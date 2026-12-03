//! Transfer functions (EOTFs / OETFs) and the HLG OOTF.
//!
//! Functions take and return one channel unless noted.

// SMPTE ST 2084 (PQ) constants.
const PQ_M1: f64 = 2610.0 / 16384.0;
const PQ_M2: f64 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f64 = 3424.0 / 4096.0;
const PQ_C2: f64 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f64 = 2392.0 / 4096.0 * 32.0;

// ARIB STD-B67 (HLG) constants.
const HLG_A: f64 = 0.17883277;
const HLG_B: f64 = 1.0 - 4.0 * HLG_A;

fn hlg_c() -> f64 {
    0.5 - HLG_A * (4.0 * HLG_A).ln()
}

/// Apply `f` to `|e|` and restore the sign of `e`. Gives `f(-x) = -f(x)`.
fn sign_preserving(e: f64, f: impl FnOnce(f64) -> f64) -> f64 {
    let v = f(e.abs());
    if e < 0.0 { -v } else { v }
}

/// PQ EOTF: code value `[0,1]` -> nits `[0,10000]`. `e` is clamped to `[0,1]`.
pub fn pq_eotf(e: f64) -> f64 {
    let e = e.clamp(0.0, 1.0);
    if e == 0.0 {
        return 0.0;
    }
    let p = e.powf(1.0 / PQ_M2);
    let num = (p - PQ_C1).max(0.0);
    let den = PQ_C2 - PQ_C3 * p;
    10000.0 * (num / den).powf(1.0 / PQ_M1)
}

/// PQ inverse EOTF: nits -> code value. `nits` is clamped to `[0,10000]`.
pub fn pq_inv_eotf(nits: f64) -> f64 {
    let y = nits.clamp(0.0, 10000.0) / 10000.0;
    let ym = y.powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * ym) / (1.0 + PQ_C3 * ym)).powf(PQ_M2)
}

/// HLG OETF: scene linear `[0,1]` -> signal `[0,1]`.
pub fn hlg_oetf(scene: f64) -> f64 {
    if scene <= 1.0 / 12.0 {
        (3.0 * scene).sqrt()
    } else {
        HLG_A * (12.0 * scene - HLG_B).ln() + hlg_c()
    }
}

/// HLG inverse OETF: signal -> scene linear.
pub fn hlg_inv_oetf(signal: f64) -> f64 {
    if signal <= 0.5 {
        signal * signal / 3.0
    } else {
        (((signal - hlg_c()) / HLG_A).exp() + HLG_B) / 12.0
    }
}

/// HLG OOTF on an RGB triple of scene-linear BT.2020 values:
/// `out = peak_nits * Ys^(gamma-1) * rgb`, with `Ys = 0.2627 r + 0.6780 g + 0.0593 b`.
/// Returns nits. `Ys <= 0` gives `[0,0,0]`.
pub fn hlg_ootf(rgb_scene: [f64; 3], peak_nits: f64, gamma: f64) -> [f64; 3] {
    let [r, g, b] = rgb_scene;
    let ys = 0.2627 * r + 0.6780 * g + 0.0593 * b;
    if ys <= 0.0 {
        return [0.0; 3];
    }
    let k = peak_nits * ys.powf(gamma - 1.0);
    [k * r, k * g, k * b]
}

/// Inverse of [`hlg_ootf`]: display light in nits (BT.2020 RGB) -> scene-linear
/// values, for a display with the nominal peak `peak_nits` and the system
/// gamma `gamma`: `out = Yd^((1-gamma)/gamma) * rgb / peak_nits`, with `Yd` the
/// luminance of `rgb / peak_nits`. `Yd <= 0` gives `[0,0,0]`.
///
/// A saturated colour near the peak comes out above 1.0: an HLG display
/// cannot show it that bright (pure blue ends at `0.0593^(gamma-1)` of the
/// peak).
pub fn hlg_inv_ootf(rgb_nits: [f64; 3], peak_nits: f64, gamma: f64) -> [f64; 3] {
    let d = rgb_nits.map(|c| c / peak_nits);
    let yd = 0.2627 * d[0] + 0.6780 * d[1] + 0.0593 * d[2];
    if yd <= 0.0 {
        return [0.0; 3];
    }
    let k = yd.powf((1.0 - gamma) / gamma);
    d.map(|c| k * c)
}

