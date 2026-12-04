//! shot: headless screenshot client for COSMIC test runs.
//!
//! Usage: `shot <output.ppm>`
//!
//! Captures the first wl_output of the compositor named by WAYLAND_DISPLAY (or
//! the one named by SHOT_OUTPUT, e.g. `HDMI-A-1`) via
//! ext-image-copy-capture-v1 and writes it as a binary PPM (P6, RGB, top row
//! first). Prints `<width>x<height> <shm format name>` on success.

use std::env;
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::os::fd::AsFd;
use std::process;
use std::thread;
use std::time::Duration;

use rustix::fs::{memfd_create, MemfdFlags};
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_output::{self, Transform, WlOutput}, wl_registry::WlRegistry, wl_shm::{self, WlShm}, wl_shm_pool::WlShmPool};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Formats we can read back, in order of preference.
const PREFERRED: [wl_shm::Format; 4] = [
    wl_shm::Format::Xrgb8888,
    wl_shm::Format::Argb8888,
    wl_shm::Format::Xbgr8888,
    wl_shm::Format::Abgr8888,
];

#[derive(Default)]
struct State {
    size: Option<(u32, u32)>,
    formats: Vec<wl_shm::Format>,
    session_done: bool,
    session_stopped: bool,
    ready: bool,
    failed: Option<String>,
    /// Transform the compositor reports for the frame contents.
    transform: Option<Transform>,
    /// (index into the bound outputs, name) as the compositor announces them.
    output_names: Vec<(usize, String)>,
}

