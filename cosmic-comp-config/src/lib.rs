// SPDX-License-Identifier: GPL-3.0-only

use cosmic_config::{CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

use crate::input::TouchpadOverride;

pub mod input;
#[cfg(feature = "output")]
pub mod output;
pub mod workspace;

#[derive(Debug, Deserialize, Serialize, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdidProduct {
    pub manufacturer: [char; 3],
    pub product: u16,
    pub serial: Option<u32>,
    pub manufacture_week: i32,
    pub manufacture_year: i32,
    pub model_year: Option<i32>,
}

#[cfg(feature = "libdisplay-info")]
impl From<libdisplay_info::edid::VendorProduct> for EdidProduct {
    fn from(vp: libdisplay_info::edid::VendorProduct) -> Self {
        Self {
            manufacturer: vp.manufacturer,
            product: vp.product,
            serial: vp.serial,
            manufacture_week: vp.manufacture_week,
            manufacture_year: vp.manufacture_year,
            model_year: vp.model_year,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyboardConfig {
    /// Boot state for numlock
    pub numlock_state: NumlockState,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumlockState {
    BootOn,
    #[default]
    BootOff,
    LastBoot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AppearanceConfig {
    pub clip_floating_windows: bool,
    pub clip_tiled_windows: bool,
    pub shadow_tiled_windows: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        AppearanceConfig {
            clip_floating_windows: true,
            clip_tiled_windows: true,
            shadow_tiled_windows: false,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecorationPreference {
    ClientSide,
    #[default]
    ServerSide,
}

/// Keep the lock files outside the compositor's watched configuration directory.
/// The settings themselves can be replaced by rename, so locking them is unsafe.
pub fn hdr_lock_file(name: &str) -> Result<std::fs::File, String> {
    use std::{
        fs::{self, File},
        os::unix::fs::OpenOptionsExt,
    };

    let dir = cosmic_config::get_config_dir()
        .ok_or("no config directory")?
        .join("cosmic-hdr");
    let open = || {
        fs::create_dir_all(&dir)?;
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(dir.join(name))
    };
    open().map_err(|err| format!("cannot open {name}: {err}"))
}

/// All DRM connector names, including unplugged ports. Keep names stable
/// when a cable moves between two cards that both offer e.g. DP-1.
pub fn drm_connectors() -> std::io::Result<Vec<String>> {
    let mut ports = Vec::new();
    for entry in std::fs::read_dir("/sys/class/drm")? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if let Some((card, _)) = name.split_once('-')
            && card
                .strip_prefix("card")
                .and_then(|n| n.parse::<u32>().ok())
                .is_some()
        {
            ports.push(name);
        }
    }
    ports.sort();
    Ok(ports)
}

/// A short name is safe only when it identifies a single port.
pub fn connector_name<'a>(port: &'a str, ports: &[String]) -> &'a str {
    let Some((_, short)) = port.split_once('-') else {
        return port;
    };
    if ports.iter().any(|other| other == port)
        && !ports.iter().any(|other| {
            other != port && other.split_once('-').is_some_and(|(_, name)| name == short)
        })
    {
        short
    } else {
        port
    }
}

/// HDR settings of one output. Stored in `hdr_outputs` under the display's
/// id (see [`HdrOutputState::id`]), or under the connector name for legacy
/// entries and displays without an id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrOutputConfig {
    /// Drive the output as HDR: BT.2020 with PQ (HDR10), or with HLG for a
    /// display that announces HLG alone
    pub enabled: bool,
    /// Luminance of SDR white in cd/m²
    pub sdr_brightness_nits: u32,
    /// Brightest luminance the panel is sent, in cd/m². 0 = automatic: what
    /// the display reports in its EDID, or [`HDR_FALLBACK_PEAK_NITS`].
    pub peak_nits: u32,
    /// How far SDR colours are stretched towards the display's gamut, in percent (0 = BT.709, 100 = BT.2020)
    pub sdr_gamut_wideness: u32,
    /// Send HDR even though the display's EDID does not announce it (for
    /// displays behind a receiver or switch that hides the EDID's HDR block)
    pub force: bool,
}

impl Default for HdrOutputConfig {
    fn default() -> Self {
        HdrOutputConfig {
            enabled: false,
            sdr_brightness_nits: 200,
            peak_nits: 0,
            sdr_gamut_wideness: 0,
            force: false,
        }
    }
}

/// Peak luminance used when the config says automatic and the display reports none.
pub const HDR_FALLBACK_PEAK_NITS: u32 = 800;

/// Name of the state key the compositor reports HDR state under
/// (`cosmic-config` state of `com.system76.CosmicComp`, version 1).
pub const HDR_STATE_KEY: &str = "hdr_state";

/// Why an output cannot be driven as HDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HdrUnavailable {
    /// The connector lacks `Colorspace` (with `BT2020_RGB`) or `HDR_OUTPUT_METADATA`.
    NoConnectorSupport,
    /// The display's EDID lists neither the PQ nor the HLG transfer function,
    /// or there is no EDID.
    DisplayNotHdr,
    /// The driver refused the HDR signal, or the output did not come up with it.
    Refused,
}

/// What the compositor knows about one output, as reported in [`HdrState`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrOutputState {
    /// HDR can be switched on for this output.
    pub capable: bool,
    /// HDR frames are being shown on this output.
    pub active: bool,
    /// Set when `capable` is false, or when the last request to switch HDR on failed.
    pub unavailable: Option<HdrUnavailable>,
    /// Desired content max luminance from the display's EDID, in cd/m².
    pub edid_peak_nits: Option<u32>,
    /// Peak luminance in effect (or that would be, with HDR on), in cd/m².
    pub peak_nits: u32,
    /// HDR is (or would be) sent as HLG, not as PQ: the display announces
    /// HLG alone.
    pub hlg: bool,
    /// Value of the connector's `max bpc` property, where it has one.
    pub max_bpc: Option<u32>,
    /// Id of the display on this connector (`hdr_outputs` key); None without a readable EDID
    pub id: Option<String>,
    /// The ICC profile `icc_outputs` names for this output; None when it names none.
    pub icc: Option<IccOutputState>,
}

/// The ICC profile of one output, as reported in [`HdrOutputState::icc`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IccOutputState {
    /// The file `icc_outputs` names.
    pub path: String,
    /// The profile's own description, where it was read and has one.
    pub description: Option<String>,
    /// The picture is being converted with the profile. False while the
    /// output is in HDR mode, which has its own conversion, and for a profile
    /// that cannot be used.
    pub active: bool,
    /// Why the profile cannot be used.
    pub error: Option<String>,
}

