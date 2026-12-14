// SPDX-License-Identifier: GPL-3.0-only

//! HDR settings for the Displays page. Kept free of UI code so it can be tested.

use cosmic_config::{ConfigGet, ConfigSet};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;

/// HDR settings of one output. Mirrors `HdrOutputConfig` of the compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrOutput {
    pub enabled: bool,
    pub sdr_brightness_nits: u32,
    /// Brightest luminance the panel is sent, in cd/m². 0 = automatic: what
    /// the display reports in its EDID, or [`HDR_FALLBACK_PEAK_NITS`].
    pub peak_nits: u32,
    pub sdr_gamut_wideness: u32,
    /// Send HDR even though the display's EDID does not announce it. Not shown
    /// on the page; kept so that saving does not drop it.
    pub force: bool,
}

impl Default for HdrOutput {
    fn default() -> Self {
        Self {
            enabled: false,
            sdr_brightness_nits: 200,
            peak_nits: 0,
            sdr_gamut_wideness: 0,
            force: false,
        }
    }
}

/// Keyed by display id (e.g. "GSM LG_TV_SSCR2 cad5f10d"), or by connector
/// name (e.g. "HDMI-A-1") for legacy entries and displays without an id.
pub type HdrOutputs = HashMap<String, HdrOutput>;

pub const CONFIG_ID: &str = "com.system76.CosmicComp";
pub const CONFIG_VERSION: u64 = 1;
pub const CONFIG_KEY: &str = "hdr_outputs";

/// `cosmic-config` key of the ICC profiles, written only by `cosmic-hdr profile`:
/// connector name or display id -> absolute path of the stored profile.
pub const ICC_CONFIG_KEY: &str = "icc_outputs";
pub type IccOutputs = HashMap<String, String>;

/// Name of the state key the compositor reports HDR state under
/// (`cosmic-config` state of `com.system76.CosmicComp`, version 1).
pub const HDR_STATE_KEY: &str = "hdr_state";

/// Peak luminance used when the config says automatic and the display reports none.
pub const HDR_FALLBACK_PEAK_NITS: u32 = 800;

pub const SDR_BRIGHTNESS_RANGE: RangeInclusive<u32> = 80..=500;
pub const PEAK_RANGE: RangeInclusive<u32> = 100..=4000;
pub const GAMUT_RANGE: RangeInclusive<u32> = 0..=100;

/// Why an output cannot be driven as HDR. Mirrors `HdrUnavailable` of the compositor.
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

/// The ICC profile of one output, as the compositor reports it. Mirrors `IccOutputState` of the compositor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IccOutputState {
    /// The file the config names.
    pub path: String,
    /// The profile's own name, when it was read.
    #[serde(default)]
    pub description: Option<String>,
    /// Frames are being converted with it.
    #[serde(default)]
    pub active: bool,
    /// Why it is not used, e.g. "the file is a LUT profile; ...".
    #[serde(default)]
    pub error: Option<String>,
}

/// What the compositor knows about one output. Mirrors `HdrOutputState` of the compositor.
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
    /// HDR is (or would be) sent as HLG, not as PQ.
    pub hlg: bool,
    /// Value of the connector's `max bpc` property, where it has one.
    pub max_bpc: Option<u32>,
    /// Id of the display on this connector (`hdr_outputs` key); None without a readable EDID.
    pub id: Option<String>,
    /// The ICC profile set for this output. None when there is none, or when
    /// the compositor does not report profiles (older builds).
    #[serde(default)]
    pub icc: Option<IccOutputState>,
}

/// HDR state of all outputs, written by the compositor for settings tools.
/// Mirrors `HdrState` of the compositor.
///
/// The file outlives the compositor, so readers check [`HdrState::is_live`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrState {
    /// Process id of the compositor that wrote this.
    pub pid: u32,
    /// Its start time: field 22 of `/proc/<pid>/stat`, in clock ticks since boot.
    pub start_time: u64,
    /// Keyed by connector name, like `hdr_outputs`.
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
    /// Whether the compositor that wrote this state is still running.
    pub fn is_live(&self) -> bool {
        self.pid != 0 && process_start_time(self.pid) == Some(self.start_time)
    }
}

/// The live HDR state reported by the compositor; `None` when there is none
/// (stock compositor, or the writer has exited).
pub fn load_state() -> Option<HdrState> {
    cosmic_config::Config::new_state(CONFIG_ID, CONFIG_VERSION)
        .and_then(|config| config.get::<HdrState>(HDR_STATE_KEY))
        .inspect_err(|err| tracing::debug!(?err, "no HDR state reported"))
        .ok()
        .filter(HdrState::is_live)
}

