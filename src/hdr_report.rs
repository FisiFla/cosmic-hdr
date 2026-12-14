// SPDX-License-Identifier: GPL-3.0-only

//! `cosmic-comp --hdr-report`: a read-only plain-text report of what every GPU,
//! connector and display on this machine can do for HDR. Meant to be pasted
//! into bug reports, so it never writes to a DRM device and prints no serial
//! numbers, host names, user names or paths.

use std::{
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{self, Write as _},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
};

use cosmic_comp_color::edid::{self, EdidHdr};
use cosmic_comp_config::{HDR_STATE_KEY, HdrState};
use cosmic_config::ConfigGet;
use smithay::reexports::drm::{
    self, ClientCapability, Device as _,
    control::{Device as ControlDevice, ResourceHandle, connector, crtc, plane, property},
};

use crate::backend::kms::drm_helpers;

/// Plane properties the report lists by name.
const PLANE_PROPS: [&str; 4] = [
    "COLOR_PIPELINE",
    "COLOR_ENCODING",
    "COLOR_RANGE",
    "IN_FORMATS",
];
/// CRTC properties the report lists by name.
const CRTC_PROPS: [&str; 4] = ["GAMMA_LUT", "DEGAMMA_LUT", "CTM", "VRR_ENABLED"];

/// Lowercase hex, 32 bytes per line, no separators. Empty input gives "".
pub fn hex_lines(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(32) {
        for byte in chunk {
            let _ = write!(out, "{byte:02x}");
        }
        out.push('\n');
    }
    out
}

/// Four-character code of a DRM format, e.g. `XR24`; the padding of shorter
/// codes (`C8  `) is dropped. Non-printable bytes become `?`.
pub fn fourcc(code: u32) -> String {
    let text: String = code
        .to_le_bytes()
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                char::from(b)
            } else {
                '?'
            }
        })
        .collect();
    text.trim_end().to_string()
}

/// Human-readable summary of an EDID's colour and HDR content. `None` means
/// the EDID was present but could not be parsed.
pub fn describe_edid(edid: Option<&EdidHdr>) -> String {
    let Some(edid) = edid else {
        return "EDID present but not understood\n".to_string();
    };
    let mut out = String::new();
    let id = &edid.identity;
    let _ = writeln!(out, "manufacturer: {}", id.manufacturer);
    let _ = writeln!(out, "product id: {}", id.product);
    let _ = writeln!(out, "name: {}", id.name.as_deref().unwrap_or("not given"));
    let _ = writeln!(out, "PQ {}", yes_no(edid.pq));
    let _ = writeln!(out, "HLG {}", yes_no(edid.hlg));
    let _ = writeln!(out, "BT2020_RGB {}", yes_no(edid.bt2020_rgb));
    let _ = writeln!(out, "max luminance: {}", nits(edid.max_luminance));
    let _ = writeln!(
        out,
        "max frame-average luminance: {}",
        nits(edid.max_frame_avg_luminance)
    );
    let _ = writeln!(out, "min luminance: {}", nits(edid.min_luminance));
    match &edid.primaries {
        Some(p) => {
            let _ = writeln!(out, "red:   {:.4}, {:.4}", p.r[0], p.r[1]);
            let _ = writeln!(out, "green: {:.4}, {:.4}", p.g[0], p.g[1]);
            let _ = writeln!(out, "blue:  {:.4}, {:.4}", p.b[0], p.b[1]);
            let _ = writeln!(out, "white: {:.4}, {:.4}", p.w[0], p.w[1]);
        }
        None => out.push_str("chromaticities: not given\n"),
    }
    out
}

/// Only include the model, capabilities and redacted bytes for a complete
/// EDID. Hardware detection can tolerate damaged blocks, reports cannot.
pub fn edid_section(edid: &[u8]) -> String {
    if edid.len() < 128
        || edid.len() != (usize::from(edid[126]) + 1) * 128
        || edid
            .chunks_exact(128)
            .any(|block| block.iter().copied().fold(0u8, u8::wrapping_add) != 0)
    {
        return "EDID omitted (invalid length or checksum)\n".to_string();
    }
    let redacted = edid::redact_serial(edid);
    if redacted.is_empty() {
        return "EDID omitted (invalid base block)\n".to_string();
    }
    let mut out = describe_edid(edid::parse(&redacted).as_ref());
    out.push_str("EDID (serial number removed):\n");
    out.push_str(&hex_lines(&redacted));
    out
}

