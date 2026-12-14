//! ICC display-profile parser for matrix/TRC RGB profiles.
//!
//! Only profiles that describe an RGB display with three colorant tags
//! (`rXYZ`, `gXYZ`, `bXYZ`) and three tone curves (`rTRC`, `gTRC`, `bTRC`) are
//! accepted. The optional `desc`, `wtpt`, `chad` and `vcgt` tags are read when
//! they are present and readable. The input is untrusted: every offset and
//! length is checked, and parsing never panics.

use crate::Rgb;
use crate::matrix::Mat3;
use crate::primaries::{Chromaticities, bradford};
use std::fmt;

/// Largest profile accepted, in bytes.
pub const MAX_PROFILE_SIZE: usize = 16 * 1024 * 1024;

/// Bytes before the tag table: the 128-byte header and the u32 tag count.
const TAG_TABLE_AT: usize = 132;
/// Bytes per tag table entry: signature, offset, size.
const TAG_ENTRY_LEN: usize = 12;
/// Most tags a profile may declare.
const MAX_TAGS: usize = 1024;
/// Most entries in a 'curv' table. A larger table is refused as `BadTag`,
/// which bounds the memory one tag can make the parser allocate.
const MAX_CURVE_ENTRIES: usize = 1 << 16;
/// Most records of an 'mluc' text that are looked at.
const MAX_MLUC_RECORDS: usize = 4096;
/// Longest description kept, in characters.
const MAX_DESCRIPTION_CHARS: usize = 128;

/// D50 white in XYZ, as used by the profile connection space.
const D50_XYZ: [f64; 3] = [0.9642, 1.0, 0.8249];
/// D65 white as xy, the fallback display white.
const D65_XY: [f64; 2] = [0.3127, 0.3290];
/// How far a 'wtpt' xy may be from D50 xy before it counts as a display white.
const D50_TOLERANCE: f64 = 0.001;

/// The required tags, in the order their absence is reported.
const REQUIRED_TAGS: [([u8; 4], &str); 6] = [
    (*b"rXYZ", "rXYZ"),
    (*b"gXYZ", "gXYZ"),
    (*b"bXYZ", "bXYZ"),
    (*b"rTRC", "rTRC"),
    (*b"gTRC", "gTRC"),
    (*b"bTRC", "bTRC"),
];

#[derive(Debug, Clone, PartialEq)]
pub enum IccError {
    /// Fewer bytes than a header and tag count, or more than MAX_PROFILE_SIZE.
    Size,
    /// No 'acsp' signature at offset 36.
    Signature,
    /// The header's size field is larger than the data, or smaller than 132.
    Truncated,
    /// Not an RGB display ('mntr') profile with an XYZ connection space.
    /// The three fields are the four-byte codes found, lossily as text.
    NotRgbDisplay {
        class: String,
        space: String,
        pcs: String,
    },
    /// A LUT profile: it has an 'A2B0' or 'B2A0' tag and not the three
    /// colorants and three curves of a matrix profile.
    LutOnly,
    /// A required tag is absent, and the profile is no LUT profile either.
    MissingTag(&'static str),
    /// A tag lies outside the file, has the wrong type or impossible contents.
    BadTag(&'static str),
    /// The colorant matrix cannot be inverted, or has non-finite values.
    Degenerate,
}

/// What is wrong, as the rest of a sentence that starts with "the file".
impl fmt::Display for IccError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IccError::Size => write!(f, "is too short or too long to be an ICC profile"),
            IccError::Signature => write!(f, "is not an ICC profile"),
            IccError::Truncated => {
                write!(f, "is cut short, or says a size that it does not have")
            }
            IccError::NotRgbDisplay { class, space, pcs } => write!(
                f,
                "is not the profile of an RGB display (class '{class}', colour space '{space}', connection space '{pcs}')"
            ),
            IccError::LutOnly => write!(
                f,
                "is a LUT profile; only matrix profiles (three colorants, three curves) are used"
            ),
            IccError::MissingTag(name) => {
                write!(f, "has no '{name}' tag, which a display profile needs")
            }
            IccError::BadTag("tag table") => {
                write!(f, "has a tag table that is damaged or too large")
            }
            IccError::BadTag(name) => write!(
                f,
                "has a '{name}' tag that is damaged or of a kind that is not read"
            ),
            IccError::Degenerate => {
                write!(f, "has colorants that do not make a colour space")
            }
        }
    }
}

impl std::error::Error for IccError {}

/// A tone curve: device signal (0..=1) -> linear light (0..=1).
#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    Identity,
    Gamma(f64),
    /// ICC parametricCurveType, all five function types normalised to type 4:
    /// y = (a*x + b)^g + e  for x >= d,  y = c*x + f  otherwise.
    Parametric {
        g: f64,
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        e: f64,
        f: f64,
    },
    /// Sampled: entry i is the value at x = i / (len - 1). At least 2 entries.
    Table(Vec<f64>),
}

impl Curve {
    /// Signal -> linear. `x` is clamped to 0..=1 first; the result is clamped to 0..=1; never NaN.
    pub fn eval(&self, x: f64) -> f64 {
        let x = clamp01(x);
        let y = match self {
            Curve::Identity => x,
            Curve::Gamma(g) => x.powf(*g),
            Curve::Parametric {
                g,
                a,
                b,
                c,
                d,
                e,
                f,
            } => {
                if x >= *d {
                    (a * x + b).max(0.0).powf(*g) + e
                } else {
                    c * x + f
                }
            }
            Curve::Table(v) => table_eval(v, x),
        };
        clamp01(y)
    }

    /// Linear -> signal: the smallest x in 0..=1 with eval(x) >= y (y clamped to 0..=1),
    /// to within 1e-9 in x for the analytic kinds and exact piecewise-linear inversion for Table
    /// (treat a table as its running maximum so that it is monotonic). Never NaN.
    pub fn inverse(&self, y: f64) -> f64 {
        let y = clamp01(y);
        match self {
            Curve::Identity => y,
            Curve::Table(v) => table_inverse(v, y),
            _ => bisect(|x| self.eval(x), y),
        }
    }
}

/// Video card gamma table: the calibration applied to the signal after the profile's curves.
#[derive(Debug, Clone, PartialEq)]
pub enum Vcgt {
    /// One table per channel (R, G, B), values 0..=1, each at least 2 entries.
    Table([Vec<f64>; 3]),
    /// Per channel: value = min + (max - min) * x^gamma.
    Formula {
        gamma: [f64; 3],
        min: [f64; 3],
        max: [f64; 3],
    },
}