/// What the Displays page shows for an output's HDR controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrStatus {
    /// No controls and no message (stock compositor, unknown output, or a display that is not HDR).
    Hidden,
    /// Show the switch and sliders. `refused`: the last attempt to switch HDR on failed.
    Available { refused: bool },
    /// Show only a message: the display is HDR but the driver offers none on this port.
    NoConnectorSupport,
}

/// The HDR controls to show for connector `output`, given the compositor's state.
pub fn status(state: Option<&HdrState>, output: &str) -> HdrStatus {
    let Some(state) = state.and_then(|state| state.outputs.get(output)) else {
        return HdrStatus::Hidden;
    };

    if state.capable {
        return HdrStatus::Available {
            refused: state.unavailable == Some(HdrUnavailable::Refused),
        };
    }

    match state.unavailable {
        Some(HdrUnavailable::NoConnectorSupport) => HdrStatus::NoConnectorSupport,
        _ => HdrStatus::Hidden,
    }
}

impl HdrOutputState {
    /// Store the settings under the display id when it is known.
    fn key_for<'a>(&'a self, connector: &'a str) -> &'a str {
        self.id
            .as_deref()
            .filter(|id| !id.is_empty())
            .unwrap_or(connector)
    }
}

/// The settings that apply to connector `connector`: the entry under the
/// connector name, else the entry under its display's id, else the default.
pub fn lookup(outputs: &HdrOutputs, state: Option<&HdrState>, connector: &str) -> HdrOutput {
    let id = state
        .and_then(|state| state.outputs.get(connector))
        .and_then(|output| output.id.as_deref());
    outputs
        .get(connector)
        .or_else(|| id.and_then(|id| outputs.get(id)))
        .copied()
        .unwrap_or_default()
}

/// The peak luminance in effect for an output: the stored value when set, else the
/// compositor's value, else [`HDR_FALLBACK_PEAK_NITS`].
pub fn effective_peak(config: &HdrOutput, state: Option<&HdrOutputState>) -> u32 {
    if config.peak_nits != 0 {
        return config.peak_nits;
    }

    match state.map(|state| state.peak_nits) {
        Some(peak) if peak != 0 => peak,
        _ => HDR_FALLBACK_PEAK_NITS,
    }
}

/// The largest SDR brightness the slider allows: the peak, kept within the slider range.
pub fn sdr_brightness_max(peak: u32) -> u32 {
    peak.clamp(*SDR_BRIGHTNESS_RANGE.start(), *SDR_BRIGHTNESS_RANGE.end())
}

/// Whether `cosmic-hdr calibrate` can find the peak of this output: it has to
/// be showing HDR, and as PQ. With HLG the peak scales the whole signal and is
/// no limit the patterns could find.
pub fn can_calibrate(state: Option<&HdrOutputState>) -> bool {
    state.is_some_and(|state| state.active && !state.hlg)
}

/// Whether a program called `name` is in `PATH`.
pub fn in_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        })
    })
}

/// The stored settings. A missing key or directory is an empty map; a file
/// that cannot be read or parsed is an error, so that it is never overwritten.
pub fn load() -> Result<HdrOutputs, cosmic_config::Error> {
    match cosmic_config::Config::new(CONFIG_ID, CONFIG_VERSION)
        .and_then(|config| config.get::<HdrOutputs>(CONFIG_KEY))
    {
        Err(err) if !err.is_err() => Ok(HdrOutputs::new()),
        result => result,
    }
}

/// The display a user saw when a dialog or a slider interaction started.
/// The connector can be reused by a different monitor before the edit ends.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub connector: String,
    pub key: String,
}

impl Target {
    pub fn new(state: Option<&HdrState>, connector: &str) -> Option<Self> {
        let output = state?.outputs.get(connector)?;
        Some(Self {
            connector: connector.to_owned(),
            key: output.key_for(connector).to_owned(),
        })
    }

    pub fn current<'a>(&self, state: Option<&'a HdrState>) -> Option<&'a HdrOutputState> {
        let output = state?.outputs.get(&self.connector)?;
        (output.key_for(&self.connector) == self.key).then_some(output)
    }

    /// Without a display id we cannot tell whether a hotplug reused this port.
    pub fn still_selected(&self, current: Option<&Self>, list_changed: bool) -> bool {
        current == Some(self) && (!list_changed || self.key != self.connector)
    }
}

/// Only the fields the user touched. Preview and save use the same bounds,
/// with the latest settings at save time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Changes {
    pub enabled: Option<bool>,
    pub brightness: Option<u32>,
    pub peak: Option<u32>,
    pub gamut: Option<u32>,
}