/// What one plane can do, as far as the report is concerned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaneSummary {
    /// `type` property as a word: Primary, Overlay, Cursor (or unknown).
    pub kind: String,
    pub formats: Vec<u32>,
    /// Which of [`PLANE_PROPS`] the plane has.
    pub props: Vec<&'static str>,
}

/// One line per distinct plane layout; planes that match are listed together.
pub fn describe_planes(planes: Vec<(u32, PlaneSummary)>) -> String {
    if planes.is_empty() {
        return "  none\n".to_string();
    }
    let mut out = String::new();
    for (ids, plane) in group(planes) {
        let formats = if plane.formats.is_empty() {
            "none".to_string()
        } else {
            plane
                .formats
                .iter()
                .map(|&f| fourcc(f))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let props = if plane.props.is_empty() {
            "none".to_string()
        } else {
            plane.props.join(" ")
        };
        let _ = writeln!(
            out,
            "  {}: type {}; formats {}; properties {}",
            describe_ids("plane", &ids),
            plane.kind,
            formats,
            props
        );
    }
    out
}

/// One line per distinct CRTC property set; CRTCs that match are listed together.
pub fn describe_crtcs(crtcs: Vec<(u32, Vec<&'static str>)>) -> String {
    if crtcs.is_empty() {
        return "  none\n".to_string();
    }
    let mut out = String::new();
    for (ids, props) in group(crtcs) {
        let names = if props.is_empty() {
            "none".to_string()
        } else {
            props.join(" ")
        };
        let _ = writeln!(out, "  {}: {}", describe_ids("crtc", &ids), names);
    }
    out
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn nits(value: Option<f32>) -> String {
    match value {
        Some(v) => format!("{v:.1} cd/m2"),
        None => "not given".to_string(),
    }
}

/// `plane 31` or `planes 31, 32 (2 identical)`.
fn describe_ids(noun: &str, ids: &[u32]) -> String {
    let list = ids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    match ids.len() {
        1 => format!("{noun} {list}"),
        n => format!("{noun}s {list} ({n} identical)"),
    }
}

/// Groups equal keys, keeping the order of first appearance.
fn group<K: PartialEq>(items: Vec<(u32, K)>) -> Vec<(Vec<u32>, K)> {
    let mut groups: Vec<(Vec<u32>, K)> = Vec::new();
    for (id, key) in items {
        match groups.iter_mut().find(|(_, existing)| *existing == key) {
            Some((ids, _)) => ids.push(id),
            None => groups.push((vec![id], key)),
        }
    }
    groups
}

fn indent(text: &str, pad: &str) -> String {
    text.lines().map(|line| format!("{pad}{line}\n")).collect()
}

/// Read-only handle on a DRM device node. Nothing here sets properties or commits.
struct ReportDevice(OwnedFd);

impl AsFd for ReportDevice {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl drm::Device for ReportDevice {}
impl ControlDevice for ReportDevice {}

type PropList = Vec<(property::Info, property::RawValue)>;

/// Every property of `handle` with its current raw value.
fn props_of<H: ResourceHandle>(dev: &ReportDevice, handle: H) -> io::Result<PropList> {
    let set = dev.get_properties(handle)?;
    let (ids, vals) = set.as_props_and_values();
    let mut out = Vec::with_capacity(ids.len());
    for (&id, &val) in ids.iter().zip(vals.iter()) {
        out.push((dev.get_property(id)?, val));
    }
    Ok(out)
}

fn prop_by_name<'a>(
    props: &'a PropList,
    name: &str,
) -> Option<&'a (property::Info, property::RawValue)> {
    props
        .iter()
        .find(|(info, _)| info.name().to_bytes() == name.as_bytes())
}

/// Name of the enum entry that `raw` selects, if it is one.
fn enum_name(info: &property::Info, raw: property::RawValue) -> Option<String> {
    match info.value_type().convert_value(raw) {
        property::Value::Enum(Some(entry)) => Some(entry.name().to_string_lossy().into_owned()),
        _ => None,
    }
}

/// Names of all entries of an enum property.
fn enum_entries(info: &property::Info) -> Vec<String> {
    match info.value_type() {
        property::ValueType::Enum(values) => values
            .values()
            .1
            .iter()
            .map(|entry| entry.name().to_string_lossy().into_owned())
            .collect(),
        _ => Vec::new(),
    }
}

fn kernel_release() -> String {
    match fs::read_to_string("/proc/sys/kernel/osrelease") {
        Ok(text) => text.trim().to_string(),
        Err(err) => format!("(error: {err})"),
    }
}

/// `/dev/dri/card*` nodes, sorted by name.
fn card_nodes() -> io::Result<Vec<PathBuf>> {
    let mut cards: Vec<PathBuf> = fs::read_dir("/dev/dri")?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("card"))
        })
        .collect();
    cards.sort();
    Ok(cards)
}

