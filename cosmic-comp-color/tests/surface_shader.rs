//! Numerical checks of the colour-decode stage of `clipped_surface.frag` against
//! the pure-Rust reference `cosmic_comp_color::pipeline::decode_surface`, plus
//! pass-through and clipping checks of the same shader.
//!
//! These tests require EGL. Run with `--include-ignored` on a render node
//! or with `HDR_TESTS_SURFACELESS=1` for the software renderer.

mod common;

use common::{Gpu, Uniform, UniformName, UniformType, UniformValue};
use cosmic_comp_color::description::ImageDescription;
use cosmic_comp_color::pipeline::{SurfaceDecode, decode_surface};
use cosmic_comp_color::primaries::{ADOBE_RGB, BT709, BT2020, DCI_P3, DISPLAY_P3, PAL};
use cosmic_comp_color::shader::DecodeUniforms;
use cosmic_comp_color::tf::TransferFunction;
use half::f16;

const SHADER: &str = include_str!("../../src/backend/render/shaders/clipped_surface.frag");

const IDENTITY: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Target (dst_sdr_nits, dst_peak_nits) pairs.
const TARGETS: [(f64, f64); 5] = [
    (200.0, 800.0),
    (80.0, 1000.0),
    (203.0, 400.0),
    (80.0, 80.0),
    (250.0, 250.0),
];

const COLOUR_TYPES: [UniformType; 8] = [
    UniformType::_1f,
    UniformType::_1f,
    UniformType::_1f,
    UniformType::Matrix3x3,
    UniformType::_1f,
    UniformType::_1f,
    UniformType::_1f,
    UniformType::_1f,
];

/// Rounds through half precision, as the RGBA16F input texture does.
fn q(x: f32) -> f32 {
    f16::from_f32(x).to_f32()
}

/// Every uniform the shader declares, for a draw of `width` texels with the
/// given `input_to_geo` (column-major).
fn uniform_lists(
    d: &DecodeUniforms,
    width: usize,
    input_to_geo: [f32; 9],
) -> (Vec<UniformName<'static>>, Vec<Uniform<'static>>) {
    let mut names = vec![
        UniformName::new("geo_size", UniformType::_2f),
        UniformName::new("corner_radius", UniformType::_4f),
        UniformName::new("input_to_geo", UniformType::Matrix3x3),
        UniformName::new("noise", UniformType::_1f),
    ];
    let mut values = vec![
        Uniform::new("geo_size", UniformValue::_2f(width as f32, 1.0)),
        Uniform::new("corner_radius", UniformValue::_4f(0.0, 0.0, 0.0, 0.0)),
        Uniform::new(
            "input_to_geo",
            UniformValue::Matrix3x3 {
                matrices: vec![input_to_geo],
                transpose: false,
            },
        ),
        Uniform::new("noise", UniformValue::_1f(0.0)),
    ];
    let colour_values = [
        UniformValue::_1f(d.tf),
        UniformValue::_1f(d.gamma),
        UniformValue::_1f(d.scale),
        UniformValue::Matrix3x3 {
            matrices: vec![d.matrix],
            transpose: false,
        },
        UniformValue::_1f(d.dst_sdr),
        UniformValue::_1f(d.src_peak),
        UniformValue::_1f(d.dst_peak),
        UniformValue::_1f(d.black),
    ];
    for ((name, ty), value) in DecodeUniforms::NAMES
        .iter()
        .zip(COLOUR_TYPES)
        .zip(colour_values)
    {
        names.push(UniformName::new(*name, ty));
        values.push(Uniform::new(*name, value));
    }
    (names, values)
}

/// One draw of `input` through the decode stage configured by `d`.
fn run(gpu: &mut Gpu, d: &DecodeUniforms, input: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let (names, values) = uniform_lists(d, input.len(), IDENTITY);
    gpu.run_texture_shader_with(SHADER, &names, &values, input)
}

/// All r, g, b combinations of `levels`.
fn grid(levels: &[f32]) -> Vec<[f32; 3]> {
    let mut v = Vec::with_capacity(levels.len().pow(3));
    for &r in levels {
        for &g in levels {
            for &b in levels {
                v.push([r, g, b]);
            }
        }
    }
    v
}

