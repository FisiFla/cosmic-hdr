// SPDX-License-Identifier: GPL-3.0-only

//! Per-output HDR state.
//!
//! The config (`hdr_outputs` in `com.system76.CosmicComp`) is the source of
//! truth. Surface threads read what is wanted for their output from here every
//! time they get a new DRM surface, because the DRM surface (and with it the
//! colour state inside Smithay) is dropped on VT switch and on output disable.
//!
//! What an output is actually doing is stored on the [`Output`] itself, so the
//! rest of the compositor (render elements for internal frames, the
//! colour-management protocol) can ask without talking to the thread.
//!
//! What a display can do ([`HdrCapability`]) is read when it is connected and
//! kept on the [`Output`] as well. The config is only followed where the
//! display can take it. The outcome is reported in the `hdr_state` state key
//! ([`publish`]) for Settings and the `cosmic-hdr` tool to read.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex, RwLock},
};

use cosmic_comp_color::{
    edid::EdidHdr,
    pipeline::OutputSignal,
    primaries::{BT709, BT2020, Chromaticities, rgb_to_rgb},
    tf::hlg_system_gamma,
};
use cosmic_comp_config::{
    HDR_FALLBACK_PEAK_NITS, HDR_STATE_KEY, HdrOutputConfig, HdrOutputState, HdrState,
    HdrUnavailable,
};
use cosmic_config::ConfigSet;
use smithay::{
    backend::{
        allocator::Fourcc,
        drm::{ColorState, ConnectorColorspace, HdrEotf, HdrStaticMetadata},
        renderer::Color32F,
    },
    output::Output,
};
use tracing::{info, warn};

use cosmic_comp_config::output::comp::OutputConfig;

/// What a connected display and its connector can do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HdrCapability {
    /// The connector has `Colorspace` with `BT2020_RGB`, and `HDR_OUTPUT_METADATA`.
    pub connector: bool,
    /// The connector has a `max bpc` property.
    pub max_bpc_property: bool,
    /// What the display's EDID says, if it has a readable one.
    pub edid: Option<EdidHdr>,
}

/// Salt of the display ids: the contents of `/etc/machine-id`, trimmed. Empty
/// when it cannot be read, in which case ids carry no serial-number token.
static MACHINE_ID: LazyLock<Vec<u8>> = LazyLock::new(|| {
    std::fs::read("/etc/machine-id").map_or_else(|_| Vec::new(), |id| id.trim_ascii().to_vec())
});

/// Id of the display connected to `edid`'s connector, the `hdr_outputs` key
/// its settings are kept under. See [`cosmic_comp_color::edid::EdidIdentity::config_key`].
pub fn display_id_of(edid: &EdidHdr) -> String {
    edid.identity.config_key(&MACHINE_ID)
}

/// Connected connector names with the ids of the displays on them, as
/// [`migrated`] takes them.
pub fn connected_ids<'a>(
    outputs: impl Iterator<Item = &'a Output>,
) -> Vec<(String, Option<String>)> {
    outputs
        .map(|output| {
            let id = capability(output).and_then(|capability| capability.display_id());
            (output.name(), id)
        })
        .collect()
}

/// The peak taken for an HLG display that reports none: the nominal peak of
/// HLG's reference display (BT.2100). Its system gamma, 1.2, is what a display
/// applies that does not adapt the gamma to its own peak.
pub const HLG_FALLBACK_PEAK_NITS: u32 = 1000;

/// `COSMIC_HDR_SIGNAL=hlg` (or `pq`) in the compositor's environment: the
/// signal of every HDR output, whatever the displays announce. For trying HLG
/// on a display that takes both.
static SIGNAL_OVERRIDE: LazyLock<Option<OutputSignal>> = LazyLock::new(|| {
    let value = std::env::var("COSMIC_HDR_SIGNAL").ok()?;
    let signal = parse_signal(&value);
    match signal {
        Some(signal) => info!(
            target: "cosmic_comp::hdr",
            ?signal,
            "COSMIC_HDR_SIGNAL sets the signal of every HDR output"
        ),
        None => warn!(
            target: "cosmic_comp::hdr",
            value = %value,
            "COSMIC_HDR_SIGNAL is neither \"pq\" nor \"hlg\", ignored"
        ),
    }
    signal
});

fn parse_signal(value: &str) -> Option<OutputSignal> {
    match value.trim().to_ascii_lowercase().as_str() {
        "pq" => Some(OutputSignal::Pq),
        "hlg" => Some(OutputSignal::Hlg),
        _ => None,
    }
}

