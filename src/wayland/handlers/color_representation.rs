// SPDX-License-Identifier: GPL-3.0-only

//! `wp_color_representation_v1`: what a client says about its YCbCr buffers
//! goes to the buffer, where the EGL import reads it.

use smithay::{
    backend::allocator::{
        Buffer as _, Fourcc,
        dmabuf::{ChromaSiting, YuvColorSpace, YuvHints, YuvRange},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{
        compositor::{
            BufferAssignment, SurfaceAttributes, SurfaceData, TraversalAction, is_sync_subsurface,
            with_surface_tree_upward,
        },
        dmabuf::get_dmabuf,
    },
};

use crate::{
    state::State,
    wayland::protocols::color_representation::{
        ChromaLocation, Coefficients, ColorRepresentation, ColorRepresentationHandler, Range,
        delegate_color_representation, surface_color_representation,
    },
};

impl ColorRepresentationHandler for State {}

delegate_color_representation!(State);

/// `Some(true)` for a YCbCr format with 4:2:0 subsampling, `Some(false)` for
/// any other YCbCr format, `None` for everything else.
fn ycbcr_is_420(format: Fourcc) -> Option<bool> {
    use Fourcc::*;
    match format {
        Nv12 | Nv21 | Nv15 | P010 | P012 | P016 | Yuv420 | Yvu420 | Yuv420_8bit | Yuv420_10bit
        | Y0l0 | Y0l2 | X0l0 | X0l2 => Some(true),
        Nv16 | Nv61 | Nv24 | Nv42 | P210 | Yuyv | Yvyu | Uyvy | Vyuy | Yuv422 | Yvu422 | Yuv444
        | Yvu444 | Yuv410 | Yvu410 | Yuv411 | Yvu411 | Ayuv | Xyuv8888 | Vuy888 | Vuy101010
        | Y210 | Y212 | Y216 | Y410 | Y412 | Y416 | Xvyu2101010 | Xvyu12_16161616
        | Xvyu16161616 | Q410 | Q401 => Some(false),
        _ => None,
    }
}

/// What the import of a buffer of `format` is told about its contents.
///
/// Nothing for a buffer that is not YCbCr, and nothing for what does not fit
/// the format (identity coefficients on a YCbCr buffer, a chroma location on
/// one without 4:2:0 subsampling): the protocol's `pixel_format` error is not
/// raised for these.
pub fn yuv_hints(representation: ColorRepresentation, format: Fourcc) -> YuvHints {
    let Some(is_420) = ycbcr_is_420(format) else {
        return YuvHints::default();
    };
    let mut hints = YuvHints::default();
    if let Some((coefficients, range)) = representation.coefficients {
        let color_space = match coefficients {
            Coefficients::Identity => None,
            Coefficients::Bt601 => Some(YuvColorSpace::Bt601),
            Coefficients::Bt709 => Some(YuvColorSpace::Bt709),
            Coefficients::Bt2020 => Some(YuvColorSpace::Bt2020),
        };
        if color_space.is_some() {
            hints.color_space = color_space;
            hints.range = Some(match range {
                Range::Full => YuvRange::Full,
                Range::Limited => YuvRange::Limited,
            });
        }
    }
    if let Some(location) = representation.chroma_location.filter(|_| is_420) {
        // H.273 Chroma420SampleLocType: horizontally on the luma sample (even
        // types) or between two; vertically between two rows (0, 1), on the
        // upper (2, 3) or on the lower (4, 5). EGL has no word for the lower
        // row, so types 4 and 5 give the horizontal position alone.
        hints.horizontal_siting = Some(match location {
            ChromaLocation::Type0 | ChromaLocation::Type2 | ChromaLocation::Type4 => {
                ChromaSiting::Zero
            }
            ChromaLocation::Type1 | ChromaLocation::Type3 | ChromaLocation::Type5 => {
                ChromaSiting::Half
            }
        });
        hints.vertical_siting = match location {
            ChromaLocation::Type0 | ChromaLocation::Type1 => Some(ChromaSiting::Half),
            ChromaLocation::Type2 | ChromaLocation::Type3 => Some(ChromaSiting::Zero),
            ChromaLocation::Type4 | ChromaLocation::Type5 => None,
        };
    }
    hints
}

fn hint_committed_buffer(states: &SurfaceData) {
    let mut attributes = states.cached_state.get::<SurfaceAttributes>();
    let Some(BufferAssignment::NewBuffer(buffer)) = attributes.current().buffer.as_ref() else {
        return;
    };
    let Ok(dmabuf) = get_dmabuf(buffer) else {
        return;
    };
    // always, also with nothing to say: the buffer may have been on a surface
    // with another representation before
    dmabuf.set_yuv_hints(yuv_hints(
        surface_color_representation(states),
        dmabuf.format().code,
    ));
}

/// Gives every buffer this commit applies its surface's colour representation.
///
/// Has to run before the renderer state takes the buffers
/// (`on_commit_buffer_handler`), and visits the same surfaces as it does. A
/// representation that changes without a new buffer is not seen.
pub fn hint_committed_buffers(surface: &WlSurface) {
    if is_sync_subsurface(surface) {
        return;
    }
    with_surface_tree_upward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| hint_committed_buffer(states),
        |_, _, _| true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn representation(
        coefficients: Option<(Coefficients, Range)>,
        chroma_location: Option<ChromaLocation>,
    ) -> ColorRepresentation {
        ColorRepresentation {
            coefficients,
            chroma_location,
        }
    }

    #[test]
    fn nothing_for_a_buffer_that_is_not_ycbcr() {
        let all = representation(
            Some((Coefficients::Bt2020, Range::Limited)),
            Some(ChromaLocation::Type2),
        );
        for format in [Fourcc::Argb8888, Fourcc::Xbgr2101010, Fourcc::Abgr16161616f] {
            assert!(yuv_hints(all, format).is_empty(), "{format:?}");
        }
    }

    #[test]
    fn nothing_said_nothing_passed_on() {
        assert!(yuv_hints(ColorRepresentation::default(), Fourcc::Nv12).is_empty());
    }

    #[test]
    fn matrix_and_range() {
        for (coefficients, color_space) in [
            (Coefficients::Bt601, YuvColorSpace::Bt601),
            (Coefficients::Bt709, YuvColorSpace::Bt709),
            (Coefficients::Bt2020, YuvColorSpace::Bt2020),
        ] {
            for (range, yuv_range) in [
                (Range::Full, YuvRange::Full),
                (Range::Limited, YuvRange::Limited),
            ] {
                // a 4:2:0 and a 4:2:2 format
                for format in [Fourcc::P010, Fourcc::Yuyv] {
                    assert_eq!(
                        yuv_hints(representation(Some((coefficients, range)), None), format),
                        YuvHints {
                            color_space: Some(color_space),
                            range: Some(yuv_range),
                            ..Default::default()
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn identity_on_a_ycbcr_buffer_is_ignored() {
        let identity = representation(Some((Coefficients::Identity, Range::Full)), None);
        assert!(yuv_hints(identity, Fourcc::Nv12).is_empty());
    }

    #[test]
    fn chroma_location_for_420_only() {
        use ChromaSiting::{Half, Zero};
        for (location, horizontal, vertical) in [
            (ChromaLocation::Type0, Zero, Some(Half)),
            (ChromaLocation::Type1, Half, Some(Half)),
            (ChromaLocation::Type2, Zero, Some(Zero)),
            (ChromaLocation::Type3, Half, Some(Zero)),
            (ChromaLocation::Type4, Zero, None),
            (ChromaLocation::Type5, Half, None),
        ] {
            let said = representation(None, Some(location));
            assert_eq!(
                yuv_hints(said, Fourcc::Nv12),
                YuvHints {
                    horizontal_siting: Some(horizontal),
                    vertical_siting: vertical,
                    ..Default::default()
                },
                "{location:?}"
            );
            assert!(yuv_hints(said, Fourcc::Nv16).is_empty(), "{location:?}");
            assert!(yuv_hints(said, Fourcc::Yuv444).is_empty(), "{location:?}");
        }
    }
}