/// HDR state of all outputs, written by the compositor for settings tools.
///
/// The file outlives the compositor, so readers check [`HdrState::is_live`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrState {
    /// Process id of the compositor that wrote this.
    pub pid: u32,
    /// Its start time: field 22 of `/proc/<pid>/stat`, in clock ticks since boot.
    pub start_time: u64,
    /// Keyed by connector name (the id, when there is one, is in each output's `id`).
    pub outputs: HashMap<String, HdrOutputState>,
}

/// Start time of process `pid` (field 22 of `/proc/<pid>/stat`), if it exists.
pub fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat_start_time(&stat)
}

// The command name (field 2) may contain spaces and parentheses; fields are
// counted from the last ')'.
fn parse_stat_start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_ascii_whitespace().nth(19)?.parse().ok()
}

impl HdrState {
    /// State for the calling process, with no outputs yet.
    pub fn for_this_process() -> Self {
        let pid = std::process::id();
        HdrState {
            pid,
            start_time: process_start_time(pid).unwrap_or(0),
            outputs: HashMap::new(),
        }
    }

    /// Whether the compositor that wrote this state is still running.
    pub fn is_live(&self) -> bool {
        self.pid != 0 && process_start_time(self.pid) == Some(self.start_time)
    }
}

#[cfg(test)]
mod hdr_state_tests {
    use super::*;

    #[test]
    fn connector_names_disambiguate_cards_before_edid_lookup() {
        let ports = [
            "card0-DP-1".into(),
            "card1-DP-1".into(),
            "card0-HDMI-A-1".into(),
        ];
        assert_eq!(connector_name("card0-DP-1", &ports), "card0-DP-1");
        assert_eq!(connector_name("card1-DP-1", &ports), "card1-DP-1");
        assert_eq!(connector_name("card0-HDMI-A-1", &ports), "HDMI-A-1");
        assert_eq!(connector_name("card1-DP-1", &[]), "card1-DP-1");
    }