/// The signal for a display with this EDID: HLG when it announces HLG and not
/// PQ, else PQ — also when it announces neither (HDR forced by the config) or
/// has no readable EDID.
fn signal_for(edid: Option<&EdidHdr>) -> OutputSignal {
    match edid {
        Some(edid) if edid.hlg && !edid.pq => OutputSignal::Hlg,
        _ => OutputSignal::Pq,
    }
}

impl HdrCapability {
    /// Id of the display (see [`display_id_of`]), None without a readable EDID.
    pub fn display_id(&self) -> Option<String> {
        self.edid.as_ref().map(display_id_of)
    }

    /// The display announces a transfer function HDR can be sent with: PQ or
    /// HLG.
    pub fn display_is_hdr(&self) -> bool {
        self.edid.as_ref().is_some_and(|edid| edid.pq || edid.hlg)
    }

    /// The signal HDR is sent with on this display.
    pub fn signal(&self) -> OutputSignal {
        SIGNAL_OVERRIDE.unwrap_or_else(|| signal_for(self.edid.as_ref()))
    }

    /// The luminance the display asks content to stay below, in cd/m².
    pub fn edid_peak_nits(&self) -> Option<u32> {
        let nits = self.edid.as_ref()?.max_luminance?.round();
        (nits >= 1.).then_some(nits as u32)
    }

    /// Why HDR cannot be switched on here, if it cannot. `force` is the
    /// config's override of what the EDID says; nothing overrides a connector
    /// that lacks the properties.
    pub fn unavailable(&self, force: bool) -> Option<HdrUnavailable> {
        if !self.display_is_hdr() && !force {
            Some(HdrUnavailable::DisplayNotHdr)
        } else if !self.connector {
            Some(HdrUnavailable::NoConnectorSupport)
        } else {
            None
        }
    }
}

/// The peak a config stands for: its own value, or for 0 (automatic) what the
/// display reports, or when it reports nothing [`HDR_FALLBACK_PEAK_NITS`]
/// (for HLG: [`HLG_FALLBACK_PEAK_NITS`]).
pub fn peak_nits(
    config: &HdrOutputConfig,
    edid_peak_nits: Option<u32>,
    signal: OutputSignal,
) -> u32 {
    match config.peak_nits {
        0 => edid_peak_nits.unwrap_or(match signal {
            OutputSignal::Pq => HDR_FALLBACK_PEAK_NITS,
            OutputSignal::Hlg => HLG_FALLBACK_PEAK_NITS,
        }),
        nits => nits,
    }
}

/// Luminance parameters of an output in HDR mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrParams {
    /// Luminance of SDR white (intermediate value 1.0) in cd/m².
    pub sdr_nits: f32,
    /// Brightest value sent to the panel in cd/m². With HLG it is also the
    /// peak the display is taken to have: its system gamma follows from it.
    pub peak_nits: f32,
    /// Wide-gamut SDR setting, 0.0 = BT.709 intermediate, 1.0 = BT.2020.
    pub gamut_wideness: f32,
    /// What the display is sent.
    pub signal: OutputSignal,
}

impl HdrParams {
    /// `edid_peak_nits`: see [`HdrCapability::edid_peak_nits`], used when the
    /// config leaves the peak to the display. `signal`: see
    /// [`HdrCapability::signal`].
    pub fn from_config(
        config: &HdrOutputConfig,
        edid_peak_nits: Option<u32>,
        signal: OutputSignal,
    ) -> Option<Self> {
        if !config.enabled {
            return None;
        }

        let sdr_nits = (config.sdr_brightness_nits as f32).clamp(40., 1000.);
        let peak_nits =
            (peak_nits(config, edid_peak_nits, signal) as f32).clamp(sdr_nits.max(100.), 10000.);
        Some(HdrParams {
            sdr_nits,
            peak_nits,
            gamut_wideness: config.sdr_gamut_wideness.min(100) as f32 / 100.,
            signal,
        })
    }

    /// The output shader's `hlg_gamma`: the system gamma an HLG display with
    /// this peak applies. Not looked at for PQ.
    pub fn hlg_gamma(&self) -> f32 {
        hlg_system_gamma(self.peak_nits as f64) as f32
    }

    /// How far above SDR white the panel can go, as a factor.
    pub fn headroom(&self) -> f32 {
        self.peak_nits / self.sdr_nits
    }

    /// Primaries of the intermediate space: BT.709 stretched towards BT.2020.
    pub fn primaries(&self) -> Chromaticities {
        BT709.interpolate(&BT2020, self.gamut_wideness as f64)
    }

