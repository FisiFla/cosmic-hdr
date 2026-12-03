//! Chromaticity coordinates, RGB<->XYZ and chromatic adaptation.

use crate::matrix::Mat3;

/// CIE xy chromaticities of R, G, B primaries and the white point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chromaticities {
    pub r: [f64; 2],
    pub g: [f64; 2],
    pub b: [f64; 2],
    pub w: [f64; 2],
}

pub const BT709: Chromaticities = Chromaticities {
    r: [0.64, 0.33],
    g: [0.30, 0.60],
    b: [0.15, 0.06],
    w: [0.3127, 0.3290],
};

pub const BT2020: Chromaticities = Chromaticities {
    r: [0.708, 0.292],
    g: [0.170, 0.797],
    b: [0.131, 0.046],
    w: [0.3127, 0.3290],
};

pub const DISPLAY_P3: Chromaticities = Chromaticities {
    r: [0.680, 0.320],
    g: [0.265, 0.690],
    b: [0.150, 0.060],
    w: [0.3127, 0.3290],
};

pub const DCI_P3: Chromaticities = Chromaticities {
    r: [0.680, 0.320],
    g: [0.265, 0.690],
    b: [0.150, 0.060],
    w: [0.314, 0.351],
};

pub const ADOBE_RGB: Chromaticities = Chromaticities {
    r: [0.64, 0.33],
    g: [0.21, 0.71],
    b: [0.15, 0.06],
    w: [0.3127, 0.3290],
};

pub const PAL: Chromaticities = Chromaticities {
    r: [0.64, 0.33],
    g: [0.29, 0.60],
    b: [0.15, 0.06],
    w: [0.3127, 0.3290],
};

pub const NTSC: Chromaticities = Chromaticities {
    r: [0.630, 0.340],
    g: [0.310, 0.595],
    b: [0.155, 0.070],
    w: [0.3127, 0.3290],
};

pub const PAL_M: Chromaticities = Chromaticities {
    r: [0.67, 0.33],
    g: [0.21, 0.71],
    b: [0.14, 0.08],
    w: [0.310, 0.316],
};

pub const GENERIC_FILM: Chromaticities = Chromaticities {
    r: [0.681, 0.319],
    g: [0.243, 0.692],
    b: [0.145, 0.049],
    w: [0.310, 0.316],
};

pub const CIE1931_XYZ: Chromaticities = Chromaticities {
    r: [1.0, 0.0],
    g: [0.0, 1.0],
    b: [0.0, 0.0],
    w: [1.0 / 3.0, 1.0 / 3.0],
};

/// Bradford cone response matrix.
const BRADFORD_CONE: Mat3 = Mat3([
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
]);

/// XYZ of an xy chromaticity with Y = 1.
fn xy_to_xyz(xy: [f64; 2]) -> [f64; 3] {
    let [x, y] = xy;
    [x / y, 1.0, (1.0 - x - y) / y]
}

impl Chromaticities {
    /// Primaries linearly interpolated in CIE xy towards `other` by `t`
    /// (clamped to 0..=1). The white point of `self` is kept.
    pub fn interpolate(&self, other: &Chromaticities, t: f64) -> Chromaticities {
        let t = t.clamp(0.0, 1.0);
        let lerp =
            |a: [f64; 2], b: [f64; 2]| [a[0] * (1.0 - t) + b[0] * t, a[1] * (1.0 - t) + b[1] * t];
        Chromaticities {
            r: lerp(self.r, other.r),
            g: lerp(self.g, other.g),
            b: lerp(self.b, other.b),
            w: self.w,
        }
    }

    /// RGB -> CIE XYZ (Y of white = 1). Columns are the primaries' XYZ scaled
    /// so that RGB (1,1,1) maps to the white point.
    ///
    /// `CIE1931_XYZ` is special-cased to the identity because its blue primary
    /// has y = 0, which makes the generic derivation singular.
    ///
    /// Panics only if the primaries are degenerate (collinear with the white
    /// point), which no published standard is. Use [`Chromaticities::is_valid`]
    /// first for untrusted input.
    pub fn rgb_to_xyz(&self) -> Mat3 {
        self.try_rgb_to_xyz()
            .expect("primaries must not be degenerate")
    }

    /// CIE XYZ -> RGB, the inverse of [`Chromaticities::rgb_to_xyz`].
    pub fn xyz_to_rgb(&self) -> Mat3 {
        self.rgb_to_xyz()
            .inverse()
            .expect("primaries must not be degenerate")
    }

