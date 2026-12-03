//! Protocol-independent image descriptions and the validating builder that
//! turns wp_image_description_creator_params_v1 requests into them.

use crate::pipeline::SurfaceDecode;
use crate::primaries::{
    ADOBE_RGB, BT709, BT2020, CIE1931_XYZ, Chromaticities, DCI_P3, DISPLAY_P3, GENERIC_FILM, NTSC,
    PAL, PAL_M,
};
use crate::tf::TransferFunction;

/// Named primaries of wp_color_manager_v1. Discriminants are the wire values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum NamedPrimaries {
    Srgb = 1,
    PalM = 2,
    Pal = 3,
    Ntsc = 4,
    GenericFilm = 5,
    Bt2020 = 6,
    Cie1931Xyz = 7,
    DciP3 = 8,
    DisplayP3 = 9,
    AdobeRgb = 10,
}

impl NamedPrimaries {
    /// Every named set, in discriminant order.
    pub const ALL: [NamedPrimaries; 10] = [
        NamedPrimaries::Srgb,
        NamedPrimaries::PalM,
        NamedPrimaries::Pal,
        NamedPrimaries::Ntsc,
        NamedPrimaries::GenericFilm,
        NamedPrimaries::Bt2020,
        NamedPrimaries::Cie1931Xyz,
        NamedPrimaries::DciP3,
        NamedPrimaries::DisplayP3,
        NamedPrimaries::AdobeRgb,
    ];

    pub fn from_wire(value: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.wire() == value)
    }

    pub fn wire(self) -> u32 {
        self as u32
    }

    pub fn chromaticities(self) -> Chromaticities {
        match self {
            NamedPrimaries::Srgb => BT709,
            NamedPrimaries::PalM => PAL_M,
            NamedPrimaries::Pal => PAL,
            NamedPrimaries::Ntsc => NTSC,
            NamedPrimaries::GenericFilm => GENERIC_FILM,
            NamedPrimaries::Bt2020 => BT2020,
            NamedPrimaries::Cie1931Xyz => CIE1931_XYZ,
            NamedPrimaries::DciP3 => DCI_P3,
            NamedPrimaries::DisplayP3 => DISPLAY_P3,
            NamedPrimaries::AdobeRgb => ADOBE_RGB,
        }
    }

    /// The named set equal to `c` (every coordinate within 1e-6), if any.
    pub fn from_chromaticities(c: &Chromaticities) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| chromaticities_close(&p.chromaticities(), c))
    }
}

fn chromaticities_close(a: &Chromaticities, b: &Chromaticities) -> bool {
    let pairs = [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.w, b.w)];
    pairs
        .iter()
        .all(|(p, q)| (p[0] - q[0]).abs() <= 1e-6 && (p[1] - q[1]).abs() <= 1e-6)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Luminances {
    /// cd/m²
    pub min: f64,
    pub max: f64,
    pub reference: f64,
}

/// How pixel values map to light. Immutable once built.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageDescription {
    pub tf: TransferFunction,
    pub primaries: Chromaticities,
    pub luminances: Luminances,
    /// Mastering display primaries, when given.
    pub mastering_primaries: Option<Chromaticities>,
    /// Mastering display (min, max) luminance in cd/m², when given.
    pub mastering_luminance: Option<(f64, f64)>,
    pub max_cll: Option<f64>,
    pub max_fall: Option<f64>,
}

impl ImageDescription {
    /// Default luminances implied by a transfer function:
    /// Bt1886 -> 0.01 / 100 / 100; St2084Pq -> 0.005 / 10000.005 / 203;
    /// Hlg -> 0.005 / 1000 / 203; everything else -> 0.2 / 80 / 80.
    pub fn default_luminances(tf: TransferFunction) -> Luminances {
        match tf {
            TransferFunction::Bt1886 => Luminances {
                min: 0.01,
                max: 100.0,
                reference: 100.0,
            },
            TransferFunction::St2084Pq => Luminances {
                min: 0.005,
                max: 10000.005,
                reference: 203.0,
            },
            TransferFunction::Hlg => Luminances {
                min: 0.005,
                max: 1000.0,
                reference: 203.0,
            },
            _ => Luminances {
                min: 0.2,
                max: 80.0,
                reference: 80.0,
            },
        }
    }

