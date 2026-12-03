// SPDX-License-Identifier: GPL-3.0-only

//! What the applet shows and what a change saves, as pure functions of the
//! compositor's HDR state and the stored settings.

use crate::hdr::{self, HdrOutput, HdrOutputs, HdrState, HdrStatus};

/// What the popup shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The compositor is not the COSMIC (HDR) session.
    NoHdrSession,
    /// The session runs, but no connected display can do HDR.
    NoDisplay,
    /// One row per HDR-capable display, sorted by connector name.
    Displays(Vec<Row>),
}

/// One HDR-capable display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub connector: String,
    /// The stored HDR setting of the display.
    pub enabled: bool,
    /// The compositor is showing HDR frames on this display.
    pub active: bool,
    /// The last attempt to switch HDR on failed.
    pub refused: bool,
    /// The stored SDR brightness, kept within the slider's range.
    pub sdr_brightness_nits: u32,
    /// The slider's upper end: the display's peak, within the slider's range.
    pub sdr_brightness_max: u32,
}

/// The popup's rows for the given compositor state and stored settings.
pub fn screen(state: Option<&HdrState>, outputs: &HdrOutputs) -> Screen {
    let Some(state) = state else {
        return Screen::NoHdrSession;
    };

    let min = *hdr::SDR_BRIGHTNESS_RANGE.start();
    let mut rows: Vec<Row> = state
        .outputs
        .iter()
        .filter_map(|(connector, output)| {
            let HdrStatus::Available { refused } = hdr::status(Some(state), connector) else {
                return None;
            };
            let config = hdr::lookup(outputs, Some(state), connector);
            let max = hdr::sdr_brightness_max(hdr::effective_peak(&config, Some(output)));
            Some(Row {
                connector: connector.clone(),
                enabled: config.enabled,
                active: output.active,
                refused,
                sdr_brightness_nits: config.sdr_brightness_nits.clamp(min, max),
                sdr_brightness_max: max,
            })
        })
        .collect();

    if rows.is_empty() {
        return Screen::NoDisplay;
    }
    rows.sort_by(|a, b| a.connector.cmp(&b.connector));
    Screen::Displays(rows)
}

/// One field of a display's settings that the popup changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Enabled(bool),
    SdrBrightness(u32),
}

