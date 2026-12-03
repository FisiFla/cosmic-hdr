// SPDX-License-Identifier: GPL-3.0-only

//! SIGTERM and SIGINT stop the compositor through its normal shutdown path.
//!
//! Without this a terminated compositor never runs the commit that takes HDR
//! signalling off its connectors, and the next DRM master inherits a display
//! that still expects PQ.
//!
//! A handler writing to an eventfd, not a signalfd: nothing has to be blocked,
//! so threads that already run and the programs the compositor spawns keep
//! their default signal handling. The handler is one-shot: it puts both
//! signals back to their default, so a second one of either kind terminates
//! the process as it always did.

use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::atomic::{AtomicI32, Ordering},
};

use calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};
use tracing::info;

use crate::state::State;

static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(_: libc::c_int) {
    let fd = WAKE_FD.load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    // SAFETY: only async-signal-safe calls; errno is put back.
    unsafe {
        let errno = *libc::__errno_location();
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        let one = 1u64;
        libc::write(fd, (&raw const one).cast(), size_of::<u64>());
        *libc::__errno_location() = errno;
    }
}

/// Makes SIGTERM and SIGINT set `should_stop`.
pub fn watch(handle: &LoopHandle<'static, State>) -> io::Result<()> {
    // SAFETY: plain syscall, the result is checked before it becomes an fd.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let raw = fd.as_raw_fd();

    // The source keeps the eventfd open for as long as the loop lives.
    handle
        .insert_source(
            Generic::new(fd, Interest::READ, Mode::Level),
            |_, fd, state| {
                let mut count = 0u64;
                // SAFETY: reads at most eight bytes into `count`.
                unsafe {
                    libc::read(fd.as_raw_fd(), (&raw mut count).cast(), size_of::<u64>());
                }
                info!("Termination signal, shutting down");
                state.common.should_stop = true;
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| io::Error::other(err.to_string()))?;
    WAKE_FD.store(raw, Ordering::Relaxed);

    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: `on_signal` is async-signal-safe and has the handler ABI.
        let res = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut())
        };
        if res != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
