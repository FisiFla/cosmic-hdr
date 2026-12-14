// SPDX-License-Identifier: GPL-3.0-only

//! `cosmic-hdr calibrate`: shows PQ test patterns with mpv and lets the user
//! pick the panel's peak by eye.

use crate::settings::{self, Ids, Outputs, Setting};
use cosmic_comp_config::HdrState;
use std::env;
use std::fs::{self, DirBuilder, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Set by the signal handler, so that an interrupted run says so.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// SMPTE ST 2084 inverse EOTF: cd/m2 -> signal 0..1.
pub fn pq(nits: f64) -> f64 {
    let y = (nits / 10000.0).powf(0.1593017578125);
    ((0.8359375 + 18.8515625 * y) / (1.0 + 18.6875 * y)).powf(78.84375)
}

/// The script's `pattern`, as the bytes of the PPM file: on black a square at
/// 10000 cd/m2, a tenth of the picture, and in it a square at `nits`.
pub fn pattern(nits: u32, width: usize, height: usize) -> Vec<u8> {
    let outer = (0.1 * width as f64 * height as f64).sqrt() as usize;
    let inner = outer / 2;
    let inner_code = (pq(f64::from(nits)) * 65535.0).round_ties_even() as u16;
    let mut out = format!("P6\n{width} {height}\n65535\n").into_bytes();
    let (centre_x, centre_y) = (width / 2, height / 2);
    for y in 0..height {
        for x in 0..width {
            let dx = x.abs_diff(centre_x);
            let dy = y.abs_diff(centre_y);
            let value: u16 = if dx < inner / 2 && dy < inner / 2 {
                inner_code
            } else if dx < outer / 2 && dy < outer / 2 {
                65535
            } else {
                0
            };
            let bytes = value.to_be_bytes();
            for _ in 0..3 {
                out.extend_from_slice(&bytes);
            }
        }
    }
    out
}

/// The luminances offered: COSMIC_HDR_CALIBRATE_NITS when it names some,
/// else the script's list.
pub fn steps(env: Option<&str>) -> Vec<u32> {
    let chosen: Vec<u32> = env
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|nits| nits.parse().ok())
        .collect();
    if !chosen.is_empty() {
        return chosen;
    }
    (300..1500)
        .step_by(50)
        .chain((1500..=4000).step_by(250))
        .collect()
}

const INSTRUCTIONS: &str = "Switch the TV's own tone mapping off first (LG: HDR Game mode with\n\
HGiG, or Dynamic Tone Mapping off). A white square appears, with a\n\
second square inside it. Left / Right change the inner square's\n\
luminance. Go up until the inner square can just no longer be told\n\
from the outer one, then press Enter. q or Esc leave it as it was.";

const PICK_SCRIPT: &str = "printf \"%s\\n\" \"$1\" > \"$2\"\n";