/// `stored` with `change` applied to display `connector`, saved the way the
/// Displays page saves it: the entry lands under the key `hdr` gives it, and
/// every other entry is kept. The other fields of the entry are kept too.
pub fn with_change(
    stored: &HdrOutputs,
    state: Option<&HdrState>,
    connector: &str,
    change: Change,
) -> HdrOutputs {
    let mut entry: HdrOutput = hdr::lookup(stored, state, connector);
    match change {
        Change::Enabled(on) => entry.enabled = on,
        Change::SdrBrightness(nits) => entry.sdr_brightness_nits = nits,
    }

    let edited = HdrOutputs::from([(connector.to_string(), entry)]);
    let mut result = stored.clone();
    hdr::merge(&mut result, &edited, state, [connector]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdr::{HdrOutputState, HdrUnavailable};

    fn state(outputs: &[(&str, HdrOutputState)]) -> HdrState {
        HdrState {
            pid: 1,
            start_time: 0,
            outputs: outputs
                .iter()
                .map(|(name, output)| (name.to_string(), output.clone()))
                .collect(),
        }
    }

    fn capable(id: Option<&str>, peak_nits: u32) -> HdrOutputState {
        HdrOutputState {
            capable: true,
            id: id.map(str::to_string),
            peak_nits,
            ..Default::default()
        }
    }

    fn rows(screen: Screen) -> Vec<Row> {
        match screen {
            Screen::Displays(rows) => rows,
            other => panic!("expected rows, got {other:?}"),
        }
    }

    #[test]
    fn no_state_is_no_hdr_session() {
        assert_eq!(screen(None, &HdrOutputs::new()), Screen::NoHdrSession);
    }

    #[test]
    fn only_non_capable_outputs_is_no_display() {
        let state = state(&[
            (
                "DP-1",
                HdrOutputState {
                    unavailable: Some(HdrUnavailable::DisplayNotHdr),
                    ..Default::default()
                },
            ),
            (
                "HDMI-A-1",
                HdrOutputState {
                    unavailable: Some(HdrUnavailable::NoConnectorSupport),
                    ..Default::default()
                },
            ),
        ]);
        assert_eq!(screen(Some(&state), &HdrOutputs::new()), Screen::NoDisplay);
    }

    #[test]
    fn two_capable_outputs_come_out_sorted() {
        let state = state(&[
            ("HDMI-A-2", capable(None, 500)),
            ("DP-1", capable(None, 600)),
            ("DP-9", HdrOutputState::default()),
        ]);
        let rows = rows(screen(Some(&state), &HdrOutputs::new()));
        let names: Vec<&str> = rows.iter().map(|row| row.connector.as_str()).collect();
        assert_eq!(names, ["DP-1", "HDMI-A-2"]);
        assert!(
            rows.iter()
                .all(|row| !row.enabled && !row.active && !row.refused)
        );
    }

    #[test]
    fn settings_stored_under_the_display_id_are_found() {
        let state = state(&[("HDMI-A-1", capable(Some("GSM TV 1"), 1000))]);
        let outputs = HdrOutputs::from([(
            "GSM TV 1".to_string(),
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 300,
                ..Default::default()
            },
        )]);
        let rows = rows(screen(Some(&state), &outputs));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].enabled);
        assert_eq!(rows[0].sdr_brightness_nits, 300);
    }

    #[test]
    fn refused_output_is_marked() {
        let state = state(&[(
            "DP-1",
            HdrOutputState {
                capable: true,
                unavailable: Some(HdrUnavailable::Refused),
                active: false,
                ..Default::default()
            },
        )]);
        let rows = rows(screen(Some(&state), &HdrOutputs::new()));
        assert!(rows[0].refused);
    }

    #[test]
    fn brightness_above_the_maximum_is_clamped() {
        let state = state(&[("DP-1", capable(None, 300))]);
        let outputs = HdrOutputs::from([(
            "DP-1".to_string(),
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 450,
                peak_nits: 300,
                ..Default::default()
            },
        )]);
        let rows = rows(screen(Some(&state), &outputs));
        assert_eq!(rows[0].sdr_brightness_max, 300);
        assert_eq!(rows[0].sdr_brightness_nits, 300);
    }

    #[test]
    fn automatic_peak_uses_the_state_peak() {
        let state = state(&[("DP-1", capable(None, 350))]);
        let rows = rows(screen(Some(&state), &HdrOutputs::new()));
        assert_eq!(rows[0].sdr_brightness_max, 350);
    }

    #[test]
    fn change_lands_under_the_display_id() {
        let state = state(&[("HDMI-A-1", capable(Some("GSM TV 1"), 1000))]);
        let result = with_change(
            &HdrOutputs::new(),
            Some(&state),
            "HDMI-A-1",
            Change::Enabled(true),
        );
        assert_eq!(result.len(), 1);
        assert!(result["GSM TV 1"].enabled);
    }

    #[test]
    fn change_moves_a_connector_entry_to_the_id_and_keeps_others() {
        let state = state(&[("HDMI-A-1", capable(Some("GSM TV 1"), 1000))]);
        let stored = HdrOutputs::from([
            ("HDMI-A-1".to_string(), HdrOutput::default()),
            (
                "DP-3".to_string(),
                HdrOutput {
                    sdr_brightness_nits: 120,
                    ..Default::default()
                },
            ),
        ]);
        let result = with_change(&stored, Some(&state), "HDMI-A-1", Change::Enabled(true));
        assert_eq!(result.len(), 2);
        assert!(!result.contains_key("HDMI-A-1"));
        assert!(result["GSM TV 1"].enabled);
        assert_eq!(result["DP-3"], stored["DP-3"]);
    }

    #[test]
    fn change_keeps_force_peak_and_gamut() {
        let state = state(&[("HDMI-A-1", capable(Some("GSM TV 1"), 1000))]);
        let stored = HdrOutputs::from([(
            "GSM TV 1".to_string(),
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 200,
                peak_nits: 900,
                sdr_gamut_wideness: 40,
                force: true,
            },
        )]);
        let result = with_change(
            &stored,
            Some(&state),
            "HDMI-A-1",
            Change::SdrBrightness(250),
        );
        assert_eq!(
            result["GSM TV 1"],
            HdrOutput {
                enabled: true,
                sdr_brightness_nits: 250,
                peak_nits: 900,
                sdr_gamut_wideness: 40,
                force: true,
            }
        );
    }
}
