//! Uniform values for the colour-decode stage of `clipped_surface.frag`.

use crate::pipeline::{SurfaceDecode, decode_matrix};
use crate::primaries::Chromaticities;
use crate::tf::TransferFunction;

/// Values of the colour-stage uniforms of `clipped_surface.frag`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodeUniforms {
    /// `color_tf`: 0 off, 1 power, 2 piecewise sRGB, 3 linear, 4 PQ, 5 HLG.
    pub tf: f32,
    /// `color_gamma`: exponent, used when tf == 1.
    pub gamma: f32,
    /// `color_scale`: TF output -> multiples of the content's reference white.
    pub scale: f32,
    /// `color_matrix`: content primaries -> the frame's primaries (linear), COLUMN-major
    /// (`matrix[col * 3 + row]`), as GL wants it with transpose = false.
    pub matrix: [f32; 9],
    /// `color_dst_sdr`: nits of the output's SDR white.
    pub dst_sdr: f32,
    /// `color_src_peak`: content peak in output nits (tone-map source peak).
    pub src_peak: f32,
    /// `color_dst_peak`: output peak in nits.
    pub dst_peak: f32,
    /// `color_black`: the content's black, in the unit `color_scale` produces.
    pub black: f32,
}

impl DecodeUniforms {
    /// Uniform names, in the field order above.
    pub const NAMES: [&'static str; 8] = [
        "color_tf",
        "color_gamma",
        "color_scale",
        "color_matrix",
        "color_dst_sdr",
        "color_src_peak",
        "color_dst_peak",
        "color_black",
    ];

    /// Stage switched off: tf 0, gamma 1, scale 1, identity matrix, 1, 1, 1, 0.
    pub const OFF: DecodeUniforms = DecodeUniforms {
        tf: 0.0,
        gamma: 1.0,
        scale: 1.0,
        matrix: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        dst_sdr: 1.0,
        src_peak: 1.0,
        dst_peak: 1.0,
        black: 0.0,
    };

    /// `target` is the primaries of the frame's intermediate space.
    pub fn new(
        s: &SurfaceDecode,
        dst_sdr_nits: f64,
        dst_peak_nits: f64,
        target: &Chromaticities,
    ) -> Self {
        let (tf, gamma) = match s.tf {
            TransferFunction::Srgb => (2.0, 1.0),
            TransferFunction::Gamma22 => (1.0, 2.2),
            TransferFunction::Gamma28 => (1.0, 2.8),
            TransferFunction::Bt1886 => (1.0, 2.4),
            TransferFunction::Power(g) => (1.0, g),
            TransferFunction::Linear => (3.0, 1.0),
            TransferFunction::St2084Pq => (4.0, 1.0),
            TransferFunction::Hlg => (5.0, 1.0),
        };
        // black -> 0 and reference white -> 1
        let span = s.ref_nits - s.black_nits;
        let scale = match s.tf {
            TransferFunction::St2084Pq => 10000.0 / span,
            TransferFunction::Hlg => 1000.0 / span,
            _ => s.max_nits / span,
        };
        DecodeUniforms {
            tf: tf as f32,
            gamma: gamma as f32,
            scale: scale as f32,
            matrix: decode_matrix(s, target).to_cols_f32(),
            dst_sdr: dst_sdr_nits as f32,
            src_peak: ((s.peak_nits - s.black_nits) / span * dst_sdr_nits) as f32,
            dst_peak: dst_peak_nits as f32,
            black: (s.black_nits / span) as f32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primaries::{BT709, BT2020, rgb_to_rgb};

    fn assert_close(a: f32, b: f64, tol: f64) {
        assert!((a as f64 - b).abs() <= tol, "{a} != {b} (tol {tol})");
    }

    #[test]
    fn off_has_identity_matrix() {
        let o = DecodeUniforms::OFF;
        assert_eq!(o.tf, 0.0);
        assert_eq!(o.gamma, 1.0);
        assert_eq!(o.scale, 1.0);
        assert_eq!(o.dst_sdr, 1.0);
        assert_eq!(o.src_peak, 1.0);
        assert_eq!(o.dst_peak, 1.0);
        assert_eq!(o.black, 0.0);
        let id = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        assert_eq!(o.matrix, id);
    }

    #[test]
    fn srgb_content_uniforms() {
        let u = DecodeUniforms::new(&SurfaceDecode::SRGB, 200.0, 800.0, &BT709);
        // SurfaceDecode::SRGB is Gamma22 (tf 1, gamma 2.2), not piecewise sRGB.
        assert_eq!(u.tf, 1.0);
        assert_close(u.gamma, 2.2, 1e-6);
        assert_close(u.scale, 1.0, 1e-6);
        let id = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        for (a, b) in u.matrix.iter().zip(id.iter()) {
            assert!((a - b).abs() <= 1e-6, "matrix entry {a} != {b}");
        }
        assert_close(u.src_peak, 200.0, 1e-4);
        assert_eq!(u.dst_sdr, 200.0);
        assert_eq!(u.dst_peak, 800.0);
    }

    #[test]
    fn black_point_uniforms() {
        let s = SurfaceDecode {
            peak_nits: 203.0,
            black_nits: 0.2,
            ..SurfaceDecode::HDR10
        };
        let u = DecodeUniforms::new(&s, 200.0, 800.0, &BT709);
        assert_close(u.scale, 10000.0 / 202.8, 1e-3);
        assert_close(u.black, 0.2 / 202.8, 1e-7);
        assert_close(u.src_peak, 200.0, 1e-3);
    }

    #[test]
    fn hdr10_content_uniforms() {
        let u = DecodeUniforms::new(&SurfaceDecode::HDR10, 200.0, 800.0, &BT709);
        assert_eq!(u.tf, 4.0);
        assert_eq!(u.gamma, 1.0);
        assert_close(u.scale, 10000.0 / 203.0, 1e-3);
        assert_close(u.src_peak, 1000.0 / 203.0 * 200.0, 1e-3);
        // Column-major: matrix[3] is column 1, row 0.
        let m = rgb_to_rgb(&BT2020, &BT709);
        assert_close(u.matrix[3], m.0[0][1], 1e-6);
        assert!((u.matrix[3] as f64 + 0.5876).abs() < 1e-3);
    }

    #[test]
    fn wide_target_gives_identity_for_bt709_and_bt2020_content() {
        for s in [SurfaceDecode::SRGB, SurfaceDecode::HDR10] {
            let u = DecodeUniforms::new(&s, 200.0, 800.0, &BT2020);
            let id = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
            for (a, b) in u.matrix.iter().zip(id.iter()) {
                assert!((a - b).abs() <= 1e-6, "matrix entry {a} != {b}");
            }
        }
    }
}
