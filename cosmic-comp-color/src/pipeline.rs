//! Compositor pipeline: client surface decode and the output encode (PQ or HLG).
//!
//! The intermediate space has BT.709 primaries (or wider ones, chosen by the
//! caller), gamma-2.2 encoded (sign-preserving), with `1.0` = SDR reference white.

use crate::Rgb;
use crate::icc::IccProfile;
use crate::matrix::Mat3;
use crate::primaries::{BT709, BT2020, Chromaticities, rgb_to_rgb};
use crate::tf::{
    TransferFunction, hlg_inv_ootf, hlg_oetf, hlg_system_gamma, power_eotf, power_inv_eotf,
    pq_inv_eotf,
};
use crate::tonemap::tonemap_bt2390;

/// How a client surface's pixel values are interpreted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceDecode {
    pub tf: TransferFunction,
    pub primaries: Chromaticities,
    /// Luminance of TF value 1.0 for relative TFs. Ignored by PQ and HLG.
    pub max_nits: f64,
    /// Luminance the content treats as reference (diffuse) white.
    pub ref_nits: f64,
    /// Brightest luminance the content is expected to contain. Source peak of
    /// the tone mapper.
    pub peak_nits: f64,
    /// Luminance the content treats as black. It is shown as the output's
    /// black (black point compensation), as reference white is shown as the
    /// output's SDR white.
    pub black_nits: f64,
}

impl SurfaceDecode {
    /// Gamma 2.2, BT.709, 80 nit reference.
    pub const SRGB: SurfaceDecode = SurfaceDecode {
        tf: TransferFunction::Gamma22,
        primaries: BT709,
        max_nits: 80.0,
        ref_nits: 80.0,
        peak_nits: 80.0,
        black_nits: 0.0,
    };

    /// PQ, BT.2020, 1000 nit content peak, 203 nit reference white.
    pub const HDR10: SurfaceDecode = SurfaceDecode {
        tf: TransferFunction::St2084Pq,
        primaries: BT2020,
        max_nits: 1000.0,
        ref_nits: 203.0,
        peak_nits: 1000.0,
        black_nits: 0.0,
    };

    /// For extended linear scRGB, 1.0 names an encoding scale, not a
    /// ceiling. Without a higher declared peak, preserve highlights up to
    /// what the display can show. This estimate is for SDR captures only.
    pub fn capture_headroom(&self, output_headroom: f64) -> f64 {
        if self.tf == TransferFunction::Linear
            && self.max_nits < self.ref_nits
            && self.peak_nits <= self.ref_nits
        {
            output_headroom
        } else {
            self.headroom()
        }
    }

    /// How far the content goes above its reference white: its peak as a
    /// multiple of it, black taken off both. Above 1.0 the content is shown
    /// brighter than SDR white on an output that has the room.
    pub fn headroom(&self) -> f64 {
        (self.peak_nits - self.black_nits) / (self.ref_nits - self.black_nits)
    }
}

/// Linear RGB in the content's primaries -> linear RGB in the intermediate's
/// primaries `target`.
///
/// SDR content tagged BT.709 is treated as if it had the target primaries
/// (identity), so it gets the same wide-gamut stretch as untagged content.
/// BT.709 primaries with a linear, PQ or HLG transfer function is HDR content
/// (scRGB from a game) and keeps its colours.
pub fn decode_matrix(s: &SurfaceDecode, target: &Chromaticities) -> Mat3 {
    let hdr = matches!(
        s.tf,
        TransferFunction::Linear | TransferFunction::St2084Pq | TransferFunction::Hlg
    );
    if s.primaries == BT709 && !hdr {
        Mat3::IDENTITY
    } else {
        rgb_to_rgb(&s.primaries, target)
    }
}

