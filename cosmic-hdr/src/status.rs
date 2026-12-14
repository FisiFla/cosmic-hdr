// SPDX-License-Identifier: GPL-3.0-only

//! What `cosmic-hdr` shows: the connected outputs, their settings and what
//! the compositor reports about them.

use crate::profile::{self, Profiles};
use crate::settings::{self, Ids, Outputs};
use cosmic_comp_config::{HdrOutputConfig, HdrOutputState, HdrState, HdrUnavailable};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Connector names that sysfs reports as connected, sorted like the script does.
pub fn connected() -> Vec<String> {
    let ports = cosmic_comp_config::drm_connectors().unwrap_or_default();
    ports
        .iter()
        .filter_map(|port| {
            let status = fs::read_to_string(format!("/sys/class/drm/{port}/status")).ok()?;
            (status.trim() == "connected")
                .then(|| cosmic_comp_config::connector_name(port, &ports).to_owned())
        })
        .collect()
}

/// Preserve offline configuration by exact name, but never guess between GPUs.
pub fn resolve_output(name: String, connected: &[String]) -> Result<String, String> {
    let mut matches = connected.iter().filter(|port| {
        **port == name
            || port
                .split_once('-')
                .is_some_and(|(card, short)| card.starts_with("card") && short == name)
    });
    let Some(first) = matches.next() else {
        return Ok(name);
    };
    if matches.next().is_some() {
        return Err(format!(
            "{name} is ambiguous, use a full output name from: {}",
            connected.join(", ")
        ));
    }
    Ok(first.clone())
}

fn reason(unavailable: Option<HdrUnavailable>) -> Option<&'static str> {
    Some(match unavailable? {
        HdrUnavailable::NoConnectorSupport => "the graphics driver offers no HDR on this port",
        HdrUnavailable::DisplayNotHdr => {
            "the display does not announce HDR (see `cosmic-hdr force`)"
        }
        HdrUnavailable::Refused => "the driver refused the HDR signal (see `cosmic-hdr report`)",
    })
}

/// One output's entry of the compositor's state, in words.
pub fn describe(reported: &HdrOutputState) -> String {
    if reported.active {
        let signal = if reported.hlg { " (HLG)" } else { "" };
        let mut text = format!("HDR is active{signal}, peak {} nits", reported.peak_nits);
        if reported.unavailable == Some(HdrUnavailable::Refused) {
            text += "; the last change was refused by the driver (see `cosmic-hdr report`)";
        }
        return text;
    }
    match reason(reported.unavailable) {
        Some(reason) => format!("HDR not possible: {reason}"),
        None => "HDR is not active".to_owned(),
    }
}

/// The profile line of output `name`, when the config names a profile for it
/// or the compositor reports one. `reported` is the compositor's entry for it,
/// if it has one.
pub fn profile_line(
    name: &str,
    profiles: &Profiles,
    ids: &Ids,
    reported: Option<&HdrOutputState>,
) -> Option<String> {
    let icc = reported.and_then(|output| output.icc.as_ref());
    let path = profile::lookup(profiles, name, ids).or_else(|| icc.map(|icc| icc.path.as_str()))?;
    let label = icc
        .and_then(|icc| icc.description.clone())
        .unwrap_or_else(|| profile::file_label(Path::new(path)));
    let note = if icc.is_some_and(|icc| icc.active) {
        " (in use)".to_owned()
    } else if let Some(error) = icc.and_then(|icc| icc.error.as_ref()) {
        format!(" (not used: {error})")
    } else if reported.is_some_and(|output| output.active) {
        " (not in use while HDR is on)".to_owned()
    } else {
        String::new()
    };
    Some(format!("    profile: {label}{note}"))
}