    #[test]
    fn stat_start_time_survives_odd_command_names() {
        let stat =
            "4242 (a b) c) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 6 0 0 20 0 3 0 987654 1000 200";
        assert_eq!(parse_stat_start_time(stat), Some(987654));
        assert_eq!(parse_stat_start_time("garbage"), None);
    }

    #[test]
    fn this_process_is_live_and_a_stale_one_is_not() {
        let state = HdrState::for_this_process();
        assert!(state.is_live());
        assert!(
            !HdrState {
                start_time: state.start_time + 1,
                ..state.clone()
            }
            .is_live()
        );
        assert!(!HdrState::default().is_live());
    }

    #[test]
    fn output_state_id_round_trips_and_is_optional() {
        let state = HdrState {
            pid: 1,
            start_time: 2,
            outputs: HashMap::from([(
                "HDMI-A-1".into(),
                HdrOutputState {
                    capable: true,
                    id: Some("GSM LG_TV_SSCR2 cad5f10d".into()),
                    ..Default::default()
                },
            )]),
        };
        let text = ron::to_string(&state).unwrap();
        assert_eq!(ron::from_str::<HdrState>(&text).unwrap(), state);
        // A state written before the id existed still parses, with no id.
        let old = r#"(pid: 3, outputs: {"HDMI-A-1": (capable: true, peak_nits: 700)})"#;
        let parsed: HdrState = ron::from_str(old).unwrap();
        assert_eq!(parsed.outputs["HDMI-A-1"].id, None);
        assert_eq!(parsed.outputs["HDMI-A-1"].peak_nits, 700);
        // ... and one written before HLG output existed is PQ.
        assert!(!parsed.outputs["HDMI-A-1"].hlg);
    }

    #[test]
    fn state_round_trips_through_ron() {
        let mut state = HdrState {
            pid: 7,
            start_time: 9,
            outputs: HashMap::new(),
        };
        state.outputs.insert(
            "HDMI-A-1".into(),
            HdrOutputState {
                capable: true,
                active: true,
                unavailable: None,
                edid_peak_nits: Some(1000),
                peak_nits: 700,
                hlg: true,
                max_bpc: Some(10),
                id: None,
                icc: Some(IccOutputState {
                    path: "/home/someone/.local/share/cosmic-hdr/profiles/tv-0a1b2c3d.icc".into(),
                    description: Some("TV, calibrated".into()),
                    active: false,
                    error: Some("the file is not a display profile".into()),
                }),
            },
        );
        state.outputs.insert(
            "DP-3".into(),
            HdrOutputState {
                unavailable: Some(HdrUnavailable::DisplayNotHdr),
                ..Default::default()
            },
        );
        let text = ron::to_string(&state).unwrap();
        assert_eq!(ron::from_str::<HdrState>(&text).unwrap(), state);
        // Fields this build does not know are tolerated, missing ones defaulted.
        let sparse = r#"(pid: 3, outputs: {"X": (capable: true)})"#;
        let parsed: HdrState = ron::from_str(sparse).unwrap();
        assert_eq!(parsed.pid, 3);
        assert!(parsed.outputs["X"].capable);
        assert_eq!(parsed.outputs["X"].icc, None);
        // ... also inside what is reported about a profile
        let profile = r#"(pid: 3, outputs: {"X": (icc: Some((path: "/p.icc", later: 1)))})"#;
        let parsed: HdrState = ron::from_str(profile).unwrap();
        let icc = parsed.outputs["X"].icc.as_ref().unwrap();
        assert_eq!(icc.path, "/p.icc");
        assert!(!icc.active && icc.error.is_none() && icc.description.is_none());
    }
}

