// SPDX-License-Identifier: GPL-3.0-only

//! User-visible strings of the applet, in English.

/// Application id; also the desktop file name the applet is installed under.
pub const APP_ID: &str = "cosmic-hdr-applet";

pub const TOOLTIP: &str = "HDR";
pub const NO_HDR_SESSION: &str = "HDR needs the COSMIC (HDR) session. Pick it at the login screen.";
pub const NO_DISPLAY: &str = "No connected display can do HDR.";
pub const REFUSED: &str = "HDR could not be switched on for this display.";
pub const UNREADABLE: &str = "The stored HDR settings cannot be read, so they are not changed here. Run “cosmic-hdr” in a terminal for details.";
pub const SDR_BRIGHTNESS: &str = "SDR brightness";
pub const DISPLAY_SETTINGS: &str = "Display settings…";

/// A brightness value as shown on the slider, e.g. "200 nits".
pub fn nits(value: u32) -> String {
    format!("{value} nits")
}
