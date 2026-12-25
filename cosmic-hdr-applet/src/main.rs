// SPDX-License-Identifier: GPL-3.0-only

mod app;
#[path = "../../cosmic-settings/src/pages/display/hdr.rs"]
#[allow(dead_code)]
mod hdr;
mod model;
mod strings;

use tracing_subscriber::EnvFilter;

/// The panel reads this process's stderr and is also its display server. When
/// the panel goes away (logout, panel restart) the toolkit still reports the
/// lost display with `eprintln!`, which panics because nobody reads the pipe
/// any more: a core dump at every logout. An applet without its panel has
/// nothing left to do: leave.
fn exit_when_panel_is_gone() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info
            .payload_as_str()
            .is_some_and(|msg| msg.starts_with("failed printing to std"))
        {
            // Not `exit`: other threads may still be using what the exit
            // handlers would tear down.
            unsafe { libc::_exit(1) }
        }
        default_hook(info);
    }));
}

fn main() -> cosmic::iced::Result {
    exit_when_panel_is_gone();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    cosmic::applet::run::<app::App>(())
}