#[derive(Clone, Debug, PartialEq, CosmicConfigEntry)]
#[version = 1]
pub struct CosmicCompConfig {
    pub workspaces: workspace::WorkspaceConfig,
    pub pinned_workspaces: Vec<workspace::PinnedWorkspace>,
    pub input_default: input::InputConfig,
    pub input_touchpad: input::InputConfig,
    pub input_touchpad_override: TouchpadOverride,
    pub input_devices: HashMap<String, input::InputConfig>,
    pub xkb_config: XkbConfig,
    pub keyboard_config: KeyboardConfig,
    /// Autotiling enabled
    pub autotile: bool,
    /// Determines the behavior of the autotile variable
    /// If set to Global, autotile applies to all windows in all workspaces
    /// If set to PerWorkspace, autotile only applies to new windows, and new workspaces
    pub autotile_behavior: TileBehavior,
    /// Active hint enabled
    pub active_hint: bool,
    /// Enables changing keyboard focus to windows when the cursor passes into them
    pub focus_follows_cursor: bool,
    /// Enables warping the cursor to the focused window when focus changes due to keyboard input
    pub cursor_follows_focus: bool,
    /// The delay in milliseconds before focus follows mouse (if enabled)
    pub focus_follows_cursor_delay: u64,
    /// Let X11 applications scale themselves
    pub descale_xwayland: XwaylandDescaling,
    /// Let X11 applications snoop on certain key-presses to allow for global shortcuts
    pub xwayland_eavesdropping: XwaylandEavesdropping,
    /// Let X11 applications emulate input without asking, except those denied in `xwayland_ei_apps`
    pub xwayland_ei_no_prompt: bool,
    /// Remembered answers for X11 applications emulating input
    pub xwayland_ei_apps: HashMap<String, XwaylandEiDecision>,
    /// The threshold before windows snap themselves to output edges
    pub edge_snap_threshold: u32,
    pub accessibility_zoom: ZoomConfig,
    pub appearance_settings: AppearanceConfig,
    /// When the cursor hides itself: idle, fullscreen idle, typing, touch
    pub cursor_hide: CursorHideConfig,
    /// Briefly magnify the cursor when the pointer is shaken, to help locate it
    pub cursor_shake_to_find: bool,
    /// Cursor size in logical pixels. `None` falls back to `$XCURSOR_SIZE`
    pub cursor_size: Option<u32>,
    pub activation_policy: ActivationPolicy,
    pub decoration_preference: DecorationPreference,
    /// HDR settings per display, keyed by display id (e.g. `GSM LG_TV_SSCR2 cad5f10d`),
    /// or by connector name (e.g. `HDMI-A-1`) for legacy entries and displays without an id
    pub hdr_outputs: HashMap<String, HdrOutputConfig>,
    /// ICC profile per display: the path of the file, keyed like `hdr_outputs`.
    /// Used while the display is not in HDR mode.
    pub icc_outputs: HashMap<String, String>,
}

impl Default for CosmicCompConfig {
    fn default() -> Self {
        Self {
            workspaces: Default::default(),
            pinned_workspaces: Vec::new(),
            input_default: Default::default(),
            // By default, enable tap-to-click and disable-while-typing.
            input_touchpad: input::InputConfig {
                state: input::DeviceState::Enabled,
                click_method: Some(input::ClickMethod::Clickfinger),
                disable_while_typing: Some(true),
                tap_config: Some(input::TapConfig {
                    enabled: true,
                    button_map: Some(input::TapButtonMap::LeftRightMiddle),
                    drag: true,
                    drag_lock: false,
                }),
                ..Default::default()
            },
            input_touchpad_override: Default::default(),
            input_devices: Default::default(),
            xkb_config: Default::default(),
            keyboard_config: Default::default(),
            autotile: Default::default(),
            autotile_behavior: Default::default(),
            active_hint: true,
            focus_follows_cursor: false,
            cursor_follows_focus: false,
            focus_follows_cursor_delay: 250,
            descale_xwayland: XwaylandDescaling::Fractional,
            xwayland_eavesdropping: XwaylandEavesdropping::default(),
            xwayland_ei_no_prompt: false,
            xwayland_ei_apps: HashMap::new(),
            edge_snap_threshold: 0,
            accessibility_zoom: ZoomConfig::default(),
            appearance_settings: AppearanceConfig::default(),
            cursor_hide: CursorHideConfig::default(),
            cursor_shake_to_find: true,
            cursor_size: None,
            activation_policy: ActivationPolicy::default(),
            decoration_preference: DecorationPreference::default(),
            hdr_outputs: HashMap::new(),
            icc_outputs: HashMap::new(),
        }
    }
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Deserialize, Serialize)]
pub enum TileBehavior {
    #[default]
    Global,
    PerWorkspace,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct XkbConfig {
    pub rules: String,
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: Option<String>,
    #[serde(default = "default_repeat_delay")]
    pub repeat_delay: u32,
    #[serde(default = "default_repeat_rate")]
    pub repeat_rate: u32,
}

impl Default for XkbConfig {
    fn default() -> XkbConfig {
        XkbConfig {
            rules: String::new(),
            model: String::new(),
            layout: String::new(),
            variant: String::new(),
            options: None,
            repeat_delay: default_repeat_delay(),
            repeat_rate: default_repeat_rate(),
        }
    }
}

fn default_repeat_rate() -> u32 {
    25
}

fn default_repeat_delay() -> u32 {
    600
}

/// What the cursor idle timer should do when it fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HideDecision {
    /// Nothing applies in this context; drop the timer until the next activity.
    Drop,
    /// Hide the cursor now.
    Hide,
    /// Not yet — re-arm for this long.
    RearmAfter(Duration),
}

