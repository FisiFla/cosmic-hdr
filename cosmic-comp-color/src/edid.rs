//! What a display's EDID says about colour and HDR.
//!
//! Parses the base block (identity, chromaticities) and CTA-861 extension
//! blocks (colorimetry and HDR static metadata). Input is untrusted: nothing
//! here panics, whatever the bytes.

use crate::primaries::Chromaticities;

const BLOCK: usize = 128;
const EDID_HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
const CTA_TAG: u8 = 0x02;
const DESCRIPTOR_OFFSETS: [usize; 4] = [54, 72, 90, 108];
const TAG_PRODUCT_NAME: u8 = 0xFC;
const TAG_SERIAL_STRING: u8 = 0xFF;
const TAG_TEXT: u8 = 0xFE;
const DATA_BLOCK_VENDOR: u8 = 3;
const DATA_BLOCK_EXTENDED: u8 = 7;
const EXT_TAG_VENDOR_VIDEO: u8 = 0x01;
const EXT_TAG_VENDOR_AUDIO: u8 = 0x11;
/// Vendor-specific data blocks that are kept in a redacted EDID, by their
/// OUI as it stands there (lowest byte first): HDMI, HDMI Forum, Dolby,
/// HDR10+ and AMD (FreeSync). Their layouts are known and hold nothing about
/// one unit. Others can: Microsoft's has a container id that is unique per
/// device.
const KNOWN_OUIS: [[u8; 3]; 5] = [
    [0x03, 0x0C, 0x00],
    [0xD8, 0x5D, 0xC4],
    [0x46, 0xD0, 0x00],
    [0x8B, 0x84, 0x90],
    [0x1A, 0x00, 0x00],
];
const EXT_TAG_COLORIMETRY: u8 = 0x05;
const EXT_TAG_HDR_STATIC_METADATA: u8 = 0x06;

/// Who made the display, from the base block.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EdidIdentity {
    /// Three-letter PNP id, e.g. "GSM".
    pub manufacturer: String,
    pub product: u16,
    /// 32-bit serial number field (0 = not given).
    pub serial: u32,
    /// Display product name descriptor (tag 0xFC), trimmed.
    pub name: Option<String>,
}