/// Client-encoded pixel -> intermediate space.
///
/// `dst_sdr_nits`: luminance the output shows SDR reference white at.
/// `dst_peak_nits`: brightest the output may go (== `dst_sdr_nits` on SDR outputs).
/// `target`: primaries of the intermediate (`BT709` unless the wide-gamut setting is on).
pub fn decode_surface(
    e: [f64; 3],
    s: &SurfaceDecode,
    dst_sdr_nits: f64,
    dst_peak_nits: f64,
    target: &Chromaticities,
) -> [f64; 3] {
    let nits = s.tf.decode_nits(e, s.max_nits);
    let span = s.ref_nits - s.black_nits;
    let rel = nits.map(|n| (n - s.black_nits) / span);
    // The roll-off goes by the largest channel, so it is done in the content's
    // own primaries: what it does must not depend on the frame's primaries.
    let v = tonemap_bt2390(
        rel.map(|c| c * dst_sdr_nits),
        (s.peak_nits - s.black_nits) / span * dst_sdr_nits,
        dst_peak_nits,
    );
    let v = decode_matrix(s, target).mul_vec(v);
    v.map(|c| power_inv_eotf(c / dst_sdr_nits, 2.2))
}

/// The signal an output in HDR mode is driven with, in a BT.2020 container
/// either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputSignal {
    /// SMPTE ST 2084, as HDR10 has it.
    #[default]
    Pq,
    /// Hybrid Log-Gamma, for a display that takes it and not PQ.
    Hlg,
}

impl OutputSignal {
    /// Value of the output shader's `hdr_mode` uniform (0.0 is an SDR output).
    pub fn shader_mode(self) -> f32 {
        match self {
            OutputSignal::Pq => 1.0,
            OutputSignal::Hlg => 2.0,
        }
    }
}

/// Intermediate space (primaries `primaries`) -> BT.2020 light in nits, each
/// channel within `[0, peak_nits]`.
fn output_nits(i: [f64; 3], sdr_nits: f64, peak_nits: f64, primaries: &Chromaticities) -> [f64; 3] {
    let lin = i.map(|c| power_eotf(c, 2.2));
    let nits2020 = rgb_to_rgb(primaries, &BT2020).mul_vec(lin.map(|c| c * sdr_nits));
    nits2020.map(|c| c.clamp(0.0, peak_nits))
}

/// Intermediate space (primaries `primaries`) -> PQ-encoded BT.2020 code values in `[0,1]`.
pub fn encode_pq_output(
    i: [f64; 3],
    sdr_nits: f64,
    peak_nits: f64,
    primaries: &Chromaticities,
) -> [f64; 3] {
    output_nits(i, sdr_nits, peak_nits, primaries).map(pq_inv_eotf)
}

/// Intermediate space (primaries `primaries`) -> HLG-encoded BT.2020 signal in
/// `[0,1]`, for a display whose nominal peak is `peak_nits`.
///
/// HLG is scene-referred: the display turns the signal into light with an
/// OOTF whose gamma follows from its peak. This goes through that OOTF
/// backwards, so that such a display shows the nits the compositor means.
/// Scene values the signal cannot carry (saturated colours near the peak)
/// are clipped per channel.
pub fn encode_hlg_output(
    i: [f64; 3],
    sdr_nits: f64,
    peak_nits: f64,
    primaries: &Chromaticities,
) -> [f64; 3] {
    let nits = output_nits(i, sdr_nits, peak_nits, primaries);
    hlg_inv_ootf(nits, peak_nits, hlg_system_gamma(peak_nits)).map(|c| hlg_oetf(c.clamp(0.0, 1.0)))
}

/// [`encode_pq_output`] or [`encode_hlg_output`], by `signal`.
pub fn encode_output(
    signal: OutputSignal,
    i: [f64; 3],
    sdr_nits: f64,
    peak_nits: f64,
    primaries: &Chromaticities,
) -> [f64; 3] {
    match signal {
        OutputSignal::Pq => encode_pq_output(i, sdr_nits, peak_nits, primaries),
        OutputSignal::Hlg => encode_hlg_output(i, sdr_nits, peak_nits, primaries),
    }
}

/// The frame of an HDR output for a capture: intermediate value `i` (as bright
/// as `peak_nits`) -> the value the capture holds, in the same encoding.
///
/// A capture ends at SDR white, so what is brighter is rolled off into the
/// range below it ([`tonemap_bt2390`] from `peak_nits` to `sdr_nits`). That
/// takes the upper part of the SDR range with it: SDR white itself comes out
/// darker. Values below the curve's knee come out as they went in. The
/// primaries stay those of the frame.
pub fn capture_roll_off(i: [f64; 3], sdr_nits: f64, peak_nits: f64) -> [f64; 3] {
    let nits = i.map(|c| power_eotf(c, 2.2) * sdr_nits);
    tonemap_bt2390(nits, peak_nits, sdr_nits).map(|c| power_inv_eotf(c / sdr_nits, 2.2))
}