/// When the cursor hides itself. Every trigger is revealed by pointer input, so
/// these differ only in what arms the hide and after how long.
// `default`: a trigger added later must not make every existing file fail to
// deserialize, which `get_entry` would swallow as "reset everyone to defaults".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct CursorHideConfig {
    /// Seconds of pointer inactivity before hiding, anywhere. `None` disables.
    pub idle_timeout: Option<u32>,
    /// Seconds of pointer inactivity before hiding over a fullscreen window.
    /// Shortens `idle_timeout` in fullscreen; it never lengthens it.
    pub fullscreen_idle_timeout: Option<u32>,
    /// Hide as soon as a key is pressed.
    pub while_typing: bool,
    /// Hide on touch input, until the pointer next moves.
    pub after_touch: bool,
}

impl CursorHideConfig {
    /// The shortest timeout that applies right now, if any.
    pub fn effective_timeout(&self, fullscreen: bool) -> Option<Duration> {
        let secs = if fullscreen {
            match (self.idle_timeout, self.fullscreen_idle_timeout) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        } else {
            self.idle_timeout
        }?;
        Some(Duration::from_secs(secs as u64))
    }

    /// What to do when the idle timer fires after `elapsed` without pointer input.
    pub fn resolve(&self, elapsed: Duration, fullscreen: bool) -> HideDecision {
        match self.effective_timeout(fullscreen) {
            None => HideDecision::Drop,
            Some(timeout) if elapsed >= timeout => HideDecision::Hide,
            Some(timeout) => HideDecision::RearmAfter(timeout - elapsed),
        }
    }

    /// How long to wait before the idle timer should next fire, given how long
    /// it has been since the last pointer event. Pessimistic: fullscreen only
    /// ever shortens a timeout, so arming as if fullscreen cannot fire too
    /// late, and `resolve` corrects an early fire once the context is known.
    pub fn arm_delay(&self, since_pointer_activity: Duration) -> Option<Duration> {
        Some(
            self.effective_timeout(true)?
                .saturating_sub(since_pointer_activity),
        )
    }
}

