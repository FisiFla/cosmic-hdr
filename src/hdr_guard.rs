// SPDX-License-Identifier: GPL-3.0-only

//! The compositor switches a display to HDR by setting the `Colorspace` and
//! `HDR_OUTPUT_METADATA` connector properties, and clears them on a clean exit.
//! cosmic-session kills the compositor (SIGKILL) at logout, so nothing clears
//! them and the next thing on screen has wrong colours. A killed process cannot
//! clean up, so this small guard process does it: it outlives the compositor,
//! waits for the pipe to close and then takes HDR signalling off the connectors.

use std::{
    collections::HashMap,
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    process::{Child, Command, Stdio},
};

use smithay::reexports::drm::{
    self, ClientCapability, Device as _,
    control::{
        self, AtomicCommitFlags, Device as ControlDevice, atomic::AtomicModeReq, connector,
        property,
    },
};

const DRM_FD: libc::c_int = 3;
const PIPE_FD: libc::c_int = 4;

/// Guard process entry point, called with `--hdr-guard` before anything else runs.
pub fn main() -> ! {
    // A session teardown signals everything at once; the guard has to outlive the compositor.
    // SAFETY: setting a disposition to SIG_IGN has no preconditions.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }

    // SAFETY: F_GETFD only queries the descriptor; it does not take ownership.
    if unsafe { libc::fcntl(DRM_FD, libc::F_GETFD) } == -1 {
        eprintln!("cosmic-comp hdr guard: DRM fd {DRM_FD} is not open");
        std::process::exit(1);
    }
    // SAFETY: fd 3 was checked to be open and is handed to us for exclusive use.
    let device = GuardDevice(unsafe { OwnedFd::from_raw_fd(DRM_FD) });

    // When the compositor dies, logind takes the device away within
    // milliseconds. Looking the property names up now leaves a handful of
    // calls for then. A failure here shows up again, and is reported, later.
    let mut names = PropertyNames::new();
    let _ = colour_props(&device, &mut names);

    if !compositor_died() {
        std::process::exit(0);
    }
    match reset(&device, &mut names) {
        Ok(_) => std::process::exit(0),
        Err(err) => {
            eprintln!("cosmic-comp hdr guard: reset failed: {err}");
            std::process::exit(1);
        }
    }
}

/// Waits for the compositor to end. `false`: it said that it shut down cleanly
/// (and so took HDR off itself); `true`: it is gone without saying so.
fn compositor_died() -> bool {
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() };
    loop {
        let mut pfd = libc::pollfd {
            fd: PIPE_FD,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd is a valid, initialised pollfd and the count is 1.
        let n = unsafe { libc::poll(&mut pfd, 1, 1000) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            eprintln!("cosmic-comp hdr guard: poll failed: {err}");
            return true;
        }
        if n == 0 {
            // Fallback in case a stray copy of the pipe's write end is still open.
            // SAFETY: getppid has no preconditions.
            if unsafe { libc::getppid() } != parent {
                return true;
            }
            continue;
        }

        let mut byte = 0u8;
        // SAFETY: reads at most one byte into a valid buffer of that size.
        let r = unsafe { libc::read(PIPE_FD, (&mut byte as *mut u8).cast(), 1) };
        if r >= 1 {
            return false;
        }
        if r < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        // EOF (or a read error): no clean-shutdown byte will come.
        return true;
    }
}

struct GuardDevice(OwnedFd);

