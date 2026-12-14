//! Numerical checks of the capture shader (`capture.frag`) against the
//! pure-Rust reference `cosmic_comp_color::pipeline::capture_roll_off`.
//!
//! These tests require EGL. Run with `--include-ignored` on a render node
//! or with `HDR_TESTS_SURFACELESS=1` for the software renderer.

mod common;

use common::Gpu;
use cosmic_comp_color::pipeline::capture_roll_off;

const SHADER: &str = include_str!("../../src/backend/render/shaders/capture.frag");

/// (sdr_nits, peak_nits) of the output.
const OUTPUTS: [(f64, f64); 5] = [
    (200.0, 700.0),
    (80.0, 1000.0),
    (203.0, 400.0),
    (100.0, 4000.0),
    (250.0, 250.0),
];

fn run(gpu: &mut Gpu, sdr: f64, peak: f64, input: &[[f32; 4]]) -> Vec<[f32; 4]> {
    gpu.run_texture_shader(
        SHADER,
        &[("sdr_nits", sdr as f32), ("peak_nits", peak as f32)],
        input,
    )
}

/// A texel as the half-float texture holds it.
fn held(texel: [f32; 4]) -> [f32; 4] {
    texel.map(|c| half::f16::from_f32(c).to_f32())
}

/// The frame value of `nits` on an output with SDR white at `sdr`.
fn frame_value(nits: f64, sdr: f64) -> f32 {
    (nits / sdr).powf(1.0 / 2.2) as f32
}

/// Greys and colours from black to the output's peak, and a few outside of
/// the frame's primaries.
fn frame_colours(sdr: f64, peak: f64) -> Vec<[f32; 4]> {
    let top = frame_value(peak, sdr);
    let mut input = Vec::new();
    for step in 0..=32 {
        let v = top * step as f32 / 32.0;
        input.push([v, v, v, 1.0]);
        input.push([v, v * 0.5, v * 0.25, 1.0]);
        input.push([v * 0.1, v * 0.6, v, 1.0]);
        input.push([-0.2 * v, v, 0.3 * v, 1.0]);
    }
    input
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn scrgb_only_capture_preserves_highlights_at_eight_bits() {
    use cosmic_comp_color::{
        description::ImageDescription, pipeline::decode_surface, primaries::BT709,
    };

    let _guard = common::lock();
    let mut gpu = Gpu::new();
    let decode = ImageDescription::windows_scrgb().decode();
    let (white, peak) = (203.0, 800.0);
    let input = [white, 400.0, 600.0, peak].map(|nits| {
        let frame = decode_surface([nits / 80.0; 3], &decode, white, peak, &BT709);
        let v = frame[0] as f32;
        [v, v, v, 1.0]
    });
    let bound = decode.capture_headroom(peak / white) * white;
    let captured = run(&mut gpu, white, bound, &input);
    let codes: Vec<_> = captured
        .iter()
        .map(|rgba| (rgba[0] * 255.0).round() as u8)
        .collect();
    assert_eq!(codes.len(), input.len());
    // At eight bits the shoulder can round both 600 and 800 to white.
    // The regression was that even diffuse white and 400 both clipped.
    assert!(codes[0] < codes[1] && codes[1] < codes[3], "{codes:?}");
    assert!(codes.windows(2).all(|p| p[0] <= p[1]), "{codes:?}");
    for (texel, code) in input.into_iter().zip(codes) {
        let expected = capture_roll_off([texel[0] as f64; 3], white, bound);
        assert!(code.abs_diff((expected[0] * 255.0).round() as u8) <= 1);
    }
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn capture_matches_the_reference() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    for (sdr, peak) in OUTPUTS {
        let input = frame_colours(sdr, peak);
        let out = run(&mut gpu, sdr, peak, &input);
        let mut worst = 0.0f64;
        for (texel, (o, i)) in out.iter().zip(&input).enumerate() {
            let expected = capture_roll_off([i[0] as f64, i[1] as f64, i[2] as f64], sdr, peak);
            for c in 0..3 {
                let d = (o[c] as f64 - expected[c]).abs();
                worst = worst.max(d);
                // a quarter of an 8-bit step, and what a half float holds
                assert!(
                    d <= 1e-3,
                    "{sdr}/{peak} texel {texel} channel {c}: input {i:?} output {} expected {}",
                    o[c],
                    expected[c]
                );
            }
            assert_eq!(o[3], 1.0, "alpha of texel {texel}");
        }
        eprintln!("capture_matches_the_reference {sdr}/{peak}: worst abs diff {worst:e}");
    }
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn capture_ends_at_sdr_white() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    for (sdr, peak) in OUTPUTS {
        let top = frame_value(peak, sdr);
        // the peak, in white and in one channel, and values a frame should
        // not hold but a half float can
        let input = [
            [top, top, top, 1.0],
            [top, 0.0, 0.0, 1.0],
            [top * 1.5, top, top, 1.0],
            [60.0, 60.0, 60.0, 1.0],
        ];
        let out = run(&mut gpu, sdr, peak, &input);
        for (o, i) in out.iter().zip(&input) {
            let brightest = o[0].max(o[1]).max(o[2]);
            if peak > sdr {
                assert!(
                    (brightest - 1.0).abs() <= 1e-3,
                    "{sdr}/{peak}: {i:?} -> {o:?}"
                );
            }
            assert!(o.iter().all(|c| c.is_finite()), "{i:?} -> {o:?}");
        }
    }
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn capture_keeps_what_is_below_the_knee_to_the_bit() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    // 200 nit white on a 700 nit display: the knee is near the frame value
    // 0.74. Every 8-bit value below it has to come out as it went in, or an
    // SDR window in a capture would differ from the same window in a capture
    // without HDR content.
    let input: Vec<[f32; 4]> = (0..=180u8)
        .map(|code| {
            let v = code as f32 / 255.0;
            [v, v * 0.5, 0.0, 1.0]
        })
        .collect();
    let out = run(&mut gpu, 200.0, 700.0, &input);
    for (o, i) in out.iter().zip(&input) {
        assert_eq!(*o, held(*i));
    }
    // without headroom nothing is touched at all
    let input = frame_colours(250.0, 250.0);
    let out = run(&mut gpu, 250.0, 250.0, &input);
    for (o, i) in out.iter().zip(&input) {
        assert_eq!(*o, held(*i));
    }
}

#[test]
#[ignore = "requires EGL, see docs/DEVELOPMENT.md"]
fn capture_keeps_transparent_texels() {
    let _guard = common::lock();
    let mut gpu = Gpu::new();
    // premultiplied: half-transparent highlight, and nothing at all
    let input = [[1.5, 1.5, 1.5, 0.5], [0.0, 0.0, 0.0, 0.0]];
    let out = run(&mut gpu, 200.0, 700.0, &input);
    let expected = capture_roll_off([3.0; 3], 200.0, 700.0)[0] * 0.5;
    assert!((out[0][0] as f64 - expected).abs() <= 1e-3, "{:?}", out[0]);
    assert_eq!(out[0][3], 0.5);
    assert_eq!(out[1], [0.0; 4]);
}
