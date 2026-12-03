//! The ICC reader against LittleCMS.
//!
//! `tests/data/icc/make.py` writes small display profiles of every kind the
//! reader takes and asks lcms2 (`transicc`) what colours they give; the
//! answers are in `reference.txt`. Here the same profiles go through the Rust
//! reader and have to give the same colours. Three implementations that do
//! not share code meet: the Python that writes the bytes, the Rust that reads
//! them, and lcms2.
//!
//! `reference-system.txt` has lcms2's answers for three profiles that
//! Ghostscript installs. They are checked when the files are there and still
//! have the checksum the answers were made for, and skipped with a line
//! otherwise.

use std::{fs, path::PathBuf, process::Command};

use cosmic_comp_color::{
    Rgb,
    icc::{IccError, IccProfile},
    pipeline::{ICC_LUT_MATRICES, ICC_LUT_POINTS, IccEncode},
    primaries::{BT709, Chromaticities},
};

fn data(name: &str) -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "tests/data/icc", name]
        .iter()
        .collect()
}

fn profile(name: &str) -> IccProfile {
    let bytes = fs::read(data(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
    IccProfile::parse(&bytes).unwrap_or_else(|err| panic!("{name}: {err}"))
}

const FIXTURES: [&str; 6] = [
    "srgb-v4-para.icc",
    "p3-v2-gamma22.icc",
    "wide-v2-table-vcgt.icc",
    "bt709-v2-linear.icc",
    "p3-v4-para-types.icc",
    "shared-trc-v2.icc",
];

/// One line of a reference file: its kind, the profiles it names, its numbers.
struct Line {
    kind: String,
    names: Vec<String>,
    numbers: Vec<f64>,
}

fn lines(file: &str) -> Vec<Line> {
    let text = fs::read_to_string(data(file)).unwrap();
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            let mut words = line.split_whitespace();
            let kind = words.next().unwrap().to_string();
            let (mut names, mut numbers) = (Vec::new(), Vec::new());
            for word in words {
                match word.parse::<f64>() {
                    Ok(number) if !names.is_empty() => numbers.push(number),
                    _ => names.push(word.to_string()),
                }
            }
            Line {
                kind,
                names,
                numbers,
            }
        })
        .collect()
}

fn triple(numbers: &[f64], at: usize) -> [f64; 3] {
    [numbers[at], numbers[at + 1], numbers[at + 2]]
}

fn worst(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f64::max)
}

/// The light a device signal stands for, per channel. Signals are compared
/// as this: near black the curves backwards are so steep that the fourth
/// decimal `transicc` prints decides the third decimal of the signal.
fn light(profile: &IccProfile, signal: Rgb) -> Rgb {
    std::array::from_fn(|i| profile.trc[i].eval(signal[i]))
}

/// How far the Rust reader may be from lcms2, as light (0..1).
///
/// `transicc` prints four decimals of 0..100 and of 0..255, which is 1e-6 and
/// 4e-7 here; lcms2 reads a sampled curve through 16-bit steps and turns one
/// around through a table of 4096, which is where the rest goes.
struct Tolerance {
    forward: f64,
    inverse: f64,
}

fn tolerance(profile: &IccProfile) -> Tolerance {
    use cosmic_comp_color::icc::Curve;
    if profile
        .trc
        .iter()
        .any(|curve| matches!(curve, Curve::Table(_)))
    {
        Tolerance {
            forward: 5e-5,
            inverse: 5e-4,
        }
    } else {
        Tolerance {
            forward: 3e-6,
            inverse: 2e-5,
        }
    }
}

/// Checks the `fwd` and `inv` lines of `file` that name `name` against
/// `profile` and returns how many there were.
fn check_forward_and_inverse(all: &[Line], name: &str, profile: &IccProfile) -> usize {
    let tolerance = tolerance(profile);
    let (mut count, mut worst_forward, mut worst_inverse) = (0, 0.0f64, 0.0f64);
    for line in all.iter().filter(|line| line.names[0] == name) {
        match line.kind.as_str() {
            "fwd" => {
                let (signal, xyz) = (triple(&line.numbers, 0), triple(&line.numbers, 3));
                let off = worst(profile.device_to_xyz(signal), xyz);
                assert!(
                    off <= tolerance.forward,
                    "{name}: {signal:?} gives {:?}, lcms2 {xyz:?}",
                    profile.device_to_xyz(signal)
                );
                worst_forward = worst_forward.max(off);
            }
            "inv" => {
                let (xyz, signal) = (triple(&line.numbers, 0), triple(&line.numbers, 3));
                let mine = profile.xyz_to_device(xyz);
                let off = worst(light(profile, mine), light(profile, signal));
                assert!(
                    off <= tolerance.inverse,
                    "{name}: {xyz:?} gives {mine:?}, lcms2 {signal:?} (as light {off:e} apart)"
                );
                worst_inverse = worst_inverse.max(off);
            }
            _ => continue,
        }
        count += 1;
    }
    println!("{name}: forward within {worst_forward:.1e}, backwards within {worst_inverse:.1e}");
    count
}