fn build_report() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "cosmic-comp HDR report (redacted v2)");
    let _ = writeln!(
        out,
        "cosmic-comp version: {} (git commit: {})",
        env!("CARGO_PKG_VERSION"),
        option_env!("GIT_HASH").unwrap_or("unknown")
    );
    let _ = writeln!(out, "kernel: {}", kernel_release());
    out.push('\n');

    match card_nodes() {
        Ok(cards) if cards.is_empty() => out.push_str("no /dev/dri/card* nodes found\n"),
        Ok(cards) => {
            for card in &cards {
                card_section(&mut out, card);
                out.push('\n');
            }
        }
        Err(err) => {
            let _ = writeln!(out, "(error: cannot list /dev/dri: {err})");
        }
    }

    hdr_state_section(&mut out);
    out
}

fn card_section(out: &mut String, path: &Path) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();

    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(err) => {
            let _ = writeln!(out, "{name}: (error: cannot open: {err})");
            return;
        }
    };
    let dev = ReportDevice(OwnedFd::from(file));
    // Whoever opens a card that nobody drives (on a text console, with no
    // compositor on this seat) is made its DRM master by the kernel. Give
    // that back at once, so that a login screen starting meanwhile gets it.
    // The error in the usual case, where somebody else is master, means
    // nothing.
    let _ = dev.release_master_lock();

    let _ = writeln!(out, "{name}");
    // These only change what this fd is able to list.
    let _ = dev.set_client_capability(ClientCapability::UniversalPlanes, true);
    let _ = dev.set_client_capability(ClientCapability::Atomic, true);

    match dev.get_driver() {
        Ok(driver) => {
            let (major, minor, patch) = driver.version;
            let _ = writeln!(
                out,
                "  driver: {} version {major}.{minor}.{patch} ({})",
                driver.name().to_string_lossy(),
                driver.description().to_string_lossy()
            );
        }
        Err(err) => {
            let _ = writeln!(out, "  driver: (error: {err})");
        }
    }

    match dev.resource_handles() {
        Ok(resources) => {
            for &conn in resources.connectors() {
                connector_section(out, &dev, conn);
            }
            planes_section(out, &dev);
            crtc_section(out, &dev, resources.crtcs());
        }
        Err(err) => {
            let _ = writeln!(out, "  resources: (error: {err})");
            planes_section(out, &dev);
        }
    }
}

