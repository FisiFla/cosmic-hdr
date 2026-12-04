//! blurwin: translucent window that asks the compositor to blur what is behind it,
//! through ext_background_effect_v1.
//!
//! Usage: `blurwin [WIDTH HEIGHT [R G B A]]`
//! Env:   `BLURWIN_NO_BLUR=1` shows the window without asking for blur.
//!
//! Defaults: 600 400 and 255 255 255 64. The colour is straight alpha; the
//! buffer stores it premultiplied. Prints `blurwin: shown WIDTHxHEIGHT` once the
//! first frame is committed, then runs until xdg_toplevel.close (SIGTERM ends it).
//! Exit codes: 0 closed, 1 Wayland failure, 2 bad arguments, 3 no
//! ext_background_effect_manager_v1 global.

use std::env;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::process;

use rustix::fs::{memfd_create, MemfdFlags};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_compositor::WlCompositor,
    wl_registry::WlRegistry,
    wl_shm::{self, WlShm},
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

const USAGE: &str = "usage: blurwin [WIDTH HEIGHT [R G B A]]";

type Failure = (i32, String);

#[derive(Default)]
struct State {
    configured: bool,
    closed: bool,
    /// Set once the buffer is attached: later configures are then committed.
    shown: Option<WlSurface>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(_: &mut Self, base: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for State {
    fn event(state: &mut Self, surface: &XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            state.configured = true;
            // An ack only counts with the next commit; the compositor keeps
            // the window hidden until its configure is answered.
            if let Some(wl_surface) = &state.shown {
                wl_surface.commit();
            }
        }
    }
}

impl Dispatch<XdgToplevel, ()> for State {
    fn event(state: &mut Self, _: &XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // Configure sizes are ignored: the window is always WIDTH x HEIGHT.
        if let xdg_toplevel::Event::Close = event {
            state.closed = true;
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
    WlCompositor,
    WlShm,
    wayland_client::protocol::wl_shm_pool::WlShmPool,
    wayland_client::protocol::wl_buffer::WlBuffer,
    wayland_client::protocol::wl_region::WlRegion,
    WlSurface,
    ExtBackgroundEffectManagerV1,
    ExtBackgroundEffectSurfaceV1,
);

fn parse_args(args: &[String]) -> Option<(u32, u32, [u8; 4])> {
    if !matches!(args.len(), 0 | 2 | 6) {
        return None;
    }
    let dimension = |s: &String| s.parse::<u32>().ok().filter(|&n| n > 0);
    let (width, height) = if args.is_empty() { (600, 400) } else { (dimension(&args[0])?, dimension(&args[1])?) };
    // The shm pool size is an i32 in the protocol.
    let stride = width.checked_mul(4)?;
    i32::try_from(stride.checked_mul(height)?).ok()?;

    let mut colour = [255, 255, 255, 64];
    if args.len() == 6 {
        for (slot, arg) in colour.iter_mut().zip(&args[2..]) {
            *slot = arg.parse::<u8>().ok()?;
        }
    }
    Some((width, height, colour))
}

/// Bytes in memory for Argb8888 are B, G, R, A, with the colour premultiplied.
fn premultiplied_pixel([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let mul = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
    [mul(b), mul(g), mul(r), a]
}

fn run(width: u32, height: u32, colour: [u8; 4]) -> Result<(), Failure> {
    let conn = Connection::connect_to_env().map_err(|e| (1, format!("cannot connect to Wayland display: {e}")))?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| (1, format!("registry: {e}")))?;
    let qh = queue.handle();
    let mut state = State::default();

    let compositor: WlCompositor = globals.bind(&qh, 1..=6, ()).map_err(|e| (1, format!("wl_compositor: {e}")))?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).map_err(|e| (1, format!("wl_shm: {e}")))?;
    let wm_base: XdgWmBase = globals.bind(&qh, 1..=6, ()).map_err(|e| (1, format!("xdg_wm_base: {e}")))?;
    let effects: ExtBackgroundEffectManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| (3, format!("no ext_background_effect_manager_v1 global: {e}")))?;

    let surface = compositor.create_surface(&qh, ());
    let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
    let toplevel = xdg_surface.get_toplevel(&qh, ());
    toplevel.set_title("blurwin".into());
    toplevel.set_app_id("blurwin".into());
    surface.commit();
    while !state.configured {
        queue.blocking_dispatch(&mut state).map_err(|e| (1, format!("dispatch: {e}")))?;
    }

    // BLURWIN_NO_BLUR: the same window without the blur request, as a control.
    if env::var_os("BLURWIN_NO_BLUR").is_none() {
        let blur = effects.get_background_effect(&surface, &qh, ());
        let region = compositor.create_region(&qh, ());
        region.add(0, 0, width as i32, height as i32);
        blur.set_blur_region(Some(&region));
        region.destroy();
    }

    let stride = width * 4;
    let len = stride as usize * height as usize;
    let fd = memfd_create("blurwin-frame", MemfdFlags::CLOEXEC).map_err(|e| (1, format!("memfd_create: {e}")))?;
    let mut file = File::from(fd);
    file.set_len(len as u64).map_err(|e| (1, format!("shm file: {e}")))?;
    let pixel = premultiplied_pixel(colour);
    let frame: Vec<u8> = std::iter::repeat(pixel).take((width * height) as usize).flatten().collect();
    file.write_all(&frame).map_err(|e| (1, format!("shm write: {e}")))?;

    let pool = shm.create_pool(file.as_fd(), len as i32, &qh, ());
    let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, wl_shm::Format::Argb8888, &qh, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, width as i32, height as i32);
    surface.commit();
    state.shown = Some(surface.clone());
    queue.flush().map_err(|e| (1, format!("flush: {e}")))?;

    println!("blurwin: shown {width}x{height}");
    io::stdout().flush().map_err(|e| (1, format!("stdout: {e}")))?;

    while !state.closed {
        queue.blocking_dispatch(&mut state).map_err(|e| (1, format!("dispatch: {e}")))?;
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some((width, height, colour)) = parse_args(&args) else {
        eprintln!("{USAGE}");
        process::exit(2);
    };
    if let Err((code, msg)) = run(width, height, colour) {
        eprintln!("blurwin: {msg}");
        process::exit(code);
    }
}