#[test]
fn the_fixtures_give_the_colours_lcms2_gives() {
    let all = lines("reference.txt");
    for name in FIXTURES {
        if name == "bt709-v2-linear.icc" {
            continue; // the source of the link lines only
        }
        let profile = profile(name);
        assert_eq!(
            check_forward_and_inverse(&all, name, &profile),
            48,
            "{name}"
        );
    }
}

/// A linear BT.709 colour through to a display's signal: what the output
/// conversion is for, without the calibration (which lcms2 does not apply).
#[test]
fn the_output_matrix_links_profiles_the_way_lcms2_does() {
    let all = lines("reference.txt");
    let source = profile("bt709-v2-linear.icc");
    for name in FIXTURES {
        let target = profile(name);
        let encode = IccEncode::new(&target, &BT709).expect(name);
        let (mut count, mut worst_seen) = (0, 0.0f64);
        for line in all
            .iter()
            .filter(|line| line.kind == "link" && line.names[1] == name)
        {
            let (linear, signal) = (triple(&line.numbers, 0), triple(&line.numbers, 3));
            let expected = light(&target, signal);
            // the reader's own two profiles, as lcms2 was given them
            let through_profiles = target.xyz_to_device(source.device_to_xyz(linear));
            // the matrix the shader gets, from the exact BT.709 primaries,
            // and the curves backwards
            let device = encode.matrix.mul_vec(linear);
            let through_matrix: Rgb = std::array::from_fn(|i| target.trc[i].inverse(device[i]));
            for (what, got) in [
                ("profiles", light(&target, through_profiles)),
                ("matrix", light(&target, through_matrix)),
            ] {
                let off = worst(got, expected);
                assert!(
                    off <= 1e-4,
                    "{name}, {what}: {linear:?} gives light {got:?}, lcms2 {expected:?}"
                );
                worst_seen = worst_seen.max(off);
            }
            count += 1;
        }
        if name != "bt709-v2-linear.icc" {
            assert_eq!(count, 16, "{name}");
            println!("{name}: linked within {worst_seen:.1e}");
        }
    }
}

#[test]
fn the_calibration_is_what_the_file_holds() {
    let all = lines("reference.txt");
    let mut count = 0;
    for line in all.iter().filter(|line| line.kind == "vcgt") {
        let profile = profile(&line.names[0]);
        let vcgt = profile.vcgt.as_ref().expect("a vcgt");
        let x = line.numbers[0];
        let off = worst(vcgt.apply([x, x, x]), triple(&line.numbers, 1));
        assert!(off <= 1e-7, "{}: at {x} off by {off:e}", line.names[0]);
        count += 1;
    }
    assert_eq!(count, 33);
    for name in [
        "srgb-v4-para.icc",
        "p3-v2-gamma22.icc",
        "bt709-v2-linear.icc",
    ] {
        assert!(profile(name).vcgt.is_none(), "{name}");
    }
}

#[test]
fn descriptions_and_versions_are_read() {
    for (name, description, version) in [
        ("srgb-v4-para.icc", "Test sRGB v4", (4, 3)),
        ("p3-v2-gamma22.icc", "Test P3 gamma 2.2", (2, 4)),
        ("wide-v2-table-vcgt.icc", "Test wide table", (2, 4)),
        ("bt709-v2-linear.icc", "Test linear BT.709", (2, 4)),
        ("p3-v4-para-types.icc", "Test P3 parametric", (4, 3)),
        ("shared-trc-v2.icc", "Test shared curve", (2, 4)),
    ] {
        let profile = profile(name);
        assert_eq!(profile.description.as_deref(), Some(description), "{name}");
        assert_eq!(profile.version, version, "{name}");
    }
}