fn connector_section(out: &mut String, dev: &ReportDevice, conn: connector::Handle) {
    let name = match drm_helpers::interface_name(dev, conn) {
        Ok(name) => name,
        Err(err) => format!("(unnamed, error: {err})"),
    };
    let info = match dev.get_connector(conn, false) {
        Ok(info) => info,
        Err(err) => {
            let _ = writeln!(out, "  connector {name}: (error: {err})");
            return;
        }
    };
    let state = match info.state() {
        connector::State::Connected => "connected",
        connector::State::Disconnected => "disconnected",
        connector::State::Unknown => "unknown",
    };
    let _ = writeln!(out, "  connector {name}: {state}");
    if !matches!(info.state(), connector::State::Connected) {
        return;
    }

    let _ = writeln!(out, "    mode: {}", current_mode(dev, &info));

    let props = props_of(dev, conn).map_err(|err| err.to_string());

    let colorspace = match &props {
        Ok(props) => match prop_by_name(props, "Colorspace") {
            Some((info, raw)) => {
                let current = enum_name(info, *raw).unwrap_or_else(|| "unknown value".into());
                let entries = enum_entries(info);
                let entries = if entries.is_empty() {
                    "none".to_string()
                } else {
                    entries.join(", ")
                };
                format!("current {current}; entries {entries}")
            }
            None => "absent".to_string(),
        },
        Err(err) => format!("(error: {err})"),
    };
    let _ = writeln!(out, "    Colorspace: {colorspace}");

    let metadata = match &props {
        Ok(props) => match prop_by_name(props, "HDR_OUTPUT_METADATA") {
            Some((_, 0)) => "present (current blob id is 0)".to_string(),
            Some(_) => "present (current blob id is not 0)".to_string(),
            None => "absent".to_string(),
        },
        Err(err) => format!("(error: {err})"),
    };
    let _ = writeln!(out, "    HDR_OUTPUT_METADATA: {metadata}");

    let bpc = match drm_helpers::get_max_bpc(dev, conn) {
        Ok(Some((value, range))) => {
            format!("max bpc: {value} (range {} to {})", range.start, range.end)
        }
        Ok(None) => "max bpc: absent".to_string(),
        Err(err) => format!("max bpc: (error: {err})"),
    };
    let _ = writeln!(out, "    {bpc}");

    let capable = drm_helpers::connector_supports_hdr(dev, conn);
    let _ = writeln!(out, "    HDR-capable connector: {}", yes_no(capable));

    match drm_helpers::edid_blob(dev, conn) {
        Ok(blob) => {
            out.push_str("    EDID:\n");
            out.push_str(&indent(&edid_section(&blob), "      "));
        }
        Err(_) => out.push_str("    EDID: none\n"),
    }
}

/// The mode the connector is driven with right now, e.g. `3840x2160@119.88`.
fn current_mode(dev: &ReportDevice, info: &connector::Info) -> String {
    let mode = info
        .current_encoder()
        .and_then(|encoder| dev.get_encoder(encoder).ok())
        .and_then(|encoder| encoder.crtc())
        .and_then(|crtc| dev.get_crtc(crtc).ok())
        .and_then(|crtc| crtc.mode());
    match mode {
        Some(mode) => {
            let (width, height) = mode.size();
            format!(
                "{width}x{height}@{:.2}",
                f64::from(drm_helpers::calculate_refresh_rate(mode)) / 1000.0
            )
        }
        None => "not driven".to_string(),
    }
}

fn planes_section(out: &mut String, dev: &ReportDevice) {
    out.push_str("  planes:\n");
    let handles = match dev.plane_handles() {
        Ok(handles) => handles,
        Err(err) => {
            let _ = writeln!(out, "  (error: {err})");
            return;
        }
    };
    let mut summaries = Vec::new();
    for handle in handles {
        let id = u32::from(handle);
        match plane_summary(dev, handle) {
            Ok(summary) => summaries.push((id, summary)),
            Err(err) => {
                let _ = writeln!(out, "  plane {id}: (error: {err})");
            }
        }
    }
    out.push_str(&describe_planes(summaries));
}

fn plane_summary(dev: &ReportDevice, handle: plane::Handle) -> io::Result<PlaneSummary> {
    let info = dev.get_plane(handle)?;
    let props = props_of(dev, handle)?;
    let kind = prop_by_name(&props, "type")
        .and_then(|(info, raw)| enum_name(info, *raw))
        .unwrap_or_else(|| "unknown".to_string());
    let present = PLANE_PROPS
        .iter()
        .copied()
        .filter(|name| prop_by_name(&props, name).is_some())
        .collect();
    Ok(PlaneSummary {
        kind,
        formats: info.formats().to_vec(),
        props: present,
    })
}