    /// Linear intermediate primaries -> BT.2020, column-major.
    pub fn gamut_matrix(&self) -> [f32; 9] {
        rgb_to_rgb(&self.primaries(), &BT2020).to_cols_f32()
    }

    /// Connector state announcing the signal: PQ (HDR10) or HLG, in a BT.2020
    /// container.
    pub fn color_state(&self) -> ColorState {
        let peak = self.peak_nits.round() as u16;
        ColorState {
            colorspace: ConnectorColorspace::Bt2020Rgb,
            hdr_metadata: Some(HdrStaticMetadata {
                eotf: match self.signal {
                    OutputSignal::Pq => HdrEotf::St2084Pq,
                    OutputSignal::Hlg => HdrEotf::Hlg,
                },
                // The container we encode into, in units of 0.00002.
                display_primaries: [(35400, 14600), (8500, 39850), (6550, 2300)],
                white_point: (15635, 16450),
                max_display_mastering_luminance: peak,
                min_display_mastering_luminance: 0,
                max_cll: peak,
                max_fall: 0,
            }),
        }
    }
}

/// Clear colour for frames drawn into a PQ or HLG scanout buffer without the output shader.
pub const BLACK: Color32F = Color32F::new(0., 0., 0., 1.);

static CONFIG: LazyLock<RwLock<HashMap<String, HdrOutputConfig>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Replaces the configured state. Returns whether anything changed.
pub fn set_config(config: &HashMap<String, HdrOutputConfig>) -> bool {
    let mut current = CONFIG.write().unwrap();
    if *current == *config {
        return false;
    }
    *current = config.clone();
    true
}

/// The settings that apply to a connector showing the display `id`: the entry
/// under the connector name if there is one, else the entry under the id,
/// else the default.
pub fn lookup(
    map: &HashMap<String, HdrOutputConfig>,
    connector: &str,
    id: Option<&str>,
) -> HdrOutputConfig {
    map.get(connector)
        .or_else(|| id.and_then(|id| map.get(id)))
        .copied()
        .unwrap_or_default()
}

/// The settings for `output`, looked up as [`lookup`] describes.
fn config(output: &Output, capability: &HdrCapability) -> HdrOutputConfig {
    let id = capability.display_id();
    lookup(&CONFIG.read().unwrap(), &output.name(), id.as_deref())
}

/// The ids that more than one of `ids` is: displays that cannot be told
/// apart (the same model, with no serial number in the EDID). Their settings
/// are kept per connector.
fn shared_ids<'a>(ids: impl Iterator<Item = &'a str>) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    ids.filter(|id| !seen.insert(*id)).collect()
}

/// The config with entries moved from connector names to display ids, for
/// `outputs` = (connector name, display id) of each connected output. An
/// entry under a connector whose display has an id moves to that id,
/// replacing an entry already there. Where several connected displays have
/// the same id it goes the other way: nothing moves, and a connector without
/// an entry gets a copy of the id's, so that each of them can be changed
/// without the others. Entries of other connectors and of displays that are
/// not connected stay where they are. `None` when nothing changes.
pub fn migrated(
    map: &HashMap<String, HdrOutputConfig>,
    outputs: &[(String, Option<String>)],
) -> Option<HashMap<String, HdrOutputConfig>> {
    let shared = shared_ids(outputs.iter().filter_map(|(_, id)| id.as_deref()));
    let mut new = map.clone();
    let mut changed = false;
    for (connector, id) in outputs {
        let Some(id) = id else { continue };
        if shared.contains(id.as_str()) {
            if !new.contains_key(connector)
                && let Some(config) = new.get(id).copied()
            {
                info!(
                    target: "cosmic_comp::hdr",
                    connector = %connector,
                    id = %id,
                    "several displays with this id, keeping HDR settings per connector"
                );
                new.insert(connector.clone(), config);
                changed = true;
            }
            continue;
        }
        if let Some(config) = new.remove(connector) {
            info!(
                target: "cosmic_comp::hdr",
                connector = %connector,
                id = %id,
                "moving HDR settings from the connector to the display"
            );
            new.insert(id.clone(), config);
            changed = true;
        }
    }
    changed.then_some(new)
}

/// What the output should be doing: what the config asks for, as far as the
/// display and its connector can take it.
pub fn desired(output: &Output) -> Option<HdrParams> {
    let capability = capability(output)?;
    let config = config(output, &capability);
    if !config.enabled {
        return None;
    }
    if capability.unavailable(config.force).is_some() {
        return None;
    }
    HdrParams::from_config(&config, capability.edid_peak_nits(), capability.signal())
}

