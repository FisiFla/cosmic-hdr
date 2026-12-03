// SPDX-License-Identifier: GPL-3.0-only

//! Server side of `wp_color_representation_v1` (staging, version 1).
//!
//! This module stores what clients set on their surfaces and announces what the
//! compositor accepts. It does not render anything. The pixel-format check at
//! commit is not done: an incompatible combination is ignored where the buffer is imported.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    reexports::{
        wayland_protocols::wp::color_representation::v1::server::{
            wp_color_representation_manager_v1::{self, WpColorRepresentationManagerV1},
            wp_color_representation_surface_v1::{
                self as surface_v1, WpColorRepresentationSurfaceV1,
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum, Weak,
            protocol::wl_surface::WlSurface,
        },
    },
    wayland::compositor::{Cacheable, SurfaceData, with_states},
};
use wayland_backend::server::GlobalId;

/// Matrix coefficients a client may set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coefficients {
    Identity,
    Bt709,
    Bt601,
    Bt2020,
}

/// Colour range of the buffer contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    Full,
    Limited,
}

/// H.273 Chroma420SampleLocType 0..=5 (wire values 1..=6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromaLocation {
    Type0,
    Type1,
    Type2,
    Type3,
    Type4,
    Type5,
}

/// What a surface's client said about its buffers. Everything None: nothing said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColorRepresentation {
    pub coefficients: Option<(Coefficients, Range)>,
    pub chroma_location: Option<ChromaLocation>,
}

/// The combinations announced to clients and accepted from them.
pub const SUPPORTED: &[(Coefficients, Range)] = &[
    (Coefficients::Identity, Range::Full),
    (Coefficients::Bt601, Range::Full),
    (Coefficients::Bt601, Range::Limited),
    (Coefficients::Bt709, Range::Full),
    (Coefficients::Bt709, Range::Limited),
    (Coefficients::Bt2020, Range::Full),
    (Coefficients::Bt2020, Range::Limited),
];

/// Wire values of the coefficients this module understands.
const WIRE_COEFFICIENTS: [(surface_v1::Coefficients, Coefficients); 4] = [
    (surface_v1::Coefficients::Identity, Coefficients::Identity),
    (surface_v1::Coefficients::Bt709, Coefficients::Bt709),
    (surface_v1::Coefficients::Bt601, Coefficients::Bt601),
    (surface_v1::Coefficients::Bt2020, Coefficients::Bt2020),
];

/// Wire values of the ranges this module understands.
const WIRE_RANGES: [(surface_v1::Range, Range); 2] = [
    (surface_v1::Range::Full, Range::Full),
    (surface_v1::Range::Limited, Range::Limited),
];

/// Wire values of the chroma locations, in H.273 order.
const WIRE_CHROMA: [(surface_v1::ChromaLocation, ChromaLocation); 6] = [
    (surface_v1::ChromaLocation::Type0, ChromaLocation::Type0),
    (surface_v1::ChromaLocation::Type1, ChromaLocation::Type1),
    (surface_v1::ChromaLocation::Type2, ChromaLocation::Type2),
    (surface_v1::ChromaLocation::Type3, ChromaLocation::Type3),
    (surface_v1::ChromaLocation::Type4, ChromaLocation::Type4),
    (surface_v1::ChromaLocation::Type5, ChromaLocation::Type5),
];

#[derive(Debug)]
pub struct ColorRepresentationState {
    global: GlobalId,
}

/// User data of `wp_color_representation_surface_v1`.
#[derive(Debug)]
pub struct ColorRepresentationSurfaceData {
    pub surface: Weak<WlSurface>,
    /// False for an object rejected with `surface_exists`: it must not release the marker.
    owns_marker: bool,
}

/// Marks a `wl_surface` that already has a representation object.
#[derive(Debug)]
struct ColorRepresentationMarker(AtomicBool);

/// Double-buffered surface state.
#[derive(Debug, Default, Clone, Copy)]
pub struct ColorRepresentationCachedState {
    pub representation: ColorRepresentation,
}

impl Cacheable for ColorRepresentationCachedState {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        *self
    }
    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        *into = self;
    }
}

