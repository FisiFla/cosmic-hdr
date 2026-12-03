// SPDX-License-Identifier: GPL-3.0-only

mod app;
#[path = "../../cosmic-settings/src/pages/display/hdr.rs"]
#[allow(dead_code)]
mod hdr;
mod model;
mod strings;

use tracing_subscriber::EnvFilter;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    cosmic::applet::run::<app::App>(())
}