/// What clients are told the display's primaries are: the ones the profile
/// was made from, whether it says how its white was adapted ('chad', v4) or
/// only names it ('wtpt', v2).
#[test]
fn primaries_come_back_out_of_the_adapted_colorants() {
    const P3: Chromaticities = Chromaticities {
        r: [0.680, 0.320],
        g: [0.265, 0.690],
        b: [0.150, 0.060],
        w: [0.3127, 0.3290],
    };
    const ADOBE: Chromaticities = Chromaticities {
        g: [0.21, 0.71],
        ..BT709
    };
    for (name, expected) in [
        ("srgb-v4-para.icc", BT709),
        ("p3-v2-gamma22.icc", P3),
        ("wide-v2-table-vcgt.icc", ADOBE),
        ("bt709-v2-linear.icc", BT709),
        ("p3-v4-para-types.icc", P3),
        ("shared-trc-v2.icc", BT709),
    ] {
        let got = profile(name).chromaticities().expect(name);
        for (which, got, expected) in [
            ("red", got.r, expected.r),
            ("green", got.g, expected.g),
            ("blue", got.b, expected.b),
            ("white", got.w, expected.w),
        ] {
            assert!(
                (got[0] - expected[0]).abs() <= 5e-4 && (got[1] - expected[1]).abs() <= 5e-4,
                "{name}: {which} is {got:?}, made from {expected:?}"
            );
        }
    }
}

/// A client that draws in the primaries it was told reaches the display's
/// own: told primaries -> intermediate -> display is no conversion at all.
#[test]
fn what_clients_are_told_round_trips_to_the_display() {
    use cosmic_comp_color::primaries::rgb_to_rgb;
    for name in FIXTURES {
        let encode = IccEncode::new(&profile(name), &BT709).expect(name);
        let round_trip = encode.matrix.mul(&rgb_to_rgb(&encode.primaries, &BT709));
        for row in 0..3 {
            for col in 0..3 {
                let expected = if row == col { 1.0 } else { 0.0 };
                assert!(
                    (round_trip.0[row][col] - expected).abs() <= 5e-5,
                    "{name}: {round_trip:?}"
                );
            }
        }
    }
}

#[test]
fn files_that_are_not_display_matrix_profiles_are_refused() {
    let parse = |name: &str| IccProfile::parse(&fs::read(data(name)).unwrap());
    assert!(matches!(
        parse("invalid-cmyk.icc"),
        Err(IccError::NotRgbDisplay { .. })
    ));
    assert_eq!(parse("invalid-lut-only.icc"), Err(IccError::LutOnly));
    assert_eq!(
        parse("invalid-tag-out-of-bounds.icc"),
        Err(IccError::BadTag("rXYZ"))
    );
    assert_eq!(parse("invalid-truncated.icc"), Err(IccError::Truncated));
    // lcms2 takes this one; a size field that names more than the file has
    // is refused here
    assert_eq!(parse("invalid-size-field.icc"), Err(IccError::Truncated));
}

/// The shader's table against the profile's curves themselves, in steps of a
/// 10-bit signal. Colours with a channel inside the table's first `skip`
/// intervals (and not at zero) are left out.
fn table_error(profile: &IccProfile, encode: &IccEncode, skip: usize) -> f64 {
    let first = (skip as f64 / (ICC_LUT_POINTS - 1) as f64).powf(2.2);
    let mut worst_seen = 0.0f64;
    let mut check = |i: Rgb| {
        let lin = i.map(|c| c.signum() * c.abs().powf(2.2));
        let device = encode.matrix.mul_vec(lin);
        if device.iter().any(|&c| c > 0.0 && c < first) {
            return;
        }
        let exact = profile.encode(device);
        worst_seen = worst_seen.max(worst(encode.encode(i), exact) * 1023.0);
    };
    for step in 0..=4096 {
        let v = step as f64 / 4096.0;
        check([v, v, v]);
        check([v, 0.0, 0.0]);
        check([0.0, v, 1.0 - v]);
        check([1.0 - v, v * v, v]);
    }
    worst_seen
}