fn crtc_section(out: &mut String, dev: &ReportDevice, crtcs: &[crtc::Handle]) {
    out.push_str("  crtcs:\n");
    let mut items = Vec::new();
    for &handle in crtcs {
        let id = u32::from(handle);
        match props_of(dev, handle) {
            Ok(props) => {
                let present = CRTC_PROPS
                    .iter()
                    .copied()
                    .filter(|name| prop_by_name(&props, name).is_some())
                    .collect();
                items.push((id, present));
            }
            Err(err) => {
                let _ = writeln!(out, "  crtc {id}: (error: {err})");
            }
        }
    }
    out.push_str(&describe_crtcs(items));
}

/// The debug representation includes user-supplied profile paths, descriptions,
/// error details and persistent display IDs. Report only fixed diagnostic fields.
fn describe_state(out: &mut String, state: &HdrState, ports: &[String]) {
    let mut outputs: Vec<_> = state.outputs.iter().collect();
    outputs.sort_by_key(|(name, _)| *name);
    for (name, output) in outputs {
        let name = ports
            .iter()
            .map(|port| cosmic_comp_config::connector_name(port, ports))
            .find(|port| *port == name)
            .unwrap_or("unknown connector");
        let profile = match &output.icc {
            None => "none",
            Some(icc) if icc.error.is_some() => "error",
            Some(icc) if icc.active => "active",
            Some(_) => "inactive",
        };
        let _ = writeln!(
            out,
            "  {name}: capable={} active={} unavailable={:?} EDID peak={:?} peak={} HLG={} max bpc={:?} ICC={profile}",
            output.capable,
            output.active,
            output.unavailable,
            output.edid_peak_nits,
            output.peak_nits,
            output.hlg,
            output.max_bpc
        );
    }
    let _ = writeln!(out, "live: {}", yes_no(state.is_live()));
}

fn hdr_state_section(out: &mut String) {
    out.push_str("hdr_state:\n");
    let state = cosmic_config::Config::new_state("com.system76.CosmicComp", 1)
        .and_then(|config| ConfigGet::get::<HdrState>(&config, HDR_STATE_KEY));
    match state {
        Ok(state) => describe_state(
            out,
            &state,
            &cosmic_comp_config::drm_connectors().unwrap_or_default(),
        ),
        Err(_) => out.push_str("none reported\n"),
    }
}