    /// Non-panicking core of [`Chromaticities::rgb_to_xyz`]. `None` when the
    /// primaries are degenerate, non-finite, or give a non-invertible result.
    fn try_rgb_to_xyz(&self) -> Option<Mat3> {
        if *self == CIE1931_XYZ {
            return Some(Mat3::IDENTITY);
        }
        let pr = xy_to_xyz(self.r);
        let pg = xy_to_xyz(self.g);
        let pb = xy_to_xyz(self.b);
        // m[row][col]: column 0 = red primary, 1 = green, 2 = blue.
        let m = Mat3([
            [pr[0], pg[0], pb[0]],
            [pr[1], pg[1], pb[1]],
            [pr[2], pg[2], pb[2]],
        ]);
        let s = m.inverse()?.mul_vec(xy_to_xyz(self.w));
        let out = Mat3([
            [m.0[0][0] * s[0], m.0[0][1] * s[1], m.0[0][2] * s[2]],
            [m.0[1][0] * s[0], m.0[1][1] * s[1], m.0[1][2] * s[2]],
            [m.0[2][0] * s[0], m.0[2][1] * s[1], m.0[2][2] * s[2]],
        ]);
        let finite = out.0.iter().flatten().all(|v| v.is_finite());
        if !finite || out.inverse().is_none() {
            return None;
        }
        Some(out)
    }

    /// False for primaries that cannot define an RGB space: any non-finite
    /// coordinate, any y <= 0 other than the exact `CIE1931_XYZ` set, or a
    /// triangle r,g,b with (absolute) area below 1e-6, or white y <= 0.
    /// Never panics.
    pub fn is_valid(&self) -> bool {
        if *self == CIE1931_XYZ {
            return true;
        }
        let coords = [self.r, self.g, self.b, self.w];
        if !coords.iter().flatten().all(|v| v.is_finite()) {
            return false;
        }
        if coords.iter().any(|p| p[1] <= 0.0) {
            return false;
        }
        let (gx, gy) = (self.g[0] - self.r[0], self.g[1] - self.r[1]);
        let (bx, by) = (self.b[0] - self.r[0], self.b[1] - self.r[1]);
        let area = 0.5 * (gx * by - gy * bx).abs();
        // Written as `!(.. >= ..)` so that a NaN area is rejected too.
        if !(area >= 1e-6) {
            return false;
        }
        self.try_rgb_to_xyz().is_some()
    }
}

/// Bradford chromatic adaptation matrix from white `from` to white `to` (xy).
/// Identity when the two are equal within 1e-9.
pub fn bradford(from: [f64; 2], to: [f64; 2]) -> Mat3 {
    if (from[0] - to[0]).abs() <= 1e-9 && (from[1] - to[1]).abs() <= 1e-9 {
        return Mat3::IDENTITY;
    }
    let lms_from = BRADFORD_CONE.mul_vec(xy_to_xyz(from));
    let lms_to = BRADFORD_CONE.mul_vec(xy_to_xyz(to));
    let scale = Mat3([
        [lms_to[0] / lms_from[0], 0.0, 0.0],
        [0.0, lms_to[1] / lms_from[1], 0.0],
        [0.0, 0.0, lms_to[2] / lms_from[2]],
    ]);
    let cone_inv = BRADFORD_CONE
        .inverse()
        .expect("Bradford cone matrix is non-singular");
    cone_inv.mul(&scale).mul(&BRADFORD_CONE)
}

/// Linear RGB in `from` -> linear RGB in `to`, Bradford-adapting the white
/// point when they differ.
pub fn rgb_to_rgb(from: &Chromaticities, to: &Chromaticities) -> Mat3 {
    to.xyz_to_rgb()
        .mul(&bradford(from.w, to.w))
        .mul(&from.rgb_to_xyz())
}

#[cfg(test)]
mod tests {
    use super::*;