impl ColorRepresentationState {
    pub fn new<D>(dh: &DisplayHandle) -> Self
    where
        D: ColorRepresentationDispatch,
    {
        let global = dh.create_global::<D, WpColorRepresentationManagerV1, _>(1, ());
        ColorRepresentationState { global }
    }

    // not used yet, as with the other protocol states
    #[allow(dead_code)]
    pub fn global_id(&self) -> GlobalId {
        self.global.clone()
    }
}

pub trait ColorRepresentationHandler {}

/// Everything the dispatch impls of this module need from the compositor state.
pub trait ColorRepresentationDispatch:
    GlobalDispatch<WpColorRepresentationManagerV1, ()>
    + Dispatch<WpColorRepresentationManagerV1, ()>
    + Dispatch<WpColorRepresentationSurfaceV1, ColorRepresentationSurfaceData>
    + ColorRepresentationHandler
    + 'static
{
}

impl<D> ColorRepresentationDispatch for D where
    D: GlobalDispatch<WpColorRepresentationManagerV1, ()>
        + Dispatch<WpColorRepresentationManagerV1, ()>
        + Dispatch<WpColorRepresentationSurfaceV1, ColorRepresentationSurfaceData>
        + ColorRepresentationHandler
        + 'static
{
}

/// The applied representation of a surface, as of its last commit.
pub fn surface_color_representation(states: &SurfaceData) -> ColorRepresentation {
    let mut guard = states.cached_state.get::<ColorRepresentationCachedState>();
    guard.current().representation
}

impl ColorRepresentationSurfaceData {
    /// Clears the pending representation and the marker, unless this object was rejected.
    fn release(&self) {
        if !self.owns_marker {
            return;
        }
        let Ok(surface) = self.surface.upgrade() else {
            return;
        };
        with_states(&surface, |states| {
            let mut cached = states.cached_state.get::<ColorRepresentationCachedState>();
            *cached.pending() = ColorRepresentationCachedState::default();
            if let Some(marker) = states.data_map.get::<ColorRepresentationMarker>() {
                marker.0.store(false, Ordering::Release);
            }
        });
    }
}

/// Maps the wire coefficients to the ones this module models. `None` for anything
/// outside [`SUPPORTED`], including unknown wire values.
fn coefficients_from_wire(c: u32, r: u32) -> Option<(Coefficients, Range)> {
    let coefficients = WIRE_COEFFICIENTS
        .iter()
        .find(|(wire, _)| *wire as u32 == c)?
        .1;
    let range = WIRE_RANGES.iter().find(|(wire, _)| *wire as u32 == r)?.1;
    let pair = (coefficients, range);
    SUPPORTED.contains(&pair).then_some(pair)
}

/// Maps a wire chroma location (1..=6) to its variant. `None` for anything else.
fn chroma_location_from_wire(l: u32) -> Option<ChromaLocation> {
    WIRE_CHROMA
        .iter()
        .find(|(wire, _)| *wire as u32 == l)
        .map(|(_, location)| *location)
}

fn wire_coefficients(c: Coefficients) -> surface_v1::Coefficients {
    match c {
        Coefficients::Identity => surface_v1::Coefficients::Identity,
        Coefficients::Bt709 => surface_v1::Coefficients::Bt709,
        Coefficients::Bt601 => surface_v1::Coefficients::Bt601,
        Coefficients::Bt2020 => surface_v1::Coefficients::Bt2020,
    }
}

fn wire_range(r: Range) -> surface_v1::Range {
    match r {
        Range::Full => surface_v1::Range::Full,
        Range::Limited => surface_v1::Range::Limited,
    }
}

impl<D> GlobalDispatch<WpColorRepresentationManagerV1, (), D> for ColorRepresentationState
where
    D: ColorRepresentationDispatch,
{
    fn bind(
        _state: &mut D,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpColorRepresentationManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, D>,
    ) {
        let manager = data_init.init(resource, ());

        manager.supported_alpha_mode(surface_v1::AlphaMode::PremultipliedElectrical);
        for &(coefficients, range) in SUPPORTED {
            manager.supported_coefficients_and_ranges(
                wire_coefficients(coefficients),
                wire_range(range),
            );
        }

        manager.done();
    }
}

