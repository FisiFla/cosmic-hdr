// SPDX-License-Identifier: GPL-3.0-only

//! The settings file and the compositor's state, read and written with the
//! compositor's own types. The decisions are pure functions over the maps.

use cosmic_comp_config::{HDR_STATE_KEY, HdrOutputConfig, HdrState};
use cosmic_config::{Config, ConfigGet, ConfigSet};
use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;

pub type Outputs = HashMap<String, HdrOutputConfig>;
/// connector name -> display id
pub type Ids = HashMap<String, String>;

pub const CONFIG_ID: &str = "com.system76.CosmicComp";
pub const CONFIG_VERSION: u64 = 1;
pub const CONFIG_KEY: &str = "hdr_outputs";

/// The three numeric settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Brightness,
    Peak,
    Gamut,
}

impl Setting {
    /// "sdr_brightness_nits", "peak_nits", "sdr_gamut_wideness"
    pub fn field(self) -> &'static str {
        match self {
            Setting::Brightness => "sdr_brightness_nits",
            Setting::Peak => "peak_nits",
            Setting::Gamut => "sdr_gamut_wideness",
        }
    }

    /// (40, 1000), (100, 10000), (0, 100)
    pub fn limits(self) -> (u32, u32) {
        match self {
            Setting::Brightness => (40, 1000),
            Setting::Peak => (100, 10000),
            Setting::Gamut => (0, 100),
        }
    }

    pub fn set(self, entry: &mut HdrOutputConfig, value: u32) {
        match self {
            Setting::Brightness => entry.sdr_brightness_nits = value,
            Setting::Peak => entry.peak_nits = value,
            Setting::Gamut => entry.sdr_gamut_wideness = value,
        }
    }
}

/// Path of the settings file, for messages and for the report.
pub fn config_file() -> Option<PathBuf> {
    key_file(CONFIG_KEY)
}

/// Path of the file that holds config key `key`.
pub fn key_file(key: &str) -> Option<PathBuf> {
    Some(
        cosmic_config::get_config_dir()?
            .join("cosmic")
            .join(CONFIG_ID)
            .join(format!("v{CONFIG_VERSION}"))
            .join(key),
    )
}

fn shown_path() -> String {
    config_file().map_or_else(
        || "no config directory".to_owned(),
        |path| path.display().to_string(),
    )
}

/// Held only during a read-modify-write, never while waiting for the user.
pub fn write_lock() -> Result<File, String> {
    let file = cosmic_comp_config::hdr_lock_file("settings.lock")?;
    file.lock()
        .map_err(|err| format!("cannot lock settings: {err}"))?;
    Ok(file)
}

/// Settings supplies the target captured when the dialog opened.
pub fn check_target(state: Option<&HdrState>, name: &str) -> Result<(), String> {
    if let Some(expected) = std::env::var_os("COSMIC_HDR_EXPECTED_KEY") {
        let current = state
            .filter(|s| s.is_live())
            .and_then(|s| s.outputs.get(name))
            .map(|out| out.id.as_deref().filter(|s| !s.is_empty()).unwrap_or(name));
        if current.is_none_or(|key| expected != key) {
            return Err(format!("the display on {name} has changed or disconnected"));
        }
    }
    Ok(())
}

/// The settings. A missing key or directory is an empty map; a file that
/// cannot be read or parsed is an error, so that it is never overwritten.
pub fn load() -> Result<Outputs, String> {
    let result =
        Config::new(CONFIG_ID, CONFIG_VERSION).and_then(|config| config.get::<Outputs>(CONFIG_KEY));
    match result {
        Ok(outputs) => Ok(outputs),
        Err(err) if !err.is_err() => Ok(Outputs::new()),
        Err(err) => Err(format!(
            "cannot read the settings ({}): {err}",
            shown_path()
        )),
    }
}

pub fn save(outputs: &Outputs) -> Result<(), String> {
    let config = Config::new(CONFIG_ID, CONFIG_VERSION)
        .map_err(|err| format!("cannot write the settings ({}): {err}", shown_path()))?;
    config
        .set(CONFIG_KEY, outputs)
        .map_err(|err| format!("cannot write the settings ({}): {err}", shown_path()))
}

/// The compositor's state as last written, live or not.
pub fn load_state() -> Option<HdrState> {
    Config::new_state(CONFIG_ID, CONFIG_VERSION)
        .ok()?
        .get::<HdrState>(HDR_STATE_KEY)
        .ok()
}