/// Accumulates comparisons against the reference for one test.
struct Report {
    name: &'static str,
    texels: usize,
    worst: f64,
    worst_at: String,
    failures: Vec<String>,
}

impl Report {
    fn new(name: &'static str) -> Self {
        Report {
            name,
            texels: 0,
            worst: 0.0,
            worst_at: String::from("none"),
            failures: Vec::new(),
        }
    }

    /// Checks the RGB channels of one texel against `reference`, with the
    /// tolerance `0.002 + 0.002 * |reference|`.
    fn check_rgb(&mut self, case: &str, input: [f32; 4], shader: [f32; 4], reference: [f64; 3]) {
        self.texels += 1;
        for c in 0..3 {
            self.check_one(case, input, c, shader[c] as f64, reference[c]);
        }
    }

    fn check_one(&mut self, case: &str, input: [f32; 4], c: usize, got: f64, want: f64) {
        let diff = (got - want).abs();
        let tol = 0.002 + 0.002 * want.abs();
        if diff > self.worst {
            self.worst = diff;
            self.worst_at = format!(
                "input {input:?}, channel {c}, shader {got}, reference {want}, case {case}"
            );
        }
        if !diff.is_finite() || diff > tol {
            self.failures.push(format!(
                "{case}: input {input:?} channel {c}: shader {got} reference {want} diff {diff:e} tol {tol:e}"
            ));
        }
    }