#[derive(Debug, Default, Clone)]
struct OutputHdrState {
    /// What the display connected right now can do. None: not looked at (yet).
    capability: Option<HdrCapability>,
    /// HDR signalling is part of the output's pending or current KMS state.
    engaged: Option<HdrParams>,
    /// A frame with that state made it to the display.
    confirmed: bool,
    /// The last request did not work on this output and the config has not
    /// changed since.
    refused: bool,
}

type OutputHdrData = Mutex<OutputHdrState>;

fn with_state<T>(output: &Output, f: impl FnOnce(&mut OutputHdrState) -> T) -> T {
    let data = output
        .user_data()
        .get_or_insert_threadsafe(OutputHdrData::default);
    f(&mut data.lock().unwrap())
}

/// Records what the display now connected as `output` can do.
pub fn set_capability(output: &Output, capability: HdrCapability) {
    with_state(output, |state| state.capability = Some(capability))
}

pub fn capability(output: &Output) -> Option<HdrCapability> {
    with_state(output, |state| state.capability.clone())
}

/// HDR state the output is known to be showing. This is what clients are told.
pub fn active(output: &Output) -> Option<HdrParams> {
    with_state(output, |state| state.engaged.filter(|_| state.confirmed))
}

/// What the main thread reports about the output: [`active`], and whether the
/// last request was refused.
pub(super) fn reported(output: &Output) -> (Option<HdrParams>, bool) {
    with_state(output, |state| {
        (state.engaged.filter(|_| state.confirmed), state.refused)
    })
}

pub(super) fn set_refused(output: &Output, refused: bool) {
    with_state(output, |state| state.refused = refused)
}

/// Whether the output's scanout buffers are (about to be) interpreted as PQ.
///
/// While this is true nothing but the output shader may draw into them.
pub fn engaged(output: &Output) -> bool {
    with_state(output, |state| state.engaged.is_some())
}

/// `stays_hdr`: HDR before and after, only its parameters differ. An output
/// that was confirmed stays so, and clients never see SDR in between.
pub(super) fn set_engaged(output: &Output, params: Option<HdrParams>, stays_hdr: bool) {
    with_state(output, |state| {
        state.confirmed &= stays_hdr && state.engaged.is_some() && params.is_some();
        state.engaged = params;
    })
}

pub(super) fn set_confirmed(output: &Output) {
    with_state(output, |state| state.confirmed = state.engaged.is_some())
}

/// What is reported about one output, None for outputs that were never looked
/// at (not driven by KMS, or not for desktop use).
///
/// Main thread only: reads the output's [`OutputConfig`].
fn output_state(output: &Output) -> Option<HdrOutputState> {
    let (capability, active, refused) = with_state(output, |state| {
        (
            state.capability.clone(),
            state.engaged.filter(|_| state.confirmed),
            state.refused,
        )
    });
    let capability = capability?;
    let config = config(output, &capability);
    let unavailable = capability.unavailable(config.force);
    let edid_peak_nits = capability.edid_peak_nits();
    let max_bpc = capability
        .max_bpc_property
        .then(|| {
            let config = output.user_data().get::<RefCell<OutputConfig>>()?;
            config.try_borrow().ok()?.max_bpc
        })
        .flatten();

    Some(HdrOutputState {
        capable: unavailable.is_none(),
        active: active.is_some(),
        unavailable: unavailable.or(refused.then_some(HdrUnavailable::Refused)),
        edid_peak_nits,
        peak_nits: match active {
            Some(params) => params.peak_nits.round() as u32,
            None => peak_nits(&config, edid_peak_nits, capability.signal()),
        },
        hlg: active.map_or_else(|| capability.signal(), |params| params.signal)
            == OutputSignal::Hlg,
        max_bpc,
        id: capability.display_id(),
        icc: super::icc::output_state(output),
    })
}

static PUBLISHED: Mutex<Option<HdrState>> = Mutex::new(None);

fn reported_state(outputs: impl Iterator<Item = (String, HdrOutputState)>) -> HdrState {
    let mut state = HdrState::for_this_process();
    state.outputs = outputs.collect();
    // Whoever writes settings stores them under the id. Not for displays
    // that share one: see [`migrated`].
    let shared: HashSet<String> =
        shared_ids(state.outputs.values().filter_map(|out| out.id.as_deref()))
            .into_iter()
            .map(str::to_owned)
            .collect();
    for output in state.outputs.values_mut() {
        if output.id.as_ref().is_some_and(|id| shared.contains(id)) {
            output.id = None;
        }
    }
    state
}

