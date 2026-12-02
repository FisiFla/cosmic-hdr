/// Value for the connector `Colorspace` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ConnectorColorspace {
    /// Driver default colourspace (kernel value 0).
    #[default]
    Default,
    /// BT.2020 RGB.
    Bt2020Rgb,
    /// BT.2020 YCbCr.
    Bt2020Ycc,
}

impl ConnectorColorspace {
    /// Name of the enum entry as the kernel spells it:
    /// "Default", "BT2020_RGB", "BT2020_YCC".
    pub fn kernel_name(&self) -> &'static str {
        match self {
            ConnectorColorspace::Default => "Default",
            ConnectorColorspace::Bt2020Rgb => "BT2020_RGB",
            ConnectorColorspace::Bt2020Ycc => "BT2020_YCC",
        }
    }
}

/// Electro-optical transfer function for `HDR_OUTPUT_METADATA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HdrEotf {
    /// Traditional gamma, SDR luminance range.
    TraditionalSdr = 0,
    /// Traditional gamma, HDR luminance range.
    TraditionalHdr = 1,
    /// SMPTE ST 2084 (PQ).
    St2084Pq = 2,
    /// Hybrid Log-Gamma.
    Hlg = 3,
}

/// CTA-861.3 static metadata type 1, as carried by `HDR_OUTPUT_METADATA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HdrStaticMetadata {
    /// Electro-optical transfer function.
    pub eotf: HdrEotf,
    /// xy of three primaries in units of 0.00002.
    pub display_primaries: [(u16, u16); 3],
    /// xy of the white point in units of 0.00002.
    pub white_point: (u16, u16),
    /// cd/m², units of 1.
    pub max_display_mastering_luminance: u16,
    /// cd/m², units of 0.0001.
    pub min_display_mastering_luminance: u16,
    /// Maximum content light level, cd/m².
    pub max_cll: u16,
    /// Maximum frame-average light level, cd/m².
    pub max_fall: u16,
}

fn put_u16(out: &mut [u8; 32], offset: usize, value: u16) {
    out[offset..offset + 2].copy_from_slice(&value.to_ne_bytes());
}

impl HdrStaticMetadata {
    /// Byte image of the kernel's `struct hdr_output_metadata`
    /// (native endian). Layout, verified with the C header on this machine,
    /// sizeof = 32:
    ///   0..4   u32 metadata_type = 0 (HDMI_STATIC_METADATA_TYPE1)
    ///   4      u8  eotf
    ///   5      u8  metadata_type = 0
    ///   6..18  u16 x,y for display_primaries[0..3]
    ///   18..22 u16 x,y white_point
    ///   22..24 u16 max_display_mastering_luminance
    ///   24..26 u16 min_display_mastering_luminance
    ///   26..28 u16 max_cll
    ///   28..30 u16 max_fall
    ///   30..32 zero padding
    pub fn to_bytes(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0..4].copy_from_slice(&0u32.to_ne_bytes());
        out[4] = self.eotf as u8;
        out[5] = 0;
        for (i, (x, y)) in self.display_primaries.iter().enumerate() {
            put_u16(&mut out, 6 + i * 4, *x);
            put_u16(&mut out, 8 + i * 4, *y);
        }
        put_u16(&mut out, 18, self.white_point.0);
        put_u16(&mut out, 20, self.white_point.1);
        put_u16(&mut out, 22, self.max_display_mastering_luminance);
        put_u16(&mut out, 24, self.min_display_mastering_luminance);
        put_u16(&mut out, 26, self.max_cll);
        put_u16(&mut out, 28, self.max_fall);
        out
    }
}

/// Colour signalling for all connectors of a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ColorState {
    /// Value of the connector `Colorspace` property.
    pub colorspace: ConnectorColorspace,
    /// Static HDR metadata for `HDR_OUTPUT_METADATA`, `None` clears it.
    pub hdr_metadata: Option<HdrStaticMetadata>,
}

#[cfg(test)]
mod test {
    use super::*;

    fn sample_metadata() -> HdrStaticMetadata {
        HdrStaticMetadata {
            eotf: HdrEotf::St2084Pq,
            display_primaries: [(34000, 16000), (13250, 34500), (7500, 3000)],
            white_point: (15635, 16450),
            max_display_mastering_luminance: 1000,
            min_display_mastering_luminance: 50,
            max_cll: 1000,
            max_fall: 400,
        }
    }

    #[test]
    fn hdr_metadata_to_bytes() {
        let bytes = sample_metadata().to_bytes();
        assert_eq!(bytes.len(), 32);
        assert_eq!(&bytes[0..4], &[0, 0, 0, 0]);
        assert_eq!(bytes[4], 2);
        assert_eq!(bytes[5], 0);
        let u16_at = |off: usize| u16::from_ne_bytes([bytes[off], bytes[off + 1]]);
        assert_eq!(u16_at(6), 34000);
        assert_eq!(u16_at(8), 16000);
        assert_eq!(u16_at(18), 15635);
        assert_eq!(u16_at(20), 16450);
        assert_eq!(u16_at(22), 1000);
        assert_eq!(u16_at(24), 50);
        assert_eq!(u16_at(26), 1000);
        assert_eq!(u16_at(28), 400);
        assert_eq!(&bytes[30..32], &[0, 0]);
    }

    #[test]
    fn kernel_names() {
        assert_eq!(ConnectorColorspace::Default.kernel_name(), "Default");
        assert_eq!(ConnectorColorspace::Bt2020Rgb.kernel_name(), "BT2020_RGB");
        assert_eq!(ConnectorColorspace::Bt2020Ycc.kernel_name(), "BT2020_YCC");
    }

    #[test]
    fn color_state_default() {
        let state = ColorState::default();
        assert_eq!(state.colorspace, ConnectorColorspace::Default);
        assert_eq!(state.hdr_metadata, None);
    }
}