impl<D> Dispatch<WpColorRepresentationManagerV1, (), D> for ColorRepresentationState
where
    D: ColorRepresentationDispatch,
{
    fn request(
        _state: &mut D,
        _client: &Client,
        resource: &WpColorRepresentationManagerV1,
        request: wp_color_representation_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use wp_color_representation_manager_v1::{Error, Request};
        match request {
            Request::Destroy => {}
            Request::GetSurface { id, surface } => {
                let already_exists = with_states(&surface, |states| {
                    states.data_map.insert_if_missing_threadsafe(|| {
                        ColorRepresentationMarker(AtomicBool::new(false))
                    });
                    states
                        .data_map
                        .get::<ColorRepresentationMarker>()
                        .is_some_and(|marker| marker.0.swap(true, Ordering::AcqRel))
                });
                if already_exists {
                    resource.post_error(
                        Error::SurfaceExists as u32,
                        "wl_surface already has a colour representation object",
                    );
                    // The client is disconnected by the error. The object is still
                    // initialised so the id is not left dangling; it owns no marker.
                    data_init.init(
                        id,
                        ColorRepresentationSurfaceData {
                            surface: surface.downgrade(),
                            owns_marker: false,
                        },
                    );
                    return;
                }
                data_init.init(
                    id,
                    ColorRepresentationSurfaceData {
                        surface: surface.downgrade(),
                        owns_marker: true,
                    },
                );
            }
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => {}
        }
    }
}

impl<D> Dispatch<WpColorRepresentationSurfaceV1, ColorRepresentationSurfaceData, D>
    for ColorRepresentationState
where
    D: ColorRepresentationDispatch,
{
    fn request(
        _state: &mut D,
        _client: &Client,
        resource: &WpColorRepresentationSurfaceV1,
        request: surface_v1::Request,
        data: &ColorRepresentationSurfaceData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        use surface_v1::{AlphaMode, Error, Request};
        match request {
            Request::Destroy => data.release(),
            Request::SetAlphaMode { alpha_mode } => {
                if data.surface.upgrade().is_err() {
                    resource.post_error(Error::Inert as u32, "wl_surface is gone");
                    return;
                }
                let WEnum::Value(AlphaMode::PremultipliedElectrical) = alpha_mode else {
                    resource.post_error(Error::AlphaMode as u32, "unsupported alpha mode");
                    return;
                };
            }
            Request::SetCoefficientsAndRange {
                coefficients,
                range,
            } => {
                let Ok(surface) = data.surface.upgrade() else {
                    resource.post_error(Error::Inert as u32, "wl_surface is gone");
                    return;
                };
                let raw_c = match coefficients {
                    WEnum::Value(c) => c as u32,
                    WEnum::Unknown(raw) => raw,
                };
                let raw_r = match range {
                    WEnum::Value(r) => r as u32,
                    WEnum::Unknown(raw) => raw,
                };
                let Some(pair) = coefficients_from_wire(raw_c, raw_r) else {
                    resource.post_error(Error::Coefficients as u32, "unsupported coefficients");
                    return;
                };
                with_states(&surface, |states| {
                    let mut cached = states.cached_state.get::<ColorRepresentationCachedState>();
                    cached.pending().representation.coefficients = Some(pair);
                });
            }
            Request::SetChromaLocation { chroma_location } => {
                let Ok(surface) = data.surface.upgrade() else {
                    resource.post_error(Error::Inert as u32, "wl_surface is gone");
                    return;
                };
                let raw = match chroma_location {
                    WEnum::Value(l) => l as u32,
                    WEnum::Unknown(raw) => raw,
                };
                let Some(location) = chroma_location_from_wire(raw) else {
                    resource.post_error(Error::ChromaLocation as u32, "invalid chroma location");
                    return;
                };
                with_states(&surface, |states| {
                    let mut cached = states.cached_state.get::<ColorRepresentationCachedState>();
                    cached.pending().representation.chroma_location = Some(location);
                });
            }
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => {}
        }
    }

    fn destroyed(
        _state: &mut D,
        _client: wayland_backend::server::ClientId,
        _resource: &WpColorRepresentationSurfaceV1,
        data: &ColorRepresentationSurfaceData,
    ) {
        data.release();
    }
}

