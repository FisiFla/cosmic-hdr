//! BT.2390 EETF tone mapping.

use crate::tf::{pq_eotf, pq_inv_eotf};

/// BT.2390 EETF roll-off applied to max(R,G,B), preserving the RGB ratios.
/// `rgb` is linear light in nits. Returns linear nits.
pub fn tonemap_bt2390(rgb: [f64; 3], src_peak_nits: f64, dst_peak_nits: f64) -> [f64; 3] {
    if src_peak_nits <= dst_peak_nits {
        return rgb;
    }
    let m = rgb[0].max(rgb[1]).max(rgb[2]);
    if m <= 1e-6 {
        return rgb;
    }
    let sp = pq_inv_eotf(src_peak_nits);
    let e1 = (pq_inv_eotf(m) / sp).min(1.0);
    let max_lum = pq_inv_eotf(dst_peak_nits) / sp;
    let ks = 1.5 * max_lum - 0.5;
    let e2 = if e1 < ks {
        e1
    } else {
        let t = (e1 - ks) / (1.0 - ks);
        let t2 = t * t;
        let t3 = t2 * t;
        (2.0 * t3 - 3.0 * t2 + 1.0) * ks
            + (t3 - 2.0 * t2 + t) * (1.0 - ks)
            + (-2.0 * t3 + 3.0 * t2) * max_lum
    };
    let m2 = pq_eotf(e2 * sp);
    rgb.map(|c| c * (m2 / m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b} (tol {tol})");
    }

    #[test]
    fn identity_when_src_not_above_dst() {
        let v = [1234.0, 56.0, 7.0];
        assert_eq!(tonemap_bt2390(v, 1000.0, 1000.0), v);
        assert_eq!(tonemap_bt2390(v, 500.0, 1000.0), v);
    }

    #[test]
    fn peak_maps_to_destination_peak() {
        let out = tonemap_bt2390([4000.0; 3], 4000.0, 1000.0);
        for c in out {
            assert_close(c, 1000.0, 1e-6 * 1000.0);
        }
    }

    #[test]
    fn input_above_src_peak_clamps() {
        let out = tonemap_bt2390([8000.0, 0.0, 0.0], 4000.0, 1000.0);
        assert_close(out[0], 1000.0, 1e-3);
        assert_eq!(out[1], 0.0);
        assert_eq!(out[2], 0.0);
    }

    #[test]
    fn below_knee_is_untouched() {
        let out = tonemap_bt2390([50.0, 50.0, 50.0], 4000.0, 1000.0);
        for c in out {
            assert_close(c, 50.0, 1e-9);
        }
    }

    #[test]
    fn monotonic_and_bounded() {
        let mut prev = f64::NEG_INFINITY;
        for i in 0..200 {
            let level = 4000.0 * i as f64 / 199.0;
            let out = tonemap_bt2390([level; 3], 4000.0, 1000.0)[0];
            assert!(out >= prev - 1e-9, "decreased at {level}: {out} < {prev}");
            assert!(out <= 1000.0 + 1e-6, "exceeded peak at {level}: {out}");
            prev = out;
        }
    }

    #[test]
    fn ratios_preserved() {
        let out = tonemap_bt2390([2000.0, 1000.0, 500.0], 4000.0, 1000.0);
        assert_close(out[1] / out[0], 0.5, 1e-9);
        assert_close(out[2] / out[0], 0.25, 1e-9);
    }

    #[test]
    fn zeros_and_tiny_values_are_finite() {
        for v in [[0.0; 3], [1e-9, 1e-9, 1e-9], [-1e-7, 0.0, 1e-8]] {
            let out = tonemap_bt2390(v, 4000.0, 1000.0);
            assert!(out.iter().all(|c| c.is_finite()), "{v:?} -> {out:?}");
        }
    }
}