impl Default for CursorHideConfig {
    fn default() -> Self {
        CursorHideConfig {
            idle_timeout: None,
            fullscreen_idle_timeout: Some(3),
            while_typing: false,
            after_touch: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct ZoomConfig {
    pub start_on_login: bool,
    pub show_overlay: bool,
    pub increment: u32,
    pub view_moves: ZoomMovement,
    pub enable_mouse_zoom_shortcuts: bool,
}

impl ZoomConfig {
    pub const ZOOM_INCREMENT_PRESETS: &[u32] = &[10, 25, 50, 75, 100, 150, 200];
}

impl Default for ZoomConfig {
    fn default() -> Self {
        ZoomConfig {
            start_on_login: false,
            show_overlay: true,
            increment: 50,
            view_moves: ZoomMovement::Continuously,
            enable_mouse_zoom_shortcuts: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum ZoomMovement {
    OnEdge,
    Centered,
    Continuously,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct XwaylandEavesdropping {
    pub keyboard: EavesdroppingKeyboardMode,
    pub pointer: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum EavesdroppingKeyboardMode {
    #[default]
    None,
    Modifiers,
    Combinations,
    All,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, Default, PartialEq, Eq)]
pub enum ActivationPolicy {
    #[default]
    Focus,
    FocusIfActiveWorkspace,
    Urgent,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
pub enum XwaylandEiDecision {
    Allow,
    Deny,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum XwaylandDescaling {
    #[serde(rename = "true")]
    Enabled,
    #[serde(rename = "false")]
    Disabled,
    #[default]
    Fractional,
}

#[cfg(test)]
mod test {
    use super::{CursorHideConfig, HideDecision};
    use std::time::Duration;

    const OFF: CursorHideConfig = CursorHideConfig {
        idle_timeout: None,
        fullscreen_idle_timeout: None,
        while_typing: false,
        after_touch: false,
    };

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn no_timeout_never_hides() {
        assert_eq!(OFF.resolve(secs(600), false), HideDecision::Drop);
        assert_eq!(OFF.resolve(secs(600), true), HideDecision::Drop);
    }

    #[test]
    fn global_timeout_applies_everywhere() {
        let cfg = CursorHideConfig {
            idle_timeout: Some(10),
            ..OFF
        };
        assert_eq!(
            cfg.resolve(secs(4), false),
            HideDecision::RearmAfter(secs(6))
        );
        assert_eq!(cfg.resolve(secs(10), false), HideDecision::Hide);
        // A fullscreen window must not suppress an enabled global timeout.
        assert_eq!(cfg.resolve(secs(10), true), HideDecision::Hide);
    }

    #[test]
    fn fullscreen_timeout_only_applies_in_fullscreen() {
        let cfg = CursorHideConfig {
            fullscreen_idle_timeout: Some(3),
            ..OFF
        };
        assert_eq!(cfg.resolve(secs(3), true), HideDecision::Hide);
        assert_eq!(cfg.resolve(secs(600), false), HideDecision::Drop);
    }

    #[test]
    fn fullscreen_shortens_but_never_lengthens() {
        let short_fs = CursorHideConfig {
            idle_timeout: Some(10),
            fullscreen_idle_timeout: Some(3),
            ..OFF
        };
        assert_eq!(short_fs.resolve(secs(3), true), HideDecision::Hide);
        assert_eq!(
            short_fs.resolve(secs(3), false),
            HideDecision::RearmAfter(secs(7))
        );

        let long_fs = CursorHideConfig {
            idle_timeout: Some(3),
            fullscreen_idle_timeout: Some(30),
            ..OFF
        };
        assert_eq!(long_fs.resolve(secs(3), true), HideDecision::Hide);
    }

    #[test]
    fn boundary_is_inclusive() {
        let cfg = CursorHideConfig {
            idle_timeout: Some(5),
            ..OFF
        };
        assert_eq!(
            cfg.resolve(Duration::from_millis(4999), false),
            HideDecision::RearmAfter(Duration::from_millis(1))
        );
        assert_eq!(cfg.resolve(secs(5), false), HideDecision::Hide);
        assert_eq!(cfg.resolve(secs(6), false), HideDecision::Hide);
    }

    #[test]
    fn arm_delay_measures_from_the_last_pointer_event() {
        let cfg = CursorHideConfig {
            idle_timeout: Some(10),
            ..OFF
        };
        assert_eq!(cfg.arm_delay(Duration::ZERO), Some(secs(10)));
        assert_eq!(cfg.arm_delay(secs(4)), Some(secs(6)));
        // Exactly due, and past due: fire immediately rather than deferring.
        assert_eq!(cfg.arm_delay(secs(10)), Some(Duration::ZERO));
        assert_eq!(cfg.arm_delay(secs(600)), Some(Duration::ZERO));

        // Armed against the shortest timeout that any context could want.
        let fs = CursorHideConfig {
            idle_timeout: Some(10),
            fullscreen_idle_timeout: Some(3),
            ..OFF
        };
        assert_eq!(fs.arm_delay(secs(1)), Some(secs(2)));

        assert_eq!(OFF.arm_delay(Duration::ZERO), None);
    }
}