/// Writes what the outputs can do and are doing to the `hdr_state` state key,
/// if it is not what was written last. Main thread only.
pub fn publish<'a>(outputs: impl Iterator<Item = &'a Output>) {
    let state =
        reported_state(outputs.filter_map(|output| Some((output.name(), output_state(output)?))));
    let mut published = PUBLISHED.lock().unwrap();
    if published.as_ref() == Some(&state) {
        return;
    }
    for (name, output) in &state.outputs {
        let before = published.as_ref().and_then(|old| old.outputs.get(name));
        if before == Some(output) {
            continue;
        }
        info!(target: "cosmic_comp::hdr", ?name, state = ?output, "HDR state");
        if output.active && output.max_bpc.is_some_and(|bpc| bpc < 10) {
            warn!(
                target: "cosmic_comp::hdr",
                ?name,
                max_bpc = output.max_bpc,
                "HDR on a connector limited to less than 10 bits per channel, expect banding"
            );
        }
    }

    match cosmic_config::Config::new_state("com.system76.CosmicComp", 1)
        .and_then(|config| config.set(HDR_STATE_KEY, &state))
    {
        Ok(()) => *published = Some(state),
        Err(err) => warn!(target: "cosmic_comp::hdr", "Unable to write the HDR state: {}", err),
    }
}