impl AsFd for GuardDevice {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl drm::Device for GuardDevice {}
impl control::Device for GuardDevice {}

/// What a property is, by handle: `Some(true)` for `HDR_OUTPUT_METADATA` (a
/// blob), `Some(false)` for `Colorspace` (an enum), `None` for all others.
/// Handles belong to the device, so they stay valid for every open of it.
type PropertyNames = HashMap<property::Handle, Option<bool>>;

struct ColourProp {
    connector: connector::Handle,
    prop: property::Handle,
    value: property::RawValue,
    blob: bool,
}

/// The HDR signalling properties of every connector, with their current values.
///
/// A connector or a property that cannot be read is left out: one that went
/// away in the meantime (a monitor behind a dock) must not keep the others
/// from being reset.
fn colour_props(device: &GuardDevice, names: &mut PropertyNames) -> io::Result<Vec<ColourProp>> {
    let mut found = Vec::new();
    for &connector in device.resource_handles()?.connectors() {
        let Ok(props) = device.get_properties(connector) else {
            continue;
        };
        for (&prop, &value) in props.iter() {
            let kind = match names.get(&prop) {
                Some(kind) => *kind,
                None => {
                    let Ok(info) = device.get_property(prop) else {
                        continue;
                    };
                    let kind = match info.name().to_bytes() {
                        b"Colorspace" => Some(false),
                        b"HDR_OUTPUT_METADATA" => Some(true),
                        _ => None,
                    };
                    names.insert(prop, kind);
                    kind
                }
            };
            if let Some(blob) = kind {
                found.push(ColourProp {
                    connector,
                    prop,
                    value,
                    blob,
                });
            }
        }
    }
    Ok(found)
}

/// Takes HDR signalling off every connector that has it on, and leaves all
/// else as it is: whatever shows next (the console, a greeter) keeps its mode.
/// Returns `Ok(false)` when there was nothing to take off.
fn reset(device: &GuardDevice, names: &mut PropertyNames) -> io::Result<bool> {
    let mut props = colour_props(device, names)?;
    props.retain(|prop| prop.value != 0);
    if props.is_empty() {
        return Ok(false);
    }
    let request = || {
        let mut req = AtomicModeReq::new();
        for prop in &props {
            let off = if prop.blob {
                property::Value::Blob(0)
            } else {
                property::Value::UnsignedRange(0)
            };
            req.add_property(prop.connector, prop.prop, off);
        }
        req
    };

    // The compositor set this on the shared file description; failure shows in the commit.
    let _ = device.set_client_capability(ClientCapability::Atomic, true);
    match device.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request()) {
        Err(err) if err.raw_os_error() == Some(libc::EACCES) => {}
        result => return result.map(|_| true),
    }

    // logind was faster and took DRM master from the compositor's file
    // description. A new open of the device becomes master when there is none;
    // when another compositor is master by now, this fails and that one is in
    // charge of the connectors anyway.
    let fresh = File::options()
        .read(true)
        .write(true)
        .open(format!("/proc/self/fd/{}", device.0.as_raw_fd()))?;
    let fresh = GuardDevice(fresh.into());
    fresh.set_client_capability(ClientCapability::Atomic, true)?;
    fresh.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request())?;
    Ok(true)
}

/// Compositor side: owns the guard child and the write end of its pipe.
#[derive(Debug)]
pub struct HdrGuard {
    child: Child,
    pipe_write: OwnedFd,
}

impl Drop for HdrGuard {
    fn drop(&mut self) {
        // Clean shutdown: the guard sees the byte and leaves the device alone.
        // SAFETY: writes one byte from a valid buffer to an owned fd.
        let _ = unsafe { libc::write(self.pipe_write.as_raw_fd(), b"c".as_ptr().cast(), 1) };
        let _ = self.child.try_wait();
    }
}

fn dup_cloexec(fd: libc::c_int) -> io::Result<OwnedFd> {
    // SAFETY: F_DUPFD_CLOEXEC returns a new descriptor or -1.
    let new = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    if new == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `new` is a freshly created descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

/// Starts a guard process that takes HDR off `drm` if the compositor dies without a clean shutdown.
pub fn spawn(drm: BorrowedFd<'_>) -> io::Result<HdrGuard> {
    let mut fds: [libc::c_int; 2] = [-1, -1];
    // SAFETY: pipe2 writes two descriptors into the array on success.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created by pipe2 and nothing else owns them.
    let pipe_read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let pipe_write = unsafe { OwnedFd::from_raw_fd(fds[1]) };

    let drm_dup = dup_cloexec(drm.as_raw_fd())?;
    let pipe_read_dup = dup_cloexec(pipe_read.as_raw_fd())?;
    let drm_raw = drm_dup.as_raw_fd();
    let pipe_raw = pipe_read_dup.as_raw_fd();

    // Not `current_exe()`: after an update of the package the running binary
    // is a deleted file, whose name cannot be started. This link can.
    let mut command = Command::new("/proc/self/exe");
    command
        .arg("--hdr-guard")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    // SAFETY: the closure only calls dup2 and reads errno, which are async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(drm_raw, DRM_FD) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::dup2(pipe_raw, PIPE_FD) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;

    drop(drm_dup);
    drop(pipe_read_dup);
    drop(pipe_read);

    Ok(HdrGuard { child, pipe_write })
}