/// connector name -> display id, for the outputs whose state has one.
pub fn ids(state: Option<&HdrState>) -> Ids {
    state
        .map(|state| {
            state
                .outputs
                .iter()
                .filter_map(|(name, output)| {
                    output
                        .id
                        .as_ref()
                        .filter(|id| !id.is_empty())
                        .map(|id| (name.clone(), id.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// (key, entry) of connector `name`'s settings: the entry under the
/// connector name, else the entry under its display's id, else (None,
/// defaults).
pub fn find(outputs: &Outputs, name: &str, ids: &Ids) -> (Option<String>, HdrOutputConfig) {
    if let Some(entry) = outputs.get(name) {
        return (Some(name.to_owned()), *entry);
    }
    if let Some(id) = ids.get(name)
        && let Some(entry) = outputs.get(id)
    {
        return (Some(id.clone()), *entry);
    }
    (None, HdrOutputConfig::default())
}

/// The entry of connector `name` for changing. `live` is connector -> display
/// id as the running compositor reports it: the entry is stored under that
/// id (the connector entry moves there). Without a running compositor the
/// entry goes under the connector name, starting from the last known
/// display's settings; the compositor moves it to the display it finds.
pub fn edit<'a>(
    outputs: &'a mut Outputs,
    name: &str,
    ids: &Ids,
    live: &Ids,
) -> &'a mut HdrOutputConfig {
    let (_, entry) = find(outputs, name, ids);
    let target = live
        .get(name)
        .filter(|id| !id.is_empty())
        .cloned()
        .unwrap_or_else(|| name.to_owned());
    if target != name {
        outputs.remove(name);
    }
    outputs.entry(target).insert_entry(entry).into_mut()
}

pub fn pick_output(
    outputs: &Outputs,
    given: Option<&str>,
    ids: &Ids,
    connected: &[String],
) -> Result<String, String> {
    if let Some(name) = given.filter(|name| !name.is_empty()) {
        return Ok(name.to_owned());
    }
    if outputs.len() == 1
        && let Some(key) = outputs.keys().next()
    {
        // The connector that holds that display; the smallest name when
        // several connectors claim the same id.
        let connector = ids
            .iter()
            .filter(|(_, id)| *id == key)
            .map(|(name, _)| name)
            .min()
            .unwrap_or(key);
        // Not when that display is away and others are here: the settings
        // of a display that is not there are changed by naming it.
        if connected.is_empty() || connected.contains(connector) {
            return Ok(connector.clone());
        }
    }
    if connected.len() == 1 {
        return Ok(connected[0].clone());
    }
    let list = if connected.is_empty() {
        "none found".to_owned()
    } else {
        connected.join(", ")
    };
    Err(format!("which output? connected: {list}"))
}

/// A value of `setting` from the command line text.
pub fn number(text: &str, setting: Setting) -> Result<u32, String> {
    let (low, high) = setting.limits();
    let value: i64 = text
        .trim()
        .parse()
        .map_err(|_| format!("not a number: {text}"))?;
    if value < i64::from(low) || value > i64::from(high) {
        return Err(format!(
            "{} must be between {low} and {high}",
            setting.field()
        ));
    }
    // In range, so it fits.
    Ok(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(peak: u32) -> HdrOutputConfig {
        HdrOutputConfig {
            peak_nits: peak,
            ..HdrOutputConfig::default()
        }
    }

    fn outputs(pairs: &[(&str, HdrOutputConfig)]) -> Outputs {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn ids(pairs: &[(&str, &str)]) -> Ids {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn find_prefers_the_connector_name() {
        let stored = outputs(&[("HDMI-A-1", entry(100)), ("GSM", entry(200))]);
        let (key, found) = find(&stored, "HDMI-A-1", &ids(&[("HDMI-A-1", "GSM")]));
        assert_eq!(key.as_deref(), Some("HDMI-A-1"));
        assert_eq!(found.peak_nits, 100);
    }

    #[test]
    fn find_falls_back_to_the_display_id() {
        let stored = outputs(&[("GSM", entry(200))]);
        let (key, found) = find(&stored, "HDMI-A-1", &ids(&[("HDMI-A-1", "GSM")]));
        assert_eq!(key.as_deref(), Some("GSM"));
        assert_eq!(found.peak_nits, 200);
    }

    #[test]
    fn find_without_entry_gives_defaults() {
        let (key, found) = find(&Outputs::new(), "HDMI-A-1", &Ids::new());
        assert_eq!(key, None);
        assert_eq!(found, HdrOutputConfig::default());
    }

    #[test]
    fn edit_with_live_id_moves_the_entry_under_it() {
        let mut stored = outputs(&[("HDMI-A-1", entry(100))]);
        let live = ids(&[("HDMI-A-1", "GSM")]);
        edit(&mut stored, "HDMI-A-1", &Ids::new(), &live).enabled = true;
        assert!(!stored.contains_key("HDMI-A-1"));
        assert!(stored["GSM"].enabled);
        assert_eq!(stored["GSM"].peak_nits, 100);
    }

    #[test]
    fn edit_without_live_id_keeps_the_connector_name() {
        let mut stored = outputs(&[("GSM", entry(800))]);
        let known = ids(&[("HDMI-A-1", "GSM")]);
        edit(&mut stored, "HDMI-A-1", &known, &Ids::new()).sdr_brightness_nits = 150;
        assert_eq!(stored["HDMI-A-1"].peak_nits, 800);
        assert_eq!(stored["HDMI-A-1"].sdr_brightness_nits, 150);
        assert!(stored.contains_key("GSM"));
    }

    #[test]
    fn pick_given_name() {
        assert_eq!(
            pick_output(&Outputs::new(), Some("DP-3"), &Ids::new(), &[]),
            Ok("DP-3".to_owned())
        );
    }

    #[test]
    fn pick_single_stored_entry_gives_its_connector() {
        let stored = outputs(&[("GSM", entry(800))]);
        let both = ["DP-3".to_owned(), "HDMI-A-1".to_owned()];
        let picked = pick_output(&stored, None, &ids(&[("HDMI-A-1", "GSM")]), &both);
        assert_eq!(picked, Ok("HDMI-A-1".to_owned()));
        // sysfs could not be read: the stored entry is all there is to go by
        let picked = pick_output(&stored, None, &ids(&[("HDMI-A-1", "GSM")]), &[]);
        assert_eq!(picked, Ok("HDMI-A-1".to_owned()));
    }

    #[test]
    fn pick_skips_a_stored_display_that_is_away() {
        // The state is the last one written: it still names the TV's connector.
        let stored = outputs(&[("GSM", entry(800))]);
        let stale = ids(&[("HDMI-A-1", "GSM")]);
        assert_eq!(
            pick_output(&stored, None, &stale, &["DP-3".to_owned()]),
            Ok("DP-3".to_owned())
        );
        let two = ["DP-3".to_owned(), "DP-4".to_owned()];
        assert_eq!(
            pick_output(&stored, None, &stale, &two),
            Err("which output? connected: DP-3, DP-4".to_owned())
        );
        // An id nobody holds is not a connector either.
        assert_eq!(
            pick_output(&stored, None, &Ids::new(), &two),
            Err("which output? connected: DP-3, DP-4".to_owned())
        );
    }

    #[test]
    fn pick_the_one_connected_whatever_is_stored() {
        let two = outputs(&[("GSM", entry(0)), ("DEL", entry(0))]);
        assert_eq!(
            pick_output(&two, None, &Ids::new(), &["DP-3".to_owned()]),
            Ok("DP-3".to_owned())
        );
    }

    #[test]
    fn pick_one_connected_when_nothing_stored() {
        let picked = pick_output(&Outputs::new(), None, &Ids::new(), &["DP-3".to_owned()]);
        assert_eq!(picked, Ok("DP-3".to_owned()));
    }

    #[test]
    fn pick_is_ambiguous_otherwise() {
        let connected = ["DP-3".to_owned(), "HDMI-A-1".to_owned()];
        assert_eq!(
            pick_output(&Outputs::new(), None, &Ids::new(), &connected),
            Err("which output? connected: DP-3, HDMI-A-1".to_owned())
        );
        let two = outputs(&[("DP-3", entry(0)), ("HDMI-A-1", entry(0))]);
        assert_eq!(
            pick_output(&two, None, &Ids::new(), &connected),
            Err("which output? connected: DP-3, HDMI-A-1".to_owned())
        );
    }

    #[test]
    fn pick_says_none_found_for_an_empty_list() {
        assert_eq!(
            pick_output(&Outputs::new(), None, &Ids::new(), &[]),
            Err("which output? connected: none found".to_owned())
        );
    }

    #[test]
    fn number_accepts_both_limits() {
        assert_eq!(number("40", Setting::Brightness), Ok(40));
        assert_eq!(number("1000", Setting::Brightness), Ok(1000));
        assert_eq!(number("100", Setting::Peak), Ok(100));
        assert_eq!(number("10000", Setting::Peak), Ok(10000));
        assert_eq!(number("0", Setting::Gamut), Ok(0));
        assert_eq!(number("100", Setting::Gamut), Ok(100));
    }

    #[test]
    fn number_rejects_one_below_and_one_above() {
        let below = "sdr_brightness_nits must be between 40 and 1000";
        assert_eq!(number("39", Setting::Brightness), Err(below.to_owned()));
        assert_eq!(number("1001", Setting::Brightness), Err(below.to_owned()));
        assert_eq!(
            number("99", Setting::Peak),
            Err("peak_nits must be between 100 and 10000".to_owned())
        );
    }

    #[test]
    fn number_rejects_text() {
        assert_eq!(
            number("abc", Setting::Brightness),
            Err("not a number: abc".to_owned())
        );
        assert_eq!(number(" 150 ", Setting::Brightness), Ok(150));
    }
}