/// Whether a scanout format has enough precision for a PQ signal.
pub fn format_is_deep(format: Fourcc) -> bool {
    matches!(
        format,
        Fourcc::Abgr2101010
            | Fourcc::Argb2101010
            | Fourcc::Xbgr2101010
            | Fourcc::Xrgb2101010
            | Fourcc::Abgr16161616f
            | Fourcc::Xbgr16161616f
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_wants_nothing() {
        assert_eq!(
            HdrParams::from_config(&HdrOutputConfig::default(), None, OutputSignal::Pq),
            None
        );
    }

    #[test]
    fn params_are_clamped() {
        let params = HdrParams::from_config(
            &HdrOutputConfig {
                enabled: true,
                sdr_brightness_nits: 5,
                peak_nits: 50,
                ..Default::default()
            },
            None,
            OutputSignal::Pq,
        )
        .unwrap();
        assert_eq!(params.sdr_nits, 40.);
        assert_eq!(params.peak_nits, 100.);

        let params = HdrParams::from_config(
            &HdrOutputConfig {
                enabled: true,
                sdr_brightness_nits: 600,
                peak_nits: 400,
                ..Default::default()
            },
            None,
            OutputSignal::Pq,
        )
        .unwrap();
        assert_eq!(params.sdr_nits, 600.);
        assert_eq!(params.peak_nits, 600.);
    }

    #[test]
    fn automatic_peak_follows_the_display() {
        let auto = HdrOutputConfig {
            enabled: true,
            ..Default::default()
        };
        assert_eq!(auto.peak_nits, 0, "automatic is the default");
        let peak = |config: &HdrOutputConfig, edid| {
            HdrParams::from_config(config, edid, OutputSignal::Pq)
                .unwrap()
                .peak_nits
        };
        assert_eq!(peak(&auto, Some(603)), 603.);
        assert_eq!(peak(&auto, None), HDR_FALLBACK_PEAK_NITS as f32);
        // a display that reports less than SDR white is not believed below it
        assert_eq!(peak(&auto, Some(60)), 200.);
        // a number in the config wins over the display
        let fixed = HdrOutputConfig {
            peak_nits: 700,
            ..auto
        };
        assert_eq!(peak(&fixed, Some(603)), 700.);
    }

    fn edid(pq: bool, max_luminance: Option<f32>) -> EdidHdr {
        use cosmic_comp_color::edid::EdidIdentity;
        EdidHdr {
            identity: EdidIdentity {
                manufacturer: "TST".into(),
                product: 1,
                serial: 0,
                name: None,
            },
            primaries: None,
            pq,
            hlg: false,
            max_luminance,
            max_frame_avg_luminance: None,
            min_luminance: None,
            bt2020_rgb: pq,
        }
    }

    #[test]
    fn capability_says_why_not() {
        let cap = |connector, edid| HdrCapability {
            connector,
            max_bpc_property: false,
            edid,
        };
        // no EDID at all, or one without PQ: the display is the reason,
        // whatever the connector can do
        assert_eq!(
            cap(true, None).unavailable(false),
            Some(HdrUnavailable::DisplayNotHdr)
        );
        assert_eq!(
            cap(false, Some(edid(false, None))).unavailable(false),
            Some(HdrUnavailable::DisplayNotHdr)
        );
        // an HDR display on a connector without the properties
        assert_eq!(
            cap(false, Some(edid(true, None))).unavailable(false),
            Some(HdrUnavailable::NoConnectorSupport)
        );
        assert_eq!(cap(true, Some(edid(true, None))).unavailable(false), None);
        // the override is for the EDID only
        assert_eq!(cap(true, None).unavailable(true), None);
        assert_eq!(
            cap(false, None).unavailable(true),
            Some(HdrUnavailable::NoConnectorSupport)
        );
    }

    #[test]
    fn edid_peak_is_rounded_and_zero_is_no_value() {
        let cap = |max| HdrCapability {
            connector: true,
            max_bpc_property: false,
            edid: Some(edid(true, max)),
        };
        assert_eq!(cap(Some(603.4)).edid_peak_nits(), Some(603));
        assert_eq!(cap(Some(0.2)).edid_peak_nits(), None);
        assert_eq!(cap(None).edid_peak_nits(), None);
        assert_eq!(HdrCapability::default().edid_peak_nits(), None);
    }

    #[test]
    fn gamut_wideness_is_clamped_percent() {
        let config = |percent| HdrOutputConfig {
            enabled: true,
            sdr_brightness_nits: 200,
            peak_nits: 800,
            sdr_gamut_wideness: percent,
            ..Default::default()
        };
        let w = |percent| {
            HdrParams::from_config(&config(percent), None, OutputSignal::Pq)
                .unwrap()
                .gamut_wideness
        };
        assert_eq!(w(0), 0.);
        assert_eq!(w(50), 0.5);
        assert_eq!(w(100), 1.);
        assert_eq!(w(250), 1.);
    }

    #[test]
    fn wideness_zero_gives_the_bt709_shader_constants() {
        let params = HdrParams {
            sdr_nits: 200.,
            peak_nits: 800.,
            gamut_wideness: 0.,
            signal: OutputSignal::Pq,
        };
        // Row-major values of the BT.709 -> BT.2020 matrix the shader used to hard-code.
        let rows = [
            [0.627404, 0.329283, 0.043313],
            [0.069097, 0.919540, 0.011362],
            [0.016391, 0.088013, 0.895595],
        ];
        let m = params.gamut_matrix();
        for (row, expected) in rows.iter().enumerate() {
            for (col, want) in expected.iter().enumerate() {
                // Column-major: element (row, col) is at col * 3 + row.
                let got = m[col * 3 + row];
                assert!((got - want).abs() <= 1e-5, "({row},{col}): {got} != {want}");
            }
        }
    }

    #[test]
    fn wideness_full_gives_identity() {
        let params = HdrParams {
            sdr_nits: 200.,
            peak_nits: 800.,
            gamut_wideness: 1.,
            signal: OutputSignal::Pq,
        };
        let m = params.gamut_matrix();
        let id = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
        for (a, b) in m.iter().zip(id.iter()) {
            assert!((a - b).abs() <= 1e-6, "{a} != {b}");
        }
    }

    fn cfg(peak_nits: u32) -> HdrOutputConfig {
        HdrOutputConfig {
            enabled: true,
            peak_nits,
            ..Default::default()
        }
    }

    #[test]
    fn lookup_prefers_connector_then_id_then_default() {
        let map = HashMap::from([
            ("HDMI-A-1".to_string(), cfg(1)),
            ("GSM LG 1234".to_string(), cfg(2)),
            ("DP-2".to_string(), cfg(3)),
        ]);
        // connector entry wins over the id entry
        assert_eq!(lookup(&map, "HDMI-A-1", Some("GSM LG 1234")).peak_nits, 1);
        // id entry when the connector has none
        assert_eq!(lookup(&map, "DP-1", Some("GSM LG 1234")).peak_nits, 2);
        // default when neither exists, or there is no id
        assert_eq!(
            lookup(&map, "DP-1", Some("GSM OTHER")),
            HdrOutputConfig::default()
        );
        assert_eq!(lookup(&map, "DP-1", None), HdrOutputConfig::default());
        assert_eq!(lookup(&map, "DP-2", None).peak_nits, 3);
    }

    #[test]
    fn migrated_moves_legacy_entry_to_id() {
        let map = HashMap::from([("HDMI-A-1".to_string(), cfg(700))]);
        let outputs = [("HDMI-A-1".to_string(), Some("GSM LG 1234".to_string()))];
        let new = migrated(&map, &outputs).expect("something moves");
        assert_eq!(new, HashMap::from([("GSM LG 1234".to_string(), cfg(700))]));
    }

    #[test]
    fn migrated_connector_entry_replaces_existing_id_entry() {
        let map = HashMap::from([
            ("HDMI-A-1".to_string(), cfg(1)),
            ("GSM LG 1234".to_string(), cfg(2)),
        ]);
        let outputs = [("HDMI-A-1".to_string(), Some("GSM LG 1234".to_string()))];
        let new = migrated(&map, &outputs).expect("something moves");
        assert_eq!(new, HashMap::from([("GSM LG 1234".to_string(), cfg(1))]));
    }

    #[test]
    fn migrated_leaves_outputs_without_id_alone() {
        let map = HashMap::from([("DP-1".to_string(), cfg(5))]);
        let outputs = [("DP-1".to_string(), None)];
        assert_eq!(migrated(&map, &outputs), None);
    }

    #[test]
    fn migrated_leaves_disconnected_displays_alone() {
        let map = HashMap::from([
            ("GSM OLD 1".to_string(), cfg(9)),
            ("HDMI-A-1".to_string(), cfg(1)),
        ]);
        let outputs = [("HDMI-A-1".to_string(), Some("GSM LG 1234".to_string()))];
        let new = migrated(&map, &outputs).expect("something moves");
        assert_eq!(new.get("GSM OLD 1"), Some(&cfg(9)));
        assert_eq!(new.get("GSM LG 1234"), Some(&cfg(1)));
        assert!(!new.contains_key("HDMI-A-1"));
    }

    #[test]
    fn migrated_keeps_displays_with_the_same_id_per_connector() {
        let id = "GSM LG 1234".to_string();
        let outputs = [
            ("DP-1".to_string(), Some(id.clone())),
            ("DP-2".to_string(), Some(id.clone())),
            ("HDMI-A-1".to_string(), Some("GSM TV".to_string())),
        ];
        // Each connector has an entry: neither moves, neither is lost.
        let map = HashMap::from([("DP-1".to_string(), cfg(1)), ("DP-2".to_string(), cfg(2))]);
        assert_eq!(migrated(&map, &outputs), None);

        // The second display of a kind arrives: both start from what the
        // first one had, and a connector's own entry is kept.
        let map = HashMap::from([(id.clone(), cfg(7)), ("DP-2".to_string(), cfg(2))]);
        let new = migrated(&map, &outputs).expect("a copy is made");
        assert_eq!(new.get("DP-1"), Some(&cfg(7)));
        assert_eq!(new.get("DP-2"), Some(&cfg(2)));
        assert_eq!(new.get(&id), Some(&cfg(7)));
        assert_eq!(migrated(&new, &outputs), None, "not stable");

        // Nothing stored for the id: nothing to copy.
        assert_eq!(migrated(&HashMap::new(), &outputs), None);

        // A display with an id of its own still moves.
        let map = HashMap::from([("HDMI-A-1".to_string(), cfg(3))]);
        let new = migrated(&map, &outputs).expect("something moves");
        assert_eq!(new, HashMap::from([("GSM TV".to_string(), cfg(3))]));
    }

    #[test]
    fn both_cards_publish_dp1_even_when_their_displays_share_an_id() {
        let ports = ["card0-DP-1".to_owned(), "card1-DP-1".to_owned()];
        for ids in [["panel A", "panel B"], ["panel A", "panel A"]] {
            let state = reported_state(ports.iter().zip(ids).map(|(port, id)| {
                let name = cosmic_comp_config::connector_name(port, &ports);
                let output = HdrOutputState {
                    id: Some(id.to_owned()),
                    ..Default::default()
                };
                (name.to_owned(), output)
            }));
            assert_eq!(state.outputs.len(), 2);
            for (port, id) in ports.iter().zip(ids) {
                let expected = (ids[0] != ids[1]).then_some(id);
                assert_eq!(state.outputs[port].id.as_deref(), expected);
            }
        }
    }

    #[test]
    fn shared_ids_are_those_given_more_than_once() {
        assert_eq!(
            shared_ids(["a", "b", "a", "c", "a"].into_iter()),
            HashSet::from(["a"])
        );
        assert!(shared_ids(["a", "b"].into_iter()).is_empty());
    }

    #[test]
    fn migrated_nothing_to_do_is_none() {
        let map = HashMap::from([("GSM LG 1234".to_string(), cfg(1))]);
        assert_eq!(migrated(&map, &[]), None);
        // already under its id: nothing to move
        let outputs = [("HDMI-A-1".to_string(), Some("GSM LG 1234".to_string()))];
        assert_eq!(migrated(&map, &outputs), None);
        assert_eq!(migrated(&HashMap::new(), &outputs), None);
    }

    #[test]
    fn display_id_comes_from_the_edid_without_serial() {
        // Serial 0: no token, and no name: the product code.
        let cap = HdrCapability {
            connector: true,
            max_bpc_property: false,
            edid: Some(edid(true, None)),
        };
        assert_eq!(cap.display_id().as_deref(), Some("TST 0001"));
        assert_eq!(HdrCapability::default().display_id(), None);
    }

    #[test]
    fn color_state_is_hdr10() {
        let state = HdrParams {
            sdr_nits: 200.,
            peak_nits: 800.,
            gamut_wideness: 0.,
            signal: OutputSignal::Pq,
        }
        .color_state();
        assert_eq!(state.colorspace, ConnectorColorspace::Bt2020Rgb);
        let metadata = state.hdr_metadata.unwrap();
        assert_eq!(metadata.eotf, HdrEotf::St2084Pq);
        assert_eq!(metadata.max_display_mastering_luminance, 800);
        assert_eq!(metadata.max_cll, 800);
    }

    #[test]
    fn color_state_for_hlg_differs_in_the_eotf_only() {
        let params = |signal| HdrParams {
            sdr_nits: 200.,
            peak_nits: 800.,
            gamut_wideness: 0.,
            signal,
        };
        let pq = params(OutputSignal::Pq).color_state();
        let hlg = params(OutputSignal::Hlg).color_state();
        assert_eq!(hlg.colorspace, ConnectorColorspace::Bt2020Rgb);
        let metadata = hlg.hdr_metadata.unwrap();
        assert_eq!(metadata.eotf, HdrEotf::Hlg);
        assert_eq!(
            HdrStaticMetadata {
                eotf: HdrEotf::St2084Pq,
                ..metadata
            },
            pq.hdr_metadata.unwrap()
        );
    }

    #[test]
    fn signal_follows_what_the_display_announces() {
        let announces = |pq, hlg| EdidHdr {
            hlg,
            ..edid(pq, None)
        };
        assert_eq!(signal_for(Some(&announces(true, false))), OutputSignal::Pq);
        assert_eq!(signal_for(Some(&announces(true, true))), OutputSignal::Pq);
        assert_eq!(signal_for(Some(&announces(false, true))), OutputSignal::Hlg);
        // forced: the display says nothing, or nothing can be read
        assert_eq!(signal_for(Some(&announces(false, false))), OutputSignal::Pq);
        assert_eq!(signal_for(None), OutputSignal::Pq);

        assert_eq!(parse_signal("hlg"), Some(OutputSignal::Hlg));
        assert_eq!(parse_signal(" PQ\n"), Some(OutputSignal::Pq));
        assert_eq!(parse_signal("hdr10"), None);
        assert_eq!(parse_signal(""), None);
    }

    #[test]
    fn a_display_with_hlg_alone_is_hdr() {
        let cap = |pq, hlg| HdrCapability {
            connector: true,
            max_bpc_property: false,
            edid: Some(EdidHdr {
                hlg,
                ..edid(pq, None)
            }),
        };
        assert_eq!(cap(false, true).unavailable(false), None);
        assert_eq!(cap(true, false).unavailable(false), None);
        assert_eq!(
            cap(false, false).unavailable(false),
            Some(HdrUnavailable::DisplayNotHdr)
        );
        assert_eq!(cap(false, false).unavailable(true), None);
    }

    #[test]
    fn hlg_takes_its_reference_peak_when_the_display_gives_none() {
        let auto = HdrOutputConfig {
            enabled: true,
            ..Default::default()
        };
        assert_eq!(peak_nits(&auto, None, OutputSignal::Hlg), 1000);
        assert_eq!(
            peak_nits(&auto, None, OutputSignal::Pq),
            HDR_FALLBACK_PEAK_NITS
        );
        assert_eq!(peak_nits(&auto, Some(600), OutputSignal::Hlg), 600);
        let fixed = HdrOutputConfig {
            peak_nits: 450,
            ..auto
        };
        assert_eq!(peak_nits(&fixed, Some(600), OutputSignal::Hlg), 450);

        let params = HdrParams::from_config(&auto, None, OutputSignal::Hlg).unwrap();
        assert_eq!(params.signal, OutputSignal::Hlg);
        assert_eq!(params.peak_nits, 1000.);
        assert!((params.hlg_gamma() - 1.2).abs() < 1e-6);
        let params = HdrParams::from_config(&fixed, None, OutputSignal::Hlg).unwrap();
        assert!((params.hlg_gamma() - (1.2 + 0.42 * 0.45f32.log10())).abs() < 1e-5);
    }
}