macro_rules! delegate_color_representation {
    ($(@<$( $lt:tt $( : $clt:tt $(+ $dlt:tt )* )? ),+>)? $ty: ty) => {
        smithay::reexports::wayland_server::delegate_global_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_representation::v1::server::wp_color_representation_manager_v1::WpColorRepresentationManagerV1: ()
        ] => $crate::wayland::protocols::color_representation::ColorRepresentationState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_representation::v1::server::wp_color_representation_manager_v1::WpColorRepresentationManagerV1: ()
        ] => $crate::wayland::protocols::color_representation::ColorRepresentationState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_representation::v1::server::wp_color_representation_surface_v1::WpColorRepresentationSurfaceV1: $crate::wayland::protocols::color_representation::ColorRepresentationSurfaceData
        ] => $crate::wayland::protocols::color_representation::ColorRepresentationState);
    };
}
pub(crate) use delegate_color_representation;

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(c: Coefficients, r: Range) -> (u32, u32) {
        (wire_coefficients(c) as u32, wire_range(r) as u32)
    }

    #[test]
    fn supported_entries_round_trip() {
        for &(c, r) in SUPPORTED {
            let (raw_c, raw_r) = wire(c, r);
            assert_eq!(coefficients_from_wire(raw_c, raw_r), Some((c, r)));
        }
    }

    #[test]
    fn wire_values_are_the_protocol_s() {
        // color-representation-v1.xml: identity 1, bt709 2, bt601 4, bt2020 6; full 1, limited 2
        assert_eq!(
            coefficients_from_wire(1, 1),
            Some((Coefficients::Identity, Range::Full))
        );
        assert_eq!(
            coefficients_from_wire(2, 2),
            Some((Coefficients::Bt709, Range::Limited))
        );
        assert_eq!(
            coefficients_from_wire(4, 1),
            Some((Coefficients::Bt601, Range::Full))
        );
        assert_eq!(
            coefficients_from_wire(6, 2),
            Some((Coefficients::Bt2020, Range::Limited))
        );
        // fcc 3, smpte240 5, bt2020_cl 7, ictcp 8
        for raw in [3, 5, 7, 8] {
            assert_eq!(coefficients_from_wire(raw, 2), None, "coefficients {raw}");
        }
    }

    #[test]
    fn unsupported_combinations_are_rejected() {
        let identity = surface_v1::Coefficients::Identity as u32;
        let fcc = surface_v1::Coefficients::Fcc as u32;
        let smpte240 = surface_v1::Coefficients::Smpte240 as u32;
        let bt2020_cl = surface_v1::Coefficients::Bt2020Cl as u32;
        let ictcp = surface_v1::Coefficients::Ictcp as u32;
        let full = surface_v1::Range::Full as u32;
        let limited = surface_v1::Range::Limited as u32;

        assert_eq!(coefficients_from_wire(identity, limited), None);
        for raw in [fcc, smpte240, bt2020_cl, ictcp] {
            assert_eq!(
                coefficients_from_wire(raw, full),
                None,
                "coefficients {raw}"
            );
            assert_eq!(
                coefficients_from_wire(raw, limited),
                None,
                "coefficients {raw}"
            );
        }
        assert_eq!(coefficients_from_wire(0, full), None);
        assert_eq!(coefficients_from_wire(99, full), None);
        assert_eq!(coefficients_from_wire(identity, 0), None);
        assert_eq!(coefficients_from_wire(identity, 99), None);
    }

    #[test]
    fn chroma_location_wire_values() {
        let expected = [
            ChromaLocation::Type0,
            ChromaLocation::Type1,
            ChromaLocation::Type2,
            ChromaLocation::Type3,
            ChromaLocation::Type4,
            ChromaLocation::Type5,
        ];
        for (index, location) in expected.into_iter().enumerate() {
            assert_eq!(chroma_location_from_wire(index as u32 + 1), Some(location));
        }
        assert_eq!(chroma_location_from_wire(0), None);
        assert_eq!(chroma_location_from_wire(7), None);
    }

    #[test]
    fn default_representation_is_unset() {
        let representation = ColorRepresentation::default();
        assert_eq!(representation.coefficients, None);
        assert_eq!(representation.chroma_location, None);
    }
}