/// System gamma an HLG display with the nominal peak `peak_nits` applies
/// (BT.2100-2, table 5): 1.2 at 1000 cd/m², `1.2 + 0.42 log10(Lw / 1000)` from
/// 400 to 2000 cd/m² (note 5f), `1.2 * 1.111^log2(Lw / 1000)` outside of that
/// range (note 5g).
pub fn hlg_system_gamma(peak_nits: f64) -> f64 {
    let ratio = peak_nits / 1000.0;
    if (400.0..=2000.0).contains(&peak_nits) {
        1.2 + 0.42 * ratio.log10()
    } else {
        1.2 * 1.111f64.powf(ratio.log2())
    }
}

/// Piecewise sRGB EOTF, sign-preserving.
pub fn srgb_eotf(e: f64) -> f64 {
    sign_preserving(e, |a| {
        if a <= 0.04045 {
            a / 12.92
        } else {
            ((a + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// Piecewise sRGB inverse EOTF, sign-preserving.
pub fn srgb_inv_eotf(l: f64) -> f64 {
    sign_preserving(l, |a| {
        if a <= 0.0031308 {
            a * 12.92
        } else {
            1.055 * a.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// Pure power EOTF: `sign(e) * |e|^gamma`.
pub fn power_eotf(e: f64, gamma: f64) -> f64 {
    sign_preserving(e, |a| a.powf(gamma))
}

/// Pure power inverse EOTF: `sign(l) * |l|^(1/gamma)`.
pub fn power_inv_eotf(l: f64, gamma: f64) -> f64 {
    sign_preserving(l, |a| a.powf(1.0 / gamma))
}

/// Transfer functions a client surface or output may use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransferFunction {
    /// Piecewise sRGB.
    Srgb,
    /// Pure power 2.2.
    Gamma22,
    /// Pure power 2.8.
    Gamma28,
    /// Pure power 2.4.
    Bt1886,
    /// Pure power with the given exponent.
    Power(f64),
    /// Identity.
    Linear,
    /// SMPTE ST 2084 PQ (absolute luminance).
    St2084Pq,
    /// ARIB STD-B67 HLG.
    Hlg,
}

impl TransferFunction {
    /// Encoded triple -> linear light in nits.
    ///
    /// - `St2084Pq`: per-channel `pq_eotf` (absolute; ignores `max_nits`).
    /// - `Hlg`: per-channel `hlg_inv_oetf`, then `hlg_ootf(.., 1000.0, 1.2)`.
    /// - all others: per-channel EOTF (sign-preserving), times `max_nits`.
    pub fn decode_nits(&self, e: [f64; 3], max_nits: f64) -> [f64; 3] {
        match *self {
            TransferFunction::St2084Pq => e.map(pq_eotf),
            TransferFunction::Hlg => hlg_ootf(e.map(hlg_inv_oetf), 1000.0, 1.2),
            TransferFunction::Srgb => e.map(|x| srgb_eotf(x) * max_nits),
            TransferFunction::Gamma22 => e.map(|x| power_eotf(x, 2.2) * max_nits),
            TransferFunction::Gamma28 => e.map(|x| power_eotf(x, 2.8) * max_nits),
            TransferFunction::Bt1886 => e.map(|x| power_eotf(x, 2.4) * max_nits),
            TransferFunction::Power(g) => e.map(|x| power_eotf(x, g) * max_nits),
            TransferFunction::Linear => e.map(|x| x * max_nits),
        }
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

    #[test]
    fn pq_endpoints() {
        assert_close(pq_inv_eotf(10000.0), 1.0, 1e-12);
        assert_eq!(pq_eotf(0.0), 0.0);
        assert!(pq_inv_eotf(0.0) < 1e-5);
    }

    #[test]
    fn pq_reference_values() {
        assert_close(pq_inv_eotf(1000.0), 0.7518, 1e-3);
        assert_close(pq_inv_eotf(203.0), 0.5807, 1e-3);
        assert_close(pq_inv_eotf(100.0), 0.5081, 1e-3);
    }

    #[test]
    fn pq_round_trip() {
        for n in [0.01, 1.0, 80.0, 203.0, 1000.0, 4000.0, 10000.0] {
            let back = pq_eotf(pq_inv_eotf(n));
            assert!((back - n).abs() / n < 1e-9, "n={n} back={back}");
        }
    }

    #[test]
    fn hlg_oetf_values() {
        assert_close(hlg_oetf(1.0 / 12.0), 0.5, 1e-9);
        assert_close(hlg_oetf(1.0), 1.0, 1e-6);
    }

    #[test]
    fn hlg_round_trip() {
        for x in [0.0, 0.01, 1.0 / 12.0, 0.3, 1.0] {
            assert_close(hlg_inv_oetf(hlg_oetf(x)), x, 1e-9);
        }
    }

    #[test]
    fn srgb_reference_values() {
        assert_close(srgb_eotf(0.5), 0.21404, 1e-4);
        assert_close(srgb_inv_eotf(0.18), 0.46136, 1e-4);
    }

    #[test]
    fn srgb_and_power_round_trips() {
        for x in [0.0, 0.001, 0.02, 0.2, 0.5, 0.9, 1.0] {
            assert_close(srgb_eotf(srgb_inv_eotf(x)), x, 1e-9);
            assert_close(srgb_inv_eotf(srgb_eotf(x)), x, 1e-9);
            assert_close(power_eotf(power_inv_eotf(x, 2.2), 2.2), x, 1e-9);
            assert_close(power_inv_eotf(power_eotf(x, 2.2), 2.2), x, 1e-9);
        }
    }

    #[test]
    fn sign_preservation() {
        assert_eq!(srgb_eotf(-0.5), -srgb_eotf(0.5));
        assert_eq!(srgb_inv_eotf(-0.5), -srgb_inv_eotf(0.5));
        assert_eq!(power_eotf(-0.5, 2.2), -power_eotf(0.5, 2.2));
        assert_eq!(power_inv_eotf(-0.5, 2.2), -power_inv_eotf(0.5, 2.2));
    }

    #[test]
    fn hlg_system_gamma_values() {
        assert_close(hlg_system_gamma(1000.0), 1.2, 1e-12);
        assert_close(hlg_system_gamma(2000.0), 1.2 + 0.42 * 2f64.log10(), 1e-12);
        assert_close(hlg_system_gamma(400.0), 1.0329, 1e-4);
        // outside of 400..2000: one doubling multiplies by 1.111
        assert_close(hlg_system_gamma(4000.0), 1.2 * 1.111 * 1.111, 1e-12);
        assert_close(hlg_system_gamma(250.0), 1.2 / (1.111 * 1.111), 1e-12);
        // the two formulas meet within a hundredth and a bit
        assert_close(hlg_system_gamma(399.999), hlg_system_gamma(400.0), 0.012);
        assert_close(hlg_system_gamma(2000.001), hlg_system_gamma(2000.0), 0.012);
    }

    #[test]
    fn hlg_inv_ootf_undoes_the_ootf() {
        for &(peak, gamma) in &[(1000.0, 1.2), (600.0, 1.1068), (4000.0, 1.48)] {
            for scene in [
                [1.0, 1.0, 1.0],
                [0.5, 0.25, 0.1],
                [0.0, 0.0, 1.0],
                [0.02, 0.0, 0.0],
                [1e-6, 1e-6, 1e-6],
            ] {
                let nits = hlg_ootf(scene, peak, gamma);
                assert_vec_close(hlg_inv_ootf(nits, peak, gamma), scene, 1e-9);
            }
        }
        assert_eq!(hlg_inv_ootf([0.0; 3], 1000.0, 1.2), [0.0; 3]);
        assert_eq!(hlg_inv_ootf([-1.0, 0.0, 0.0], 1000.0, 1.2), [0.0; 3]);
    }

    #[test]
    fn hlg_ootf_unit_and_zero() {
        assert_vec_close(hlg_ootf([1.0, 1.0, 1.0], 1000.0, 1.2), [1000.0; 3], 1e-6);
        let z = hlg_ootf([0.0, 0.0, 0.0], 1000.0, 1.2);
        assert_eq!(z, [0.0; 3]);
        assert!(z.iter().all(|v| !v.is_nan()));
    }

    #[test]
    fn gamma22_decode_scales_by_max() {
        assert_vec_close(
            TransferFunction::Gamma22.decode_nits([1.0, 1.0, 1.0], 80.0),
            [80.0; 3],
            1e-9,
        );
    }
}