#[test]
fn the_shaders_table_stays_within_a_step_of_the_curves() {
    for (name, steps) in [
        // the sRGB curve, whose two pieces meet at an angle, and gamma 2.2,
        // for which the table is a straight line
        ("srgb-v4-para.icc", 0.2),
        ("p3-v2-gamma22.icc", 0.01),
        ("bt709-v2-linear.icc", 0.05),
        // The sRGB curve as 1024 samples, with a calibration of 256 8-bit
        // entries on top. Those entries are each up to two steps of 10 bit
        // off their curve, to one side and the other, and a table of half
        // as many points draws through that instead of following it.
        ("shared-trc-v2.icc", 2.5),
    ] {
        let profile = profile(name);
        let encode = IccEncode::new(&profile, &BT709).expect(name);
        let off = table_error(&profile, &encode, 0);
        println!("{name}: the table is within {off:.3} steps of 10 bit");
        assert!(off <= steps, "{name}: {off} steps");
    }

    // Power curves as 256 samples of 16 bit: the first samples are 0, 0, 1,
    // 2, 5, so the curve backwards jumps from signal 0 to 1/255 right above
    // black and goes on in corners, where the table draws a ramp (the better
    // picture of the two). From 5 % of signal on it follows.
    let wide = profile("wide-v2-table-vcgt.icc");
    let encode = IccEncode::new(&wide, &BT709).unwrap();
    let (all, above) = (
        table_error(&wide, &encode, 0),
        table_error(&wide, &encode, 6),
    );
    println!(
        "wide-v2-table-vcgt.icc: the table is within {all:.3} steps of 10 bit, {above:.3} from its seventh entry on"
    );
    assert!(all <= 4.1 && above <= 0.25, "{all}, {above}");

    // Curves no display has (three different kinds, one of them with black
    // lifted to 0.6 % so that a stretch of signal means nothing): the table
    // rounds the corner off. Only that nothing goes badly wrong is asked.
    let odd = profile("p3-v4-para-types.icc");
    let encode = IccEncode::new(&odd, &BT709).unwrap();
    let off = table_error(&odd, &encode, 0);
    println!("p3-v4-para-types.icc: the table is within {off:.3} steps of 10 bit");
    assert!(off <= 32.0, "{off} steps");
}

#[test]
fn the_table_fills_the_shaders_uniform() {
    let encode = IccEncode::new(&profile("wide-v2-table-vcgt.icc"), &BT709).unwrap();
    assert_eq!(encode.lut.len(), ICC_LUT_POINTS);
    let uniform = encode.lut_uniform();
    assert_eq!(uniform.len(), ICC_LUT_MATRICES);
    const { assert!(3 * ICC_LUT_MATRICES >= ICC_LUT_POINTS) };
    for k in 0..3 * ICC_LUT_MATRICES {
        let entry = encode.lut[k.min(ICC_LUT_POINTS - 1)];
        for channel in 0..3 {
            // column k % 3 of matrix k / 3, column-major
            assert_eq!(uniform[k / 3][3 * (k % 3) + channel], entry[channel] as f32);
        }
    }
}

fn sha256(path: &str) -> Option<String> {
    let output = Command::new("sha256sum").arg(path).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output
        .status
        .success()
        .then(|| text.split_whitespace().next().map(str::to_string))?
}

#[test]
fn installed_profiles_give_the_colours_lcms2_gives() {
    let all = lines("reference-system.txt");
    let mut checked = 0;
    for line in all.iter().filter(|line| line.kind == "sha256") {
        let (path, digest) = (&line.names[0], &line.names[1]);
        match sha256(path) {
            Some(found) if found == *digest => {}
            Some(_) => {
                println!("skipped {path}: not the file the reference values were made for");
                continue;
            }
            None => {
                println!("skipped {path}: not installed");
                continue;
            }
        }
        let bytes = fs::read(path).unwrap();
        let profile = IccProfile::parse(&bytes).unwrap_or_else(|err| panic!("{path}: {err}"));
        assert_eq!(
            check_forward_and_inverse(&all, path, &profile),
            48,
            "{path}"
        );
        let encode = IccEncode::new(&profile, &BT709).expect(path);
        let off = table_error(&profile, &encode, 0);
        println!("{path}: the table is within {off:.3} steps of 10 bit");
        assert!(off <= 0.5, "{path}: {off} steps");
        assert!(encode.legible(), "{path}");
        checked += 1;
    }
    println!("{checked} installed profiles checked");
}

#[test]
fn a_profile_that_would_leave_the_screen_unreadable_is_told_apart() {
    for name in FIXTURES {
        let encode = IccEncode::new(&profile(name), &BT709).expect(name);
        assert!(encode.legible(), "{name}");
    }
    let mut dark = IccEncode::new(&profile("srgb-v4-para.icc"), &BT709).unwrap();
    for entry in &mut dark.lut {
        *entry = entry.map(|c| c * 0.4);
    }
    assert!(!dark.legible());
    let mut flat = IccEncode::new(&profile("srgb-v4-para.icc"), &BT709).unwrap();
    for entry in &mut flat.lut[1..] {
        *entry = [1.0; 3];
    }
    assert!(!flat.legible());
}