impl Dispatch<WlOutput, usize> for State {
    fn event(state: &mut Self, _: &WlOutput, event: wl_output::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = event {
            state.output_names.push((*index, name));
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(state: &mut Self, _: &ExtImageCopyCaptureSessionV1, event: ext_image_copy_capture_session_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use ext_image_copy_capture_session_v1::Event;
        match event {
            Event::BufferSize { width, height } => state.size = Some((width, height)),
            Event::ShmFormat { format } => {
                if let Ok(f) = format.into_result() {
                    state.formats.push(f);
                }
            }
            Event::Done => state.session_done = true,
            Event::Stopped => state.session_stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(state: &mut Self, _: &ExtImageCopyCaptureFrameV1, event: ext_image_copy_capture_frame_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use ext_image_copy_capture_frame_v1::Event;
        match event {
            Event::Ready => state.ready = true,
            Event::Transform { transform } => state.transform = transform.into_result().ok(),
            Event::Failed { reason } => {
                state.failed = Some(match reason.into_result() {
                    Ok(FailureReason::Stopped) => "capture failed: session stopped".to_string(),
                    Ok(FailureReason::BufferConstraints) => "capture failed: buffer constraints".to_string(),
                    Ok(r) => format!("capture failed: {r:?}"),
                    Err(raw) => format!("capture failed: unknown reason {raw}"),
                });
            }
            _ => {}
        }
    }
}

/// Objects whose events carry no information we need.
macro_rules! ignore_events {
    ($($iface:ty),* $(,)?) => {
        $(
            impl Dispatch<$iface, ()> for State {
                fn event(_: &mut Self, _: &$iface, _: <$iface as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
            }
        )*
    };
}

ignore_events!(
    WlShm,
    WlShmPool,
    WlBuffer,
    ExtImageCaptureSourceV1,
    ExtOutputImageCaptureSourceManagerV1,
    ExtImageCopyCaptureManagerV1,
);

fn run(out_path: &str) -> Result<(u32, u32, wl_shm::Format), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect to Wayland display: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("registry: {e}"))?;
    let qh = queue.handle();
    let mut state = State::default();

    let shm: WlShm = globals.bind(&qh, 1..=1, ()).map_err(|e| format!("wl_shm: {e}"))?;
    let outputs: Vec<WlOutput> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|global| global.interface == "wl_output")
            .enumerate()
            .map(|(index, global)| globals.registry().bind(global.name, global.version.min(4), &qh, index))
            .collect()
    });
    let output = match env::var("SHOT_OUTPUT") {
        Ok(wanted) => {
            queue.roundtrip(&mut state).map_err(|e| format!("roundtrip: {e}"))?;
            let index = state.output_names.iter().find(|(_, name)| *name == wanted).map(|(index, _)| *index);
            let names = state.output_names.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", ");
            outputs[index.ok_or_else(|| format!("no output named {wanted} (have: {names})"))?].clone()
        }
        Err(_) => outputs.first().cloned().ok_or("no wl_output")?,
    };
    let source_mgr: ExtOutputImageCaptureSourceManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| format!("ext_output_image_capture_source_manager_v1: {e}"))?;
    let copy_mgr: ExtImageCopyCaptureManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| format!("ext_image_copy_capture_manager_v1: {e}"))?;

    let source = source_mgr.create_source(&output, &qh, ());
    // SHOT_CURSOR=1: with the cursor in the picture
    let options = if env::var_os("SHOT_CURSOR").is_some() { Options::PaintCursors } else { Options::empty() };
    let session = copy_mgr.create_session(&source, options, &qh, ());

    // Session setup: buffer_size and shm_format events until done.
    while !state.session_done {
        if state.session_stopped {
            return Err("capture session stopped before it was ready".into());
        }
        queue.blocking_dispatch(&mut state).map_err(|e| format!("dispatch: {e}"))?;
    }

    let format = PREFERRED
        .into_iter()
        .find(|f| state.formats.contains(f))
        .ok_or_else(|| format!("no supported shm format; offered: {:?}", state.formats))?;
    let (w, h) = state.size.ok_or("session sent no buffer_size")?;
    if w == 0 || h == 0 {
        return Err(format!("invalid buffer size {w}x{h}"));
    }
    let (wi, hi) = (w as i32, h as i32);
    let stride = wi * 4;
    let len = w as u64 * h as u64 * 4;

    let fd = memfd_create("shot-frame", MemfdFlags::CLOEXEC).map_err(|e| format!("memfd_create: {e}"))?;
    let file = File::from(fd);
    file.set_len(len).map_err(|e| format!("shm file: {e}"))?;
    let pool = shm.create_pool(file.as_fd(), len as i32, &qh, ());
    let buffer = pool.create_buffer(0, wi, hi, stride, format, &qh, ());

    let frame = session.create_frame(&qh, ());
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, wi, hi);
    frame.capture();
    queue.flush().map_err(|e| format!("flush: {e}"))?;

    while !state.ready {
        if let Some(reason) = state.failed.take() {
            return Err(reason);
        }
        if state.session_stopped {
            return Err("capture session stopped".into());
        }
        queue.blocking_dispatch(&mut state).map_err(|e| format!("dispatch: {e}"))?;
    }

    let mut raw = vec![0u8; len as usize];
    file.read_exact_at(&mut raw, 0).map_err(|e| format!("read shm: {e}"))?;

    // The buffer holds the output as scanned out. Undo the transform so the
    // PPM is upright; the nested backend reports a vertical flip.
    let flip_rows = match state.transform {
        None | Some(Transform::Normal) => false,
        Some(Transform::Flipped180) => true,
        Some(other) => return Err(format!("unsupported frame transform {other:?}")),
    };

    // Xrgb/Argb are stored B,G,R,X; Xbgr/Abgr are stored R,G,B,X.
    let bgr_order = matches!(format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);
    let header = format!("P6\n{w} {h}\n255\n");
    let mut out = Vec::with_capacity(header.len() + (w as usize) * (h as usize) * 3);
    out.extend_from_slice(header.as_bytes());
    let rows = raw.chunks_exact(stride as usize);
    let rows: Box<dyn Iterator<Item = &[u8]>> = if flip_rows { Box::new(rows.rev()) } else { Box::new(rows) };
    for px in rows.flat_map(|row| row.chunks_exact(4)) {
        let (r, g, b) = if bgr_order { (px[2], px[1], px[0]) } else { (px[0], px[1], px[2]) };
        out.extend_from_slice(&[r, g, b]);
    }
    fs::write(out_path, &out).map_err(|e| format!("write {out_path}: {e}"))?;

    Ok((w, h, format))
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 2 {
        eprintln!("usage: shot <output.ppm>");
        process::exit(1);
    }

    // Hard bound on the whole run, so a silent compositor cannot hang us.
    thread::spawn(|| {
        thread::sleep(TIMEOUT);
        eprintln!("shot: timed out after {}s waiting for the frame", TIMEOUT.as_secs());
        process::exit(1);
    });

    match run(&args[1]) {
        Ok((w, h, format)) => println!("{w}x{h} {format:?}"),
        Err(e) => {
            eprintln!("shot: {e}");
            process::exit(1);
        }
    }
}