/// Whether the patterns would mean anything on output `name`: `state` is
/// the running HDR compositor's (None without one), and it has to be
/// showing HDR there. Otherwise the squares are SDR, or go to no screen at
/// all, and what gets picked would be saved as the panel's peak.
pub fn ready(state: Option<&HdrState>, name: &str) -> Result<(), String> {
    let Some(state) = state else {
        return Err(
            "calibrate needs the HDR session: log in to COSMIC (HDR), then run it there".to_owned(),
        );
    };
    match state.outputs.get(name) {
        None => Err(format!("{name} is not an output of this session")),
        Some(output) if !output.active => {
            Err(format!("{name} is not showing HDR; `cosmic-hdr` says why"))
        }
        // With HLG the peak is what the signal is scaled by, not a limit the
        // squares can find: raising it for the patterns changes every level.
        Some(output) if output.hlg => Err(format!(
            "{name} is driven with HLG, where this cannot find the peak; \
             set it with `cosmic-hdr peak N` ({name}'s nominal peak brightness)"
        )),
        Some(_) => Ok(()),
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| {
            fs::metadata(candidate)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// Installs a handler for SIGINT, SIGTERM and SIGHUP that only records the
/// signal, so that this process survives it and restores the peak. (SIG_IGN
/// would be inherited by mpv; a handler is reset on exec.) The previous
/// handlers come back on drop.
struct SignalGuard {
    previous: Vec<(libc::c_int, libc::sighandler_t)>,
}

extern "C" fn on_signal(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

impl SignalGuard {
    fn install() -> Self {
        INTERRUPTED.store(false, Ordering::SeqCst);
        let handler = on_signal as *const () as libc::sighandler_t;
        let previous = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP]
            .into_iter()
            .map(|signal| {
                // SAFETY: `on_signal` is an extern "C" fn that only stores to
                // an atomic, which is allowed in a signal handler. The previous
                // disposition is kept and restored in Drop.
                let old = unsafe { libc::signal(signal, handler) };
                (signal, old)
            })
            .collect();
        SignalGuard { previous }
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        for (signal, old) in &self.previous {
            // SAFETY: `old` is the disposition that `signal` returned when this
            // guard was installed, so putting it back restores the old state.
            unsafe {
                libc::signal(*signal, *old);
            }
        }
    }
}

fn make_work_dir() -> io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let path = env::temp_dir().join(format!(
        "cosmic-hdr-calibrate-{}-{nanos}",
        std::process::id()
    ));
    DirBuilder::new().mode(0o700).create(&path)?;
    Ok(path)
}

fn set_peak(outputs: &mut Outputs, key: &str, peak: u32) {
    if let Some(entry) = outputs.get_mut(key) {
        entry.peak_nits = peak;
    }
}

/// Keep the lock across both the temporary peak and the final write. It belongs
/// to the display even if the compositor moves the config entry from its port.
fn calibration_lock(display: &str) -> Result<fs::File, String> {
    let mut hash = DefaultHasher::new();
    display.hash(&mut hash);
    let lock =
        cosmic_comp_config::hdr_lock_file(&format!("calibrate-{:016x}.lock", hash.finish()))?;
    lock.try_lock().map_err(|err| match err {
        TryLockError::WouldBlock => "this display is already being calibrated".to_owned(),
        TryLockError::Error(err) => format!("cannot lock calibration: {err}"),
    })?;
    Ok(lock)
}

/// Apply the final peak only while the temporary one is still present. An
/// explicit change or removal during calibration takes precedence.
fn restore_in(stored: &mut Outputs, key: &str, ids: &Ids, peak: u32) -> bool {
    if let (Some(key), entry) = settings::find(stored, key, ids)
        && entry.peak_nits == Setting::Peak.limits().1
    {
        set_peak(stored, &key, peak);
        return true;
    }
    false
}

fn finish(key: &str, ids: &Ids, peak: u32) -> Result<Option<Outputs>, String> {
    let _lock = settings::write_lock()?;
    let mut stored = settings::load()?;
    if !restore_in(&mut stored, key, ids, peak) {
        return Ok(None);
    }
    settings::save(&stored)?;
    Ok(Some(stored))
}

/// On selection return the updated settings. A cancellation commits no choice.
pub fn calibrate(name: &str) -> Result<Option<Outputs>, String> {
    let mpv = find_in_path("mpv").ok_or_else(|| "calibrate needs mpv".to_owned())?;
    let state = settings::load_state().filter(HdrState::is_live);
    ready(state.as_ref(), name)?;
    settings::check_target(state.as_ref(), name)?;
    let ids = settings::ids(state.as_ref());
    let _calibration = calibration_lock(ids.get(name).map_or(name, String::as_str))?;
    let steps = steps(env::var("COSMIC_HDR_CALIBRATE_NITS").ok().as_deref());
    let guard = SignalGuard::install();
    let lock = settings::write_lock()?;
    let mut outputs = settings::load()?;
    let (key, entry) = settings::find(&outputs, name, &ids);
    let Some(key) = key.filter(|_| entry.enabled) else {
        return Err(format!(
            "{name} is not in HDR mode; run `cosmic-hdr on {name}` first"
        ));
    };
    let saved = entry.peak_nits;
    println!("{INSTRUCTIONS}");
    let work = make_work_dir().map_err(|err| format!("cannot make a work directory: {err}"))?;
    set_peak(&mut outputs, &key, Setting::Peak.limits().1);
    let raised = settings::save(&outputs);
    drop(lock);
    if let Err(err) = raised {
        let _ = fs::remove_dir(&work);
        return Err(err);
    }

    let mut outcome = session(&steps, &work, &mpv, name, saved);
    if INTERRUPTED.load(Ordering::SeqCst) {
        outcome = Err("calibrate interrupted".to_owned());
    } else if matches!(outcome, Ok(Some(_))) {
        let now = settings::load_state().filter(HdrState::is_live);
        if ready(now.as_ref(), name).is_err()
            || settings::ids(now.as_ref()).get(name) != ids.get(name)
        {
            outcome = Err(format!("the display on {name} has changed or disconnected"));
        }
    }
    let peak = match &outcome {
        Ok(Some(peak)) => *peak,
        _ => saved,
    };
    let written = finish(&key, &ids, peak);
    let _ = fs::remove_dir_all(&work);
    drop(guard);

    let written = written.map_err(|err| match &outcome {
        Err(why) => format!("{why}. Could not restore the peak: {err}"),
        Ok(_) => format!("could not finish calibration: {err}"),
    })?;
    match outcome? {
        None => Ok(None),
        Some(_) if written.is_none() => {
            Err("peak changed during calibration, leaving the new setting alone".to_owned())
        }
        Some(_) => Ok(written),
    }
}

fn session(
    steps: &[u32],
    work: &Path,
    mpv: &Path,
    name: &str,
    saved: u32,
) -> Result<Option<u32>, String> {
    let mut files = Vec::new();
    for nits in steps {
        let file = work.join(format!("{nits}.ppm"));
        fs::write(&file, pattern(*nits, 640, 360))
            .map_err(|err| format!("cannot write {}: {err}", file.display()))?;
        files.push(file);
    }
    // Run through /bin/sh by name: the temporary directory may be mounted noexec.
    let pick = work.join("pick.sh");
    fs::write(&pick, PICK_SCRIPT)
        .map_err(|err| format!("cannot write {}: {err}", pick.display()))?;

    let result = work.join("result");
    let keys = work.join("input.conf");
    let (pick_s, result_s) = (pick.display(), result.display());
    let bindings = format!(
        "RIGHT playlist-next\nUP playlist-next\n\
         LEFT playlist-prev\nDOWN playlist-prev\n\
         ENTER run /bin/sh \"{pick_s}\" \"${{filename/no-ext}}\" \"{result_s}\"; quit\n\
         KP_ENTER run /bin/sh \"{pick_s}\" \"${{filename/no-ext}}\" \"{result_s}\"; quit\n\
         q quit\nESC quit\n"
    );
    fs::write(&keys, bindings).map_err(|err| format!("cannot write {}: {err}", keys.display()))?;

    thread::sleep(Duration::from_millis(1500));

    // The step nearest the stored peak, or 800 when none is stored.
    let target = if saved == 0 { 800 } else { saved };
    let start = (0..steps.len())
        .min_by_key(|&i| steps[i].abs_diff(target))
        .unwrap_or(0);
    let mut args: Vec<String> = [
        "--no-config",
        "--no-audio",
        "--no-osc",
        "--really-quiet",
        "--no-input-default-bindings",
    ]
    .map(str::to_owned)
    .into_iter()
    .collect();
    args.extend([
        format!("--input-conf={}", keys.display()),
        "--fullscreen".to_owned(),
        format!("--fs-screen-name={name}"),
        "--image-display-duration=inf".to_owned(),
        "--loop-playlist=no".to_owned(),
        "--keep-open=always".to_owned(),
        format!("--playlist-start={start}"),
        // The files hold PQ / BT.2020 values, and are to reach the
        // compositor as they are.
        "--vf=format=gamma=pq:primaries=bt.2020".to_owned(),
        "--vo=gpu-next".to_owned(),
        "--target-colorspace-hint=yes".to_owned(),
        "--tone-mapping=clip".to_owned(),
        "--gamut-mapping-mode=clip".to_owned(),
        "--hdr-compute-peak=no".to_owned(),
        "--scale=nearest".to_owned(),
        "--osd-level=1".to_owned(),
        "--osd-font-size=28".to_owned(),
        "--osd-align-y=bottom".to_owned(),
        "--osd-msg1=${filename/no-ext} cd/m²    ← → change    Enter: use this    q: cancel"
            .to_owned(),
    ]);
    // COSMIC_HDR_CALIBRATE_IPC is for tests.
    if let Some(ipc) = env::var("COSMIC_HDR_CALIBRATE_IPC")
        .ok()
        .filter(|ipc| !ipc.is_empty())
    {
        args.push(format!("--input-ipc-server={ipc}"));
    }
    if INTERRUPTED.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let mut child = Command::new(mpv)
        .args(&args)
        .args(&files)
        .spawn()
        .map_err(|err| format!("cannot run mpv: {err}"))?;
    let status = loop {
        if INTERRUPTED.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|err| format!("cannot wait for mpv: {err}"))?
        {
            break status;
        }
        thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        return Err(format!("mpv failed ({status})"));
    }
    thread::sleep(Duration::from_millis(300));
    match fs::read_to_string(&result) {
        Ok(text) => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|nits| steps.contains(nits))
            .map(Some)
            .ok_or_else(|| "invalid calibration result".to_owned()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("cannot read calibration result: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> &'static [u8] {
        b"P6\n640 360\n65535\n"
    }

    fn pixel(data: &[u8], x: usize, y: usize) -> Vec<u8> {
        let offset = header().len() + (y * 640 + x) * 6;
        data[offset..offset + 6].to_vec()
    }

    #[test]
    fn pq_reaches_one_at_ten_thousand_nits() {
        assert!((pq(10000.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn pq_of_100_nits() {
        assert!((pq(100.0) - 0.5081).abs() < 1e-4);
    }

    #[test]
    fn pq_increases() {
        let values: Vec<f64> = [0.0, 1.0, 10.0, 100.0, 1000.0, 4000.0, 10000.0]
            .iter()
            .map(|&nits| pq(nits))
            .collect();
        assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn pattern_layout() {
        let data = pattern(1000, 640, 360);
        assert!(data.starts_with(header()));
        assert_eq!(data.len(), header().len() + 640 * 360 * 6);
        // Corner: outside the outer square.
        assert_eq!(pixel(&data, 0, 0), vec![0u8; 6]);
        // Outer square (half-width 75), outside the inner one (half-width 37).
        assert_eq!(pixel(&data, 320 + 50, 180), vec![0xff; 6]);
        assert_eq!(pixel(&data, 320 + 74, 180), vec![0xff; 6]);
        assert_eq!(pixel(&data, 320 + 75, 180), vec![0u8; 6]);
        // Centre: the inner square at 1000 cd/m2.
        let code = (pq(1000.0) * 65535.0).round_ties_even() as u16;
        let [hi, lo] = code.to_be_bytes();
        assert_eq!(pixel(&data, 320, 180), vec![hi, lo, hi, lo, hi, lo]);
    }

    #[test]
    fn steps_default_list() {
        let list = steps(None);
        assert_eq!(list.first(), Some(&300));
        assert_eq!(list.last(), Some(&4000));
        assert_eq!(list.len(), 35);
    }

    #[test]
    fn steps_from_the_environment() {
        assert_eq!(steps(Some("100 150")), vec![100, 150]);
        assert_eq!(steps(Some("  ")).len(), 35);
    }

    #[test]
    fn ready_needs_a_running_compositor_showing_hdr() {
        use cosmic_comp_config::HdrOutputState;
        assert!(ready(None, "HDMI-A-1").is_err_and(|why| why.contains("COSMIC (HDR)")));

        let mut state = HdrState::default();
        state.outputs.insert(
            "HDMI-A-1".to_owned(),
            HdrOutputState {
                capable: true,
                active: true,
                ..Default::default()
            },
        );
        state.outputs.insert(
            "DP-3".to_owned(),
            HdrOutputState {
                capable: true,
                ..Default::default()
            },
        );
        state.outputs.insert(
            "DP-1".to_owned(),
            HdrOutputState {
                capable: true,
                active: true,
                hlg: true,
                ..Default::default()
            },
        );
        assert_eq!(ready(Some(&state), "HDMI-A-1"), Ok(()));
        assert!(ready(Some(&state), "DP-1").is_err_and(|why| why.contains("HLG")));
        assert!(ready(Some(&state), "DP-3").is_err_and(|why| why.contains("not showing HDR")));
        assert!(ready(Some(&state), "DP-9").is_err_and(|why| why.contains("not an output")));
    }

    #[test]
    fn restore_follows_the_entry_to_the_display_id() {
        use cosmic_comp_config::HdrOutputConfig;
        let entry = |peak_nits, sdr_brightness_nits| HdrOutputConfig {
            enabled: true,
            peak_nits,
            sdr_brightness_nits,
            ..Default::default()
        };
        let ids: Ids = [("HDMI-A-1".to_owned(), "GSM".to_owned())].into();

        // Started under the connector name; meanwhile the compositor moved the
        // entry to the id and the brightness was changed elsewhere.
        let mut stored: Outputs = [
            ("GSM".to_owned(), entry(10000, 150)),
            ("DP-3".to_owned(), entry(600, 200)),
        ]
        .into();
        restore_in(&mut stored, "HDMI-A-1", &ids, 800);
        assert_eq!(stored["GSM"], entry(800, 150));
        assert_eq!(stored["DP-3"], entry(600, 200));

        // The entry is gone: nothing is made up.
        let mut stored: Outputs = [("DP-3".to_owned(), entry(600, 200))].into();
        restore_in(&mut stored, "HDMI-A-1", &ids, 800);
        assert_eq!(stored.len(), 1);
    }

    #[test]
    fn work_dir_is_private_and_not_reused() {
        let dir = make_work_dir();
        assert!(dir.is_ok());
        if let Ok(path) = dir {
            let mode = fs::metadata(&path).map(|m| m.permissions().mode() & 0o777);
            assert_eq!(mode.ok(), Some(0o700));
            // The name exists already: creation must fail.
            assert!(DirBuilder::new().mode(0o700).create(&path).is_err());
            let _ = fs::remove_dir(&path);
        }
    }
}