/// Value of the output shader's `hdr_mode` uniform for an SDR output with an
/// ICC profile.
pub const ICC_SHADER_MODE: f32 = 3.0;

/// Entries of the output shader's `icc_lut`.
///
/// Entry k is what the display is sent for the linear value `l` of one of
/// its channels with `l^(1/2.2) = k / 128`. Sampled in that domain the curve
/// of a display is close to a straight line (it is one where the display's
/// curve is gamma 2.2). 129 entries keep the piecewise sRGB curve, the worst
/// common case, within a fifth of a 10-bit step of the exact value; 65 would
/// leave it at 0.6 (`tests/icc_profiles.rs` measures it).
pub const ICC_LUT_POINTS: usize = 129;

/// The `mat3` the shader keeps the entries in, three to a matrix.
pub const ICC_LUT_MATRICES: usize = 43;

/// The output conversion for an SDR display with an ICC profile, as the output
/// shader does it.
#[derive(Debug, Clone, PartialEq)]
pub struct IccEncode {
    /// The display's primaries and white. This is what clients are told the
    /// output's primaries are: what they draw for these comes out at the
    /// display's own primaries.
    pub primaries: Chromaticities,
    /// Linear intermediate space -> the display's linear RGB (`gamut_matrix`).
    pub matrix: Mat3,
    /// [`ICC_LUT_POINTS`] entries, see there.
    pub lut: Vec<Rgb>,
}

impl IccEncode {
    /// None when the profile's colorants do not make a colour space.
    pub fn new(profile: &IccProfile, intermediate: &Chromaticities) -> Option<Self> {
        let primaries = profile.chromaticities()?;
        let matrix = profile.linear_from(intermediate)?;
        if !matrix.0.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        Some(Self {
            primaries,
            matrix,
            lut: profile.encode_lut(ICC_LUT_POINTS),
        })
    }

    /// The output shader with its ICC stage, from the shader's source. That
    /// stage is in a program of its own: a driver that does not take it
    /// (an array of uniforms indexed by a value, which GLSL ES 1.00 lets a
    /// driver refuse in a fragment shader) leaves everything else as it was.
    pub fn shader_source(output_shader: &str) -> String {
        output_shader.replacen("//_DEFINES_", "#define ICC\n//_DEFINES_", 1)
    }

    /// Intermediate space -> what the display is sent, each channel in `[0,1]`.
    /// The same steps as the shader's `icc_encode`, table included.
    pub fn encode(&self, i: Rgb) -> Rgb {
        let lin = i.map(|c| power_eotf(c, 2.2));
        // what is outside of the display's gamut is clipped
        let device = self.matrix.mul_vec(lin).map(|c| c.clamp(0.0, 1.0));
        let last = (ICC_LUT_POINTS - 1) as f64;
        std::array::from_fn(|channel| {
            let t = device[channel].powf(1.0 / 2.2) * last;
            let k = t.floor().min(last - 1.0);
            let f = t - k;
            let (a, b) = (
                self.lut[k as usize][channel],
                self.lut[k as usize + 1][channel],
            );
            a + (b - a) * f
        })
    }

    /// Whether a desktop drawn through this could still be read: white comes
    /// out at half the signal or more in every channel, and a middle grey
    /// neither near black nor near white. Every real display's profile passes
    /// by a wide margin. What does not is a file that parses but describes
    /// no display, and using it would leave a screen on which the way back
    /// cannot be seen.
    pub fn legible(&self) -> bool {
        let white = self.encode([1.0; 3]);
        let grey = self.encode([0.5; 3]);
        white.iter().all(|&c| c >= 0.5) && grey.iter().all(|&c| (0.1..=0.95).contains(&c))
    }