/// The lines `cosmic-hdr` shows. `state` is the state file as last written;
/// it counts only when `live` (its compositor is running). The ids come from
/// the file either way.
pub fn lines(
    outputs: &Outputs,
    profiles: &Profiles,
    state: Option<&HdrState>,
    live: bool,
    connected: &[String],
) -> Vec<String> {
    let ids = settings::ids(state);
    let no_outputs = HashMap::new();
    let reported = match state {
        Some(state) if live => &state.outputs,
        _ => &no_outputs,
    };

    let mut names: BTreeSet<String> = connected.iter().cloned().collect();
    names.extend(reported.keys().cloned());
    names.extend(ids.keys().cloned());

    let mut shown: HashSet<String> = HashSet::new();
    let mut rows: Vec<(String, Option<String>, HdrOutputConfig)> = Vec::new();
    for name in &names {
        let (key, entry) = settings::find(outputs, name, &ids);
        if let Some(key) = &key {
            shown.insert(key.clone());
        }
        rows.push((name.clone(), key, entry));
    }
    // Stored entries that no connector uses: under a name, or under an id,
    // that belongs to no connector in the state.
    let id_values: HashSet<&String> = ids.values().collect();
    let stored: BTreeSet<&String> = outputs
        .keys()
        .filter(|key| !shown.contains(*key) && !id_values.contains(key))
        .collect();
    for key in stored {
        rows.push((key.clone(), Some(key.clone()), outputs[key]));
    }
    // Profiles that no row above would show: stored for a connector, or for
    // a display, that is neither here nor in the settings.
    let covered: HashSet<&str> = rows
        .iter()
        .flat_map(|(name, ..)| [Some(name), ids.get(name)])
        .flatten()
        .map(String::as_str)
        .collect();
    let alone: BTreeSet<&String> = profiles
        .keys()
        .filter(|key| !covered.contains(key.as_str()))
        .collect();
    for key in alone {
        rows.push((key.clone(), None, HdrOutputConfig::default()));
    }

    let mut out = Vec::new();
    for (name, key, entry) in &rows {
        let plugged = if connected.contains(name) {
            "connected"
        } else {
            "not connected"
        };
        match key {
            None => out.push(format!("{name}: SDR (no HDR settings), {plugged}")),
            Some(_) => {
                let peak = if entry.peak_nits != 0 {
                    format!("{} nits", entry.peak_nits)
                } else {
                    "automatic".to_owned()
                };
                let forced = if entry.force { ", forced" } else { "" };
                out.push(format!(
                    "{name}: HDR {}, SDR white {} nits, peak {peak}, SDR gamut {} %{forced}, {plugged}",
                    if entry.enabled { "on" } else { "off" },
                    entry.sdr_brightness_nits,
                    entry.sdr_gamut_wideness,
                ));
            }
        }
        if let Some(output) = reported.get(name) {
            out.push(format!("    compositor: {}", describe(output)));
        }
        if let Some(line) = profile_line(name, profiles, &ids, reported.get(name)) {
            out.push(line);
        }
    }
    if !live {
        out.push(
            "note: the HDR build of the compositor is not running; settings apply once it is"
                .to_owned(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_output_requires_card_name() {
        let pair = ["card0-DP-1".into(), "card1-DP-1".into()];
        assert!(resolve_output("DP-1".into(), &pair).is_err());
        assert_eq!(
            resolve_output("card1-DP-1".into(), &pair).unwrap(),
            "card1-DP-1"
        );
        assert_eq!(
            resolve_output("DP-1".into(), &pair[..1]).unwrap(),
            "card0-DP-1"
        );
        assert_eq!(resolve_output("DP-2".into(), &pair).unwrap(), "DP-2");
    }

    use cosmic_comp_config::{HdrOutputConfig, IccOutputState};

    fn reported(active: bool, unavailable: Option<HdrUnavailable>) -> HdrOutputState {
        HdrOutputState {
            capable: true,
            active,
            unavailable,
            edid_peak_nits: None,
            peak_nits: 800,
            hlg: false,
            max_bpc: None,
            id: None,
            icc: None,
        }
    }

    #[test]
    fn describe_active() {
        assert_eq!(
            describe(&reported(true, None)),
            "HDR is active, peak 800 nits"
        );
    }

    #[test]
    fn describe_active_but_refused() {
        assert_eq!(
            describe(&reported(true, Some(HdrUnavailable::Refused))),
            "HDR is active, peak 800 nits; the last change was refused by the driver (see `cosmic-hdr report`)"
        );
    }

    #[test]
    fn describe_each_reason() {
        assert_eq!(
            describe(&reported(false, Some(HdrUnavailable::NoConnectorSupport))),
            "HDR not possible: the graphics driver offers no HDR on this port"
        );
        assert_eq!(
            describe(&reported(false, Some(HdrUnavailable::DisplayNotHdr))),
            "HDR not possible: the display does not announce HDR (see `cosmic-hdr force`)"
        );
        assert_eq!(
            describe(&reported(false, Some(HdrUnavailable::Refused))),
            "HDR not possible: the driver refused the HDR signal (see `cosmic-hdr report`)"
        );
    }

    #[test]
    fn describe_not_active_without_reason() {
        assert_eq!(describe(&reported(false, None)), "HDR is not active");
    }

    #[test]
    fn describe_names_hlg() {
        let mut output = reported(true, None);
        assert_eq!(describe(&output), "HDR is active, peak 800 nits");
        output.hlg = true;
        assert_eq!(describe(&output), "HDR is active (HLG), peak 800 nits");
        // what it would be sent as is not news while HDR is off
        output.active = false;
        assert_eq!(describe(&output), "HDR is not active");
    }

    fn state_output(id: Option<&str>, active: bool, peak: u32) -> HdrOutputState {
        HdrOutputState {
            capable: true,
            active,
            unavailable: None,
            edid_peak_nits: None,
            peak_nits: peak,
            hlg: false,
            max_bpc: None,
            id: id.map(str::to_owned),
            icc: None,
        }
    }

    fn icc_state(active: bool, error: Option<&str>, description: Option<&str>) -> IccOutputState {
        IccOutputState {
            path: "/home/al/.local/share/cosmic-hdr/profiles/p3-0123456789abcdef.icc".to_owned(),
            description: description.map(str::to_owned),
            active,
            error: error.map(str::to_owned),
        }
    }

    #[test]
    fn profile_line_in_use() {
        let mut output = reported(false, None);
        output.icc = Some(icc_state(true, None, Some("Display P3")));
        assert_eq!(
            profile_line("DP-3", &Profiles::new(), &Ids::new(), Some(&output)),
            Some("    profile: Display P3 (in use)".to_owned())
        );
    }

    #[test]
    fn profile_line_not_in_use_while_hdr_is_on() {
        let mut output = reported(true, None);
        output.icc = Some(icc_state(false, None, None));
        assert_eq!(
            profile_line("DP-3", &Profiles::new(), &Ids::new(), Some(&output)),
            Some("    profile: p3-0123456789abcdef.icc (not in use while HDR is on)".to_owned())
        );
    }

    #[test]
    fn profile_line_not_used_with_its_error() {
        let mut output = reported(false, None);
        output.icc = Some(icc_state(
            false,
            Some("the file is not a display profile"),
            None,
        ));
        assert_eq!(
            profile_line("DP-3", &Profiles::new(), &Ids::new(), Some(&output)),
            Some(
                "    profile: p3-0123456789abcdef.icc (not used: the file is not a display profile)"
                    .to_owned()
            )
        );
    }

    #[test]
    fn profile_line_from_the_config_without_a_live_state() {
        let stored = Profiles::from([(
            "GSM".to_owned(),
            "/home/al/.local/share/cosmic-hdr/profiles/a.icc".to_owned(),
        )]);
        let known = Ids::from([("DP-3".to_owned(), "GSM".to_owned())]);
        assert_eq!(
            profile_line("DP-3", &stored, &known, None),
            Some("    profile: a.icc".to_owned())
        );
        assert_eq!(profile_line("DP-4", &stored, &known, None), None);
    }

    #[test]
    fn a_profile_for_an_output_that_is_not_here_is_still_shown() {
        let stored = Profiles::from([
            ("DP-9".to_owned(), "/p/gone.icc".to_owned()),
            ("DP-3".to_owned(), "/p/here.icc".to_owned()),
        ]);
        assert_eq!(
            lines(&Outputs::new(), &stored, None, true, &["DP-3".to_owned()]),
            vec![
                "DP-3: SDR (no HDR settings), connected",
                "    profile: here.icc",
                "DP-9: SDR (no HDR settings), not connected",
                "    profile: gone.icc",
            ]
        );
    }

    #[test]
    fn lines_for_a_live_state_with_three_kinds_of_output() {
        let mut state = HdrState {
            pid: 1,
            start_time: 1,
            outputs: HashMap::new(),
        };
        state.outputs.insert(
            "HDMI-A-1".to_owned(),
            state_output(Some("GSM LG_TV_SSCR2"), true, 800),
        );
        state.outputs.insert(
            "DP-3".to_owned(),
            HdrOutputState {
                unavailable: Some(HdrUnavailable::NoConnectorSupport),
                ..state_output(None, false, 0)
            },
        );
        let mut stored = Outputs::new();
        stored.insert(
            "GSM LG_TV_SSCR2".to_owned(),
            HdrOutputConfig {
                enabled: true,
                ..HdrOutputConfig::default()
            },
        );
        stored.insert("OLD-1".to_owned(), HdrOutputConfig::default());
        let connected = ["DP-3".to_owned(), "HDMI-A-1".to_owned()];

        assert_eq!(
            lines(&stored, &Profiles::new(), Some(&state), true, &connected),
            vec![
                "DP-3: SDR (no HDR settings), connected",
                "    compositor: HDR not possible: the graphics driver offers no HDR on this port",
                "HDMI-A-1: HDR on, SDR white 200 nits, peak automatic, SDR gamut 0 %, connected",
                "    compositor: HDR is active, peak 800 nits",
                "OLD-1: HDR off, SDR white 200 nits, peak automatic, SDR gamut 0 %, not connected",
            ]
        );
    }

    #[test]
    fn lines_when_the_compositor_is_not_running() {
        let mut state = HdrState {
            pid: 1,
            start_time: 1,
            outputs: HashMap::new(),
        };
        state.outputs.insert(
            "HDMI-A-1".to_owned(),
            state_output(Some("GSM LG_TV_SSCR2"), true, 800),
        );
        let mut stored = Outputs::new();
        stored.insert(
            "GSM LG_TV_SSCR2".to_owned(),
            HdrOutputConfig {
                enabled: true,
                peak_nits: 900,
                ..HdrOutputConfig::default()
            },
        );
        assert_eq!(
            lines(&stored, &Profiles::new(), Some(&state), false, &[]),
            vec![
                "HDMI-A-1: HDR on, SDR white 200 nits, peak 900 nits, SDR gamut 0 %, not connected",
                "note: the HDR build of the compositor is not running; settings apply once it is",
            ]
        );
    }
}