pub type Edits = HashMap<Target, Changes>;

impl Changes {
    pub fn apply_to(self, entry: &mut HdrOutput, output: &HdrOutputState) {
        if let Some(enabled) = self.enabled {
            entry.enabled = enabled;
        }
        if let Some(peak) = self.peak {
            entry.peak_nits = peak;
            if peak != 0 {
                entry.sdr_brightness_nits = entry.sdr_brightness_nits.min(sdr_brightness_max(peak));
            }
        }
        if let Some(brightness) = self.brightness {
            let max = sdr_brightness_max(effective_peak(entry, Some(output)));
            entry.sdr_brightness_nits = brightness.min(max);
        }
        if let Some(gamut) = self.gamut {
            entry.sdr_gamut_wideness = gamut;
        }
    }
}

/// Merge into the file as it is now, migrating legacy connector entries.
/// Skip a target that disappeared or changed while an edit was pending.
pub fn merge(stored: &mut HdrOutputs, state: &HdrState, edits: Edits) -> bool {
    let mut changed = false;
    for (target, changes) in edits {
        let name = &target.connector;
        let Some(output) = target.current(Some(state)).filter(|o| o.capable) else {
            tracing::warn!(connector = name.as_str(), "HDR display changed before save");
            continue;
        };
        let mut entry = lookup(stored, Some(state), name);
        changes.apply_to(&mut entry, output);
        if target.key != *name {
            stored.remove(name);
        }
        stored.insert(target.key, entry);
        changed = true;
    }
    changed
}

/// Use the same lock as cosmic-hdr around the whole read-modify-write.
pub fn save(edits: Edits) -> Result<HdrOutputs, cosmic_config::Error> {
    use std::os::unix::fs::OpenOptionsExt;

    let dir = cosmic_config::get_config_dir()
        .ok_or(cosmic_config::Error::NoConfigDirectory)?
        .join("cosmic-hdr");
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("settings.lock"))?;
    lock.try_lock().map_err(std::io::Error::from)?;

    let mut stored = load()?;
    if let Some(state) = load_state()
        && merge(&mut stored, &state, edits)
    {
        cosmic_config::Config::new(CONFIG_ID, CONFIG_VERSION)?.set(CONFIG_KEY, &stored)?;
    }
    Ok(stored)
}

/// The stored ICC profiles. A missing or unreadable key is an empty map: the
/// page only shows them, and never writes this key.
pub fn load_icc() -> IccOutputs {
    cosmic_config::Config::new(CONFIG_ID, CONFIG_VERSION)
        .and_then(|config| config.get::<IccOutputs>(ICC_CONFIG_KEY))
        .inspect_err(|err| tracing::debug!(?err, "no ICC profiles stored"))
        .unwrap_or_default()
}

/// The profile path stored for connector `connector`: under its connector
/// name, else under the id of its display, the same order as [`lookup`].
pub fn icc_lookup<'a>(
    profiles: &'a IccOutputs,
    state: Option<&HdrState>,
    connector: &str,
) -> Option<&'a str> {
    let id = state
        .and_then(|state| state.outputs.get(connector))
        .and_then(|output| output.id.as_deref());
    profiles
        .get(connector)
        .or_else(|| id.and_then(|id| profiles.get(id)))
        .map(String::as_str)
}

/// What the Displays page shows for an output's colour profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IccStatus {
    /// No profile is set for the output.
    None,
    /// A profile is set. `label` is its name, else the file name of its path.
    Set { label: String, note: IccNote },
}

/// What the page says about a set profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IccNote {
    /// Set, but the compositor has not reported on it (yet).
    Pending,
    /// Frames are converted with it.
    InUse,
    /// The output is in HDR mode, where profiles are not used.
    NotWhileHdr,
    /// Not used, for this reason.
    NotUsed(String),
}

/// The colour profile row for connector `connector`, given the stored profiles
/// and the compositor's state. The path is the stored one, else the one the
/// live state reports.
pub fn icc_status(profiles: &IccOutputs, state: Option<&HdrState>, connector: &str) -> IccStatus {
    // A state from a compositor that has exited says nothing about what is in use now.
    let state = state.filter(|state| state.is_live());
    let output = state.and_then(|state| state.outputs.get(connector));

    let Some(path) = icc_lookup(profiles, state, connector)
        .map(str::to_string)
        .or_else(|| output?.icc.as_ref().map(|icc| icc.path.clone()))
    else {
        return IccStatus::None;
    };

    // The report is about the file the compositor was given; one about another file says nothing of this one.
    let reported = output
        .and_then(|output| output.icc.as_ref())
        .filter(|icc| icc.path == path);

    let label = reported
        .and_then(|icc| icc.description.clone())
        .unwrap_or_else(|| file_name(&path));

    let note = if reported.is_some_and(|icc| icc.active) {
        IccNote::InUse
    } else if let Some(error) = reported.and_then(|icc| icc.error.clone()) {
        IccNote::NotUsed(error)
    } else if output.is_some_and(|output| output.active) {
        IccNote::NotWhileHdr
    } else {
        IccNote::Pending
    };

    IccStatus::Set { label, note }
}