    /// The value of the shader's `icc_lut` uniform: entry k is column `k % 3`
    /// of matrix `k / 3`, each matrix column-major.
    pub fn lut_uniform(&self) -> Vec<[f32; 9]> {
        let entry = |k: usize| self.lut[k.min(self.lut.len() - 1)];
        (0..ICC_LUT_MATRICES)
            .map(|m| std::array::from_fn(|at| entry(3 * m + at / 3)[at % 3] as f32))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b} (tol {tol})");
    }

    fn assert_vec_close(v: [f64; 3], expected: [f64; 3], tol: f64) {
        for i in 0..3 {
            assert_close(v[i], expected[i], tol);
        }
    }

    fn assert_finite(v: [f64; 3]) {
        assert!(v.iter().all(|c| c.is_finite()), "non-finite: {v:?}");
    }

    /// What a reference HLG display with the nominal peak `peak_nits` shows
    /// for a signal, in nits (BT.2020).
    fn hlg_display(signal: [f64; 3], peak_nits: f64) -> [f64; 3] {
        use crate::tf::{hlg_inv_oetf, hlg_ootf};
        hlg_ootf(
            signal.map(hlg_inv_oetf),
            peak_nits,
            hlg_system_gamma(peak_nits),
        )
    }

    #[test]
    fn scrgb_capture_separates_diffuse_white_from_highlights() {
        let decode = crate::description::ImageDescription::windows_scrgb().decode();
        let white = 203.0;
        let peak = 800.0;
        let headroom = decode.capture_headroom(peak / white);
        let capture = |nits| {
            let frame = decode_surface([nits / 80.0; 3], &decode, white, peak, &BT709);
            let rolled = capture_roll_off(frame, white, headroom * white);
            (rolled[0] * 255.0).round() as u8
        };
        assert!(capture(white) < capture(400.0));
        assert_eq!(decode.capture_headroom(1.0), 1.0);
        assert_eq!(SurfaceDecode::SRGB.capture_headroom(peak / white), 1.0);
        let declared = SurfaceDecode {
            peak_nits: 600.0,
            ..decode
        };
        assert_eq!(declared.capture_headroom(peak / white), 600.0 / white);
    }

    #[test]
    fn headroom_is_the_peak_in_reference_whites() {
        assert_close(SurfaceDecode::SRGB.headroom(), 1.0, 1e-12);
        assert_close(SurfaceDecode::HDR10.headroom(), 1000.0 / 203.0, 1e-12);
        // PQ that stays at its reference white is SDR content in a PQ signal
        let flat = SurfaceDecode {
            peak_nits: 203.0,
            ..SurfaceDecode::HDR10
        };
        assert_close(flat.headroom(), 1.0, 1e-12);
        // black is taken off, as the decode does it
        let lifted = SurfaceDecode {
            black_nits: 3.0,
            ..SurfaceDecode::HDR10
        };
        assert_close(lifted.headroom(), 997.0 / 200.0, 1e-12);
    }

    #[test]
    fn capture_roll_off_ends_at_sdr_white() {
        for &(sdr, peak) in &[
            (200.0, 700.0),
            (80.0, 1000.0),
            (203.0, 400.0),
            (100.0, 4000.0),
        ] {
            // the frame's brightest value comes out as SDR white
            let top = power_inv_eotf(peak / sdr, 2.2);
            assert_vec_close(capture_roll_off([top; 3], sdr, peak), [1.0; 3], 1e-9);
            // nothing comes out above it, and the order of greys is kept
            let mut last = -1.0;
            for step in 0..=400 {
                let v = top * step as f64 / 400.0;
                let out = capture_roll_off([v; 3], sdr, peak)[0];
                assert!(out <= 1.0 + 1e-9, "{v} -> {out} at {sdr}/{peak}");
                assert!(out >= last, "{v} -> {out} after {last} at {sdr}/{peak}");
                last = out;
            }
        }
    }

    #[test]
    fn capture_roll_off_leaves_the_low_range_alone() {
        // 200 nit white on a 700 nit display: the knee is near 104 nits,
        // which is the frame value 0.74
        for v in [0.0, 0.1, 0.25, 0.5, 0.7] {
            let i = [v, v * 0.5, v * 0.25];
            assert_vec_close(capture_roll_off(i, 200.0, 700.0), i, 1e-12);
        }
        // SDR white pays for the room the highlights get
        let white = capture_roll_off([1.0; 3], 200.0, 700.0)[0];
        assert!(white > 0.85 && white < 0.95, "white -> {white}");
        // the hue of a highlight is kept
        let out = capture_roll_off([1.6, 0.8, 0.4], 200.0, 700.0);
        assert_close(out[1] / out[0], 0.5, 1e-9);
        assert_close(out[2] / out[0], 0.25, 1e-9);
    }

    #[test]
    fn capture_roll_off_without_headroom_changes_nothing() {
        for i in [[0.3, 0.9, 1.0], [-0.2, 0.5, 1.0]] {
            assert_vec_close(capture_roll_off(i, 200.0, 200.0), i, 1e-12);
        }
        // a colour outside of the frame's primaries keeps its sign
        let out = capture_roll_off([-0.3, 1.2, 0.4], 200.0, 700.0);
        assert!(out[0] < 0.0 && out[1] > 0.0);
        assert_finite(out);
    }

    #[test]
    fn hlg_output_shows_the_nits_that_were_meant() {
        // Greys and moderately saturated colours: nothing is clipped, so the
        // display's light is the intermediate's light.
        for &(sdr, peak) in &[(200.0, 1000.0), (80.0, 600.0), (203.0, 3000.0)] {
            for i in [
                [1.0, 1.0, 1.0],
                [0.5, 0.5, 0.5],
                [0.01, 0.01, 0.01],
                [0.9, 0.5, 0.3],
                [0.2, 0.7, 0.4],
                [1.6, 1.5, 1.4],
            ] {
                let meant = output_nits(i, sdr, peak, &BT709);
                let shown = hlg_display(encode_hlg_output(i, sdr, peak, &BT709), peak);
                for c in 0..3 {
                    assert_close(shown[c], meant[c], 1e-6 * peak);
                }
            }
        }
    }

    #[test]
    fn hlg_output_ends_at_the_signal_range() {
        // White at the peak, and anything above it, is the top of the signal
        // (to the precision of the OETF's published constants).
        let peak = 1000.0;
        let at_peak = power_inv_eotf(peak / 200.0, 2.2);
        assert_vec_close(
            encode_hlg_output([at_peak; 3], 200.0, peak, &BT709),
            [1.0; 3],
            1e-6,
        );
        assert_vec_close(
            encode_hlg_output([20.0; 3], 200.0, peak, &BT709),
            [1.0; 3],
            1e-6,
        );
        // Black, and colours with nothing left after the clamp, are 0.
        assert_eq!(encode_hlg_output([0.0; 3], 200.0, peak, &BT709), [0.0; 3]);
        assert_eq!(encode_hlg_output([-0.5; 3], 200.0, peak, &BT709), [0.0; 3]);
        // Pure BT.2020 blue at the peak is more than the display can show:
        // clipped to the signal's top, not wrapped or NaN.
        let blue = encode_hlg_output([0.0, 0.0, at_peak], 200.0, peak, &BT2020);
        assert_vec_close(blue, [0.0, 0.0, 1.0], 1e-6);
        for i in [[-0.2, 0.5, 0.1], [1.2, -0.1, -0.1], [1e-9, 0.0, 0.0]] {
            let e = encode_hlg_output(i, 200.0, peak, &BT709);
            assert_finite(e);
            assert!(e.iter().all(|c| (0.0..=1.0).contains(c)), "{e:?}");
        }
    }

    #[test]
    fn encode_output_goes_by_the_signal() {
        let i = [0.7, 0.4, 0.9];
        assert_eq!(
            encode_output(OutputSignal::Pq, i, 200.0, 800.0, &BT709),
            encode_pq_output(i, 200.0, 800.0, &BT709)
        );
        assert_eq!(
            encode_output(OutputSignal::Hlg, i, 200.0, 800.0, &BT709),
            encode_hlg_output(i, 200.0, 800.0, &BT709)
        );
        assert_eq!(OutputSignal::default(), OutputSignal::Pq);
        assert_eq!(OutputSignal::Pq.shader_mode(), 1.0);
        assert_eq!(OutputSignal::Hlg.shader_mode(), 2.0);
    }

    const SDR_OUT_NITS: f64 = 200.0;
    const SDR_OUT_PEAK: f64 = 800.0;

    #[test]
    fn sdr_passes_through_untouched() {
        for x in [[0.0, 0.0, 0.0], [0.5, 0.25, 0.75], [1.0, 1.0, 1.0]] {
            let out = decode_surface(x, &SurfaceDecode::SRGB, SDR_OUT_NITS, SDR_OUT_PEAK, &BT709);
            assert_vec_close(out, x, 1e-9);
        }
    }

    #[test]
    fn encode_reference_white() {
        assert_vec_close(
            encode_pq_output([1.0, 1.0, 1.0], 203.0, 1000.0, &BT709),
            [0.5807; 3],
            1e-3,
        );
    }

    #[test]
    fn encode_black() {
        for c in encode_pq_output([0.0, 0.0, 0.0], 203.0, 1000.0, &BT709) {
            assert!(c < 1e-5, "black encoded to {c}");
        }
    }

    #[test]
    fn hdr10_reference_white_lands_on_one() {
        let c = pq_inv_eotf(203.0);
        let out = decode_surface(
            [c, c, c],
            &SurfaceDecode::HDR10,
            SDR_OUT_NITS,
            SDR_OUT_PEAK,
            &BT709,
        );
        assert_vec_close(out, [1.0, 1.0, 1.0], 1e-6);
    }

    #[test]
    fn content_black_lands_on_zero() {
        // What mpv sends for SDR video shown as PQ: black at 0.2 nits.
        let s = SurfaceDecode {
            peak_nits: 203.0,
            black_nits: 0.2,
            ..SurfaceDecode::HDR10
        };
        let black = pq_inv_eotf(0.2);
        let white = pq_inv_eotf(203.0);
        let out = decode_surface(
            [black, black, black],
            &s,
            SDR_OUT_NITS,
            SDR_OUT_PEAK,
            &BT709,
        );
        assert_vec_close(out, [0.0, 0.0, 0.0], 1e-6);
        let out = decode_surface(
            [white, white, white],
            &s,
            SDR_OUT_NITS,
            SDR_OUT_PEAK,
            &BT709,
        );
        assert_vec_close(out, [1.0, 1.0, 1.0], 1e-6);
        // a saturated colour keeps its zero channels at zero
        let green = rgb_to_rgb(&BT709, &BT2020).mul_vec([0.0, 100.0, 0.0]);
        let e = green.map(|n| pq_inv_eotf(n + 0.2));
        let out = decode_surface(e, &s, SDR_OUT_NITS, SDR_OUT_PEAK, &BT709);
        assert_close(out[0], 0.0, 1e-4);
        assert_close(out[2], 0.0, 1e-4);
    }

    #[test]
    fn hdr10_round_trip_grey() {
        let s = SurfaceDecode {
            max_nits: 1000.0,
            ..SurfaceDecode::HDR10
        };
        for c in [0.1, 0.3, 0.5, 0.58, 0.65, 0.7] {
            let i = decode_surface([c, c, c], &s, 203.0, 1000.0, &BT709);
            let back = encode_pq_output(i, 203.0, 1000.0, &BT709);
            assert_vec_close(back, [c, c, c], 1e-6);
        }
    }

    #[test]
    fn saturated_bt2020_round_trip() {
        let s = SurfaceDecode {
            max_nits: 1000.0,
            ..SurfaceDecode::HDR10
        };
        let input = [0.6, 0.2, 0.1];
        let i = decode_surface(input, &s, 203.0, 1000.0, &BT709);
        let back = encode_pq_output(i, 203.0, 1000.0, &BT709);
        assert_vec_close(back, input, 1e-6);
    }

    #[test]
    fn no_nan_or_inf_on_edge_inputs() {
        for x in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [-0.1, 0.5, 2.0]] {
            assert_finite(decode_surface(
                x,
                &SurfaceDecode::SRGB,
                SDR_OUT_NITS,
                SDR_OUT_PEAK,
                &BT709,
            ));
            assert_finite(decode_surface(
                x,
                &SurfaceDecode::HDR10,
                SDR_OUT_NITS,
                SDR_OUT_PEAK,
                &BT709,
            ));
            assert_finite(encode_pq_output(x, 203.0, 1000.0, &BT709));
        }
    }

    fn assert_mat_close(m: Mat3, want: Mat3) {
        for r in 0..3 {
            for c in 0..3 {
                assert_close(m.0[r][c], want.0[r][c], 1e-12);
            }
        }
    }

    fn assert_mat_identity(m: Mat3) {
        assert_mat_close(m, Mat3::IDENTITY);
    }

    #[test]
    fn decode_matrix_sdr_bt709_content_is_identity_for_any_target() {
        assert_mat_identity(decode_matrix(&SurfaceDecode::SRGB, &BT709));
        assert_mat_identity(decode_matrix(&SurfaceDecode::SRGB, &BT2020));
    }

    #[test]
    fn decode_matrix_bt2020_content_into_bt2020_is_identity() {
        assert_mat_identity(decode_matrix(&SurfaceDecode::HDR10, &BT2020));
    }

    #[test]
    fn decode_matrix_other_content_uses_rgb_to_rgb() {
        assert_mat_close(
            decode_matrix(&SurfaceDecode::HDR10, &BT709),
            rgb_to_rgb(&BT2020, &BT709),
        );
    }

    #[test]
    fn decode_matrix_hdr_content_with_bt709_primaries_keeps_its_colours() {
        let scrgb = SurfaceDecode {
            tf: TransferFunction::Linear,
            ref_nits: 203.0,
            peak_nits: 203.0,
            ..SurfaceDecode::SRGB
        };
        assert_mat_close(decode_matrix(&scrgb, &BT2020), rgb_to_rgb(&BT709, &BT2020));
        assert_mat_identity(decode_matrix(&scrgb, &BT709));
    }

    #[test]
    fn hdr_content_looks_the_same_at_any_wideness() {
        // Decoding into stretched primaries and encoding from them again must
        // give what the BT.709 intermediate gives: the setting is for SDR only.
        // The last two cases are above the output's peak and get tone-mapped.
        let scrgb = SurfaceDecode {
            tf: TransferFunction::Linear,
            ref_nits: 203.0,
            peak_nits: 203.0,
            ..SurfaceDecode::SRGB
        };
        let cases = [
            (SurfaceDecode::HDR10, [0.6, 0.2, 0.1]),
            (SurfaceDecode::HDR10, [0.2, 0.65, 0.3]),
            (scrgb, [1.5, 0.2, -0.1]),
            (scrgb, [0.1, 0.9, 0.4]),
            (SurfaceDecode::HDR10, [0.9, 0.5, 0.3]),
            (SurfaceDecode::HDR10, [0.2, 0.3, 0.9]),
        ];
        for (s, e) in cases {
            let want = encode_pq_output(
                decode_surface(e, &s, 200.0, 800.0, &BT709),
                200.0,
                800.0,
                &BT709,
            );
            for w in [0.3, 0.5, 1.0] {
                let p = BT709.interpolate(&BT2020, w);
                let got =
                    encode_pq_output(decode_surface(e, &s, 200.0, 800.0, &p), 200.0, 800.0, &p);
                assert_vec_close(got, want, 1e-6);
            }
        }
    }

    #[test]
    fn tagged_and_untagged_sdr_are_stretched_alike() {
        // Untagged content is not decoded at all, so tagged sRGB has to come
        // out of the decode with the values it went in with.
        let p = BT709.interpolate(&BT2020, 0.5);
        for e in [[1.0, 0.0, 0.0], [0.2, 0.7, 0.4]] {
            let out = decode_surface(e, &SurfaceDecode::SRGB, 200.0, 800.0, &p);
            assert_vec_close(out, e, 1e-9);
        }
    }

    #[test]
    fn bt709_sdr_into_wide_target_is_stretched_not_changed() {
        // Tagged BT.709 SDR white stays white; a pure BT.709 red has the same
        // components in a BT.2020 intermediate, so it is saturated as untagged
        // SDR would be.
        let out = decode_surface(
            [1.0, 0.0, 0.0],
            &SurfaceDecode::SRGB,
            SDR_OUT_NITS,
            SDR_OUT_PEAK,
            &BT2020,
        );
        assert_close(out[0], 1.0, 1e-9);
        assert_close(out[1], 0.0, 1e-9);
        assert_close(out[2], 0.0, 1e-9);
    }

    #[test]
    fn encode_bt2020_intermediate_red_keeps_only_red() {
        let out = encode_pq_output([1.0, 0.0, 0.0], 200.0, 800.0, &BT2020);
        assert_close(out[0], pq_inv_eotf(200.0), 1e-9);
        assert_close(out[1], 0.0, 1e-5);
        assert_close(out[2], 0.0, 1e-5);
    }
}
