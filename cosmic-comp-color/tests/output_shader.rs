//! Numerical checks of the output shader (`offscreen.frag`) against the
//! pure-Rust reference maths in `cosmic_comp_color::pipeline`.
//!
//! These tests require EGL. Run with `--include-ignored` on a render node
//! or with `HDR_TESTS_SURFACELESS=1` for the software renderer.

mod common;

use common::{Gpu, Uniform, UniformName, UniformType, UniformValue};
use cosmic_comp_color::icc::IccProfile;
use cosmic_comp_color::pipeline::{ICC_SHADER_MODE, IccEncode, OutputSignal, encode_output};
use cosmic_comp_color::primaries::{BT709, BT2020, Chromaticities, rgb_to_rgb};
use cosmic_comp_color::tf::hlg_system_gamma;

const OUTPUT_SHADER: &str = include_str!("../../src/backend/render/shaders/offscreen.frag");

const IDENTITY_GAMUT: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Intermediate primaries for wide-gamut wideness `w` (0 = BT.709, 1 = BT.2020).
fn primaries_for(w: f64) -> Chromaticities {
    BT709.interpolate(&BT2020, w)
}

/// The shader's `gamut_matrix` for wideness `w`: linear P(w) -> BT.2020,
/// column-major, as `HdrParams::gamut_matrix` produces it.
fn gamut_for(w: f64) -> [f32; 9] {
    rgb_to_rgb(&primaries_for(w), &BT2020).to_cols_f32()
}

/// Smithay custom-texture-shader form, pass-through.
const PASSTHROUGH_SHADER: &str = "#version 100
//_DEFINES_
precision highp float;
uniform sampler2D tex;
uniform float alpha;
varying vec2 v_coords;
void main() {
    gl_FragColor = texture2D(tex, v_coords) * alpha;
}
";