impl Vcgt {
    /// Applies the calibration to one signal triple (inputs clamped to 0..=1, tables interpolated linearly, results clamped to 0..=1).
    pub fn apply(&self, signal: Rgb) -> Rgb {
        let s = signal.map(clamp01);
        match self {
            Vcgt::Table(t) => [
                lerp_raw(&t[0], s[0]),
                lerp_raw(&t[1], s[1]),
                lerp_raw(&t[2], s[2]),
            ],
            Vcgt::Formula { gamma, min, max } => std::array::from_fn(|i| {
                let span = max[i] - min[i];
                if span == 0.0 {
                    clamp01(min[i])
                } else {
                    clamp01(min[i] + span * s[i].powf(gamma[i]))
                }
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IccProfile {
    /// From the 'desc' tag: at most 128 characters, control characters removed. None when absent or unreadable (a bad 'desc' tag is NOT an error).
    pub description: Option<String>,
    /// Major and minor version from header bytes 8 and 9 (minor = high nibble of byte 9).
    pub version: (u8, u8),
    /// Linear device RGB -> connection space XYZ (D50): the columns are the rXYZ, gXYZ, bXYZ tags.
    pub colorants: Mat3,
    /// rTRC, gTRC, bTRC.
    pub trc: [Curve; 3],
    /// The 'wtpt' tag, when present and readable.
    pub white_point: Option<[f64; 3]>,
    /// The 'chad' tag (row-major 3x3), when present and readable.
    pub chad: Option<Mat3>,
    /// The 'vcgt' tag, when present and readable (a bad 'vcgt' is NOT an error: None).
    pub vcgt: Option<Vcgt>,
}

impl IccProfile {
    pub fn parse(input: &[u8]) -> Result<IccProfile, IccError> {
        if input.len() < TAG_TABLE_AT || input.len() > MAX_PROFILE_SIZE {
            return Err(IccError::Size);
        }
        if sig_at(input, 36) != Some(*b"acsp") {
            return Err(IccError::Signature);
        }
        let declared = u32_at(input, 0).ok_or(IccError::Truncated)? as usize;
        if declared < TAG_TABLE_AT {
            return Err(IccError::Truncated);
        }
        let data = input.get(..declared).ok_or(IccError::Truncated)?;

        let class = sig_at(data, 12).ok_or(IccError::Truncated)?;
        let space = sig_at(data, 16).ok_or(IccError::Truncated)?;
        let pcs = sig_at(data, 20).ok_or(IccError::Truncated)?;
        if class != *b"mntr" || space != *b"RGB " || pcs != *b"XYZ " {
            return Err(IccError::NotRgbDisplay {
                class: lossy(class),
                space: lossy(space),
                pcs: lossy(pcs),
            });
        }

        let major = *data.get(8).ok_or(IccError::Truncated)?;
        let minor = *data.get(9).ok_or(IccError::Truncated)? >> 4;

        let count = u32_at(data, 128).ok_or(IccError::BadTag("tag table"))? as usize;
        if count > MAX_TAGS {
            return Err(IccError::BadTag("tag table"));
        }
        let table_end = count
            .checked_mul(TAG_ENTRY_LEN)
            .and_then(|n| n.checked_add(TAG_TABLE_AT))
            .ok_or(IccError::BadTag("tag table"))?;
        if table_end > data.len() {
            return Err(IccError::BadTag("tag table"));
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let at = TAG_TABLE_AT + i * TAG_ENTRY_LEN;
            let sig = sig_at(data, at).ok_or(IccError::BadTag("tag table"))?;
            let offset = u32_at(data, at + 4).ok_or(IccError::BadTag("tag table"))? as usize;
            let size = u32_at(data, at + 8).ok_or(IccError::BadTag("tag table"))? as usize;
            entries.push((sig, offset, size));
        }
        let tags = TagTable { data, entries };

        for (sig, name) in REQUIRED_TAGS {
            if matches!(tags.find(&sig), Found::Absent) {
                let lut = [*b"A2B0", *b"B2A0"]
                    .iter()
                    .any(|sig| !matches!(tags.find(sig), Found::Absent));
                return Err(if lut {
                    IccError::LutOnly
                } else {
                    IccError::MissingTag(name)
                });
            }
        }
        let r_xyz = read_xyz(&tags, b"rXYZ", "rXYZ")?;
        let g_xyz = read_xyz(&tags, b"gXYZ", "gXYZ")?;
        let b_xyz = read_xyz(&tags, b"bXYZ", "bXYZ")?;
        let r_trc = read_curve(&tags, b"rTRC", "rTRC")?;
        let g_trc = read_curve(&tags, b"gTRC", "gTRC")?;
        let b_trc = read_curve(&tags, b"bTRC", "bTRC")?;

        let columns = [r_xyz, g_xyz, b_xyz];
        let colorants = Mat3(std::array::from_fn(|row| {
            std::array::from_fn(|col| columns[col][row])
        }));
        if !colorants.0.iter().flatten().all(|v| v.is_finite()) || colorants.inverse().is_none() {
            return Err(IccError::Degenerate);
        }

        Ok(IccProfile {
            description: tags.optional(b"desc").and_then(parse_text),
            version: (major, minor),
            colorants,
            trc: [r_trc, g_trc, b_trc],
            white_point: tags.optional(b"wtpt").and_then(parse_xyz),
            chad: tags.optional(b"chad").and_then(parse_sf32),
            vcgt: tags.optional(b"vcgt").and_then(parse_vcgt),
        })
    }

    /// Device signal -> connection space XYZ (D50): the three curves, then `colorants`.
    pub fn device_to_xyz(&self, signal: Rgb) -> [f64; 3] {
        let linear: [f64; 3] = std::array::from_fn(|i| self.trc[i].eval(signal[i]));
        self.colorants.mul_vec(linear)
    }

    /// Connection space XYZ (D50) -> device signal: inverse matrix, clamp to 0..=1, inverse curves. Does NOT apply vcgt.
    pub fn xyz_to_device(&self, xyz: [f64; 3]) -> Rgb {
        let Some(inverse) = self.colorants.inverse() else {
            return [0.0; 3];
        };
        let linear = inverse.mul_vec(xyz).map(clamp01);
        std::array::from_fn(|i| self.trc[i].inverse(linear[i]))
    }

    /// Linear device RGB (already in the device's primaries) -> what is sent to the display:
    /// clamp to 0..=1, inverse curves, then the vcgt when there is one.
    pub fn encode(&self, linear: Rgb) -> Rgb {
        let linear = linear.map(clamp01);
        let signal: Rgb = std::array::from_fn(|i| self.trc[i].inverse(linear[i]));
        match &self.vcgt {
            Some(vcgt) => vcgt.apply(signal),
            None => signal,
        }
    }

    /// The device's primaries and white as chromaticities, with the D50 adaptation of the
    /// colorants undone by a Bradford transform. See below. None when the result is not valid.
    pub fn chromaticities(&self) -> Option<Chromaticities> {
        let d50 = xy_of(D50_XYZ);
        let white = match self.chad.and_then(|c| c.inverse()) {
            Some(inverse) => xy_of(inverse.mul_vec(D50_XYZ)),
            None => match self.white_point.map(xy_of) {
                Some(wp) if differs(wp, d50) => wp,
                _ => D65_XY,
            },
        };
        let n = bradford(d50, white).mul(&self.colorants);
        let column = |c: usize| [n.0[0][c], n.0[1][c], n.0[2][c]];
        let row_sums = [
            n.0[0].iter().sum::<f64>(),
            n.0[1].iter().sum::<f64>(),
            n.0[2].iter().sum::<f64>(),
        ];
        let out = Chromaticities {
            r: xy_of(column(0)),
            g: xy_of(column(1)),
            b: xy_of(column(2)),
            w: xy_of(row_sums),
        };
        let finite = [out.r, out.g, out.b, out.w]
            .iter()
            .flatten()
            .all(|v| v.is_finite());
        (finite && out.is_valid()).then_some(out)
    }

    /// Linear RGB with the primaries `source` -> the device's linear RGB, the
    /// way a colour management module links two profiles with the relative
    /// colorimetric intent: to XYZ, Bradford from the source's white to the
    /// connection space's D50, and through `colorants` backwards. Neither
    /// 'wtpt' nor 'chad' has a part in it. None when `source` is not a colour
    /// space.
    pub fn linear_from(&self, source: &Chromaticities) -> Option<Mat3> {
        if !source.is_valid() {
            return None;
        }
        let to_pcs = bradford(source.w, xy_of(D50_XYZ)).mul(&source.rgb_to_xyz());
        Some(self.colorants.inverse()?.mul(&to_pcs))
    }

    /// `points` (>= 2) samples of `encode` for the output shader: entry k is
    /// encode([l, l, l]) with l = (k / (points - 1))^2.2. Fewer than 2 points gives an empty Vec.
    pub fn encode_lut(&self, points: usize) -> Vec<Rgb> {
        if points < 2 {
            return Vec::new();
        }
        (0..points)
            .map(|k| {
                let t = k as f64 / (points - 1) as f64;
                let l = t.powf(2.2);
                self.encode([l, l, l])
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Curve and table maths.

fn clamp01(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

/// Index of the segment containing `x` (0..=1) in a table of `n >= 2` samples, and the
/// position within it.
fn locate(n: usize, x: f64) -> (usize, f64) {
    let pos = x * (n - 1) as f64;
    let i = (pos.floor() as usize).min(n - 2);
    (i, (pos - i as f64).clamp(0.0, 1.0))
}

/// Linear interpolation of the raw samples. Used for vcgt tables.
fn lerp_raw(v: &[f64], x: f64) -> f64 {
    if v.len() < 2 {
        return clamp01(v.first().copied().unwrap_or(x));
    }
    let (i, t) = locate(v.len(), x);
    match (v.get(i), v.get(i + 1)) {
        (Some(&a), Some(&b)) => clamp01(a + t * (b - a)),
        _ => 0.0,
    }
}

/// Largest of the first `i + 1` samples.
fn prefix_max(v: &[f64], i: usize) -> f64 {
    v.iter()
        .take(i + 1)
        .fold(f64::NEG_INFINITY, |m, &x| m.max(x))
}

/// Table curve value: interpolation of the running maximum, so that a table
/// is monotonic and `table_inverse` is its exact inverse.
fn table_eval(v: &[f64], x: f64) -> f64 {
    if v.len() < 2 {
        return lerp_raw(v, x);
    }
    let (i, t) = locate(v.len(), x);
    let m0 = prefix_max(v, i);
    let m1 = prefix_max(v, i + 1);
    clamp01(m0 + t * (m1 - m0))
}

fn table_inverse(v: &[f64], y: f64) -> f64 {
    if v.is_empty() {
        return y;
    }
    let mut running = f64::NEG_INFINITY;
    let env: Vec<f64> = v
        .iter()
        .map(|&x| {
            running = running.max(x);
            running
        })
        .collect();
    let n = env.len();
    let (Some(&first), Some(&last)) = (env.first(), env.last()) else {
        return y;
    };
    if first >= y {
        return 0.0;
    }
    if last < y {
        return 1.0;
    }
    // First sample at or above y. `first < y` makes this at least 1.
    let i = env.partition_point(|&e| e < y);
    let (Some(&lo), Some(&hi)) = (env.get(i.saturating_sub(1)), env.get(i)) else {
        return 1.0;
    };
    let t = if hi > lo {
        ((y - lo) / (hi - lo)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let pos = (i.saturating_sub(1)) as f64 + t;
    clamp01(pos / (n - 1) as f64)
}

/// Smallest x in 0..=1 with f(x) >= y, by bisection, for a non-decreasing f.
fn bisect(f: impl Fn(f64) -> f64, y: f64) -> f64 {
    if f(0.0) >= y {
        return 0.0;
    }
    if f(1.0) < y {
        return 1.0;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if f(mid) >= y {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

// ---------------------------------------------------------------------------
// Byte reading. Every reader returns None rather than panicking.

fn bytes_at(d: &[u8], off: usize, len: usize) -> Option<&[u8]> {
    d.get(off..off.checked_add(len)?)
}

fn u16_at(d: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = bytes_at(d, off, 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

fn u32_at(d: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = bytes_at(d, off, 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

fn s15_at(d: &[u8], off: usize) -> Option<f64> {
    Some(u32_at(d, off)? as i32 as f64 / 65536.0)
}

fn sig_at(d: &[u8], off: usize) -> Option<[u8; 4]> {
    let b: [u8; 4] = bytes_at(d, off, 4)?.try_into().ok()?;
    Some(b)
}

fn lossy(code: [u8; 4]) -> String {
    String::from_utf8_lossy(&code).into_owned()
}

/// Lookup result for a tag signature.
enum Found<'a> {
    Absent,
    /// Present in the table, but its offset and size reach past the end of the profile.
    Outside,
    Data(&'a [u8]),
}

struct TagTable<'a> {
    /// The profile up to its declared size.
    data: &'a [u8],
    /// (signature, offset, size) in table order.
    entries: Vec<([u8; 4], usize, usize)>,
}

impl<'a> TagTable<'a> {
    fn find(&self, sig: &[u8; 4]) -> Found<'a> {
        let Some(&(_, off, len)) = self.entries.iter().find(|e| &e.0 == sig) else {
            return Found::Absent;
        };
        match bytes_at(self.data, off, len) {
            Some(d) => Found::Data(d),
            None => Found::Outside,
        }
    }

    fn optional(&self, sig: &[u8; 4]) -> Option<&'a [u8]> {
        match self.find(sig) {
            Found::Data(d) => Some(d),
            _ => None,
        }
    }

    fn required(&self, sig: &[u8; 4], name: &'static str) -> Result<&'a [u8], IccError> {
        match self.find(sig) {
            Found::Data(d) => Ok(d),
            Found::Absent => Err(IccError::MissingTag(name)),
            Found::Outside => Err(IccError::BadTag(name)),
        }
    }
}

fn read_xyz(tags: &TagTable, sig: &[u8; 4], name: &'static str) -> Result<[f64; 3], IccError> {
    let d = tags.required(sig, name)?;
    parse_xyz(d).ok_or(IccError::BadTag(name))
}

fn read_curve(tags: &TagTable, sig: &[u8; 4], name: &'static str) -> Result<Curve, IccError> {
    let d = tags.required(sig, name)?;
    parse_curve(d).ok_or(IccError::BadTag(name))
}

// ---------------------------------------------------------------------------
// Tag types.

/// 'XYZ ' type.
fn parse_xyz(d: &[u8]) -> Option<[f64; 3]> {
    if sig_at(d, 0)? != *b"XYZ " {
        return None;
    }
    Some([s15_at(d, 8)?, s15_at(d, 12)?, s15_at(d, 16)?])
}

/// 'sf32' type, nine s15Fixed16 values, row-major.
fn parse_sf32(d: &[u8]) -> Option<Mat3> {
    if sig_at(d, 0)? != *b"sf32" {
        return None;
    }
    let mut rows = [[0.0f64; 3]; 3];
    for (i, slot) in rows.iter_mut().flatten().enumerate() {
        *slot = s15_at(d, 8 + 4 * i)?;
    }
    Some(Mat3(rows))
}

/// 'curv' or 'para' type.
fn parse_curve(d: &[u8]) -> Option<Curve> {
    match d.get(0..4)? {
        b"curv" => parse_curv(d),
        b"para" => parse_para(d),
        _ => None,
    }
}

fn parse_curv(d: &[u8]) -> Option<Curve> {
    let count = u32_at(d, 8)? as usize;
    match count {
        0 => Some(Curve::Identity),
        1 => Some(Curve::Gamma(u16_at(d, 12)? as f64 / 256.0)),
        n if n > MAX_CURVE_ENTRIES => None,
        n => {
            let end = n.checked_mul(2)?.checked_add(12)?;
            if end > d.len() {
                return None;
            }
            let values = (0..n)
                .map(|i| u16_at(d, 12 + 2 * i).map(|v| f64::from(v) / 65535.0))
                .collect::<Option<Vec<f64>>>()?;
            Some(Curve::Table(values))
        }
    }
}

fn parse_para(d: &[u8]) -> Option<Curve> {
    let kind = u16_at(d, 8)?;
    let count = match kind {
        0 => 1,
        1 => 3,
        2 => 4,
        3 => 5,
        4 => 7,
        _ => return None,
    };
    let mut p = [0.0f64; 7];
    for (i, slot) in p.iter_mut().take(count).enumerate() {
        *slot = s15_at(d, 12 + 4 * i)?;
    }
    let [g, a, b, c, brk, e, f] = p;
    match kind {
        // y = x^g
        0 => Some(Curve::Parametric {
            g,
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: 0.0,
            f: 0.0,
        }),
        // y = (a x + b)^g for x >= -b/a, else 0
        1 => {
            if a == 0.0 {
                return None;
            }
            Some(Curve::Parametric {
                g,
                a,
                b,
                c: 0.0,
                d: -b / a,
                e: 0.0,
                f: 0.0,
            })
        }
        // y = (a x + b)^g + c for x >= -b/a, else c
        2 => {
            if a == 0.0 {
                return None;
            }
            Some(Curve::Parametric {
                g,
                a,
                b,
                c: 0.0,
                d: -b / a,
                e: c,
                f: c,
            })
        }
        // y = (a x + b)^g for x >= d, else c x
        3 => Some(Curve::Parametric {
            g,
            a,
            b,
            c,
            d: brk,
            e: 0.0,
            f: 0.0,
        }),
        // y = (a x + b)^g + e for x >= d, else c x + f
        _ => Some(Curve::Parametric {
            g,
            a,
            b,
            c,
            d: brk,
            e,
            f,
        }),
    }
}

/// 'vcgt' tag. Any problem gives None, never an error.
fn parse_vcgt(d: &[u8]) -> Option<Vcgt> {
    match u32_at(d, 8)? {
        0 => {
            let channels = usize::from(u16_at(d, 12)?);
            let entries = usize::from(u16_at(d, 14)?);
            let width = usize::from(u16_at(d, 16)?);
            if !(channels == 1 || channels == 3) || entries < 2 || !(width == 1 || width == 2) {
                return None;
            }
            let body = 18;
            let total = channels.checked_mul(entries)?.checked_mul(width)?;
            bytes_at(d, body, total)?;
            let channel = |c: usize| -> Option<Vec<f64>> {
                (0..entries)
                    .map(|i| {
                        let off = body + (c * entries + i) * width;
                        if width == 1 {
                            d.get(off).map(|&b| f64::from(b) / 255.0)
                        } else {
                            u16_at(d, off).map(|v| f64::from(v) / 65535.0)
                        }
                    })
                    .collect()
            };
            let red = channel(0)?;
            let (green, blue) = if channels == 3 {
                (channel(1)?, channel(2)?)
            } else {
                (red.clone(), red.clone())
            };
            Some(Vcgt::Table([red, green, blue]))
        }
        1 => {
            let mut p = [0.0f64; 9];
            for (i, slot) in p.iter_mut().enumerate() {
                *slot = s15_at(d, 12 + 4 * i)?;
            }
            Some(Vcgt::Formula {
                gamma: [p[0], p[3], p[6]],
                min: [p[1], p[4], p[7]],
                max: [p[2], p[5], p[8]],
            })
        }
        _ => None,
    }
}

/// 'desc' (v2) or 'mluc' (v4) text. Either may appear in either version.
fn parse_text(d: &[u8]) -> Option<String> {
    let raw = match d.get(0..4)? {
        b"desc" => {
            let len = u32_at(d, 8)? as usize;
            let body = bytes_at(d, 12, len)?;
            let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
            String::from_utf8_lossy(body.get(..end)?).into_owned()
        }
        b"mluc" => mluc_text(d)?,
        _ => return None,
    };
    Some(
        raw.chars()
            .filter(|c| !c.is_control())
            .take(MAX_DESCRIPTION_CHARS)
            .collect(),
    )
}

/// The 'en' record if there is one, else the first readable record.
fn mluc_text(d: &[u8]) -> Option<String> {
    let count = u32_at(d, 8)? as usize;
    let record_len = u32_at(d, 12)? as usize;
    if record_len < 12 {
        return None;
    }
    // Only the start of a record is ever kept, and only of the first record
    // and of the English one: a table of a million records that each name
    // megabytes of text costs a million small steps, not more.
    let mut first = None;
    for i in 0..count.min(MAX_MLUC_RECORDS) {
        let Some(rec) = i.checked_mul(record_len).and_then(|o| o.checked_add(16)) else {
            break;
        };
        let Some(len) = u32_at(d, rec.saturating_add(4)) else {
            break;
        };
        let Some(off) = u32_at(d, rec.saturating_add(8)) else {
            break;
        };
        let english = bytes_at(d, rec, 2) == Some(&b"en"[..]);
        if !english && first.is_some() {
            continue;
        }
        let Some(bytes) = bytes_at(d, off as usize, len as usize) else {
            continue;
        };
        // a character is at most two units of two bytes
        let text = utf16be(bytes.get(..4 * MAX_DESCRIPTION_CHARS).unwrap_or(bytes));
        if english {
            return Some(text);
        }
        first = Some(text);
    }
    first
}

fn utf16be(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks_exact(2)
        .filter_map(|c| <[u8; 2]>::try_from(c).ok())
        .map(u16::from_be_bytes)
        .collect();
    String::from_utf16_lossy(&units)
}

// ---------------------------------------------------------------------------
// Chromaticity helpers.

/// xy of an XYZ triple.
fn xy_of(v: [f64; 3]) -> [f64; 2] {
    let sum = v[0] + v[1] + v[2];
    [v[0] / sum, v[1] / sum]
}

fn differs(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() > D50_TOLERANCE || (a[1] - b[1]).abs() > D50_TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Builder ------------------------------------------------------------

    fn s15(v: f64) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }

    /// The value a s15Fixed16 field actually stores.
    fn quant(v: f64) -> f64 {
        (v * 65536.0).round() / 65536.0
    }

    fn xyz_blob(v: [f64; 3]) -> Vec<u8> {
        let mut b = b"XYZ \0\0\0\0".to_vec();
        for x in v {
            b.extend_from_slice(&s15(x));
        }
        b
    }

    fn curv_raw(count: u32, values: &[u16]) -> Vec<u8> {
        let mut b = b"curv\0\0\0\0".to_vec();
        b.extend_from_slice(&count.to_be_bytes());
        for v in values {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b
    }

    fn curv_gamma(g: f64) -> Vec<u8> {
        curv_raw(1, &[(g * 256.0).round() as u16])
    }

    fn para_blob(kind: u16, params: &[f64]) -> Vec<u8> {
        let mut b = b"para\0\0\0\0".to_vec();
        b.extend_from_slice(&kind.to_be_bytes());
        b.extend_from_slice(&[0, 0]);
        for &p in params {
            b.extend_from_slice(&s15(p));
        }
        b
    }

    fn desc_v2(text: &[u8]) -> Vec<u8> {
        let mut b = b"desc\0\0\0\0".to_vec();
        b.extend_from_slice(&(text.len() as u32).to_be_bytes());
        b.extend_from_slice(text);
        b
    }

    /// 'mluc' with the given (language, country, text) records.
    fn mluc(records: &[([u8; 2], [u8; 2], &str)]) -> Vec<u8> {
        let mut b = b"mluc\0\0\0\0".to_vec();
        b.extend_from_slice(&(records.len() as u32).to_be_bytes());
        b.extend_from_slice(&12u32.to_be_bytes());
        let mut strings = Vec::new();
        let mut at = 16 + 12 * records.len();
        for (lang, country, text) in records {
            let utf16: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
            b.extend_from_slice(lang);
            b.extend_from_slice(country);
            b.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
            b.extend_from_slice(&(at as u32).to_be_bytes());
            at += utf16.len();
            strings.extend_from_slice(&utf16);
        }
        b.extend_from_slice(&strings);
        b
    }

    /// 'vcgt' kind 0 with the given channel count, entries per channel, bytes per entry and body.
    fn vcgt_table(channels: u16, entries: u16, width: u16, body: &[u8]) -> Vec<u8> {
        let mut b = b"vcgt\0\0\0\0".to_vec();
        b.extend_from_slice(&0u32.to_be_bytes());
        b.extend_from_slice(&channels.to_be_bytes());
        b.extend_from_slice(&entries.to_be_bytes());
        b.extend_from_slice(&width.to_be_bytes());
        b.extend_from_slice(body);
        b
    }

    /// 'vcgt' kind 1: red, green, blue as (gamma, min, max).
    fn vcgt_formula(p: [f64; 9]) -> Vec<u8> {
        let mut b = b"vcgt\0\0\0\0".to_vec();
        b.extend_from_slice(&1u32.to_be_bytes());
        for v in p {
            b.extend_from_slice(&s15(v));
        }
        b
    }

    /// Lays out a profile. Each entry is (signature, index into `blobs`); a blob
    /// named by several entries is stored once. Offsets follow the table.
    fn assemble(
        version: u8,
        class: &[u8; 4],
        entries: &[([u8; 4], usize)],
        blobs: &[Vec<u8>],
    ) -> Vec<u8> {
        let table_end = TAG_TABLE_AT + TAG_ENTRY_LEN * entries.len();
        let mut offsets = Vec::new();
        let mut body = Vec::new();
        for blob in blobs {
            offsets.push((table_end + body.len()) as u32);
            body.extend_from_slice(blob);
            while body.len() % 4 != 0 {
                body.push(0);
            }
        }
        let total = (table_end + body.len()) as u32;
        let mut out = vec![0u8; 128];
        out[0..4].copy_from_slice(&total.to_be_bytes());
        out[8] = version;
        out[12..16].copy_from_slice(class);
        out[16..20].copy_from_slice(b"RGB ");
        out[20..24].copy_from_slice(b"XYZ ");
        out[36..40].copy_from_slice(b"acsp");
        out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for (sig, idx) in entries {
            out.extend_from_slice(sig);
            out.extend_from_slice(&offsets[*idx].to_be_bytes());
            out.extend_from_slice(&(blobs[*idx].len() as u32).to_be_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    /// One tag per blob, v2 header, 'mntr' class.
    fn profile(tags: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let blobs: Vec<Vec<u8>> = tags.iter().map(|(_, b)| b.clone()).collect();
        let entries: Vec<([u8; 4], usize)> = tags
            .iter()
            .enumerate()
            .map(|(i, (sig, _))| (*sig, i))
            .collect();
        assemble(2, b"mntr", &entries, &blobs)
    }

    /// BT.709 colorants (D50-adapted, as in ICC files), gamma 2.2 curves, D65 wtpt.
    fn standard_tags() -> Vec<([u8; 4], Vec<u8>)> {
        vec![
            (*b"rXYZ", xyz_blob([0.4360747, 0.2225045, 0.0139322])),
            (*b"gXYZ", xyz_blob([0.3850649, 0.7168786, 0.0971045])),
            (*b"bXYZ", xyz_blob([0.1430804, 0.0606169, 0.7141733])),
            (*b"rTRC", curv_gamma(2.2)),
            (*b"gTRC", curv_gamma(2.2)),
            (*b"bTRC", curv_gamma(2.2)),
            (*b"wtpt", xyz_blob([0.9505, 1.0, 1.0891])),
        ]
    }

    fn standard_profile() -> Vec<u8> {
        profile(&standard_tags())
    }

    fn parse(bytes: &[u8]) -> IccProfile {
        IccProfile::parse(bytes).expect("profile should parse")
    }

    fn all_finite(v: &[f64]) -> bool {
        v.iter().all(|x| x.is_finite())
    }

    fn assert_close3(got: [f64; 3], want: [f64; 3], tol: f64) {
        for i in 0..3 {
            assert!(
                (got[i] - want[i]).abs() <= tol,
                "{got:?} != {want:?} (tol {tol})"
            );
        }
    }

    // -- Valid profiles -----------------------------------------------------

    #[test]
    fn bt709_v2_profile_parses_and_matches_standard() {
        let p = parse(&standard_profile());
        assert_eq!(p.version, (2, 0));
        assert_eq!(p.description, None);
        assert_eq!(p.white_point, Some([0.9505, 1.0, 1.0891].map(quant)));
        assert!(p.chad.is_none() && p.vcgt.is_none());

        // The colorants sum to D50 only to about 3e-4 in Z (0.82521 against 0.8249),
        // so the tolerance is 4e-4 rather than 2e-4.
        let white = p.device_to_xyz([1.0, 1.0, 1.0]);
        assert_close3(white, D50_XYZ, 4e-4);

        let c = p.chromaticities().expect("valid chromaticities");
        let want = crate::primaries::BT709;
        for (got, exp) in [(c.r, want.r), (c.g, want.g), (c.b, want.b), (c.w, want.w)] {
            assert!(
                (got[0] - exp[0]).abs() <= 2e-3 && (got[1] - exp[1]).abs() <= 2e-3,
                "{got:?} vs {exp:?}"
            );
        }
    }

    #[test]
    fn xyz_to_device_inverts_device_to_xyz() {
        let p = parse(&standard_profile());
        let colours: [Rgb; 12] = [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5, 0.5, 0.5],
            [0.2, 0.4, 0.6],
            [0.9, 0.1, 0.3],
            [0.05, 0.5, 0.95],
            [0.33, 0.66, 0.99],
            [0.7, 0.7, 0.1],
            [0.01, 0.02, 0.03],
        ];
        for c in colours {
            let back = p.xyz_to_device(p.device_to_xyz(c));
            assert_close3(back, c, 1e-6);
        }
    }

    #[test]
    fn encode_lut_endpoints_and_monotonic() {
        let p = parse(&standard_profile());
        let lut = p.encode_lut(65);
        assert_eq!(lut.len(), 65);
        assert_eq!(lut[0], p.encode([0.0; 3]));
        assert_eq!(lut[64], p.encode([1.0; 3]));
        for (k, pair) in lut.windows(2).enumerate() {
            for (ch, (a, b)) in pair[0].iter().zip(&pair[1]).enumerate() {
                assert!(a <= b, "channel {ch} decreases at {}", k + 1);
            }
        }
        assert!(p.encode_lut(1).is_empty());
    }

    #[test]
    fn missing_wtpt_falls_back_to_d65() {
        // With no chad and a D50-like wtpt, the display white falls back to D65.
        let mut tags = standard_tags();
        tags.retain(|(s, _)| s != b"wtpt");
        let p = parse(&profile(&tags));
        assert!(p.white_point.is_none());
        assert!(p.chromaticities().is_some());
    }

    // -- Parametric curves --------------------------------------------------

    /// Evaluates `curve` at each x and compares with `expect`.
    fn check_curve(curve: &Curve, expect: impl Fn(f64) -> f64, xs: &[f64]) {
        for &x in xs {
            let got = curve.eval(x);
            let want = expect(x).clamp(0.0, 1.0);
            assert!((got - want).abs() < 1e-9, "x={x}: got {got}, want {want}");
        }
    }

    /// Checks inverse(eval(x)) == x on a grid, for x in `from..=0.9`.
    fn check_inverse(curve: &Curve, from: f64) {
        let mut x = from;
        while x <= 0.9 + 1e-12 {
            let back = curve.inverse(curve.eval(x));
            assert!((back - x).abs() < 1e-6, "x={x}: inverse gave {back}");
            x += 0.02;
        }
    }

    #[test]
    fn para_type_0_is_a_power() {
        let g = quant(2.2);
        let curve = parse_curve(&para_blob(0, &[2.2])).unwrap();
        check_curve(&curve, |x| x.powf(g), &[0.0, 0.01, 0.3, 0.6, 1.0]);
        check_inverse(&curve, 0.0);
    }

    #[test]
    fn para_type_1_breaks_at_minus_b_over_a() {
        let (g, a, b) = (quant(2.0), quant(1.2), quant(-0.2));
        let d = -b / a;
        let curve = parse_curve(&para_blob(1, &[2.0, 1.2, -0.2])).unwrap();
        let expect = |x: f64| {
            if x >= d {
                (a * x + b).max(0.0).powf(g)
            } else {
                0.0
            }
        };
        check_curve(
            &curve,
            expect,
            &[0.0, 0.05, d - 1e-3, d + 1e-3, 0.5, 0.9, 1.0],
        );
        check_inverse(&curve, d + 0.01);
    }

    #[test]
    fn para_type_2_has_offset_outside_the_break() {
        let (g, a, b, c) = (quant(2.0), quant(1.0), quant(-0.1), quant(0.03));
        let d = -b / a;
        let curve = parse_curve(&para_blob(2, &[2.0, 1.0, -0.1, 0.03])).unwrap();
        let expect = |x: f64| {
            if x >= d {
                (a * x + b).max(0.0).powf(g) + c
            } else {
                c
            }
        };
        check_curve(&curve, expect, &[0.0, 0.05, d - 1e-3, d + 1e-3, 0.5, 0.9]);
        check_inverse(&curve, d + 0.01);
    }

    #[test]
    fn para_type_3_is_srgb() {
        let (g, a, b, c, d) = (
            quant(2.4),
            quant(1.0 / 1.055),
            quant(0.055 / 1.055),
            quant(1.0 / 12.92),
            quant(0.04045),
        );
        let curve = parse_curve(&para_blob(
            3,
            &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045],
        ))
        .unwrap();
        let expect = |x: f64| if x >= d { (a * x + b).powf(g) } else { c * x };
        check_curve(&curve, expect, &[0.0, 0.02, d - 1e-3, d + 1e-3, 0.5, 0.9]);
        check_inverse(&curve, 0.0);
        let srgb = parse_curve(&para_blob(
            3,
            &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045],
        ))
        .unwrap();
        assert!(
            (srgb.eval(0.5) - 0.21404).abs() < 1e-4,
            "got {}",
            srgb.eval(0.5)
        );
    }

    #[test]
    fn para_type_4_is_general() {
        let p = [2.2, 0.95, 0.05, 0.1, 0.1, 0.002, 0.001].map(quant);
        let [g, a, b, c, d, e, f] = p;
        let curve = parse_curve(&para_blob(4, &[2.2, 0.95, 0.05, 0.1, 0.1, 0.002, 0.001])).unwrap();
        let expect = |x: f64| {
            if x >= d {
                (a * x + b).max(0.0).powf(g) + e
            } else {
                c * x + f
            }
        };
        check_curve(&curve, expect, &[0.0, 0.05, d - 1e-3, d + 1e-3, 0.5, 0.9]);
        check_inverse(&curve, 0.0);
    }

    #[test]
    fn para_type_1_with_zero_slope_is_bad() {
        assert!(parse_curve(&para_blob(1, &[2.0, 0.0, 0.1])).is_none());
        assert!(parse_curve(&para_blob(2, &[2.0, 0.0, 0.1, 0.0])).is_none());
    }

    #[test]
    fn para_unknown_function_type_is_bad() {
        assert!(parse_curve(&para_blob(5, &[2.0; 7])).is_none());
    }

    #[test]
    fn para_truncated_parameters_are_bad() {
        let mut b = para_blob(4, &[2.2, 0.95, 0.05, 0.1, 0.1, 0.002, 0.001]);
        b.truncate(b.len() - 1);
        assert!(parse_curve(&b).is_none());
    }

    // -- curv ----------------------------------------------------------------

    #[test]
    fn curv_count_zero_is_identity_and_one_is_gamma() {
        assert_eq!(parse_curve(&curv_raw(0, &[])), Some(Curve::Identity));
        assert_eq!(
            parse_curve(&curv_raw(1, &[563])),
            Some(Curve::Gamma(563.0 / 256.0))
        );
        assert_eq!(
            parse_curve(&curv_gamma(2.2)),
            Some(Curve::Gamma(2.19921875))
        );
    }

    #[test]
    fn curv_table_is_parsed_and_interpolated() {
        let curve = parse_curve(&curv_raw(3, &[0, 32768, 65535])).unwrap();
        match &curve {
            Curve::Table(v) => assert_eq!(v.len(), 3),
            other => panic!("expected a table, got {other:?}"),
        }
        assert!((curve.eval(0.25) - 0.25).abs() < 1e-4);
        assert!((curve.eval(0.5) - 32768.0 / 65535.0).abs() < 1e-12);
    }

    #[test]
    fn curv_count_larger_than_tag_is_bad() {
        assert!(parse_curve(&curv_raw(1000, &[1, 2])).is_none());
    }

    #[test]
    fn table_inverse_on_flat_stretch() {
        let curve = Curve::Table(vec![0.0, 0.5, 0.5, 0.5, 1.0]);
        // The smallest x with eval(x) >= 0.5 is the first flat sample, x = 1/4.
        assert!((curve.inverse(0.5) - 0.25).abs() < 1e-12);
        // Between samples 3 (0.5, x = 3/4) and 4 (1.0, x = 1): halfway is x = 7/8.
        assert!((curve.inverse(0.75) - 0.875).abs() < 1e-12);
        assert_eq!(curve.inverse(0.0), 0.0);
        assert_eq!(curve.inverse(1.0), 1.0);
    }

    #[test]
    fn table_inverse_on_non_monotonic_table() {
        let curve = Curve::Table(vec![0.0, 0.8, 0.3, 0.6, 1.0]);
        for k in 0..=100 {
            let y = k as f64 / 100.0;
            let x = curve.inverse(y);
            assert!((0.0..=1.0).contains(&x) && !x.is_nan(), "y={y}: x={x}");
            let back = curve.eval(x);
            assert!(back >= y - 1e-9, "y={y}: eval(inverse) = {back}");
        }
        // Running maximum is 0.8 from x = 1/4 on, so 0.5 is reached inside the first segment.
        assert!((curve.inverse(0.5) - 0.15625).abs() < 1e-12);
    }

    #[test]
    fn table_inverse_handles_degenerate_tables() {
        for curve in [
            Curve::Table(vec![]),
            Curve::Table(vec![0.4]),
            Curve::Table(vec![0.4, 0.4]),
        ] {
            for k in 0..=10 {
                let x = curve.inverse(k as f64 / 10.0);
                assert!(x.is_finite() && (0.0..=1.0).contains(&x));
            }
        }
    }

    #[test]
    fn shared_curve_data_is_read_three_times() {
        let blobs = vec![
            curv_gamma(2.0),
            xyz_blob([0.4360747, 0.2225045, 0.0139322]),
            xyz_blob([0.3850649, 0.7168786, 0.0971045]),
            xyz_blob([0.1430804, 0.0606169, 0.7141733]),
            xyz_blob([0.9505, 1.0, 1.0891]),
        ];
        let entries = [
            (*b"rXYZ", 1),
            (*b"gXYZ", 2),
            (*b"bXYZ", 3),
            (*b"rTRC", 0),
            (*b"gTRC", 0),
            (*b"bTRC", 0),
            (*b"wtpt", 4),
        ];
        let p = parse(&assemble(2, b"mntr", &entries, &blobs));
        assert_eq!(
            p.trc,
            [Curve::Gamma(2.0), Curve::Gamma(2.0), Curve::Gamma(2.0)]
        );
    }

    // -- desc, mluc, wtpt, chad --------------------------------------------

    #[test]
    fn v2_desc_is_read_and_cleaned() {
        let mut tags = standard_tags();
        tags.push((*b"desc", desc_v2(b"Panel\x07 one\0")));
        let p = parse(&profile(&tags));
        assert_eq!(p.description.as_deref(), Some("Panel one"));
    }

    #[test]
    fn description_is_capped_at_128_characters() {
        let mut text = vec![b'a'; 200];
        text.push(0);
        let mut tags = standard_tags();
        tags.push((*b"desc", desc_v2(&text)));
        let p = parse(&profile(&tags));
        assert_eq!(p.description.unwrap().chars().count(), 128);
    }

    #[test]
    fn v4_mluc_picks_english_record() {
        let mut tags = standard_tags();
        tags.push((
            *b"desc",
            mluc(&[
                (*b"fr", *b"FR", "Écran"),
                (*b"en", *b"US", "Panel"),
                (*b"de", *b"DE", "Bild"),
            ]),
        ));
        let p = parse(&profile(&tags));
        assert_eq!(p.description.as_deref(), Some("Panel"));
        assert_eq!(p.version, (2, 0));
    }

    #[test]
    fn v4_mluc_falls_back_to_first_record() {
        let mut tags = standard_tags();
        tags.push((*b"desc", mluc(&[(*b"fr", *b"FR", "Écran")])));
        let p = parse(&profile(&tags));
        assert_eq!(p.description.as_deref(), Some("Écran"));
    }

    #[test]
    fn bad_description_is_none_not_an_error() {
        let mut tags = standard_tags();
        tags.push((*b"desc", b"desc\0\0\0\0\xff\xff\xff\xff".to_vec()));
        let p = parse(&profile(&tags));
        assert_eq!(p.description, None);
    }

    #[test]
    fn chad_gives_white_through_its_inverse() {
        // chad maps the display white to D50; its inverse maps D50 to the white.
        let white = [0.9505, 1.0, 1.0891];
        let mut m = [[0.0f64; 3]; 3];
        // Diagonal adaptation from D65 to D50 scaled so that the result is D65-like.
        for (i, row) in m.iter_mut().enumerate() {
            row[i] = white[i] / D50_XYZ[i];
        }
        let mut b = b"sf32\0\0\0\0".to_vec();
        for row in m {
            for v in row {
                b.extend_from_slice(&s15(v));
            }
        }
        let mut tags = standard_tags();
        tags.push((*b"chad", b));
        let p = parse(&profile(&tags));
        let chad = p.chad.expect("chad read");
        assert_eq!(chad.0[0][0], quant(m[0][0]));
        assert!(p.chromaticities().is_some());
    }

    // -- vcgt ----------------------------------------------------------------

    #[test]
    fn vcgt_table_three_channels_two_bytes() {
        let body: Vec<u8> = [0u16, 65535, 65535, 0, 0, 65535, 0, 0, 65535]
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect();
        let mut tags = standard_tags();
        tags.push((*b"vcgt", vcgt_table(3, 3, 2, &body)));
        let p = parse(&profile(&tags));
        match p.vcgt {
            Some(Vcgt::Table([r, g, b])) => {
                assert_eq!(r, vec![0.0, 1.0, 1.0]);
                assert_eq!(g, vec![0.0, 0.0, 1.0]);
                assert_eq!(b, vec![0.0, 0.0, 1.0]);
            }
            other => panic!("unexpected vcgt {other:?}"),
        }
    }

    #[test]
    fn vcgt_table_one_channel_one_byte_is_used_thrice() {
        let mut tags = standard_tags();
        tags.push((*b"vcgt", vcgt_table(1, 3, 1, &[0, 128, 255])));
        let p = parse(&profile(&tags));
        let vcgt = p.vcgt.expect("vcgt read");
        assert_eq!(vcgt.apply([0.5, 0.5, 0.5]), [128.0 / 255.0; 3]);
        assert_eq!(vcgt.apply([2.0, -1.0, 1.0]), [1.0, 0.0, 1.0]);
    }

    #[test]
    fn vcgt_formula_applies_per_channel() {
        let params = [2.2, 0.0, 1.0, 2.0, 0.01, 0.9, 1.8, 0.02, 0.8];
        let mut tags = standard_tags();
        tags.push((*b"vcgt", vcgt_formula(params)));
        let p = parse(&profile(&tags));
        let got = p.vcgt.expect("vcgt read").apply([0.5, 0.5, 0.5]);
        let q = params.map(quant);
        let want = [
            q[1] + (q[2] - q[1]) * 0.5f64.powf(q[0]),
            q[4] + (q[5] - q[4]) * 0.5f64.powf(q[3]),
            q[7] + (q[8] - q[7]) * 0.5f64.powf(q[6]),
        ];
        assert_close3(got, want, 1e-12);
    }

    #[test]
    fn broken_vcgt_is_none_not_an_error() {
        // Two entries per channel promised, but only one byte of body given.
        let mut tags = standard_tags();
        tags.push((*b"vcgt", vcgt_table(3, 2, 2, &[0, 1])));
        let p = parse(&profile(&tags));
        assert!(p.vcgt.is_none());
        // Unknown kind.
        let mut tags = standard_tags();
        tags.push((*b"vcgt", b"vcgt\0\0\0\0\0\0\0\x07".to_vec()));
        assert!(parse(&profile(&tags)).vcgt.is_none());
    }

    #[test]
    fn encode_applies_vcgt_after_curves() {
        let mut tags = standard_tags();
        tags.push((*b"vcgt", vcgt_table(1, 2, 1, &[0, 255])));
        let p = parse(&profile(&tags));
        let plain = parse(&standard_profile());
        let linear = [0.3, 0.6, 0.9];
        assert_close3(p.encode(linear), plain.encode(linear), 1e-12);
    }

    // -- Errors --------------------------------------------------------------

    #[test]
    fn size_errors() {
        assert_eq!(IccProfile::parse(&[]), Err(IccError::Size));
        assert_eq!(IccProfile::parse(&[0u8; 131]), Err(IccError::Size));
        assert_eq!(
            IccProfile::parse(&vec![0u8; MAX_PROFILE_SIZE + 1]),
            Err(IccError::Size)
        );
    }

    #[test]
    fn signature_error() {
        let mut p = standard_profile();
        p[36..40].copy_from_slice(b"xxxx");
        assert_eq!(IccProfile::parse(&p), Err(IccError::Signature));
    }

    #[test]
    fn header_size_errors() {
        let mut too_big = standard_profile();
        let len = too_big.len() as u32;
        too_big[0..4].copy_from_slice(&(len + 1).to_be_bytes());
        assert_eq!(IccProfile::parse(&too_big), Err(IccError::Truncated));

        let mut too_small = standard_profile();
        too_small[0..4].copy_from_slice(&100u32.to_be_bytes());
        assert_eq!(IccProfile::parse(&too_small), Err(IccError::Truncated));
    }

    #[test]
    fn not_rgb_display_errors() {
        let mut prtr = standard_profile();
        prtr[12..16].copy_from_slice(b"prtr");
        assert_eq!(
            IccProfile::parse(&prtr),
            Err(IccError::NotRgbDisplay {
                class: "prtr".into(),
                space: "RGB ".into(),
                pcs: "XYZ ".into(),
            })
        );

        let mut cmyk = standard_profile();
        cmyk[16..20].copy_from_slice(b"CMYK");
        assert_eq!(
            IccProfile::parse(&cmyk),
            Err(IccError::NotRgbDisplay {
                class: "mntr".into(),
                space: "CMYK".into(),
                pcs: "XYZ ".into(),
            })
        );
    }

    #[test]
    fn missing_tags() {
        let mut tags = standard_tags();
        tags.retain(|(s, _)| s != b"gTRC");
        assert_eq!(
            IccProfile::parse(&profile(&tags)),
            Err(IccError::MissingTag("gTRC"))
        );

        let only_a2b0 = profile(&[(*b"A2B0", vec![0; 8])]);
        assert_eq!(IccProfile::parse(&only_a2b0), Err(IccError::LutOnly));
        let only_b2a0 = profile(&[(*b"B2A0", vec![0; 8])]);
        assert_eq!(IccProfile::parse(&only_b2a0), Err(IccError::LutOnly));
        assert_eq!(
            IccProfile::parse(&profile(&[])),
            Err(IccError::MissingTag("rXYZ"))
        );
    }

    #[test]
    fn tag_outside_the_file_is_bad() {
        // rXYZ is the first table entry: its size field sits at 132 + 8.
        let mut p = standard_profile();
        p[140..144].copy_from_slice(&0x00FF_FFFFu32.to_be_bytes());
        assert_eq!(IccProfile::parse(&p), Err(IccError::BadTag("rXYZ")));
    }

    #[test]
    fn tag_offset_overflow_is_bad() {
        let mut p = standard_profile();
        p[136..140].copy_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
        assert_eq!(IccProfile::parse(&p), Err(IccError::BadTag("rXYZ")));
    }

    #[test]
    fn curv_count_beyond_tag_is_bad() {
        let mut tags = standard_tags();
        // Four-entry table claimed in a tag that holds only two entries.
        let mut bad = b"curv\0\0\0\0".to_vec();
        bad.extend_from_slice(&4u32.to_be_bytes());
        bad.extend_from_slice(&[0, 0, 0xff, 0xff]);
        tags[3] = (*b"rTRC", bad);
        assert_eq!(
            IccProfile::parse(&profile(&tags)),
            Err(IccError::BadTag("rTRC"))
        );
    }

    #[test]
    fn zero_colorants_are_degenerate() {
        let mut tags = standard_tags();
        tags[0] = (*b"rXYZ", xyz_blob([0.0; 3]));
        tags[1] = (*b"gXYZ", xyz_blob([0.0; 3]));
        tags[2] = (*b"bXYZ", xyz_blob([0.0; 3]));
        assert_eq!(
            IccProfile::parse(&profile(&tags)),
            Err(IccError::Degenerate)
        );
    }

    #[test]
    fn tag_count_limits_are_bad() {
        let mut too_many = standard_profile();
        too_many[128..132].copy_from_slice(&1025u32.to_be_bytes());
        assert_eq!(
            IccProfile::parse(&too_many),
            Err(IccError::BadTag("tag table"))
        );

        let mut past_end = standard_profile();
        past_end[128..132].copy_from_slice(&500u32.to_be_bytes());
        assert_eq!(
            IccProfile::parse(&past_end),
            Err(IccError::BadTag("tag table"))
        );
    }

    #[test]
    fn error_messages_go_on_from_the_file() {
        let all = [
            IccError::Size,
            IccError::Signature,
            IccError::Truncated,
            IccError::NotRgbDisplay {
                class: "a".into(),
                space: "b".into(),
                pcs: "c".into(),
            },
            IccError::LutOnly,
            IccError::MissingTag("rXYZ"),
            IccError::BadTag("tag table"),
            IccError::BadTag("rTRC"),
            IccError::Degenerate,
        ];
        for e in all {
            let text = e.to_string();
            // read after "the file": no capital, no full stop
            assert!(
                (text.starts_with("is ") || text.starts_with("has ")) && !text.ends_with('.'),
                "{text}"
            );
        }
    }

    // -- Robustness ----------------------------------------------------------

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }
    }

    /// Runs every reader on a parsed profile and asserts that no output is NaN or infinite.
    fn exercise(p: &IccProfile) {
        for s in [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.5, 0.25, 0.75],
            [f64::NAN, 2.0, -1.0],
        ] {
            assert!(all_finite(&p.device_to_xyz(s)));
            assert!(all_finite(&p.xyz_to_device(s)));
            assert!(all_finite(&p.encode(s)));
        }
        if let Some(c) = p.chromaticities() {
            assert!(all_finite(&[
                c.r[0], c.r[1], c.g[0], c.g[1], c.b[0], c.b[1], c.w[0], c.w[1]
            ]));
        }
        for c in p.encode_lut(65) {
            assert!(all_finite(&c));
        }
    }

    #[test]
    fn every_prefix_is_refused_without_panic() {
        let base = standard_profile();
        for n in 0..base.len() {
            assert!(IccProfile::parse(&base[..n]).is_err(), "prefix {n} parsed");
        }
    }

    #[test]
    fn single_byte_mutations_never_panic() {
        let base = standard_profile();
        let mut rng = Lcg(0x5eed_1cc0);
        let mut parsed = 0usize;
        for _ in 0..20_000 {
            let mut bytes = base.clone();
            let idx = rng.next() as usize % bytes.len();
            bytes[idx] = rng.next() as u8;
            if let Ok(p) = IccProfile::parse(&bytes) {
                parsed += 1;
                exercise(&p);
            }
        }
        // Most mutations land in padding or values and still parse; the count is only a sanity check.
        assert!(parsed > 0);
    }
}