/// The last component of `path`, or `path` itself when it has none.
fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn this_process_state(start_time_offset: u64) -> HdrState {
        let pid = std::process::id();
        HdrState {
            pid,
            start_time: process_start_time(pid).unwrap() + start_time_offset,
            outputs: HashMap::new(),
        }
    }

    fn state_with(name: &str, output: HdrOutputState) -> HdrState {
        let mut state = HdrState::default();
        state.outputs.insert(name.to_string(), output);
        state
    }

    #[test]
    fn merge_changes_only_the_edited_displays() {
        let state = state_with(
            "HDMI-A-1",
            HdrOutputState {
                capable: true,
                id: Some("TV 1".to_string()),
                ..Default::default()
            },
        );
        let on = HdrOutput {
            enabled: true,
            ..Default::default()
        };
        let dim = HdrOutput {
            sdr_brightness_nits: 100,
            ..Default::default()
        };

        let target = Target::new(Some(&state), "HDMI-A-1").unwrap();
        let edits = Edits::from([(
            target,
            Changes {
                enabled: Some(true),
                ..Default::default()
            },
        )]);

        // The file meanwhile: DP-3 changed from a terminal, HDMI-A-1 still
        // under its connector name, a display the page never saw.
        let mut stored = HdrOutputs::new();
        stored.insert("HDMI-A-1".to_string(), HdrOutput::default());
        stored.insert("DP-3".to_string(), dim);
        stored.insert("Other 2".to_string(), on);

        assert!(merge(&mut stored, &state, edits));

        assert_eq!(stored.len(), 3);
        assert_eq!(stored["TV 1"], on);
        assert_eq!(stored["DP-3"], dim);
        assert_eq!(stored["Other 2"], on);

        // Nothing edited: nothing changes.
        let before = stored.clone();
        assert!(!merge(&mut stored, &state, Edits::new()));
        assert_eq!(stored, before);

        // No id known: the entry stays under the connector name.
        let mut stored = HdrOutputs::new();
        let state = state_with("DP-3", output_with_id(None));
        let target = Target::new(Some(&state), "DP-3").unwrap();
        let edits = Edits::from([(
            target,
            Changes {
                brightness: Some(100),
                ..Default::default()
            },
        )]);
        assert!(merge(&mut stored, &state, edits));
        assert_eq!(stored["DP-3"], dim);
    }

    #[test]
    fn gamut_drag_keeps_newer_toggle_peak_brightness_and_force() {
        let state = state_with("DP-1", output_with_id(Some("Panel")));
        let target = Target::new(Some(&state), "DP-1").unwrap();
        let edits = Edits::from([(
            target,
            Changes {
                gamut: Some(40),
                ..Default::default()
            },
        )]);
        let external = HdrOutput {
            enabled: false,
            peak_nits: 1000,
            sdr_brightness_nits: 300,
            force: true,
            ..Default::default()
        };
        let mut stored = HdrOutputs::from([("Panel".to_owned(), external)]);
        assert!(merge(&mut stored, &state, edits));
        assert_eq!(
            stored["Panel"],
            HdrOutput {
                sdr_gamut_wideness: 40,
                ..external
            }
        );
    }

    #[test]
    fn peak_and_brightness_changes_respect_the_latest_limit() {
        let mut entry = HdrOutput {
            sdr_brightness_nits: 350,
            ..Default::default()
        };
        let output = output_with_id(None);
        Changes {
            peak: Some(200),
            ..Default::default()
        }
        .apply_to(&mut entry, &output);
        assert_eq!(entry.sdr_brightness_nits, 200);
        Changes {
            brightness: Some(300),
            ..Default::default()
        }
        .apply_to(&mut entry, &output);
        assert_eq!(entry.sdr_brightness_nits, 200);
        Changes {
            peak: Some(0),
            ..Default::default()
        }
        .apply_to(&mut entry, &output);
        assert_eq!(entry.sdr_brightness_nits, 200);
    }

    #[test]
    fn pending_target_rejects_removal_port_reuse_and_missing_state() {
        let mut state = state_with("DP-1", output_with_id(Some("Panel A")));
        let target = Target::new(Some(&state), "DP-1").unwrap();
        assert!(target.current(Some(&state)).is_some());
        assert!(target.current(None).is_none());
        state.outputs.remove("DP-1");
        state
            .outputs
            .insert("DP-2".into(), output_with_id(Some("Panel B")));
        assert!(target.current(Some(&state)).is_none());
        state
            .outputs
            .insert("DP-1".into(), output_with_id(Some("Panel C")));
        assert!(target.current(Some(&state)).is_none());

        let mut stored = HdrOutputs::new();
        let edits = Edits::from([(
            target,
            Changes {
                enabled: Some(true),
                ..Default::default()
            },
        )]);
        assert!(!merge(&mut stored, &state, edits));
        assert!(stored.is_empty());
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
        assert!(this_process_state(0).is_live());
        assert!(!this_process_state(1).is_live());
        assert!(!HdrState::default().is_live());
    }

    #[test]
    fn parses_compositor_state_example() {
        let text = r#"(pid:7,start_time:9,outputs:{"HDMI-A-1":(capable:true,active:true,unavailable:None,edid_peak_nits:Some(1000),peak_nits:700,max_bpc:Some(10)),"DP-3":(capable:false,active:false,unavailable:Some(DisplayNotHdr),edid_peak_nits:None,peak_nits:0,max_bpc:None)})"#;
        let state: HdrState = ron::from_str(text).unwrap();
        assert_eq!(state.pid, 7);
        assert_eq!(state.start_time, 9);
        assert_eq!(
            state.outputs["HDMI-A-1"],
            HdrOutputState {
                capable: true,
                active: true,
                unavailable: None,
                edid_peak_nits: Some(1000),
                peak_nits: 700,
                hlg: false,
                max_bpc: Some(10),
                id: None,
                icc: None,
            }
        );
        assert_eq!(
            state.outputs["DP-3"],
            HdrOutputState {
                capable: false,
                active: false,
                unavailable: Some(HdrUnavailable::DisplayNotHdr),
                edid_peak_nits: None,
                peak_nits: 0,
                hlg: false,
                max_bpc: None,
                id: None,
                icc: None,
            }
        );
    }

    /// A live state (this process) reporting `output` under connector `name`.
    fn live_with(name: &str, output: HdrOutputState) -> HdrState {
        let mut state = this_process_state(0);
        state.outputs.insert(name.to_string(), output);
        state
    }

    fn icc_file(path: &str) -> IccOutputState {
        IccOutputState {
            path: path.to_string(),
            ..Default::default()
        }
    }

    fn stored(connector: &str, path: &str) -> IccOutputs {
        HashMap::from([(connector.to_string(), path.to_string())])
    }

    #[test]
    fn icc_lookup_prefers_connector_then_display_id() {
        let state = state_with("HDMI-A-1", output_with_id(Some("GSM LG 1234")));
        let mut profiles = stored("GSM LG 1234", "/p/tv.icc");
        assert_eq!(
            icc_lookup(&profiles, Some(&state), "HDMI-A-1"),
            Some("/p/tv.icc")
        );

        profiles.insert("HDMI-A-1".to_string(), "/p/port.icc".to_string());
        assert_eq!(
            icc_lookup(&profiles, Some(&state), "HDMI-A-1"),
            Some("/p/port.icc")
        );

        // no state: the display id is not known, so only the connector name counts
        let by_id_only = stored("GSM LG 1234", "/p/tv.icc");
        assert_eq!(icc_lookup(&by_id_only, None, "HDMI-A-1"), None);
        assert_eq!(icc_lookup(&by_id_only, Some(&state), "DP-3"), None);
    }

    #[test]
    fn icc_status_without_a_path_is_none() {
        let profiles = IccOutputs::new();
        assert_eq!(icc_status(&profiles, None, "DP-3"), IccStatus::None);

        // the compositor reports no profile on this output either
        let state = live_with("DP-3", HdrOutputState::default());
        assert_eq!(icc_status(&profiles, Some(&state), "DP-3"), IccStatus::None);
    }

    #[test]
    fn icc_status_label_is_the_file_name_without_a_report() {
        let profiles = stored("DP-3", "/home/me/Profiles/panel.icc");
        assert_eq!(
            icc_status(&profiles, None, "DP-3"),
            IccStatus::Set {
                label: "panel.icc".to_string(),
                note: IccNote::Pending,
            }
        );
    }

    #[test]
    fn icc_status_takes_the_path_from_the_report_when_the_config_has_none() {
        let state = live_with(
            "DP-3",
            HdrOutputState {
                icc: Some(IccOutputState {
                    description: Some("Panel calibration".to_string()),
                    active: true,
                    ..icc_file("/p/panel.icc")
                }),
                ..Default::default()
            },
        );
        assert_eq!(
            icc_status(&IccOutputs::new(), Some(&state), "DP-3"),
            IccStatus::Set {
                label: "Panel calibration".to_string(),
                note: IccNote::InUse,
            }
        );
    }

    #[test]
    fn icc_status_notes_in_order() {
        let profiles = stored("DP-3", "/p/panel.icc");
        let note_of = |output: HdrOutputState| match icc_status(
            &profiles,
            Some(&live_with("DP-3", output)),
            "DP-3",
        ) {
            IccStatus::Set { note, .. } => note,
            IccStatus::None => panic!("a profile is set"),
        };

        // in use, whatever else is reported
        let in_use = HdrOutputState {
            active: true,
            icc: Some(IccOutputState {
                active: true,
                ..icc_file("/p/panel.icc")
            }),
            ..Default::default()
        };
        assert_eq!(note_of(in_use), IccNote::InUse);

        // an error beats the HDR note
        let errored = HdrOutputState {
            active: true,
            icc: Some(IccOutputState {
                error: Some("the file is a LUT profile".to_string()),
                ..icc_file("/p/panel.icc")
            }),
            ..Default::default()
        };
        assert_eq!(
            note_of(errored),
            IccNote::NotUsed("the file is a LUT profile".to_string())
        );

        // HDR on, nothing else reported
        let hdr_on = HdrOutputState {
            active: true,
            icc: Some(icc_file("/p/panel.icc")),
            ..Default::default()
        };
        assert_eq!(note_of(hdr_on), IccNote::NotWhileHdr);

        // SDR, nothing reported yet
        let sdr = HdrOutputState {
            icc: Some(icc_file("/p/panel.icc")),
            ..Default::default()
        };
        assert_eq!(note_of(sdr), IccNote::Pending);
    }

    #[test]
    fn icc_status_ignores_a_report_for_another_file() {
        // The config was just changed; the report still names the old file.
        let state = live_with(
            "DP-3",
            HdrOutputState {
                icc: Some(IccOutputState {
                    description: Some("Old".to_string()),
                    active: true,
                    ..icc_file("/p/old.icc")
                }),
                ..Default::default()
            },
        );
        assert_eq!(
            icc_status(&stored("DP-3", "/p/new.icc"), Some(&state), "DP-3"),
            IccStatus::Set {
                label: "new.icc".to_string(),
                note: IccNote::Pending,
            }
        );
    }

    #[test]
    fn icc_status_ignores_a_state_that_is_not_live() {
        let mut state = HdrState::default();
        state.outputs.insert(
            "DP-3".to_string(),
            HdrOutputState {
                icc: Some(IccOutputState {
                    description: Some("Stale".to_string()),
                    active: true,
                    ..icc_file("/p/panel.icc")
                }),
                ..Default::default()
            },
        );
        assert_eq!(
            icc_status(&stored("DP-3", "/p/panel.icc"), Some(&state), "DP-3"),
            IccStatus::Set {
                label: "panel.icc".to_string(),
                note: IccNote::Pending,
            }
        );
    }

    #[test]
    fn parses_state_with_and_without_icc() {
        // written by an older compositor: no `icc` field
        let older: HdrState =
            ron::from_str(r#"(pid: 3, outputs: {"DP-3": (capable: true, active: true)})"#).unwrap();
        assert_eq!(older.outputs["DP-3"].icc, None);

        let newer: HdrState = ron::from_str(
            r#"(pid: 3, outputs: {"DP-3": (capable: true, icc: Some((path: "/p/x.icc", description: Some("Panel"), active: true, error: None)))})"#,
        )
        .unwrap();
        assert_eq!(
            newer.outputs["DP-3"].icc,
            Some(IccOutputState {
                path: "/p/x.icc".to_string(),
                description: Some("Panel".to_string()),
                active: true,
                error: None,
            })
        );

        // only the path is required; the rest takes defaults
        let sparse: HdrState =
            ron::from_str(r#"(pid: 3, outputs: {"DP-3": (icc: Some((path: "/p/x.icc")))})"#)
                .unwrap();
        assert_eq!(sparse.outputs["DP-3"].icc, Some(icc_file("/p/x.icc")));
    }

    #[test]
    fn parses_icc_config_on_disk_format() {
        let profiles: IccOutputs =
            ron::from_str(r#"{"DP-3": "/home/me/Profiles/panel.icc", "GSM LG 1234": "/p/tv.icc"}"#)
                .unwrap();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles["DP-3"], "/home/me/Profiles/panel.icc");
    }

    #[test]
    fn state_with_a_field_not_mirrored_here_still_parses() {
        // what a later compositor may add
        let parsed: HdrState = ron::from_str(
            r#"(pid: 3, outputs: {"X": (capable: true, peak_nits: 1000, hlg: true, later: 7)})"#,
        )
        .unwrap();
        assert!(parsed.outputs["X"].capable);
        assert!(parsed.outputs["X"].hlg);
        assert_eq!(parsed.outputs["X"].peak_nits, 1000);
    }

    #[test]
    fn calibration_needs_hdr_shown_as_pq() {
        let showing = HdrOutputState {
            capable: true,
            active: true,
            ..Default::default()
        };
        assert!(can_calibrate(Some(&showing)));
        assert!(!can_calibrate(None));
        assert!(!can_calibrate(Some(&HdrOutputState {
            active: false,
            ..showing.clone()
        })));
        assert!(!can_calibrate(Some(&HdrOutputState {
            hlg: true,
            ..showing
        })));
    }

    #[test]
    fn in_path_finds_programs_only() {
        assert!(in_path("sh"));
        assert!(!in_path("no-such-program-cosmic-hdr-test"));
    }

    #[test]
    fn sparse_state_takes_defaults() {
        let parsed: HdrState =
            ron::from_str(r#"(pid: 3, outputs: {"X": (capable: true)})"#).unwrap();
        assert_eq!(parsed.pid, 3);
        assert!(parsed.outputs["X"].capable);
        assert_eq!(parsed.outputs["X"].peak_nits, 0);
    }

    #[test]
    fn status_without_state_or_output_is_hidden() {
        assert_eq!(status(None, "HDMI-A-1"), HdrStatus::Hidden);
        let state = state_with(
            "HDMI-A-1",
            HdrOutputState {
                capable: true,
                ..Default::default()
            },
        );
        assert_eq!(status(Some(&state), "DP-3"), HdrStatus::Hidden);
    }

    #[test]
    fn status_capable_output() {
        let state = state_with(
            "X",
            HdrOutputState {
                capable: true,
                ..Default::default()
            },
        );
        assert_eq!(
            status(Some(&state), "X"),
            HdrStatus::Available { refused: false }
        );

        let refused = state_with(
            "X",
            HdrOutputState {
                capable: true,
                unavailable: Some(HdrUnavailable::Refused),
                ..Default::default()
            },
        );
        assert_eq!(
            status(Some(&refused), "X"),
            HdrStatus::Available { refused: true }
        );
    }

    #[test]
    fn status_not_capable_outputs() {
        let no_connector = state_with(
            "X",
            HdrOutputState {
                unavailable: Some(HdrUnavailable::NoConnectorSupport),
                ..Default::default()
            },
        );
        assert_eq!(
            status(Some(&no_connector), "X"),
            HdrStatus::NoConnectorSupport
        );

        let not_hdr = state_with(
            "X",
            HdrOutputState {
                unavailable: Some(HdrUnavailable::DisplayNotHdr),
                ..Default::default()
            },
        );
        assert_eq!(status(Some(&not_hdr), "X"), HdrStatus::Hidden);

        let unknown = state_with("X", HdrOutputState::default());
        assert_eq!(status(Some(&unknown), "X"), HdrStatus::Hidden);
    }

    #[test]
    fn effective_peak_prefers_config_then_state_then_fallback() {
        let explicit = HdrOutput {
            peak_nits: 700,
            ..Default::default()
        };
        let state = HdrOutputState {
            peak_nits: 1000,
            ..Default::default()
        };
        assert_eq!(effective_peak(&explicit, Some(&state)), 700);
        assert_eq!(effective_peak(&explicit, None), 700);

        let automatic = HdrOutput::default();
        let reported = HdrOutputState {
            peak_nits: 650,
            ..Default::default()
        };
        assert_eq!(effective_peak(&automatic, Some(&reported)), 650);

        let unreported = HdrOutputState {
            peak_nits: 0,
            ..Default::default()
        };
        assert_eq!(effective_peak(&automatic, Some(&unreported)), 800);
        assert_eq!(effective_peak(&automatic, None), 800);
    }

    #[test]
    fn sdr_brightness_max_is_the_peak_within_the_slider_range() {
        assert_eq!(sdr_brightness_max(100), 100);
        assert_eq!(sdr_brightness_max(60), 80);
        assert_eq!(sdr_brightness_max(300), 300);
        assert_eq!(sdr_brightness_max(4000), 500);
    }

    fn output_with_id(id: Option<&str>) -> HdrOutputState {
        HdrOutputState {
            capable: true,
            id: id.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn key_is_the_id_when_the_state_has_one() {
        let output = output_with_id(Some("GSM LG_TV_SSCR2 cad5f10d"));
        assert_eq!(output.key_for("HDMI-A-1"), "GSM LG_TV_SSCR2 cad5f10d");
        assert_eq!(output_with_id(None).key_for("HDMI-A-1"), "HDMI-A-1");
        assert_eq!(output_with_id(Some("")).key_for("HDMI-A-1"), "HDMI-A-1");
        assert!(Target::new(None, "HDMI-A-1").is_none());
        assert!(Target::new(Some(&HdrState::default()), "DP-3").is_none());
    }

    #[test]
    fn chooser_requires_the_original_selection_and_rejects_anonymous_hotplug() {
        let mut state = state_with("DP-1", output_with_id(Some("Panel")));
        state.outputs.insert("DP-2".into(), output_with_id(None));
        let panel = Target::new(Some(&state), "DP-1").unwrap();
        let anonymous = Target::new(Some(&state), "DP-2").unwrap();
        assert!(panel.still_selected(Some(&panel), true));
        assert!(!panel.still_selected(Some(&anonymous), false));
        assert!(!panel.still_selected(None, true));
        assert!(anonymous.still_selected(Some(&anonymous), false));
        assert!(!anonymous.still_selected(Some(&anonymous), true));
    }

    #[test]
    fn lookup_prefers_connector_then_id_then_default() {
        let state = state_with("HDMI-A-1", output_with_id(Some("GSM LG 1234")));
        let outputs: HdrOutputs = HashMap::from([
            (
                "GSM LG 1234".to_string(),
                HdrOutput {
                    peak_nits: 700,
                    ..Default::default()
                },
            ),
            (
                "DP-2".to_string(),
                HdrOutput {
                    peak_nits: 900,
                    ..Default::default()
                },
            ),
        ]);
        // the id entry, the connector has none
        assert_eq!(lookup(&outputs, Some(&state), "HDMI-A-1").peak_nits, 700);
        // the connector entry wins over the id entry
        let mut both = outputs.clone();
        both.insert(
            "HDMI-A-1".to_string(),
            HdrOutput {
                peak_nits: 300,
                ..Default::default()
            },
        );
        assert_eq!(lookup(&both, Some(&state), "HDMI-A-1").peak_nits, 300);
        // no id known for the connector: only the connector entry counts
        assert_eq!(lookup(&outputs, None, "HDMI-A-1"), HdrOutput::default());
        assert_eq!(lookup(&outputs, Some(&state), "DP-3"), HdrOutput::default());
        assert_eq!(lookup(&outputs, Some(&state), "DP-2").peak_nits, 900);
    }

    #[test]
    fn default_peak_is_automatic() {
        assert_eq!(HdrOutput::default().peak_nits, 0);
        assert_eq!(
            HdrOutputs::new()
                .get("X")
                .copied()
                .unwrap_or_default()
                .peak_nits,
            0
        );
    }

    #[test]
    fn parses_ron_on_disk_format() {
        let text = r#"{"HDMI-A-1": (enabled: true, sdr_brightness_nits: 300, peak_nits: 1000, sdr_gamut_wideness:40,),}"#;
        let outputs: HdrOutputs = ron::from_str(text).unwrap();
        assert_eq!(outputs.len(), 1);
        assert_eq!(
            outputs["HDMI-A-1"],
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 300,
                peak_nits: 1000,
                sdr_gamut_wideness: 40,
                force: false,
            }
        );
    }

    #[test]
    fn missing_fields_take_defaults() {
        let outputs: HdrOutputs = ron::from_str(r#"{"DP-3": (enabled: true)}"#).unwrap();
        assert_eq!(
            outputs["DP-3"],
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 200,
                peak_nits: 0,
                sdr_gamut_wideness: 0,
                force: false,
            }
        );
    }

    #[test]
    fn gamut_wideness_survives_round_trip() {
        let mut outputs = HdrOutputs::new();
        outputs.insert(
            "DP-3".to_string(),
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 250,
                peak_nits: 1200,
                sdr_gamut_wideness: 65,
                force: false,
            },
        );
        let text = ron::to_string(&outputs).unwrap();
        let parsed: HdrOutputs = ron::from_str(&text).unwrap();
        assert_eq!(parsed, outputs);
    }
}