    fn finish(self) {
        eprintln!(
            "{}: {} texels, worst abs diff {:e} ({})",
            self.name, self.texels, self.worst, self.worst_at
        );
        assert!(
            self.failures.is_empty(),
            "{}: {} channel(s) out of tolerance, first ones:\n{}",
            self.name,
            self.failures.len(),
            self.failures
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// Runs `inputs` (rgb, alpha 1) through the stage and compares every texel
/// with `decode_surface` on the half-float-quantised input.
fn run_grid(
    gpu: &mut Gpu,
    rep: &mut Report,
    case: &str,
    content: &SurfaceDecode,
    dst_sdr: f64,
    dst_peak: f64,
    inputs: &[[f32; 3]],
) {
    let u = DecodeUniforms::new(content, dst_sdr, dst_peak, &BT709);
    let texels: Vec<[f32; 4]> = inputs.iter().map(|e| [e[0], e[1], e[2], 1.0]).collect();
    let out = run(gpu, &u, &texels);
    assert_eq!(out.len(), texels.len());
    for (t, o) in texels.iter().zip(&out) {
        let eq = [q(t[0]) as f64, q(t[1]) as f64, q(t[2]) as f64];
        let reference = decode_surface(eq, content, dst_sdr, dst_peak, &BT709);
        rep.check_rgb(case, *t, *o, reference);
    }
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn stage_off_is_passthrough() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let input = [
        [-0.5, 0.0, 0.25, 1.0],
        [1.0, 2.0, 7.5, 1.0],
        [0.1, 0.2, 0.3, 1.0],
    ];
    let out = run(&mut gpu, &DecodeUniforms::OFF, &input);
    let mut worst = 0.0f32;
    for (i, (o, e)) in out.iter().zip(input.iter()).enumerate() {
        for c in 0..4 {
            let d = (o[c] - e[c]).abs();
            worst = worst.max(d);
            assert!(
                d <= 1e-3,
                "texel {i} channel {c}: input {} output {} (diff {d})\nall outputs: {out:?}",
                e[c],
                o[c]
            );
        }
    }
    eprintln!("stage_off_is_passthrough: worst abs diff {worst:e}");
}

fn decode_contents() -> Vec<(&'static str, SurfaceDecode)> {
    vec![
        ("HDR10", SurfaceDecode::HDR10),
        (
            "PQ BT2020 black 0.2 (SDR video from mpv)",
            SurfaceDecode {
                peak_nits: 203.0,
                black_nits: 0.2,
                ..SurfaceDecode::HDR10
            },
        ),
        (
            "PQ BT2020 10000/203/4000",
            SurfaceDecode {
                tf: TransferFunction::St2084Pq,
                primaries: BT2020,
                max_nits: 10000.0,
                ref_nits: 203.0,
                peak_nits: 4000.0,
                black_nits: 0.0,
            },
        ),
        (
            "hdr_output(200, 800)",
            ImageDescription::hdr_output(200.0, 800.0).decode(),
        ),
        (
            "HLG BT2020 1000/203/1000",
            SurfaceDecode {
                tf: TransferFunction::Hlg,
                primaries: BT2020,
                max_nits: 1000.0,
                ref_nits: 203.0,
                peak_nits: 1000.0,
                black_nits: 0.0,
            },
        ),
        (
            "sRGB DISPLAY_P3 80/80/80",
            SurfaceDecode {
                tf: TransferFunction::Srgb,
                primaries: DISPLAY_P3,
                max_nits: 80.0,
                ref_nits: 80.0,
                peak_nits: 80.0,
                black_nits: 0.0,
            },
        ),
        (
            "Gamma22 ADOBE_RGB 80/80/80",
            SurfaceDecode {
                tf: TransferFunction::Gamma22,
                primaries: ADOBE_RGB,
                max_nits: 80.0,
                ref_nits: 80.0,
                peak_nits: 80.0,
                black_nits: 0.0,
            },
        ),
        (
            "Power(2.6) DCI_P3 48/48/48",
            SurfaceDecode {
                tf: TransferFunction::Power(2.6),
                primaries: DCI_P3,
                max_nits: 48.0,
                ref_nits: 48.0,
                peak_nits: 48.0,
                black_nits: 0.0,
            },
        ),
        (
            "Bt1886 BT709 100/100/100",
            SurfaceDecode {
                tf: TransferFunction::Bt1886,
                primaries: BT709,
                max_nits: 100.0,
                ref_nits: 100.0,
                peak_nits: 100.0,
                black_nits: 0.0,
            },
        ),
        (
            "Gamma28 PAL 80/80/80",
            SurfaceDecode {
                tf: TransferFunction::Gamma28,
                primaries: PAL,
                max_nits: 80.0,
                ref_nits: 80.0,
                peak_nits: 80.0,
                black_nits: 0.0,
            },
        ),
    ]
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn decode_matches_reference() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let inputs = grid(&[0.0, 0.02, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0]);
    let mut rep = Report::new("decode_matches_reference");
    for (label, content) in decode_contents() {
        for (dst_sdr, dst_peak) in TARGETS {
            let case = format!("{label} -> sdr {dst_sdr} peak {dst_peak}");
            run_grid(
                &mut gpu, &mut rep, &case, &content, dst_sdr, dst_peak, &inputs,
            );
        }
    }
    rep.finish();
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn scrgb_matches_reference() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let inputs = grid(&[-0.5, 0.0, 0.1, 0.5, 1.0, 2.5, 6.0]);
    let content = ImageDescription::windows_scrgb().decode();
    let mut rep = Report::new("scrgb_matches_reference");
    for (dst_sdr, dst_peak) in TARGETS {
        let case = format!("windows_scrgb -> sdr {dst_sdr} peak {dst_peak}");
        run_grid(
            &mut gpu, &mut rep, &case, &content, dst_sdr, dst_peak, &inputs,
        );
    }
    rep.finish();
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn sdr_target_never_exceeds_white() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let u = DecodeUniforms::new(&SurfaceDecode::HDR10, 80.0, 80.0, &BT709);
    let levels: Vec<f32> = (0..=20).map(|i| i as f32 * 0.05).collect();
    let texels: Vec<[f32; 4]> = levels.iter().map(|&c| [c, c, c, 1.0]).collect();
    let out = run(&mut gpu, &u, &texels);

    let mut max_value = f64::NEG_INFINITY;
    let mut worst_drop = 0.0f64;
    for (i, o) in out.iter().enumerate() {
        for c in 0..3 {
            let v = o[c] as f64;
            max_value = max_value.max(v);
            assert!(
                v <= 1.0 + 0.004,
                "grey {:?}: channel {c} = {v} exceeds SDR white",
                texels[i]
            );
            if i > 0 {
                let drop = out[i - 1][c] as f64 - v;
                worst_drop = worst_drop.max(drop);
                assert!(
                    drop <= 0.002,
                    "grey {:?} -> {:?}: channel {c} decreased from {} to {v}",
                    texels[i - 1],
                    texels[i],
                    out[i - 1][c]
                );
            }
        }
    }
    eprintln!(
        "sdr_target_never_exceeds_white: max output {max_value:e}, largest decrease between steps {worst_drop:e}"
    );
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn premultiplied_alpha() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let content = SurfaceDecode::HDR10;
    let u = DecodeUniforms::new(&content, 200.0, 800.0, &BT709);
    let encoded: [[f32; 3]; 2] = [[0.6, 0.2, 0.1], [0.75, 0.75, 0.75]];
    let alpha = 0.5f32;
    let mut rep = Report::new("premultiplied_alpha");
    for e in encoded {
        let texel = [e[0] * alpha, e[1] * alpha, e[2] * alpha, alpha];
        let out = run(&mut gpu, &u, &[texel]);
        let o = out[0];
        let eq = [
            (q(texel[0]) / q(alpha)) as f64,
            (q(texel[1]) / q(alpha)) as f64,
            (q(texel[2]) / q(alpha)) as f64,
        ];
        let reference =
            decode_surface(eq, &content, 200.0, 800.0, &BT709).map(|c| c * alpha as f64);
        let case = format!("premultiplied e {e:?} alpha {alpha}");
        rep.check_rgb(&case, texel, o, reference);
        rep.check_one(&case, texel, 3, o[3] as f64, alpha as f64);
    }
    rep.finish();
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn zero_alpha_and_finite() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let u = DecodeUniforms::new(&SurfaceDecode::HDR10, 200.0, 800.0, &BT709);
    let input = [
        [0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0, 1.0],
        [1e-4, 0.0, 0.0, 1.0],
    ];
    let out = run(&mut gpu, &u, &input);
    assert_eq!(
        out[0], [0.0; 4],
        "zero-alpha texel must read back as zeros, got {:?}",
        out[0]
    );
    for (i, texel) in out.iter().enumerate() {
        for (c, v) in texel.iter().enumerate() {
            assert!(
                v.is_finite(),
                "HDR10 texel {i} channel {c} not finite: {out:?}"
            );
        }
    }

    let scrgb = ImageDescription::windows_scrgb().decode();
    let u = DecodeUniforms::new(&scrgb, 200.0, 800.0, &BT709);
    let out = run(&mut gpu, &u, &[[-1.0, 20.0, 0.0, 1.0]]);
    for (c, v) in out[0].iter().enumerate() {
        assert!(v.is_finite(), "scRGB channel {c} not finite: {:?}", out[0]);
    }
    eprintln!("zero_alpha_and_finite: scRGB output {out:?}");
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn clipping_still_works() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let texel = [[0.5, 0.5, 0.5, 1.0]];

    let (names, values) = uniform_lists(&DecodeUniforms::OFF, 1, IDENTITY);
    let out = gpu.run_texture_shader_with(SHADER, &names, &values, &texel);
    for c in 0..4 {
        assert!(
            (out[0][c] - texel[0][c]).abs() <= 1e-3,
            "identity input_to_geo: channel {c} got {} (all {out:?})",
            out[0][c]
        );
    }

    // Column-major translation by +2 in x: column 2 = (2, 0, 1), index 6.
    let shifted: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 1.0];
    let (names, values) = uniform_lists(&DecodeUniforms::OFF, 1, shifted);
    let out = gpu.run_texture_shader_with(SHADER, &names, &values, &texel);
    assert_eq!(
        out[0], [0.0; 4],
        "texel shifted outside the geometry must be clipped, got {out:?}"
    );
    eprintln!(
        "clipping_still_works: identity {:?}, shifted {:?}",
        texel[0], out[0]
    );
}