impl EdidIdentity {
    /// Id of the display this identity belongs to, used as the `hdr_outputs`
    /// key: `"<manufacturer> <name>"`, with `" <token>"` appended when the
    /// serial number is given and `salt` is not empty. The name is the
    /// product name, or the product code as four hex digits when there is
    /// none. The token is the low 32 bits of FNV-1a 64 over `salt` followed
    /// by the serial's four little-endian bytes, as eight hex digits, so that
    /// the id never shows the serial number. Characters outside
    /// `[A-Za-z0-9._-]` in the manufacturer and name become `_`.
    pub fn config_key(&self, salt: &[u8]) -> String {
        let name = match &self.name {
            Some(name) => name.clone(),
            None => format!("{:04x}", self.product),
        };
        let mut key = format!("{} {}", sanitize(&self.manufacturer), sanitize(&name));
        if self.serial != 0 && self.serial != 0x0101_0101 && !salt.is_empty() {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for &b in salt.iter().chain(self.serial.to_le_bytes().iter()) {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            key.push_str(&format!(" {:08x}", hash as u32));
        }
        key
    }
}

/// Replaces every character outside `[A-Za-z0-9._-]` with `_`.
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// What the EDID says about colour and HDR.
#[derive(Debug, Clone, PartialEq)]
pub struct EdidHdr {
    pub identity: EdidIdentity,
    /// Chromaticities from the base block; None when all coordinates are zero.
    pub primaries: Option<Chromaticities>,
    /// CTA-861 HDR static metadata block lists SMPTE ST 2084.
    pub pq: bool,
    /// ... lists Hybrid Log-Gamma.
    pub hlg: bool,
    /// Desired content max luminance in cd/m², when given (code value != 0).
    pub max_luminance: Option<f32>,
    /// Desired content max frame-average luminance in cd/m², when given.
    pub max_frame_avg_luminance: Option<f32>,
    /// Desired content min luminance in cd/m², when given (needs max_luminance).
    pub min_luminance: Option<f32>,
    /// Colorimetry data block lists BT2020RGB.
    pub bt2020_rgb: bool,
}

/// None when `edid` is shorter than 128 bytes or lacks the EDID header
/// (00 FF FF FF FF FF FF 00). Never panics, whatever the input.
pub fn parse(edid: &[u8]) -> Option<EdidHdr> {
    if edid.len() < BLOCK || edid[..8] != EDID_HEADER {
        return None;
    }
    let base = &edid[..BLOCK];
    let mut hdr = EdidHdr {
        identity: identity(base),
        primaries: primaries(base),
        pq: false,
        hlg: false,
        max_luminance: None,
        max_frame_avg_luminance: None,
        min_luminance: None,
        bt2020_rgb: false,
    };

    // Every further block the slice holds, not the count in byte 126: with an
    // HF-EEODB that byte says 1 while the display has more.
    for block in edid[BLOCK..].chunks_exact(BLOCK) {
        // Only CTA-861 revision 3 and later carry the data blocks read here.
        if block[0] == CTA_TAG && block[1] >= 3 {
            cta_data_blocks(block, &mut hdr);
        }
    }
    Some(hdr)
}

/// Copy of `edid` with what identifies one unit removed, so it can be put in
/// a bug report or kept as a test fixture:
/// - bytes 12..16 (the serial number) zeroed;
/// - the text of every serial-number descriptor (tag 0xFF) and of every
///   free-text descriptor (tag 0xFE, which a maker may fill with anything)
///   replaced by "0\n" padded with spaces to 13 bytes, in block 0 and among
///   the detailed descriptors of CTA extension blocks (displays do put a
///   serial number there);
/// - in CTA extension blocks, what follows the OUI in a vendor-specific data
///   block of a vendor not in [`KNOWN_OUIS`] zeroed, as is whatever of the
///   data block area cannot be walked;
/// - extension blocks of any other kind zeroed apart from their tag (a
///   DisplayID block has a serial number of its own, and nothing here reads
///   those blocks), as is a trailing partial block;
/// - every block's checksum fixed.
///
/// Without a complete EDID base block there is no safe payload to print.
pub fn redact_serial(edid: &[u8]) -> Vec<u8> {
    if edid.len() < BLOCK || edid[..8] != EDID_HEADER {
        return Vec::new();
    }
    let mut out = edid.to_vec();
    let whole = out.len() / BLOCK * BLOCK;
    out[whole..].fill(0);
    out[12..16].fill(0);
    for off in DESCRIPTOR_OFFSETS {
        blank_serial_text(&mut out[off..off + 18]);
    }
    fix_checksum(&mut out[..BLOCK]);
    for block in out[BLOCK..whole].chunks_exact_mut(BLOCK) {
        if block[0] == CTA_TAG {
            blank_vendor_blocks(block);
            // Byte 2 is where the detailed descriptors start (below 4: there
            // are none); they run in 18-byte slots up to the checksum.
            let mut off = usize::from(block[2]);
            while off >= 4 && off + 18 < BLOCK {
                blank_serial_text(&mut block[off..off + 18]);
                off += 18;
            }
        } else {
            block[1..].fill(0);
        }
        fix_checksum(block);
    }
    out
}

/// Blanks the text of an 18-byte descriptor if it is a serial-number or a
/// free-text one.
fn blank_serial_text(desc: &mut [u8]) {
    if desc[..3] == [0, 0, 0] && matches!(desc[3], TAG_SERIAL_STRING | TAG_TEXT) && desc[4] == 0 {
        desc[5..18].copy_from_slice(b"0\n           ");
    }
}

/// In the data blocks of one CTA extension (bytes 4..d, as
/// [`cta_data_blocks`] walks them): zeroes what follows the OUI of every
/// vendor-specific block whose vendor is not in [`KNOWN_OUIS`], and all of
/// the area from where it stops making sense. Before revision 3 the area has
/// no data blocks and is zeroed as a whole.
fn blank_vendor_blocks(block: &mut [u8]) {
    let end = usize::from(block[2]).min(BLOCK - 1);
    let mut pos = 4;
    if block[1] < 3 {
        block[pos.min(end)..end].fill(0);
        return;
    }
    while pos < end {
        let header = block[pos];
        let tag = header >> 5;
        let payload_end = pos + 1 + usize::from(header & 0x1f);
        if payload_end > end {
            block[pos..end].fill(0);
            return;
        }
        let payload = &mut block[pos + 1..payload_end];
        // Where the OUI starts: behind the extended tag, if there is one.
        let oui = match tag {
            DATA_BLOCK_VENDOR => Some(0),
            DATA_BLOCK_EXTENDED
                if matches!(
                    payload.first(),
                    Some(&(EXT_TAG_VENDOR_VIDEO | EXT_TAG_VENDOR_AUDIO))
                ) =>
            {
                Some(1)
            }
            _ => None,
        };
        if let Some(oui) = oui {
            let known = payload
                .get(oui..oui + 3)
                .is_some_and(|oui| KNOWN_OUIS.iter().any(|known| known == oui));
            if !known {
                let from = (oui + 3).min(payload.len());
                payload[from..].fill(0);
            }
        }
        pos = payload_end;
    }
}

fn fix_checksum(block: &mut [u8]) {
    block[BLOCK - 1] = 0;
    let sum = block.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    block[BLOCK - 1] = sum.wrapping_neg();
}

/// Three 5-bit letters, big-endian, with 'A' = 1.
fn identity(base: &[u8]) -> EdidIdentity {
    let pnp = u16::from_be_bytes([base[8], base[9]]);
    let letter = |shift: u16| match (pnp >> shift) & 0x1f {
        n @ 1..=26 => char::from(b'A' + n as u8 - 1),
        _ => '?',
    };
    let manufacturer: String = [letter(10), letter(5), letter(0)].into_iter().collect();
    EdidIdentity {
        manufacturer,
        product: u16::from_le_bytes([base[10], base[11]]),
        serial: u32::from_le_bytes([base[12], base[13], base[14], base[15]]),
        name: descriptor_text(base, TAG_PRODUCT_NAME),
    }
}

/// Text of the first descriptor with `tag`, cut at 0x0A and trimmed.
fn descriptor_text(base: &[u8], tag: u8) -> Option<String> {
    DESCRIPTOR_OFFSETS.iter().find_map(|&off| {
        let desc = &base[off..off + 18];
        if desc[..3] != [0, 0, 0] || desc[3] != tag || desc[4] != 0 {
            return None;
        }
        let text = &desc[5..18];
        let end = text.iter().position(|&b| b == 0x0A).unwrap_or(text.len());
        let s = String::from_utf8_lossy(&text[..end]).trim().to_string();
        (!s.is_empty()).then_some(s)
    })
}

/// Chromaticities from bytes 25..=34: two low bits packed in bytes 25 and 26,
/// high eight bits in bytes 27..=34. Each value is a 10-bit number over 1024.
fn primaries(base: &[u8]) -> Option<Chromaticities> {
    if base[25..35].iter().all(|&b| b == 0) {
        return None;
    }
    let lo = |byte: u8, shift: u8| ((byte >> shift) & 0x3) as u16;
    let coord = |hi: u8, low: u16| (((hi as u16) << 2) | low) as f64 / 1024.0;
    let (b25, b26) = (base[25], base[26]);
    let xy = |hi_x: usize, hi_y: usize, low_x: u16, low_y: u16| {
        [coord(base[hi_x], low_x), coord(base[hi_y], low_y)]
    };
    Some(Chromaticities {
        r: xy(27, 28, lo(b25, 6), lo(b25, 4)),
        g: xy(29, 30, lo(b25, 2), lo(b25, 0)),
        b: xy(31, 32, lo(b26, 6), lo(b26, 4)),
        w: xy(33, 34, lo(b26, 2), lo(b26, 0)),
    })
}

/// Walks the data blocks of one CTA extension, folding them into `hdr`.
fn cta_data_blocks(block: &[u8], hdr: &mut EdidHdr) {
    // Data blocks occupy bytes 4..d; d is where detailed timings begin.
    let end = (block[2] as usize).min(BLOCK);
    let mut pos = 4;
    while pos < end {
        let header = block[pos];
        let tag = header >> 5;
        let len = (header & 0x1f) as usize;
        let payload_end = pos + 1 + len;
        if payload_end > end {
            break;
        }
        let payload = &block[pos + 1..payload_end];
        if tag == DATA_BLOCK_EXTENDED && !payload.is_empty() {
            match payload[0] {
                EXT_TAG_COLORIMETRY if payload.len() >= 2 => {
                    hdr.bt2020_rgb |= payload[1] & 0x80 != 0;
                }
                EXT_TAG_HDR_STATIC_METADATA if payload.len() >= 2 => {
                    hdr_static_metadata(payload, hdr);
                }
                _ => {}
            }
        }
        pos = payload_end;
    }
}

/// HDR static metadata payload: `[ext tag, EOTF, descriptor type, max, frame
/// average, min]`, luminance bytes present only when the length says so.
fn hdr_static_metadata(payload: &[u8], hdr: &mut EdidHdr) {
    let eotf = payload[1];
    hdr.pq |= eotf & 0x04 != 0;
    hdr.hlg |= eotf & 0x08 != 0;

    let max = payload
        .get(3)
        .copied()
        .filter(|&cv| cv != 0)
        .map(max_luminance);
    let frame_avg = payload
        .get(4)
        .copied()
        .filter(|&cv| cv != 0)
        .map(max_luminance);
    // Min luminance is relative to max, so it needs max from the same block.
    let min = match (max, payload.get(5).copied()) {
        (Some(max), Some(cv)) if cv != 0 => Some(max * (cv as f32 / 255.0).powi(2) / 100.0),
        _ => None,
    };

    hdr.max_luminance = hdr.max_luminance.or(max);
    hdr.max_frame_avg_luminance = hdr.max_frame_avg_luminance.or(frame_avg);
    hdr.min_luminance = hdr.min_luminance.or(min);
}

/// Code value for max or frame-average luminance: `50 * 2^(cv / 32)` cd/m².
fn max_luminance(cv: u8) -> f32 {
    (50.0 * 2f64.powf(cv as f64 / 32.0)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const TV: &[u8] = include_bytes!("../tests/data/tv-oled-pq.edid");
    const ULTRAWIDE: &[u8] = include_bytes!("../tests/data/ultrawide-sdr.edid");

    /// Sets byte 127 so that the 128-byte block sums to 0 mod 256.
    fn checksum_fix(block: &mut [u8]) {
        block[127] = 0;
        let sum = block.iter().fold(0u8, |a, b| a.wrapping_add(*b));
        block[127] = sum.wrapping_neg();
    }

    /// A CTA extension with revision `rev`, detailed timings at offset `d`,
    /// and `data` starting at offset 4.
    fn cta(rev: u8, d: u8, data: &[u8]) -> [u8; BLOCK] {
        let mut b = [0u8; BLOCK];
        b[0] = 0x02;
        b[1] = rev;
        b[2] = d;
        b[4..4 + data.len()].copy_from_slice(data);
        checksum_fix(&mut b);
        b
    }

    /// A revision-3 CTA extension whose `d` points just past `data`.
    fn cta_auto(data: &[u8]) -> [u8; BLOCK] {
        cta(3, (4 + data.len()) as u8, data)
    }

    /// Valid base block (header, PNP id "GSM", checksum) followed by `exts`.
    fn edid_with(exts: &[[u8; BLOCK]]) -> Vec<u8> {
        let mut base = [0u8; BLOCK];
        base[..8].copy_from_slice(&EDID_HEADER);
        base[8] = 0x1e;
        base[9] = 0x6d;
        base[10] = 0x01;
        base[126] = exts.len() as u8;
        checksum_fix(&mut base);
        let mut out = base.to_vec();
        for e in exts {
            out.extend_from_slice(e);
        }
        out
    }

    /// HDR static metadata data block: header, ext tag 0x06, EOTF byte, a
    /// descriptor-type byte of 0, then the luminance code values in `lum`.
    fn hdr_block(eotf: u8, lum: &[u8]) -> Vec<u8> {
        let len = 3 + lum.len();
        let mut v = vec![0xE0 | len as u8, 0x06, eotf, 0x00];
        v.extend_from_slice(lum);
        v
    }

    /// Parses a single revision-3 CTA extension holding `data`.
    fn parse_cta(data: &[u8]) -> EdidHdr {
        parse(&edid_with(&[cta_auto(data)])).expect("valid EDID")
    }

    fn assert_xy(actual: [f64; 2], x: f64, y: f64) {
        assert!(
            (actual[0] - x).abs() <= 0.0006 && (actual[1] - y).abs() <= 0.0006,
            "chromaticity {actual:?} not within 0.0006 of ({x}, {y})"
        );
    }

    #[test]
    fn tv_fixture_parses() {
        let h = parse(TV).expect("TV fixture parses");
        assert_eq!(h.identity.manufacturer, "GSM");
        assert_eq!(h.identity.product, 49352);
        assert_eq!(h.identity.serial, 0);
        assert_eq!(h.identity.name.as_deref(), Some("LG TV SSCR2"));
        assert!(h.pq);
        assert!(h.hlg);
        assert!(h.bt2020_rgb);
        assert_eq!(h.max_luminance, None);
        assert_eq!(h.max_frame_avg_luminance, None);
        assert_eq!(h.min_luminance, None);
        let p = h.primaries.expect("TV has primaries");
        assert_xy(p.r, 0.6396, 0.3300);
        assert_xy(p.g, 0.2998, 0.5996);
        assert_xy(p.b, 0.1503, 0.0595);
        assert_xy(p.w, 0.3125, 0.3291);
    }

    #[test]
    fn ultrawide_fixture_parses() {
        let h = parse(ULTRAWIDE).expect("ultrawide fixture parses");
        assert_eq!(h.identity.manufacturer, "GSM");
        assert_eq!(h.identity.product, 30461);
        assert_eq!(h.identity.name.as_deref(), Some("LG ULTRAWIDE"));
        assert!(!h.pq);
        assert!(!h.hlg);
        assert!(!h.bt2020_rgb);
        assert_eq!(h.max_luminance, None);
        assert_eq!(h.max_frame_avg_luminance, None);
        assert_eq!(h.min_luminance, None);
        let p = h.primaries.expect("ultrawide has primaries");
        assert_xy(p.r, 0.6513, 0.3320);
        assert_xy(p.g, 0.3066, 0.6308);
        assert_xy(p.b, 0.1503, 0.0595);
        assert_xy(p.w, 0.3134, 0.3291);
    }

    #[test]
    fn hdr_luminance_code_values_96_64_255() {
        let h = parse_cta(&hdr_block(0x05, &[96, 64, 255]));
        assert!(h.pq);
        assert!(!h.hlg);
        assert!((h.max_luminance.unwrap() - 400.0).abs() < 0.01);
        assert!((h.max_frame_avg_luminance.unwrap() - 200.0).abs() < 0.01);
        assert!((h.min_luminance.unwrap() - 4.0).abs() < 0.01);
    }

    #[test]
    fn hdr_luminance_code_values_128_0_13() {
        let h = parse_cta(&hdr_block(0x05, &[128, 0, 13]));
        assert!((h.max_luminance.unwrap() - 800.0).abs() < 0.01);
        assert_eq!(h.max_frame_avg_luminance, None);
        assert!((h.min_luminance.unwrap() - 0.02079).abs() < 0.0005);
    }

    #[test]
    fn hdr_block_without_luminance_bytes() {
        let h = parse_cta(&hdr_block(0x05, &[]));
        assert!(h.pq);
        assert_eq!(h.max_luminance, None);
        assert_eq!(h.max_frame_avg_luminance, None);
        assert_eq!(h.min_luminance, None);
    }

    #[test]
    fn eotf_0x09_is_hlg_not_pq() {
        let h = parse_cta(&hdr_block(0x09, &[]));
        assert!(!h.pq);
        assert!(h.hlg);
    }

    #[test]
    fn cta_revision_2_is_ignored() {
        let e = edid_with(&[cta(2, 4 + 6, &hdr_block(0x05, &[96, 64, 255]))]);
        let h = parse(&e).expect("valid EDID");
        assert!(!h.pq);
        assert_eq!(h.max_luminance, None);
    }

    #[test]
    fn d_zero_means_no_data_blocks() {
        let e = edid_with(&[cta(3, 0, &hdr_block(0x05, &[96, 64, 255]))]);
        let h = parse(&e).expect("valid EDID");
        assert!(!h.pq);
        assert_eq!(h.max_luminance, None);
    }

    #[test]
    fn data_block_past_d_or_slice_end_is_ignored() {
        // HDR block is 7 bytes (4..11); d = 6 cuts it short.
        let data = hdr_block(0x05, &[96, 64, 255]);
        let h = parse(&edid_with(&[cta(3, 6, &data)])).expect("valid EDID");
        assert!(!h.pq);

        // Same block with d covering it: recognised, proving the test above
        // is about the bound and not about the block being malformed.
        let h = parse(&edid_with(&[cta(3, 11, &data)])).expect("valid EDID");
        assert!(h.pq);

        // Extension cut off by the end of the slice.
        let mut e = edid_with(&[cta_auto(&hdr_block(0x05, &[96, 64, 255]))]);
        e.truncate(BLOCK + 10);
        let h = parse(&e).expect("base block still valid");
        assert!(!h.pq);
        assert_eq!(h.max_luminance, None);
    }

    #[test]
    fn several_cta_blocks_combine() {
        let exts = [
            cta_auto(&hdr_block(0x05, &[96, 64, 255])),
            cta_auto(&[0xE2, 0x05, 0x80]), // colorimetry, BT2020RGB
            cta_auto(&hdr_block(0x09, &[128, 0, 13])),
        ];
        let h = parse(&edid_with(&exts)).expect("valid EDID");
        assert!(h.pq);
        assert!(h.hlg);
        assert!(h.bt2020_rgb);
        assert!(
            (h.max_luminance.unwrap() - 400.0).abs() < 0.01,
            "first luminance wins"
        );
        assert!(
            (h.min_luminance.unwrap() - 4.0).abs() < 0.01,
            "first luminance wins"
        );
    }

    #[test]
    fn colorimetry_bt2020_rgb_bit() {
        assert!(parse_cta(&[0xE2, 0x05, 0x80]).bt2020_rgb);
        assert!(!parse_cta(&[0xE2, 0x05, 0x00]).bt2020_rgb);
    }

    #[test]
    fn bad_header_or_short_input_is_none() {
        assert!(parse(&[]).is_none());
        assert!(parse(&TV[..127]).is_none());
        let mut e = TV.to_vec();
        e[0] = 0x01;
        assert!(parse(&e).is_none());
    }

    #[test]
    fn every_prefix_is_safe() {
        for n in 0..=TV.len() {
            let r = parse(&TV[..n]);
            if n < BLOCK {
                assert!(r.is_none(), "prefix {n} should be None");
            }
        }
    }

    #[test]
    fn every_byte_set_to_ff_or_00_is_safe() {
        for i in 0..TV.len() {
            for v in [0xFF, 0x00] {
                let mut e = TV.to_vec();
                e[i] = v;
                let _ = parse(&e);
            }
        }
    }

    /// Writes a serial-number descriptor (tag 0xFF) with `text` (13 bytes) at `off`.
    fn write_serial_descriptor(e: &mut [u8], off: usize, text: &str) {
        assert_eq!(text.len(), 13);
        e[off..off + 3].copy_from_slice(&[0, 0, 0]);
        e[off + 3] = TAG_SERIAL_STRING;
        e[off + 4] = 0;
        e[off + 5..off + 18].copy_from_slice(text.as_bytes());
    }

    #[test]
    fn redact_serial_removes_serial_and_keeps_rest() {
        let mut e = TV.to_vec();
        e[12..16].copy_from_slice(&[0x78, 0x56, 0x34, 0x12]);
        write_serial_descriptor(&mut e, 90, "ABC123\n      ");

        let out = redact_serial(&e);
        assert_eq!(out.len(), 256);
        assert_eq!(parse(&out).expect("valid").identity.serial, 0);
        assert_eq!(&out[95..108], b"0\n           ");
        let sum = out[..BLOCK].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        assert_eq!(sum, 0, "block 0 checksum");
        for i in 0..BLOCK {
            if (12..16).contains(&i) || (95..108).contains(&i) || i == 127 {
                continue;
            }
            assert_eq!(out[i], e[i], "block 0 byte {i} changed");
        }
        assert_eq!(&out[BLOCK..], &e[BLOCK..], "block 1 changed");
        assert_eq!(redact_serial(&out), out, "not idempotent");
    }

    #[test]
    fn redact_serial_reaches_extension_blocks() {
        // A CTA block whose detailed descriptors start at byte 4, the first
        // of them a serial-number text; then a DisplayID block.
        let mut e = TV.to_vec();
        e[BLOCK + 2] = 4;
        write_serial_descriptor(&mut e, BLOCK + 4, "SN4711SECRET\n");
        let mut display_id = [0x5a_u8; BLOCK];
        display_id[0] = 0x70;
        e.extend_from_slice(&display_id);
        e.extend_from_slice(&[0x5a; 40]);

        let out = redact_serial(&e);
        assert_eq!(out.len(), e.len());
        assert!(!out.windows(6).any(|w| w == b"SECRET"));
        assert_eq!(&out[BLOCK + 9..BLOCK + 22], b"0\n           ");
        assert_eq!(out[2 * BLOCK], 0x70, "tag of the other block kept");
        assert!(out[2 * BLOCK + 1..3 * BLOCK - 1].iter().all(|&b| b == 0));
        assert!(out[3 * BLOCK..].iter().all(|&b| b == 0), "partial block");
        for block in out[..3 * BLOCK].chunks_exact(BLOCK) {
            let sum = block.iter().fold(0u8, |a, b| a.wrapping_add(*b));
            assert_eq!(sum, 0, "checksum");
        }
        assert_eq!(redact_serial(&out), out, "not idempotent");
    }

    #[test]
    fn redact_serial_blanks_free_text_and_unknown_vendor_blocks() {
        // Vendor-specific blocks: HDMI (kept), Microsoft (payload zeroed),
        // a vendor-specific video block of Dolby (kept) and one of an
        // unknown vendor (zeroed); then a block that runs past the area.
        let data = [
            0x65, 0x03, 0x0C, 0x00, 0x10, 0x00, // HDMI
            0x66, 0xCA, 0x12, 0x5C, 0xAA, 0xBB, 0xCC, // Microsoft
            0xE5, 0x01, 0x46, 0xD0, 0x00, 0x77, // Dolby video
            0xE6, 0x01, 0x11, 0x22, 0x33, 0xDD, 0xEE, // unknown video
            0x7F, 0x99, 0x98, // claims 31 bytes, has two
        ];
        let mut e = edid_with(&[cta_auto(&data)]);
        e[72..75].copy_from_slice(&[0, 0, 0]);
        e[75] = TAG_TEXT;
        e[76] = 0;
        e[77..90].copy_from_slice(b"UNIT 0042\n   ");
        checksum_fix(&mut e[..BLOCK]);

        let out = redact_serial(&e);
        assert_eq!(&out[77..90], b"0\n           ");
        let got = &out[BLOCK + 4..BLOCK + 4 + data.len()];
        assert_eq!(&got[..6], &data[..6], "HDMI block changed");
        assert_eq!(&got[6..13], &[0x66, 0xCA, 0x12, 0x5C, 0, 0, 0]);
        assert_eq!(&got[13..19], &data[13..19], "Dolby block changed");
        assert_eq!(&got[19..26], &[0xE6, 0x01, 0x11, 0x22, 0x33, 0, 0]);
        assert_eq!(&got[26..], &[0, 0, 0], "the rest cannot be walked");
        for block in out.chunks_exact(BLOCK) {
            let sum = block.iter().fold(0u8, |a, b| a.wrapping_add(*b));
            assert_eq!(sum, 0, "checksum");
        }
        assert_eq!(redact_serial(&out), out, "not idempotent");

        // Before revision 3 there are no data blocks to keep.
        let old = redact_serial(&edid_with(&[cta(1, 8, &[0x11, 0x22, 0x33, 0x44])]));
        assert_eq!(&old[BLOCK + 4..BLOCK + 8], &[0, 0, 0, 0]);
        // Never panics, whatever byte 2 says.
        for d in 0..=255u8 {
            for rev in [1, 3] {
                let _ = redact_serial(&edid_with(&[cta(rev, d, &[0xFF; 123])]));
            }
        }
    }

    /// The fixtures are captures of real displays; this is what keeps a
    /// serial number from being committed with one.
    #[test]
    fn fixtures_hold_no_serial() {
        for fixture in [TV, ULTRAWIDE] {
            assert_eq!(redact_serial(fixture), fixture);
        }
    }

    #[test]
    fn redact_serial_omits_incomplete_and_unrecognized_base_blocks() {
        let mut edid = TV.to_vec();
        edid[12..16].copy_from_slice(b"UNIT");
        for len in 0..BLOCK {
            assert!(redact_serial(&edid[..len]).is_empty());
        }
        edid[0] = 0xff;
        assert!(redact_serial(&edid).is_empty());
    }

    fn identity(name: Option<&str>, product: u16, serial: u32) -> EdidIdentity {
        EdidIdentity {
            manufacturer: "GSM".to_string(),
            product,
            serial,
            name: name.map(str::to_string),
        }
    }

    #[test]
    fn config_key_with_name_and_token() {
        let id = identity(Some("LG TV SSCR2"), 49352, 0x1234_5678);
        // Spaces in the name become '_'; the token is FNV-1a over the salt
        // then the serial's little-endian bytes.
        assert_eq!(
            id.config_key(b"0123456789abcdef"),
            "GSM LG_TV_SSCR2 cad5f10d"
        );
    }

    #[test]
    fn config_key_fixed_vector() {
        // Fixed expected value: the format must never change silently.
        let id = identity(Some("LG TV SSCR2"), 49352, 0x1234_5678);
        assert_eq!(
            id.config_key(b"fedcba9876543210"),
            "GSM LG_TV_SSCR2 a08c27c9"
        );
    }

    #[test]
    fn config_key_name_absent_uses_product_code() {
        let id = identity(None, 0xc0de, 0);
        assert_eq!(id.config_key(b"salt"), "GSM c0de");
        assert_eq!(id.config_key(&[]), "GSM c0de");
    }

    #[test]
    fn config_key_serial_zero_or_01010101_has_no_token() {
        let salt = b"0123456789abcdef";
        assert_eq!(identity(Some("LG"), 1, 0).config_key(salt), "GSM LG");
        assert_eq!(
            identity(Some("LG"), 1, 0x0101_0101).config_key(salt),
            "GSM LG"
        );
    }

    #[test]
    fn config_key_empty_salt_has_no_token() {
        let id = identity(Some("LG"), 1, 0x1234_5678);
        assert_eq!(id.config_key(&[]), "GSM LG");
    }

    #[test]
    fn config_key_different_salt_different_token() {
        let id = identity(Some("LG"), 1, 0x1234_5678);
        let a = id.config_key(b"machine-a");
        let b = id.config_key(b"machine-b");
        assert_ne!(a, b);
        assert!(a.starts_with("GSM LG "));
        assert!(b.starts_with("GSM LG "));
    }

    #[test]
    fn config_key_sanitizes_odd_characters() {
        let id = EdidIdentity {
            manufacturer: "G(S)".to_string(),
            product: 1,
            serial: 0,
            name: Some("a\"b(c),d e".to_string()),
        };
        assert_eq!(id.config_key(&[]), "G_S_ a_b_c__d_e");
    }

    #[test]
    fn config_key_fixture_has_space_and_no_quotes_or_parens() {
        let h = parse(TV).expect("valid");
        let key = h.identity.config_key(b"salt");
        assert!(key.contains(' '));
        assert!(!key.contains(['"', '(', ')']));
        assert_eq!(key, "GSM LG_TV_SSCR2");
    }
}