    const D65: [f64; 2] = [0.3127, 0.3290];

    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b} (tol {tol})");
    }

    fn assert_mat_close(m: Mat3, expected: [[f64; 3]; 3], tol: f64) {
        for r in 0..3 {
            for c in 0..3 {
                assert_close(m.0[r][c], expected[r][c], tol);
            }
        }
    }

    fn assert_vec_close(v: [f64; 3], expected: [f64; 3], tol: f64) {
        for i in 0..3 {
            assert_close(v[i], expected[i], tol);
        }
    }

    #[test]
    fn bt709_rgb_to_xyz_matches_standard() {
        assert_mat_close(
            BT709.rgb_to_xyz(),
            [
                [0.4124, 0.3576, 0.1805],
                [0.2126, 0.7152, 0.0722],
                [0.0193, 0.1192, 0.9505],
            ],
            1e-4,
        );
    }

    #[test]
    fn bt2020_luma_row() {
        let m = BT2020.rgb_to_xyz();
        assert_vec_close(m.0[1], [0.2627, 0.6780, 0.0593], 1e-4);
    }

    #[test]
    fn display_p3_rgb_to_xyz_matches_standard() {
        assert_mat_close(
            DISPLAY_P3.rgb_to_xyz(),
            [
                [0.4866, 0.2657, 0.1982],
                [0.2290, 0.6917, 0.0793],
                [0.0000, 0.0451, 1.0439],
            ],
            1e-4,
        );
    }

    #[test]
    fn bt709_to_bt2020() {
        assert_mat_close(
            rgb_to_rgb(&BT709, &BT2020),
            [
                [0.6274, 0.3293, 0.0433],
                [0.0691, 0.9195, 0.0114],
                [0.0164, 0.0880, 0.8956],
            ],
            1e-4,
        );
    }

    #[test]
    fn same_primaries_is_identity() {
        assert_mat_close(rgb_to_rgb(&BT709, &BT709), Mat3::IDENTITY.0, 1e-12);
    }

    #[test]
    fn identical_whites_adapt_to_identity() {
        assert_mat_close(bradford(D65, D65), Mat3::IDENTITY.0, 1e-12);
    }

    #[test]
    fn white_stays_white_under_adaptation() {
        let v = rgb_to_rgb(&DCI_P3, &DISPLAY_P3).mul_vec([1.0, 1.0, 1.0]);
        assert_vec_close(v, [1.0, 1.0, 1.0], 1e-9);
    }

    #[test]
    fn cie1931_xyz_is_identity() {
        assert_mat_close(CIE1931_XYZ.rgb_to_xyz(), Mat3::IDENTITY.0, 1e-12);
    }

    #[test]
    fn every_constant_maps_white_to_its_white_point() {
        let all = [
            BT709,
            BT2020,
            DISPLAY_P3,
            DCI_P3,
            ADOBE_RGB,
            PAL,
            NTSC,
            PAL_M,
            GENERIC_FILM,
            CIE1931_XYZ,
        ];
        for c in all {
            let [x, y] = c.w;
            let expected = [x / y, 1.0, (1.0 - x - y) / y];
            let got = c.rgb_to_xyz().mul_vec([1.0, 1.0, 1.0]);
            assert_vec_close(got, expected, 1e-9);
        }
    }

    #[test]
    fn valid_sets_never_panic_in_rgb_to_xyz() {
        let all = [
            BT709,
            BT2020,
            DISPLAY_P3,
            DCI_P3,
            ADOBE_RGB,
            PAL,
            NTSC,
            PAL_M,
            GENERIC_FILM,
            CIE1931_XYZ,
        ];
        for c in all {
            assert!(c.is_valid(), "named set rejected: {c:?}");
            let _ = c.rgb_to_xyz();
            let _ = c.xyz_to_rgb();
        }
    }

    #[test]
    fn is_valid_rejects_degenerate_and_non_finite() {
        let mut collinear = BT709;
        collinear.g = collinear.r;
        collinear.b = collinear.r;
        assert!(!collinear.is_valid());

        let mut nan = BT709;
        nan.r[0] = f64::NAN;
        assert!(!nan.is_valid());

        let mut inf = BT709;
        inf.w[0] = f64::INFINITY;
        assert!(!inf.is_valid());

        let mut zero_white_y = BT709;
        zero_white_y.w[1] = 0.0;
        assert!(!zero_white_y.is_valid());

        let mut zero_blue_y = BT709;
        zero_blue_y.b[1] = 0.0;
        assert!(!zero_blue_y.is_valid());
    }

    #[test]
    fn interpolate_endpoints_and_midpoint() {
        let at0 = BT709.interpolate(&BT2020, 0.0);
        assert_eq!(at0, BT709);

        let at1 = BT709.interpolate(&BT2020, 1.0);
        assert_eq!(at1.r, BT2020.r);
        assert_eq!(at1.g, BT2020.g);
        assert_eq!(at1.b, BT2020.b);
        assert_eq!(at1.w, BT709.w);

        let mid = BT709.interpolate(&BT2020, 0.5);
        assert_close(mid.r[0], (0.64 + 0.708) / 2.0, 1e-12);
        assert_close(mid.r[1], (0.33 + 0.292) / 2.0, 1e-12);
        assert_close(mid.g[0], (0.30 + 0.170) / 2.0, 1e-12);
        assert_close(mid.g[1], (0.60 + 0.797) / 2.0, 1e-12);
        assert_close(mid.b[0], (0.15 + 0.131) / 2.0, 1e-12);
        assert_close(mid.b[1], (0.06 + 0.046) / 2.0, 1e-12);
    }

    #[test]
    fn interpolate_clamps_t() {
        assert_eq!(BT709.interpolate(&BT2020, -3.0), BT709);
        assert_eq!(BT709.interpolate(&BT2020, 7.0).r, BT2020.r);
    }

    #[test]
    fn is_valid_rejects_singular_result_without_panicking() {
        // Area 1.5e-6 passes the area check, but the determinant of the
        // primary matrix is about 2 * area / (1000^3), far below 1e-12.
        let thin = Chromaticities {
            r: [0.0, 1000.0],
            g: [3e-6, 1000.0],
            b: [0.0, 1001.0],
            w: [0.3127, 0.3290],
        };
        assert!(!thin.is_valid());
    }
}