/// Every uniform the output shader declares. Passed in every call so GL never
/// keeps a stale value from an earlier draw. `hlg_gamma` follows from the
/// peak, as `HdrParams::hlg_gamma` has it.
fn output_uniforms(
    invert: f32,
    color_mode: f32,
    hdr_mode: f32,
    sdr_nits: f32,
    peak_nits: f32,
) -> [(&'static str, f32); 6] {
    [
        ("invert", invert),
        ("color_mode", color_mode),
        ("hdr_mode", hdr_mode),
        ("sdr_nits", sdr_nits),
        ("peak_nits", peak_nits),
        ("hlg_gamma", hlg_system_gamma(peak_nits as f64) as f32),
    ]
}

/// Runs the output shader with the six scalar uniforms of `output_uniforms`
/// and the given `gamut_matrix`.
fn run_output(
    gpu: &mut Gpu,
    u: [(&str, f32); 6],
    gamut: [f32; 9],
    input: &[[f32; 4]],
) -> Vec<[f32; 4]> {
    let mut names: Vec<UniformName<'static>> = u
        .iter()
        .map(|(n, _)| UniformName::new(n.to_string(), UniformType::_1f))
        .collect();
    let mut values: Vec<Uniform<'static>> = u
        .iter()
        .map(|(n, v)| Uniform::new(n.to_string(), UniformValue::_1f(*v)))
        .collect();
    names.push(UniformName::new(
        "gamut_matrix".to_string(),
        UniformType::Matrix3x3,
    ));
    values.push(Uniform::new(
        "gamut_matrix".to_string(),
        UniformValue::Matrix3x3 {
            matrices: vec![gamut],
            transpose: false,
        },
    ));
    gpu.run_texture_shader_with(OUTPUT_SHADER, &names, &values, input)
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn harness_roundtrip() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    // Exercise the production defaults on a power-of-two row. Numerical
    // tests below isolate shader arithmetic from neighbouring texels.
    gpu.set_filter(smithay::backend::renderer::TextureFilter::Linear);
    let input = [
        [-0.5, 0.0, 0.25, 1.0],
        [1.0, 2.0, 7.5, 1.0],
        [0.1, 0.2, 0.3, 1.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let out = gpu.run_texture_shader(PASSTHROUGH_SHADER, &[], &input);
    assert_eq!(out.len(), input.len());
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
    eprintln!("harness_roundtrip: worst abs diff {worst:e}");
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn sdr_passthrough() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let input: Vec<[f32; 4]> = [0.0f32, 0.01, 0.1, 0.25, 0.5, 0.75, 1.0]
        .iter()
        .flat_map(|&r| [0.0f32, 0.5, 1.0].map(move |g| [r, g, 1.0 - r, 1.0]))
        .collect();
    let u = output_uniforms(0.0, 0.0, 0.0, 203.0, 203.0);
    let out = run_output(&mut gpu, u, IDENTITY_GAMUT, &input);
    let mut worst = 0.0f32;
    for (o, e) in out.iter().zip(input.iter()) {
        for c in 0..3 {
            let d = (o[c] - e[c]).abs();
            worst = worst.max(d);
        }
    }
    eprintln!(
        "sdr_passthrough: worst abs diff {worst:e} over {} texels",
        input.len()
    );
    for (i, (o, e)) in out.iter().zip(input.iter()).enumerate() {
        for c in 0..3 {
            assert!(
                (o[c] - e[c]).abs() <= 1e-3,
                "texel {i} channel {c}: input {} output {}",
                e[c],
                o[c]
            );
        }
    }
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hdr_encode_matches_reference() {
    hdr_encode_check(OutputSignal::Pq, 0.0);
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hdr_encode_matches_reference_wideness_half() {
    hdr_encode_check(OutputSignal::Pq, 0.5);
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hdr_encode_matches_reference_wideness_full() {
    hdr_encode_check(OutputSignal::Pq, 1.0);
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hlg_encode_matches_reference() {
    hdr_encode_check(OutputSignal::Hlg, 0.0);
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hlg_encode_matches_reference_wideness_full() {
    hdr_encode_check(OutputSignal::Hlg, 1.0);
}

/// Shader encode with intermediate primaries P(w) against `encode_output`
/// with the same signal and primaries, over a grid that includes pure
/// primaries, white, values above 1.0 and negative components.
fn hdr_encode_check(signal: OutputSignal, w: f64) {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let primaries = primaries_for(w);
    let gamut = gamut_for(w);

    let levels = [0.0f64, 0.01, 0.1, 0.25, 0.5, 0.75, 1.0];
    let mut inputs: Vec<[f64; 3]> = Vec::new();
    for &r in &levels {
        for &g in &levels {
            for &b in &levels {
                inputs.push([r, g, b]);
            }
        }
    }
    inputs.extend([
        [1.5, 1.5, 1.5],
        [2.5, 2.0, 0.5],
        [4.0, 4.0, 4.0],
        [-0.2, 0.5, 0.1],
        [1.2, -0.1, -0.1],
        [20.0, 20.0, 20.0],
    ]);
    let tex: Vec<[f32; 4]> = inputs
        .iter()
        .map(|i| [i[0] as f32, i[1] as f32, i[2] as f32, 1.0])
        .collect();

    const TOL: f64 = 0.002;
    let mut global_worst = 0.0f64;
    for &(sdr_nits, peak_nits) in &[(200.0f64, 800.0f64), (80.0, 1000.0), (203.0, 400.0)] {
        let u = output_uniforms(
            0.0,
            0.0,
            signal.shader_mode(),
            sdr_nits as f32,
            peak_nits as f32,
        );
        let out = run_output(&mut gpu, u, gamut, &tex);
        assert_eq!(out.len(), inputs.len());

        let mut worst = (0.0f64, 0usize, 0usize);
        for (idx, (o, i)) in out.iter().zip(inputs.iter()).enumerate() {
            let reference = encode_output(signal, *i, sdr_nits, peak_nits, &primaries);
            for c in 0..3 {
                let d = (o[c] as f64 - reference[c]).abs();
                if d > worst.0 {
                    worst = (d, idx, c);
                }
            }
        }
        let (d, idx, c) = worst;
        global_worst = global_worst.max(d);
        eprintln!(
            "hdr_encode_matches_reference {signal:?} sdr={sdr_nits} peak={peak_nits}: worst abs diff {d:e} \
             (input {:?}, channel {c}, shader {:?}, reference {:?})",
            inputs[idx],
            out[idx],
            encode_output(signal, inputs[idx], sdr_nits, peak_nits, &primaries)
        );
        assert!(
            d <= TOL,
            "{signal:?} w={w} sdr={sdr_nits} peak={peak_nits}: worst offender input {:?} channel {c}: shader {} reference {} diff {d}",
            inputs[idx],
            out[idx][c],
            encode_output(signal, inputs[idx], sdr_nits, peak_nits, &primaries)[c]
        );
    }
    eprintln!("hdr_encode_matches_reference: global worst abs diff {global_worst:e}");
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hdr_no_nan() {
    no_nan_check(OutputSignal::Pq);
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn hlg_no_nan() {
    no_nan_check(OutputSignal::Hlg);
}

fn no_nan_check(signal: OutputSignal) {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let input = [[0.0, 0.0, 0.0, 0.0], [0.25, 0.25, 0.25, 0.5]];
    let u = output_uniforms(0.0, 0.0, signal.shader_mode(), 203.0, 400.0);
    let out = run_output(&mut gpu, u, gamut_for(0.0), &input);
    for (i, texel) in out.iter().enumerate() {
        for (c, v) in texel.iter().enumerate() {
            assert!(v.is_finite(), "texel {i} channel {c} not finite: {out:?}");
        }
    }
    assert_eq!(
        &out[0][..3],
        &[0.0, 0.0, 0.0],
        "alpha-0 texel must give rgb == 0, got {:?}",
        out[0]
    );
    eprintln!("no_nan_check {signal:?}: outputs {out:?}");
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn invert_clamps() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let input = [[2.0, 0.5, -1.0, 1.0]];
    let u = output_uniforms(1.0, 0.0, 0.0, 203.0, 203.0);
    let out = run_output(&mut gpu, u, IDENTITY_GAMUT, &input);
    let expected = [0.0f32, 0.5, 1.0, 1.0];
    let mut worst = 0.0f32;
    for c in 0..4 {
        worst = worst.max((out[0][c] - expected[c]).abs());
    }
    eprintln!(
        "invert_clamps: output {:?}, worst abs diff {worst:e}",
        out[0]
    );
    for c in 0..4 {
        assert!(
            (out[0][c] - expected[c]).abs() <= 1e-3,
            "channel {c}: expected {} got {} (all {:?})",
            expected[c],
            out[0][c],
            out[0]
        );
    }
}

/// What a half-float texture holds for `v`.
fn half(v: f64) -> f64 {
    half::f16::from_f64(v).to_f64()
}

/// The ICC stage on every GPU there is, since it asks more of a driver than
/// the rest of the shader: each test profile's conversion against
/// `IccEncode::encode`, which `tests/icc_profiles.rs` holds against the
/// profile's curves and those against lcms2.
#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn icc_encode_matches_reference_on_every_gpu() {
    let _guard = common::lock();
    let source = IccEncode::shader_source(OUTPUT_SHADER);
    assert!(source.contains("#define ICC\n"));

    let levels = [0.0f64, 0.002, 0.01, 0.05, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0];
    let mut inputs: Vec<[f64; 3]> = Vec::new();
    for &r in &levels {
        for &g in &levels {
            for &b in &levels {
                inputs.push([r, g, b].map(half));
            }
        }
    }
    // outside of what the display can show: clipped, not wrapped
    inputs.extend(
        [
            [1.5, 1.5, 1.5],
            [-0.2, 0.5, 0.1],
            [1.2, -0.1, -0.1],
            [20.0, 0.3, 0.0],
        ]
        .map(|i| i.map(half)),
    );
    // every entry of the table, and half-way between each two
    for step in 0..=256 {
        inputs.push([half(step as f64 / 256.0); 3]);
    }
    let tex: Vec<[f32; 4]> = inputs
        .iter()
        .map(|i| [i[0] as f32, i[1] as f32, i[2] as f32, 1.0])
        .collect();

    let names: Vec<UniformName<'static>> = output_uniforms(0.0, 0.0, 0.0, 80.0, 80.0)
        .iter()
        .map(|(n, _)| UniformName::new(n.to_string(), UniformType::_1f))
        .chain(
            ["gamut_matrix", "icc_lut"]
                .map(|n| UniformName::new(n.to_string(), UniformType::Matrix3x3)),
        )
        .collect();

    let nodes = Gpu::on_every_node(|node, gpu| {
        for name in [
            "srgb-v4-para.icc",
            "p3-v2-gamma22.icc",
            "wide-v2-table-vcgt.icc",
            "bt709-v2-linear.icc",
            "p3-v4-para-types.icc",
            "shared-trc-v2.icc",
        ] {
            let path = format!("{}/tests/data/icc/{name}", env!("CARGO_MANIFEST_DIR"));
            let profile = IccProfile::parse(&std::fs::read(path).unwrap()).unwrap();
            let encode = IccEncode::new(&profile, &BT709).unwrap();

            let mut values: Vec<Uniform<'static>> =
                output_uniforms(0.0, 0.0, ICC_SHADER_MODE, 80.0, 80.0)
                    .iter()
                    .map(|(n, v)| Uniform::new(n.to_string(), UniformValue::_1f(*v)))
                    .collect();
            values.push(Uniform::new(
                "gamut_matrix".to_string(),
                UniformValue::Matrix3x3 {
                    matrices: vec![encode.matrix.to_cols_f32()],
                    transpose: false,
                },
            ));
            values.push(Uniform::new(
                "icc_lut".to_string(),
                UniformValue::Matrix3x3 {
                    matrices: encode.lut_uniform(),
                    transpose: false,
                },
            ));
            let out = gpu.run_texture_shader_with(&source, &names, &values, &tex);
            assert_eq!(out.len(), inputs.len());

            // the result is read back as half floats: 5e-4 apart below 1.0
            const TOL: f64 = 1e-3;
            let mut worst = (0.0f64, 0usize, 0usize);
            for (idx, (o, i)) in out.iter().zip(inputs.iter()).enumerate() {
                let reference = encode.encode(*i);
                for c in 0..3 {
                    let d = (o[c] as f64 - reference[c]).abs();
                    if d > worst.0 || !d.is_finite() {
                        worst = (d, idx, c);
                    }
                }
            }
            let (d, idx, c) = worst;
            eprintln!(
                "icc_encode {node} {name}: worst abs diff {d:e} (input {:?}, channel {c})",
                inputs[idx]
            );
            assert!(
                d <= TOL,
                "{node} {name}: input {:?} channel {c}: shader {:?}, reference {:?}",
                inputs[idx],
                out[idx],
                encode.encode(inputs[idx])
            );
        }
    });
    eprintln!("icc_encode: {nodes} render nodes");
}

/// Without its ICC stage the shader is the program it always was: it takes
/// no `icc_lut`, and an output in HDR mode is not touched by any of this.
#[test]
fn the_plain_program_has_no_icc_stage() {
    assert!(!OUTPUT_SHADER.contains("#define ICC"));
    let stage = OUTPUT_SHADER
        .split("#if defined(ICC)")
        .nth(1)
        .and_then(|rest| rest.split("#endif").next())
        .expect("the ICC stage is between its own #if and #endif");
    assert!(stage.contains("uniform mat3 icc_lut["));
    assert!(stage.contains(&format!(
        "icc_lut[{}]",
        cosmic_comp_color::pipeline::ICC_LUT_MATRICES
    )));
    assert!(stage.contains(&format!(
        "* {}.0;",
        cosmic_comp_color::pipeline::ICC_LUT_POINTS - 1
    )));
}