    /// What unmanaged (SDR) content is: Gamma22, BT709, 0.2 / 80 / 80, nothing else set.
    pub fn srgb() -> Self {
        ImageDescription {
            tf: TransferFunction::Gamma22,
            primaries: BT709,
            luminances: Self::default_luminances(TransferFunction::Gamma22),
            mastering_primaries: None,
            mastering_luminance: None,
            max_cll: None,
            max_fall: None,
        }
    }

    /// What an HDR10 output expects: St2084Pq, BT2020,
    /// luminances 0.005 / 10000.005 / `sdr_nits`,
    /// mastering_primaries Some(BT2020), mastering_luminance Some((0.0, peak_nits)),
    /// max_cll Some(peak_nits), max_fall None.
    ///
    /// The mastering minimum is the black point (see `black_point`). The
    /// output stage shows the value 0.0 as 0 cd/m², so that is what a client
    /// rendering for this description has to be told.
    pub fn hdr_output(sdr_nits: f64, peak_nits: f64) -> Self {
        ImageDescription {
            tf: TransferFunction::St2084Pq,
            primaries: BT2020,
            luminances: Luminances {
                min: 0.005,
                max: 10000.005,
                reference: sdr_nits,
            },
            mastering_primaries: Some(BT2020),
            mastering_luminance: Some((0.0, peak_nits)),
            max_cll: Some(peak_nits),
            max_fall: None,
        }
    }

    /// Windows scRGB: Linear, BT709, luminances 0.0 / 80.0 / 203.0,
    /// mastering_primaries Some(BT2020), nothing else set.
    pub fn windows_scrgb() -> Self {
        ImageDescription {
            tf: TransferFunction::Linear,
            primaries: BT709,
            luminances: Luminances {
                min: 0.0,
                max: 80.0,
                reference: 203.0,
            },
            mastering_primaries: Some(BT2020),
            mastering_luminance: None,
            max_cll: None,
            max_fall: None,
        }
    }

    /// Target colour volume primaries: mastering primaries, else the primaries.
    pub fn target_primaries(&self) -> Chromaticities {
        self.mastering_primaries.unwrap_or(self.primaries)
    }

    /// Target (min, max) luminance: mastering luminance, else (luminances.min, luminances.max).
    pub fn target_luminance(&self) -> (f64, f64) {
        self.mastering_luminance
            .unwrap_or((self.luminances.min, self.luminances.max))
    }

    /// Brightest luminance the content is expected to contain, in cd/m²:
    /// max_cll if Some and > 0; else mastering max if Some; else 1000.0 for
    /// St2084Pq and Hlg; else luminances.max. Never below luminances.reference.
    pub fn content_peak(&self) -> f64 {
        let peak = match self.max_cll {
            Some(cll) if cll > 0.0 => cll,
            _ => match self.mastering_luminance {
                Some((_, max)) => max,
                None => match self.tf {
                    TransferFunction::St2084Pq | TransferFunction::Hlg => 1000.0,
                    _ => self.luminances.max,
                },
            },
        };
        peak.max(self.luminances.reference)
    }

    /// Luminance the content treats as black, in cd/m².
    ///
    /// Relative transfer functions put black at code value zero, which decodes
    /// to zero. St2084Pq and Hlg are absolute, so their black is the darkest
    /// level of the mastering display when that is given (and darker than
    /// reference white), else zero.
    pub fn black_point(&self) -> f64 {
        match (self.tf, self.mastering_luminance) {
            (TransferFunction::St2084Pq | TransferFunction::Hlg, Some((min, _)))
                if min < self.luminances.reference * 0.5 =>
            {
                min
            }
            _ => 0.0,
        }
    }

    /// Parameters for the renderer:
    /// tf, primaries, max_nits = luminances.max, ref_nits = luminances.reference,
    /// peak_nits = content_peak(), black_nits = black_point().
    pub fn decode(&self) -> SurfaceDecode {
        SurfaceDecode {
            tf: self.tf,
            primaries: self.primaries,
            max_nits: self.luminances.max,
            ref_nits: self.luminances.reference,
            peak_nits: self.content_peak(),
            black_nits: self.black_point(),
        }
    }