/// Entry point for `cosmic-comp --hdr-report`. Prints the report and exits 0.
pub fn main() -> ! {
    let report = build_report();
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(report.as_bytes());
    let _ = stdout.flush();
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_comp_color::edid::parse;

    const TV: &[u8] = include_bytes!("../cosmic-comp-color/tests/data/tv-oled-pq.edid");
    const ULTRAWIDE: &[u8] = include_bytes!("../cosmic-comp-color/tests/data/ultrawide-sdr.edid");

    #[test]
    fn hex_lines_wraps_at_32_bytes() {
        let bytes: Vec<u8> = (0..70u8).collect();
        let text = hex_lines(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), 64);
        assert_eq!(lines[1].len(), 64);
        assert_eq!(lines[2].len(), 12);
        assert!(text.starts_with("000102"));
    }

    #[test]
    fn hex_lines_empty_input_is_empty() {
        assert_eq!(hex_lines(&[]), "");
    }

    #[test]
    fn fourcc_prints_printable_codes() {
        assert_eq!(fourcc(0x3432_5258), "XR24");
        assert_eq!(fourcc(0x4834_4241), "AB4H");
    }

    #[test]
    fn fourcc_replaces_non_printable_bytes() {
        assert_eq!(fourcc(0x0032_5258), "XR2?");
        assert_eq!(fourcc(0x2020_3843), "C8");
    }

    #[test]
    fn describe_edid_tv_fixture() {
        let text = describe_edid(parse(TV).as_ref());
        assert!(text.contains("GSM"), "{text}");
        assert!(text.contains("PQ yes"), "{text}");
        assert!(text.contains("HLG yes"), "{text}");
        assert!(text.contains("BT2020_RGB yes"), "{text}");
        assert!(text.contains("not given"), "{text}");
    }

    #[test]
    fn describe_edid_ultrawide_fixture_is_not_pq() {
        let text = describe_edid(parse(ULTRAWIDE).as_ref());
        assert!(text.contains("PQ no"), "{text}");
    }

    #[test]
    fn describe_edid_unparsed() {
        let text = describe_edid(None);
        assert!(text.contains("not understood"), "{text}");
    }

    fn repair_test_checksum(block: &mut [u8]) {
        block[127] = block[..127].iter().copied().fold(0u8, u8::wrapping_sub);
    }

    #[test]
    fn edid_section_never_contains_original_serial_bytes() {
        let mut edid = TV.to_vec();
        edid[12..16].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        repair_test_checksum(&mut edid[..128]);
        let section = edid_section(&edid);
        assert!(section.contains("serial number removed"), "{section}");
        assert!(!section.contains("deadbeef"), "{section}");
    }

    #[test]
    fn edid_section_omits_unparseable_bytes() {
        let mut data = TV.to_vec();
        assert!(edid_section(&data[..64]).contains("omitted"));
        assert!(edid_section(&data[..128]).contains("omitted"));
        assert!(edid_section(&data[..255]).contains("omitted"));
        data[128] ^= 1;
        assert!(edid_section(&data).contains("omitted"));
        data[128] ^= 1;
        data[0] = 0xff;
        repair_test_checksum(&mut data[..128]);
        assert!(edid_section(&data).contains("omitted"));
    }

    #[test]
    fn state_report_omits_profile_text_and_display_identifiers() {
        use cosmic_comp_config::{HdrOutputState, IccOutputState};
        let mut state = HdrState::default();
        state.outputs.insert(
            "DP-1".to_owned(),
            HdrOutputState {
                id: Some("SECRET ID".into()),
                icc: Some(IccOutputState {
                    path: "/profiles/SECRET.icc".into(),
                    description: Some("SECRET description".into()),
                    error: Some("SECRET error".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        state
            .outputs
            .insert("SECRET".into(), HdrOutputState::default());
        let mut report = String::new();
        describe_state(&mut report, &state, &["card0-DP-1".to_owned()]);
        assert!(
            report.contains("DP-1") && report.contains("ICC=error"),
            "{report}"
        );
        assert!(!report.contains("SECRET"), "{report}");
    }

    #[test]
    fn extension_block_serial_text_is_not_printed() {
        let mut edid = TV.to_vec();
        assert_eq!(edid[128], 0x02, "fixture block 1 should be CTA");
        // Detailed descriptors of block 1 start at byte 4; put a serial text
        // descriptor (tag 0xFF) in the first slot.
        edid[130] = 4;
        let slot = 128 + 4;
        edid[slot..slot + 3].fill(0);
        edid[slot + 3] = 0xff;
        edid[slot + 4] = 0;
        edid[slot + 5..slot + 18].copy_from_slice(b"SN4711SECRET\n");
        repair_test_checksum(&mut edid[128..]);
        let section = edid_section(&edid);
        assert!(section.contains("serial number removed"), "{section}");
        let secret = hex_lines(b"SECRET");
        assert!(!section.contains(secret.trim()), "{section}");
    }

    #[test]
    fn identical_planes_are_listed_once() {
        let plane = PlaneSummary {
            kind: "Primary".into(),
            formats: vec![0x3432_5258],
            props: vec!["IN_FORMATS"],
        };
        let text = describe_planes(vec![(31, plane.clone()), (32, plane)]);
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("31, 32"), "{text}");
        assert!(text.contains("XR24"), "{text}");
    }

    #[test]
    fn identical_crtcs_are_listed_once() {
        let text = describe_crtcs(vec![(52, vec!["CTM"]), (53, vec!["CTM"]), (54, vec![])]);
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains("52, 53"), "{text}");
    }
}
