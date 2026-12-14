// SPDX-License-Identifier: GPL-3.0-only

//! Per-surface colour conversion.
//!
//! Surfaces with an image description (`wp_color_management_v1`) are drawn with
//! the colour stage of the clipping shader, which brings them into the
//! compositor's space (the frame's primaries, gamma 2.2, 1.0 = SDR white) and
//! tone-maps them to what the frame being drawn can show.

use std::{cell::Cell, sync::Mutex};

use cosmic_comp_color::{
    pipeline::SurfaceDecode,
    primaries::{BT709, Chromaticities},
    shader::DecodeUniforms,
};
use smithay::{
    backend::renderer::{
        gles::{Uniform, UniformName, UniformType, UniformValue},
        utils::CommitCounter,
    },
    wayland::compositor::SurfaceData,
};

use crate::wayland::protocols::color_management::surface_image_description;

/// Luminance range of the frame being drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetLuminance {
    /// cd/m² of the value 1.0 (SDR white).
    pub sdr_nits: f64,
    /// Brightest cd/m² the target shows.
    pub peak_nits: f64,
    /// Whether the frame is a half-float buffer, which holds values outside
    /// 0..=1 (brighter than SDR white, or outside the frame's primaries).
    pub extended: bool,
    /// Primaries of the frame's intermediate space.
    pub primaries: Chromaticities,
}

impl TargetLuminance {
    /// A target without headroom: everything that is not an HDR output
    /// (SDR outputs, the nested backends, screenshots and screencasts).
    /// The values are the luminances of the sRGB image description.
    pub const SDR: Self = TargetLuminance {
        sdr_nits: 80.0,
        peak_nits: 80.0,
        extended: false,
        primaries: BT709,
    };
}

thread_local! {
    static TARGET: Cell<TargetLuminance> = const { Cell::new(TargetLuminance::SDR) };
}

/// Sets the target of everything drawn on this thread until it is dropped.
///
/// A thread-local rather than a parameter, because the elements that need it
/// are built and drawn many layers below the code that knows the target.
#[must_use]
pub struct TargetGuard(TargetLuminance);

impl TargetGuard {
    pub fn set(target: TargetLuminance) -> Self {
        TargetGuard(TARGET.replace(target))
    }
}

impl Drop for TargetGuard {
    fn drop(&mut self) {
        TARGET.set(self.0);
    }
}

/// Target of the frame this thread is drawing.
pub fn target() -> TargetLuminance {
    TARGET.get()
}

thread_local! {
    static OUTPUT_HEADROOM: Cell<f64> = const { Cell::new(1.0) };
    static HEADROOM: Cell<f64> = const { Cell::new(1.0) };
}

/// Starts watching the surfaces this thread makes render elements for.
///
/// It is the elements that are watched and not what is drawn: a surface that
/// did not change is not drawn again, and is on screen all the same.
pub fn watch_hdr_content(output_headroom: f64) {
    OUTPUT_HEADROOM.set(output_headroom);
    HEADROOM.set(1.0);
}

/// The brightest content among them since [`watch_hdr_content`], as a
/// multiple of SDR white ([`SurfaceDecode::headroom`]). `None` if no surface
/// had content brighter than that.
pub fn brightest_hdr_content() -> Option<f64> {
    Some(HEADROOM.get()).filter(|headroom| *headroom > 1.0)
}

/// Declarations of the colour-stage uniforms of `clipped_surface.frag`.
pub fn uniform_names() -> impl Iterator<Item = UniformName<'static>> {
    DecodeUniforms::NAMES.into_iter().map(|name| {
        let ty = if name == "color_matrix" {
            UniformType::Matrix3x3
        } else {
            UniformType::_1f
        };
        UniformName::new(name, ty)
    })
}

/// Values of the colour-stage uniforms for content `decode` on the current
/// target, or for the stage switched off.
///
/// Every draw with the clipping shader has to set them: uniforms belong to
/// the program and keep the value of the previous draw.
pub fn uniforms(decode: Option<&SurfaceDecode>) -> [Uniform<'static>; 8] {
    let values = match decode {
        Some(decode) => {
            let target = target();
            DecodeUniforms::new(decode, target.sdr_nits, target.peak_nits, &target.primaries)
        }
        None => DecodeUniforms::OFF,
    };
    [
        Uniform::new("color_tf", UniformValue::_1f(values.tf)),
        Uniform::new("color_gamma", UniformValue::_1f(values.gamma)),
        Uniform::new("color_scale", UniformValue::_1f(values.scale)),
        Uniform::new(
            "color_matrix",
            UniformValue::Matrix3x3 {
                matrices: vec![values.matrix],
                transpose: false,
            },
        ),
        Uniform::new("color_dst_sdr", UniformValue::_1f(values.dst_sdr)),
        Uniform::new("color_src_peak", UniformValue::_1f(values.src_peak)),
        Uniform::new("color_dst_peak", UniformValue::_1f(values.dst_peak)),
        Uniform::new("color_black", UniformValue::_1f(values.black)),
    ]
}

/// Value of a commit counter.
fn counter_value(counter: CommitCounter) -> usize {
    counter
        .distance(Some(CommitCounter::default()))
        .unwrap_or_default()
}

/// Colour state of a surface that has, or once had, an image description.
///
/// A commit can change the description without attaching a buffer, which the
/// commit counter of the surface does not see. Elements of such surfaces
/// therefore report a counter that is `generation` ahead of the surface's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceColor {
    /// How to decode the surface. `None` when it is back to the default.
    pub decode: Option<SurfaceDecode>,
    /// Number of description changes so far.
    generation: usize,
    /// Reported counter at the last description change.
    changed_at: usize,
}

impl SurfaceColor {
    /// The counter the element reports for the surface counter `inner`.
    pub fn commit(&self, inner: CommitCounter) -> CommitCounter {
        CommitCounter::from(counter_value(inner).wrapping_add(self.generation))
    }

    /// Translates a counter reported earlier back to a counter of the
    /// surface. `None` means everything has to be redrawn.
    pub fn inner_commit(&self, reported: Option<CommitCounter>) -> Option<CommitCounter> {
        let reported = counter_value(reported?);
        if reported < self.changed_at {
            // the description changed since
            return None;
        }
        Some(CommitCounter::from(reported - self.generation))
    }
}

#[derive(Debug, Default)]
struct Tracker {
    last: Option<SurfaceDecode>,
    generation: usize,
    changed_at: usize,
}

/// Colour state of a surface, `None` if it never had an image description that
/// differs from the default. `commit` is the current commit counter of the
/// surface's render element.
pub fn surface_color(states: &SurfaceData, commit: CommitCounter) -> Option<SurfaceColor> {
    let decode = surface_image_description(states)
        .filter(|description| !description.is_default())
        .map(|description| description.decode());

    if let Some(decode) = decode {
        let headroom = decode.capture_headroom(OUTPUT_HEADROOM.get());
        // a description with reference white at its black has none to speak of
        if headroom.is_finite() && headroom > HEADROOM.get() {
            HEADROOM.set(headroom);
        }
    }

    if decode.is_none() && states.data_map.get::<Mutex<Tracker>>().is_none() {
        return None;
    }

    let mut tracker = states
        .data_map
        .get_or_insert_threadsafe(|| Mutex::new(Tracker::default()))
        .lock()
        .unwrap();
    if tracker.last != decode {
        tracker.last = decode;
        tracker.generation += 1;
        tracker.changed_at = counter_value(commit).wrapping_add(tracker.generation);
    }

    Some(SurfaceColor {
        decode,
        generation: tracker.generation,
        changed_at: tracker.changed_at,
    })
}