    /// True when rendering this is the same as rendering unmanaged content:
    /// `decode()` equals `ImageDescription::srgb().decode()`.
    pub fn is_default(&self) -> bool {
        self.decode() == ImageDescription::srgb().decode()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildError {
    /// A property was set twice.
    AlreadySet,
    /// tf or primaries missing at build time.
    IncompleteSet,
    /// Luminance values out of order.
    InvalidLuminance,
    /// Power exponent outside 1.0..=10.0.
    InvalidTf,
    /// Well-formed request the compositor cannot render (degenerate primaries).
    Unsupported,
}

/// HDR static metadata naming more than this many cd/m² is not believed:
/// PQ ends at 10000, and some programs write values like ten million.
pub const SANE_METADATA_NITS: f64 = 10_000.0;

/// Collects the parameters of wp_image_description_creator_params_v1.
#[derive(Debug, Clone, Default)]
pub struct ImageDescriptionBuilder {
    tf: Option<TransferFunction>,
    primaries: Option<Chromaticities>,
    luminances: Option<Luminances>,
    mastering_primaries: Option<Chromaticities>,
    mastering_luminance: Option<(f64, f64)>,
    max_cll: Option<f64>,
    max_fall: Option<f64>,
}

impl ImageDescriptionBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// AlreadySet if a tf (named or power) was set before.
    pub fn set_tf(&mut self, tf: TransferFunction) -> Result<(), BuildError> {
        if self.tf.is_some() {
            return Err(BuildError::AlreadySet);
        }
        self.tf = Some(tf);
        Ok(())
    }

    /// InvalidTf unless 1.0 <= exponent <= 10.0 (checked first), then as set_tf
    /// with TransferFunction::Power(exponent).
    pub fn set_tf_power(&mut self, exponent: f64) -> Result<(), BuildError> {
        if !(1.0..=10.0).contains(&exponent) {
            return Err(BuildError::InvalidTf);
        }
        self.set_tf(TransferFunction::Power(exponent))
    }

    /// AlreadySet if primaries (named or explicit) were set before.
    pub fn set_primaries(&mut self, primaries: Chromaticities) -> Result<(), BuildError> {
        if self.primaries.is_some() {
            return Err(BuildError::AlreadySet);
        }
        self.primaries = Some(primaries);
        Ok(())
    }

    /// InvalidLuminance if max <= min or reference <= min (checked first);
    /// AlreadySet if set before.
    pub fn set_luminances(&mut self, min: f64, max: f64, reference: f64) -> Result<(), BuildError> {
        if max <= min || reference <= min {
            return Err(BuildError::InvalidLuminance);
        }
        if self.luminances.is_some() {
            return Err(BuildError::AlreadySet);
        }
        self.luminances = Some(Luminances {
            min,
            max,
            reference,
        });
        Ok(())
    }

    /// AlreadySet if set before.
    pub fn set_mastering_primaries(&mut self, primaries: Chromaticities) -> Result<(), BuildError> {
        if self.mastering_primaries.is_some() {
            return Err(BuildError::AlreadySet);
        }
        self.mastering_primaries = Some(primaries);
        Ok(())
    }

    /// InvalidLuminance if max <= min (checked first); AlreadySet if set before.
    pub fn set_mastering_luminance(&mut self, min: f64, max: f64) -> Result<(), BuildError> {
        if max <= min {
            return Err(BuildError::InvalidLuminance);
        }
        if self.mastering_luminance.is_some() {
            return Err(BuildError::AlreadySet);
        }
        self.mastering_luminance = Some((min, max));
        Ok(())
    }

    /// Overwrites; never fails.
    pub fn set_max_cll(&mut self, nits: f64) {
        self.max_cll = Some(nits);
    }

    pub fn set_max_fall(&mut self, nits: f64) {
        self.max_fall = Some(nits);
    }

    /// Checks, in this order:
    /// 1. tf and primaries both set, else IncompleteSet.
    /// 2. primaries pass `is_valid` and every luminance value is finite, else
    ///    Unsupported.
    ///
    /// The HDR static metadata (mastering primaries and luminance, max_cll,
    /// max_fall) never fails a description. A game writes it, Wine and
    /// gamescope hand it on unchecked, and neither waits for `ready` before
    /// using the description, so failing it here ends the client with a
    /// protocol error on its next request. What cannot be right is left out
    /// instead, which is what KWin does:
    /// - mastering primaries that are not `is_valid` (gamescope 3.17 sends
    ///   overflowed coordinates for every game that gives metadata);
    /// - max_cll or max_fall of 0, CTA-861's "unknown";
    /// - all of the luminance metadata when any of it is above
    ///   `SANE_METADATA_NITS`;
    /// - max_fall above max_cll. The protocol asks for the invalid_luminance
    ///   error there; KWin does not raise it either.
    ///
    /// Luminances default to `default_luminances(tf)`. For St2084Pq with
    /// explicitly set luminances, `max` is replaced by `min + 10000.0`.
    pub fn build(&self) -> Result<ImageDescription, BuildError> {
        let (tf, primaries) = match (self.tf, self.primaries) {
            (Some(tf), Some(p)) => (tf, p),
            _ => return Err(BuildError::IncompleteSet),
        };

        if !primaries.is_valid() {
            return Err(BuildError::Unsupported);
        }
        let mut finite_values = Vec::with_capacity(7);
        if let Some(l) = self.luminances {
            finite_values.extend([l.min, l.max, l.reference]);
        }
        if let Some((min, max)) = self.mastering_luminance {
            finite_values.extend([min, max]);
        }
        finite_values.extend(self.max_cll);
        finite_values.extend(self.max_fall);
        if !finite_values.iter().all(|v| v.is_finite()) {
            return Err(BuildError::Unsupported);
        }

        let mastering_primaries = self.mastering_primaries.filter(|m| m.is_valid());
        let mut mastering_luminance = self.mastering_luminance;
        let mut max_cll = self.max_cll.filter(|v| *v > 0.0);
        let mut max_fall = self.max_fall.filter(|v| *v > 0.0);
        let brightest = [max_cll, max_fall, mastering_luminance.map(|(_, max)| max)]
            .into_iter()
            .flatten()
            .fold(0.0, f64::max);
        if brightest > SANE_METADATA_NITS {
            mastering_luminance = None;
            max_cll = None;
            max_fall = None;
        }
        if let (Some(cll), Some(fall)) = (max_cll, max_fall) {
            if fall > cll {
                max_fall = None;
            }
        }

        let luminances = match self.luminances {
            Some(l) if tf == TransferFunction::St2084Pq => Luminances {
                max: l.min + 10000.0,
                ..l
            },
            Some(l) => l,
            None => ImageDescription::default_luminances(tf),
        };

        Ok(ImageDescription {
            tf,
            primaries,
            luminances,
            mastering_primaries,
            mastering_luminance,
            max_cll,
            max_fall,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{decode_surface, encode_pq_output};
    use crate::tf::pq_inv_eotf;

    fn builder_with(tf: TransferFunction, primaries: Chromaticities) -> ImageDescriptionBuilder {
        let mut b = ImageDescriptionBuilder::new();
        b.set_tf(tf).unwrap();
        b.set_primaries(primaries).unwrap();
        b
    }

    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b} (tol {tol})");
    }

    #[test]
    fn named_primaries_roundtrip() {
        for p in NamedPrimaries::ALL {
            assert_eq!(NamedPrimaries::from_wire(p.wire()), Some(p));
            assert_eq!(
                NamedPrimaries::from_chromaticities(&p.chromaticities()),
                Some(p)
            );
        }
        assert_eq!(NamedPrimaries::from_wire(0), None);
        assert_eq!(NamedPrimaries::from_wire(11), None);

        let mut off = BT709;
        off.r[0] += 0.01;
        assert_eq!(NamedPrimaries::from_chromaticities(&off), None);
    }

    #[test]
    fn default_luminances_by_tf() {
        let bt1886 = ImageDescription::default_luminances(TransferFunction::Bt1886);
        assert_eq!(
            bt1886,
            Luminances {
                min: 0.01,
                max: 100.0,
                reference: 100.0
            }
        );
        let pq = ImageDescription::default_luminances(TransferFunction::St2084Pq);
        assert_eq!(
            pq,
            Luminances {
                min: 0.005,
                max: 10000.005,
                reference: 203.0
            }
        );
        let hlg = ImageDescription::default_luminances(TransferFunction::Hlg);
        assert_eq!(
            hlg,
            Luminances {
                min: 0.005,
                max: 1000.0,
                reference: 203.0
            }
        );
        let other = ImageDescription::default_luminances(TransferFunction::Gamma22);
        assert_eq!(
            other,
            Luminances {
                min: 0.2,
                max: 80.0,
                reference: 80.0
            }
        );
    }

    #[test]
    fn builder_minimal() {
        let d = builder_with(TransferFunction::Gamma22, BT709)
            .build()
            .unwrap();
        assert_eq!(d, ImageDescription::srgb());
        assert!(d.is_default());
    }

    #[test]
    fn builder_incomplete() {
        let mut only_tf = ImageDescriptionBuilder::new();
        only_tf.set_tf(TransferFunction::Gamma22).unwrap();
        assert_eq!(only_tf.build(), Err(BuildError::IncompleteSet));

        let mut only_primaries = ImageDescriptionBuilder::new();
        only_primaries.set_primaries(BT709).unwrap();
        assert_eq!(only_primaries.build(), Err(BuildError::IncompleteSet));
    }

    #[test]
    fn builder_already_set() {
        let mut b = ImageDescriptionBuilder::new();
        b.set_tf(TransferFunction::Gamma22).unwrap();
        assert_eq!(
            b.set_tf(TransferFunction::Gamma28),
            Err(BuildError::AlreadySet)
        );

        let mut b = ImageDescriptionBuilder::new();
        b.set_tf(TransferFunction::Gamma22).unwrap();
        assert_eq!(b.set_tf_power(2.2), Err(BuildError::AlreadySet));

        let mut b = ImageDescriptionBuilder::new();
        b.set_tf_power(2.2).unwrap();
        assert_eq!(b.set_tf_power(2.2), Err(BuildError::AlreadySet));

        let mut b = ImageDescriptionBuilder::new();
        b.set_primaries(BT709).unwrap();
        assert_eq!(b.set_primaries(BT2020), Err(BuildError::AlreadySet));

        let mut b = ImageDescriptionBuilder::new();
        b.set_luminances(0.2, 80.0, 80.0).unwrap();
        assert_eq!(
            b.set_luminances(0.2, 80.0, 80.0),
            Err(BuildError::AlreadySet)
        );

        let mut b = ImageDescriptionBuilder::new();
        b.set_mastering_primaries(BT2020).unwrap();
        assert_eq!(
            b.set_mastering_primaries(BT2020),
            Err(BuildError::AlreadySet)
        );

        let mut b = ImageDescriptionBuilder::new();
        b.set_mastering_luminance(0.005, 1000.0).unwrap();
        assert_eq!(
            b.set_mastering_luminance(0.005, 1000.0),
            Err(BuildError::AlreadySet)
        );
    }

    #[test]
    fn builder_invalid_values() {
        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(b.set_tf_power(0.9), Err(BuildError::InvalidTf));
        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(b.set_tf_power(10.1), Err(BuildError::InvalidTf));
        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(b.set_tf_power(1.0), Ok(()));
        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(b.set_tf_power(10.0), Ok(()));

        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(
            b.set_luminances(1.0, 1.0, 5.0),
            Err(BuildError::InvalidLuminance)
        );
        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(
            b.set_luminances(1.0, 5.0, 1.0),
            Err(BuildError::InvalidLuminance)
        );

        let mut b = ImageDescriptionBuilder::new();
        assert_eq!(
            b.set_mastering_luminance(5.0, 5.0),
            Err(BuildError::InvalidLuminance)
        );
    }

    /// Metadata that cannot be right is left out, never a reason to fail.
    #[test]
    fn builder_tolerates_bad_metadata() {
        // what gamescope 3.17 sends for BT.2020 mastering primaries: its
        // conversion to the protocol's unit overflows 32 bits
        let overflowed = Chromaticities {
            r: [0.020805, 0.034301],
            g: [-0.001798, 0.023905],
            b: [-0.040798, -0.039899],
            w: [-0.030897, -0.014597],
        };
        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_mastering_primaries(overflowed).unwrap();
        b.set_mastering_luminance(0.005, 203.0).unwrap();
        b.set_max_cll(203.0);
        b.set_max_fall(102.0);
        let d = b.build().unwrap();
        assert_eq!(d.mastering_primaries, None);
        assert_eq!(d.target_primaries(), BT2020);
        assert_eq!(d.mastering_luminance, Some((0.005, 203.0)));
        assert_eq!((d.max_cll, d.max_fall), (Some(203.0), Some(102.0)));
        assert_eq!(d.content_peak(), 203.0);

        // zero is "unknown"
        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_max_cll(0.0);
        b.set_max_fall(400.0);
        let d = b.build().unwrap();
        assert_eq!((d.max_cll, d.max_fall), (None, Some(400.0)));
        assert_eq!(d.content_peak(), 1000.0);

        // max_fall above max_cll: max_fall goes
        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_max_cll(400.0);
        b.set_max_fall(500.0);
        let d = b.build().unwrap();
        assert_eq!((d.max_cll, d.max_fall), (Some(400.0), None));

        // ten million nits: none of the luminance metadata is believed
        for which in 0..3 {
            let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
            b.set_mastering_primaries(BT2020).unwrap();
            b.set_mastering_luminance(0.005, if which == 0 { 1e7 } else { 1000.0 })
                .unwrap();
            b.set_max_cll(if which == 1 { 1e7 } else { 800.0 });
            b.set_max_fall(if which == 2 { 1e7 } else { 400.0 });
            let d = b.build().unwrap();
            assert_eq!(d.mastering_luminance, None, "case {which}");
            assert_eq!((d.max_cll, d.max_fall), (None, None), "case {which}");
            assert_eq!(d.mastering_primaries, Some(BT2020));
            assert_eq!(d.content_peak(), 1000.0);
            assert_eq!(d.black_point(), 0.0);
        }
        // exactly 10000 is PQ's own limit and stays
        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_mastering_luminance(0.005, 10_000.0).unwrap();
        b.set_max_cll(10_000.0);
        let d = b.build().unwrap();
        assert_eq!(d.mastering_luminance, Some((0.005, 10_000.0)));
        assert_eq!(d.max_cll, Some(10_000.0));
    }

    #[test]
    fn builder_pq_luminances() {
        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_luminances(0.01, 500.0, 100.0).unwrap();
        let d = b.build().unwrap();
        assert_close(d.luminances.max, 10000.01, 1e-9);
        assert_eq!(d.luminances.reference, 100.0);
    }

    #[test]
    fn builder_degenerate_primaries() {
        let mut same = BT709;
        same.g = same.r;
        same.b = same.r;
        assert_eq!(
            builder_with(TransferFunction::Gamma22, same).build(),
            Err(BuildError::Unsupported)
        );

        let mut nan = BT709;
        nan.g[0] = f64::NAN;
        assert_eq!(
            builder_with(TransferFunction::Gamma22, nan).build(),
            Err(BuildError::Unsupported)
        );
    }

    #[test]
    fn content_peak_rules() {
        let pq = builder_with(TransferFunction::St2084Pq, BT2020)
            .build()
            .unwrap();
        assert_eq!(pq.content_peak(), 1000.0);

        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_mastering_luminance(0.005, 4000.0).unwrap();
        let mastered = b.build().unwrap();
        assert_eq!(mastered.content_peak(), 4000.0);

        let mut b = builder_with(TransferFunction::St2084Pq, BT2020);
        b.set_mastering_luminance(0.005, 4000.0).unwrap();
        b.set_max_cll(600.0);
        assert_eq!(b.build().unwrap().content_peak(), 600.0);

        let mut b = builder_with(TransferFunction::Gamma22, BT709);
        b.set_luminances(0.2, 80.0, 203.0).unwrap();
        b.set_max_cll(50.0);
        assert_eq!(b.build().unwrap().content_peak(), 203.0);

        let gamma = builder_with(TransferFunction::Gamma22, BT709)
            .build()
            .unwrap();
        assert_eq!(gamma.content_peak(), 80.0);

        assert_eq!(ImageDescription::windows_scrgb().content_peak(), 203.0);
    }

    #[test]
    fn hdr_output_is_identity() {
        let d = ImageDescription::hdr_output(200.0, 800.0);
        let decode = d.decode();
        for nits in [10.0, 200.0, 800.0] {
            let c = pq_inv_eotf(nits);
            let e = [c, c, c];
            let i = decode_surface(e, &decode, 200.0, 800.0, &BT709);
            let back = encode_pq_output(i, 200.0, 800.0, &BT709);
            for ch in 0..3 {
                assert_close(back[ch], e[ch], 1e-6);
            }
        }
    }

    #[test]
    fn srgb_decode_matches_const() {
        assert_eq!(ImageDescription::srgb().decode(), SurfaceDecode::SRGB);
    }
}
