// SPDX-License-Identifier: GPL-3.0-only

//! Server side of `wp_color_manager_v1` (staging colour management, version 1).
//!
//! This module stores what clients set and answers their queries. It does not
//! render anything.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use cosmic_comp_color::{
    description::{BuildError, ImageDescription, ImageDescriptionBuilder, NamedPrimaries},
    primaries::Chromaticities,
    tf::TransferFunction,
};
use smithay::{
    output::{Output, WeakOutput},
    reexports::{
        wayland_protocols::wp::color_management::v1::server::{
            wp_color_management_output_v1::{self, WpColorManagementOutputV1},
            wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
            wp_color_management_surface_v1::{self, WpColorManagementSurfaceV1},
            wp_color_manager_v1::{
                self, Feature, Primaries, RenderIntent, TransferFunction as WireTf,
                WpColorManagerV1,
            },
            wp_image_description_creator_params_v1::{self, WpImageDescriptionCreatorParamsV1},
            wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
            wp_image_description_v1::{self, WpImageDescriptionV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum, Weak,
            protocol::wl_surface::WlSurface,
        },
    },
    wayland::compositor::{Cacheable, SurfaceData, with_states},
};
use wayland_backend::server::GlobalId;

/// One image description known to the compositor. Equal descriptions share a record.
#[derive(Debug)]
pub struct DescriptionRecord {
    pub id: u32, // never 0
    pub description: ImageDescription,
}

#[derive(Debug)]
pub struct ColorManagementState {
    global: GlobalId,
    records: Vec<std::sync::Weak<DescriptionRecord>>,
    next_id: u32,
    outputs: Vec<WpColorManagementOutputV1>,
    feedbacks: Vec<WpColorManagementSurfaceFeedbackV1>,
    /// Information objects whose events still have to be sent, see
    /// [`ColorManagementHandler::information_queued`].
    pending_info: Vec<(WpImageDescriptionInfoV1, ImageDescription)>,
}

/// User data of `wp_color_management_output_v1`.
#[derive(Debug)]
pub struct ColorOutputData {
    pub output: WeakOutput,
}

/// User data of `wp_color_management_surface_v1`.
#[derive(Debug)]
pub struct ColorSurfaceData {
    pub surface: Weak<WlSurface>,
}

/// User data of `wp_color_management_surface_feedback_v1`.
#[derive(Debug)]
pub struct ColorFeedbackData {
    pub surface: Weak<WlSurface>,
    /// The record last sent to the client as its preferred description.
    pub last: Mutex<Option<Arc<DescriptionRecord>>>,
}

/// User data of `wp_image_description_v1`. `record == None` means the object was sent `failed`.
#[derive(Debug)]
pub struct ImageDescriptionData {
    pub record: Option<Arc<DescriptionRecord>>,
    pub info_allowed: bool,
}

/// Marks a `wl_surface` that already has a colour surface object.
#[derive(Debug)]
struct ColorSurfaceMarker(AtomicBool);

impl ColorManagementState {
    pub fn new<D>(dh: &DisplayHandle) -> Self
    where
        D: ColorManagementDispatch,
    {
        let global = dh.create_global::<D, WpColorManagerV1, _>(1, ());
        ColorManagementState {
            global,
            records: Vec::new(),
            next_id: 1,
            outputs: Vec::new(),
            feedbacks: Vec::new(),
            pending_info: Vec::new(),
        }
    }

    // used by the renderer / backend integration
    #[allow(dead_code)]
    pub fn global_id(&self) -> GlobalId {
        self.global.clone()
    }

    fn fresh_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }

    /// Record for `description`: a live record that compares equal is reused,
    /// otherwise a new one with a fresh id. Dead weak entries are pruned here.
    pub fn intern(&mut self, description: ImageDescription) -> Arc<DescriptionRecord> {
        self.records.retain(|weak| weak.strong_count() > 0);
        let existing = self
            .records
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(|record| record.description == description);
        if let Some(record) = existing {
            return record;
        }
        let record = Arc::new(DescriptionRecord {
            id: self.fresh_id(),
            description,
        });
        self.records.push(Arc::downgrade(&record));
        record
    }

    /// Sends `image_description_changed` to every live
    /// wp_color_management_output_v1 created for `output`, followed by one
    /// `wl_output.done` per client. Drops dead objects from the list.
    pub fn output_description_changed(&mut self, output: &Output) {
        self.outputs.retain(|obj| obj.is_alive());
        let mut clients: Vec<Client> = Vec::new();
        for obj in &self.outputs {
            let Some(data) = obj.data::<ColorOutputData>() else {
                continue;
            };
            if data.output.upgrade().as_ref() == Some(output) {
                obj.image_description_changed();
                if let Some(client) = obj.client()
                    && !clients.contains(&client)
                {
                    clients.push(client);
                }
            }
        }
        for client in &clients {
            for wl_output in output.client_outputs(client) {
                if wl_output.version() >= 2 {
                    wl_output.done();
                }
            }
        }
    }

    pub fn has_feedbacks(&self) -> bool {
        !self.feedbacks.is_empty()
    }

    /// Sends the events of every queued information object.
    pub fn flush_information(&mut self) {
        for (info, description) in self.pending_info.drain(..) {
            if info.is_alive() {
                send_information(&info, &description);
            }
        }
    }
}

pub trait ColorManagementHandler {
    fn color_management_state(&mut self) -> &mut ColorManagementState;
    /// What `output` currently expects.
    fn output_image_description(&mut self, output: &Output) -> ImageDescription;
    /// What the compositor would like `surface` to be rendered in.
    fn preferred_image_description(&mut self, surface: &WlSurface) -> ImageDescription;
    /// An information object was queued. The implementation has to call
    /// [`ColorManagementState::flush_information`] once the current request is
    /// fully dispatched (an idle callback of the event loop).
    ///
    /// The events cannot be sent from the request handler: the last one,
    /// `done`, destroys the object, and wayland-backend panics when the
    /// object a request created is gone by the time its handler returns.
    fn information_queued(&mut self);
}

/// Everything the dispatch impls of this module need from the compositor state.
pub trait ColorManagementDispatch:
    GlobalDispatch<WpColorManagerV1, ()>
    + Dispatch<WpColorManagerV1, ()>
    + Dispatch<WpColorManagementOutputV1, ColorOutputData>
    + Dispatch<WpColorManagementSurfaceV1, ColorSurfaceData>
    + Dispatch<WpColorManagementSurfaceFeedbackV1, ColorFeedbackData>
    + Dispatch<WpImageDescriptionCreatorParamsV1, Mutex<ImageDescriptionBuilder>>
    + Dispatch<WpImageDescriptionV1, ImageDescriptionData>
    + Dispatch<WpImageDescriptionInfoV1, ()>
    + ColorManagementHandler
    + 'static
{
}

impl<D> ColorManagementDispatch for D where
    D: GlobalDispatch<WpColorManagerV1, ()>
        + Dispatch<WpColorManagerV1, ()>
        + Dispatch<WpColorManagementOutputV1, ColorOutputData>
        + Dispatch<WpColorManagementSurfaceV1, ColorSurfaceData>
        + Dispatch<WpColorManagementSurfaceFeedbackV1, ColorFeedbackData>
        + Dispatch<WpImageDescriptionCreatorParamsV1, Mutex<ImageDescriptionBuilder>>
        + Dispatch<WpImageDescriptionV1, ImageDescriptionData>
        + Dispatch<WpImageDescriptionInfoV1, ()>
        + ColorManagementHandler
        + 'static
{
}

/// Re-evaluates the preferred description of the feedback objects of
/// `surface` (all feedback objects when `None`) and sends `preferred_changed`
/// where the record id differs from the one last told to that object.
pub fn refresh_preferred<D: ColorManagementHandler + 'static>(
    state: &mut D,
    surface: Option<&WlSurface>,
) {
    let mut feedbacks = std::mem::take(&mut state.color_management_state().feedbacks);
    feedbacks.retain(|obj| obj.is_alive());

    for obj in &feedbacks {
        let Some(data) = obj.data::<ColorFeedbackData>() else {
            continue;
        };
        let Ok(wl_surface) = data.surface.upgrade() else {
            continue;
        };
        if surface.is_some_and(|wanted| *wanted != wl_surface) {
            continue;
        }
        let description = state.preferred_image_description(&wl_surface);
        let record = state.color_management_state().intern(description);
        let mut last = data.last.lock().unwrap();
        if last.as_ref().map(|r| r.id) != Some(record.id) {
            obj.preferred_changed(record.id);
            *last = Some(record);
        }
    }

    state.color_management_state().feedbacks = feedbacks;
}

/// Double-buffered surface state.
#[derive(Debug, Default, Clone)]
pub struct ColorSurfaceCachedState {
    pub description: Option<Arc<DescriptionRecord>>,
}

impl Cacheable for ColorSurfaceCachedState {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        self.clone()
    }
    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        *into = self;
    }
}

/// Committed image description of a surface, if the client set one.
pub fn surface_image_description(states: &SurfaceData) -> Option<ImageDescription> {
    let mut guard = states.cached_state.get::<ColorSurfaceCachedState>();
    guard
        .current()
        .description
        .as_ref()
        .map(|record| record.description)
}

/// Wire value of a named primaries set.
fn wire_primaries(named: NamedPrimaries) -> Primaries {
    match named {
        NamedPrimaries::Srgb => Primaries::Srgb,
        NamedPrimaries::PalM => Primaries::PalM,
        NamedPrimaries::Pal => Primaries::Pal,
        NamedPrimaries::Ntsc => Primaries::Ntsc,
        NamedPrimaries::GenericFilm => Primaries::GenericFilm,
        NamedPrimaries::Bt2020 => Primaries::Bt2020,
        NamedPrimaries::Cie1931Xyz => Primaries::Cie1931Xyz,
        NamedPrimaries::DciP3 => Primaries::DciP3,
        NamedPrimaries::DisplayP3 => Primaries::DisplayP3,
        NamedPrimaries::AdobeRgb => Primaries::AdobeRgb,
    }
}

/// Maps a wire transfer function to the one the compositor models.
/// `srgb` maps to Gamma22 on purpose (same as KWin).
fn tf_from_wire(tf: WireTf) -> Option<TransferFunction> {
    Some(match tf {
        WireTf::Bt1886 => TransferFunction::Bt1886,
        WireTf::Gamma22 => TransferFunction::Gamma22,
        WireTf::Gamma28 => TransferFunction::Gamma28,
        WireTf::ExtLinear => TransferFunction::Linear,
        WireTf::Srgb => TransferFunction::Gamma22,
        WireTf::St2084Pq => TransferFunction::St2084Pq,
        WireTf::Hlg => TransferFunction::Hlg,
        _ => return None,
    })
}

fn chromaticities(values: [i32; 8]) -> Chromaticities {
    let v = values.map(|raw| raw as f64 / 1_000_000.0);
    Chromaticities {
        r: [v[0], v[1]],
        g: [v[2], v[3]],
        b: [v[4], v[5]],
        w: [v[6], v[7]],
    }
}

fn chromaticities_wire(c: &Chromaticities) -> [i32; 8] {
    [
        c.r[0], c.r[1], c.g[0], c.g[1], c.b[0], c.b[1], c.w[0], c.w[1],
    ]
    .map(|v| (v * 1_000_000.0).round() as i32)
}

fn post_build_error(resource: &WpImageDescriptionCreatorParamsV1, error: BuildError) {
    use wp_image_description_creator_params_v1::Error;
    let (code, message) = match error {
        BuildError::AlreadySet => (Error::AlreadySet, "property already set"),
        BuildError::IncompleteSet => (Error::IncompleteSet, "tf or primaries missing"),
        BuildError::InvalidLuminance => (Error::InvalidLuminance, "invalid luminance"),
        BuildError::InvalidTf => (Error::InvalidTf, "invalid power transfer function"),
        BuildError::Unsupported => (Error::UnsupportedFeature, "unsupported parameters"),
    };
    resource.post_error(code as u32, message);
}

/// Sends the information events of `description`, in protocol order.
fn send_information(info: &WpImageDescriptionInfoV1, description: &ImageDescription) {
    let [r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y] = chromaticities_wire(&description.primaries);
    info.primaries(r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y);

    if let Some(named) = NamedPrimaries::from_chromaticities(&description.primaries) {
        info.primaries_named(wire_primaries(named));
    }

    match description.tf {
        TransferFunction::Power(gamma) => {
            info.tf_power((gamma * 10_000.0).round() as u32);
        }
        TransferFunction::Srgb => info.tf_named(WireTf::Srgb),
        TransferFunction::Gamma22 => info.tf_named(WireTf::Gamma22),
        TransferFunction::Gamma28 => info.tf_named(WireTf::Gamma28),
        TransferFunction::Bt1886 => info.tf_named(WireTf::Bt1886),
        TransferFunction::Linear => info.tf_named(WireTf::ExtLinear),
        TransferFunction::St2084Pq => info.tf_named(WireTf::St2084Pq),
        TransferFunction::Hlg => info.tf_named(WireTf::Hlg),
    }

    let luminances = description.luminances;
    info.luminances(
        (luminances.min * 10_000.0).round() as u32,
        luminances.max.round() as u32,
        luminances.reference.round() as u32,
    );

    let [r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y] =
        chromaticities_wire(&description.target_primaries());
    info.target_primaries(r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y);

    let (min, max) = description.target_luminance();
    info.target_luminance((min * 10_000.0).round() as u32, max.round() as u32);

    if let Some(max_cll) = description.max_cll {
        info.target_max_cll(max_cll.round() as u32);
    }
    if let Some(max_fall) = description.max_fall {
        info.target_max_fall(max_fall.round() as u32);
    }

    info.done();
}

/// Clears the pending description of a colour surface and its marker.
fn release_surface(surface: &Weak<WlSurface>) {
    let Ok(surface) = surface.upgrade() else {
        return;
    };
    with_states(&surface, |states| {
        let mut cached = states.cached_state.get::<ColorSurfaceCachedState>();
        *cached.pending() = ColorSurfaceCachedState::default();
        if let Some(marker) = states.data_map.get::<ColorSurfaceMarker>() {
            marker.0.store(false, Ordering::Release);
        }
    });
}

impl<D> GlobalDispatch<WpColorManagerV1, (), D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn bind(
        _state: &mut D,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpColorManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, D>,
    ) {
        let manager = data_init.init(resource, ());

        manager.supported_intent(RenderIntent::Perceptual);

        for feature in [
            Feature::Parametric,
            Feature::SetPrimaries,
            Feature::SetTfPower,
            Feature::SetLuminances,
            Feature::SetMasteringDisplayPrimaries,
            Feature::ExtendedTargetVolume,
            Feature::WindowsScrgb,
        ] {
            manager.supported_feature(feature);
        }

        for tf in [
            WireTf::Bt1886,
            WireTf::Gamma22,
            WireTf::Gamma28,
            WireTf::ExtLinear,
            WireTf::Srgb,
            WireTf::St2084Pq,
            WireTf::Hlg,
        ] {
            manager.supported_tf_named(tf);
        }

        for named in NamedPrimaries::ALL {
            manager.supported_primaries_named(wire_primaries(named));
        }

        manager.done();
    }
}

impl<D> Dispatch<WpColorManagerV1, (), D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        state: &mut D,
        _client: &Client,
        _resource: &WpColorManagerV1,
        request: wp_color_manager_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use wp_color_manager_v1::{Error, Request};
        match request {
            Request::Destroy => {}
            Request::GetOutput { id, output } => {
                let weak = Output::from_resource(&output)
                    .map(|output| output.downgrade())
                    .unwrap_or_default();
                let obj = data_init.init(id, ColorOutputData { output: weak });
                state.color_management_state().outputs.push(obj);
            }
            Request::GetSurface { id, surface } => {
                let already_exists = with_states(&surface, |states| {
                    states.data_map.insert_if_missing_threadsafe(|| {
                        ColorSurfaceMarker(AtomicBool::new(false))
                    });
                    states
                        .data_map
                        .get::<ColorSurfaceMarker>()
                        .is_some_and(|marker| marker.0.swap(true, Ordering::AcqRel))
                });
                if already_exists {
                    data_init.post_error(
                        id,
                        Error::SurfaceExists as u32,
                        "wl_surface already has a colour surface object",
                    );
                    return;
                }
                data_init.init(
                    id,
                    ColorSurfaceData {
                        surface: surface.downgrade(),
                    },
                );
            }
            Request::GetSurfaceFeedback { id, surface } => {
                let description = state.preferred_image_description(&surface);
                let record = state.color_management_state().intern(description);
                let obj = data_init.init(
                    id,
                    ColorFeedbackData {
                        surface: surface.downgrade(),
                        last: Mutex::new(Some(record)),
                    },
                );
                state.color_management_state().feedbacks.push(obj);
            }
            Request::CreateIccCreator { obj } => {
                data_init.post_error(
                    obj,
                    Error::UnsupportedFeature as u32,
                    "ICC profiles are not supported",
                );
            }
            Request::CreateParametricCreator { obj } => {
                data_init.init(obj, Mutex::new(ImageDescriptionBuilder::new()));
            }
            Request::CreateWindowsScrgb { image_description } => {
                let record = state
                    .color_management_state()
                    .intern(ImageDescription::windows_scrgb());
                let obj = data_init.init(
                    image_description,
                    ImageDescriptionData {
                        record: Some(record.clone()),
                        info_allowed: false,
                    },
                );
                obj.ready(record.id);
            }
            Request::GetImageDescription {
                image_description, ..
            } => {
                data_init.post_error(
                    image_description,
                    Error::UnsupportedFeature as u32,
                    "get_image_description is not supported",
                );
            }
            Request::CreateWindowsBt2100 {
                image_description, ..
            } => {
                data_init.post_error(
                    image_description,
                    Error::UnsupportedFeature as u32,
                    "windows_bt2100 is not supported",
                );
            }
            _ => {}
        }
    }
}

impl<D> Dispatch<WpColorManagementOutputV1, ColorOutputData, D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        state: &mut D,
        _client: &Client,
        _resource: &WpColorManagementOutputV1,
        request: wp_color_management_output_v1::Request,
        data: &ColorOutputData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use wp_color_management_output_v1::Request;
        match request {
            Request::Destroy => {}
            Request::GetImageDescription { image_description } => match data.output.upgrade() {
                None => {
                    let obj = data_init.init(
                        image_description,
                        ImageDescriptionData {
                            record: None,
                            info_allowed: false,
                        },
                    );
                    obj.failed(
                        wp_image_description_v1::Cause::NoOutput,
                        "output is gone".to_string(),
                    );
                }
                Some(output) => {
                    let description = state.output_image_description(&output);
                    let record = state.color_management_state().intern(description);
                    let obj = data_init.init(
                        image_description,
                        ImageDescriptionData {
                            record: Some(record.clone()),
                            info_allowed: true,
                        },
                    );
                    obj.ready(record.id);
                }
            },
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => {}
        }
    }

    fn destroyed(
        state: &mut D,
        _client: wayland_backend::server::ClientId,
        resource: &WpColorManagementOutputV1,
        _data: &ColorOutputData,
    ) {
        state
            .color_management_state()
            .outputs
            .retain(|obj| obj != resource);
    }
}

impl<D> Dispatch<WpColorManagementSurfaceV1, ColorSurfaceData, D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        _state: &mut D,
        _client: &Client,
        resource: &WpColorManagementSurfaceV1,
        request: wp_color_management_surface_v1::Request,
        data: &ColorSurfaceData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        use wp_color_management_surface_v1::{Error, Request};
        match request {
            Request::Destroy => release_surface(&data.surface),
            Request::SetImageDescription {
                image_description,
                render_intent,
            } => {
                let Ok(surface) = data.surface.upgrade() else {
                    resource.post_error(Error::Inert as u32, "wl_surface is gone");
                    return;
                };
                let WEnum::Value(RenderIntent::Perceptual) = render_intent else {
                    resource.post_error(Error::RenderIntent as u32, "unsupported render intent");
                    return;
                };
                let Some(record) = image_description
                    .data::<ImageDescriptionData>()
                    .and_then(|d| d.record.clone())
                else {
                    resource.post_error(
                        Error::ImageDescription as u32,
                        "image description is not ready",
                    );
                    return;
                };
                with_states(&surface, |states| {
                    let mut cached = states.cached_state.get::<ColorSurfaceCachedState>();
                    *cached.pending() = ColorSurfaceCachedState {
                        description: Some(record),
                    };
                });
            }
            Request::UnsetImageDescription => {
                let Ok(surface) = data.surface.upgrade() else {
                    resource.post_error(Error::Inert as u32, "wl_surface is gone");
                    return;
                };
                with_states(&surface, |states| {
                    let mut cached = states.cached_state.get::<ColorSurfaceCachedState>();
                    *cached.pending() = ColorSurfaceCachedState::default();
                });
            }
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => {}
        }
    }

    fn destroyed(
        _state: &mut D,
        _client: wayland_backend::server::ClientId,
        _resource: &WpColorManagementSurfaceV1,
        data: &ColorSurfaceData,
    ) {
        release_surface(&data.surface);
    }
}

impl<D> Dispatch<WpColorManagementSurfaceFeedbackV1, ColorFeedbackData, D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        state: &mut D,
        _client: &Client,
        resource: &WpColorManagementSurfaceFeedbackV1,
        request: wp_color_management_surface_feedback_v1::Request,
        data: &ColorFeedbackData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use wp_color_management_surface_feedback_v1::{Error, Request};
        match request {
            Request::Destroy => {}
            Request::GetPreferred { image_description }
            | Request::GetPreferredParametric { image_description } => {
                let Ok(surface) = data.surface.upgrade() else {
                    resource.post_error(Error::Inert as u32, "wl_surface is gone");
                    return;
                };
                let description = state.preferred_image_description(&surface);
                let record = state.color_management_state().intern(description);
                *data.last.lock().unwrap() = Some(record.clone());
                let obj = data_init.init(
                    image_description,
                    ImageDescriptionData {
                        record: Some(record.clone()),
                        info_allowed: true,
                    },
                );
                obj.ready(record.id);
            }
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => {}
        }
    }

    fn destroyed(
        state: &mut D,
        _client: wayland_backend::server::ClientId,
        resource: &WpColorManagementSurfaceFeedbackV1,
        _data: &ColorFeedbackData,
    ) {
        state
            .color_management_state()
            .feedbacks
            .retain(|obj| obj != resource);
    }
}

impl<D> Dispatch<WpImageDescriptionCreatorParamsV1, Mutex<ImageDescriptionBuilder>, D>
    for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        state: &mut D,
        _client: &Client,
        resource: &WpImageDescriptionCreatorParamsV1,
        request: wp_image_description_creator_params_v1::Request,
        data: &Mutex<ImageDescriptionBuilder>,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use wp_image_description_creator_params_v1::{Error, Request};
        let mut builder = data.lock().unwrap();
        let result = match request {
            Request::SetTfNamed { tf } => match tf {
                WEnum::Value(tf) => match tf_from_wire(tf) {
                    Some(tf) => builder.set_tf(tf),
                    None => {
                        resource
                            .post_error(Error::InvalidTf as u32, "unsupported transfer function");
                        return;
                    }
                },
                WEnum::Unknown(_) => {
                    resource.post_error(Error::InvalidTf as u32, "unsupported transfer function");
                    return;
                }
            },
            Request::SetTfPower { eexp } => builder.set_tf_power(eexp as f64 / 10_000.0),
            Request::SetPrimariesNamed { primaries } => {
                let raw = match primaries {
                    WEnum::Value(p) => p as u32,
                    WEnum::Unknown(raw) => raw,
                };
                match NamedPrimaries::from_wire(raw) {
                    Some(named) => builder.set_primaries(named.chromaticities()),
                    None => {
                        resource.post_error(
                            Error::InvalidPrimariesNamed as u32,
                            "unknown named primaries",
                        );
                        return;
                    }
                }
            }
            Request::SetPrimaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => builder.set_primaries(chromaticities([r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y])),
            Request::SetLuminances {
                min_lum,
                max_lum,
                reference_lum,
            } => builder.set_luminances(
                min_lum as f64 / 10_000.0,
                max_lum as f64,
                reference_lum as f64,
            ),
            Request::SetMasteringDisplayPrimaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => builder
                .set_mastering_primaries(chromaticities([r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y])),
            Request::SetMasteringLuminance { min_lum, max_lum } => {
                builder.set_mastering_luminance(min_lum as f64 / 10_000.0, max_lum as f64)
            }
            Request::SetMaxCll { max_cll } => {
                builder.set_max_cll(max_cll as f64);
                Ok(())
            }
            Request::SetMaxFall { max_fall } => {
                builder.set_max_fall(max_fall as f64);
                Ok(())
            }
            Request::Create { image_description } => {
                let built = builder.build();
                drop(builder);
                match built {
                    Ok(description) => {
                        let record = state.color_management_state().intern(description);
                        let obj = data_init.init(
                            image_description,
                            ImageDescriptionData {
                                record: Some(record.clone()),
                                info_allowed: false,
                            },
                        );
                        obj.ready(record.id);
                    }
                    Err(error @ (BuildError::IncompleteSet | BuildError::InvalidLuminance)) => {
                        let (code, message) = match error {
                            BuildError::IncompleteSet => {
                                (Error::IncompleteSet as u32, "tf or primaries missing")
                            }
                            _ => (Error::InvalidLuminance as u32, "invalid luminance"),
                        };
                        data_init.post_error(image_description, code, message);
                    }
                    Err(_) => {
                        let obj = data_init.init(
                            image_description,
                            ImageDescriptionData {
                                record: None,
                                info_allowed: false,
                            },
                        );
                        obj.failed(
                            wp_image_description_v1::Cause::Unsupported,
                            "unsupported parameters".to_string(),
                        );
                    }
                }
                return;
            }
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => Ok(()),
        };
        if let Err(error) = result {
            post_build_error(resource, error);
        }
    }
}

impl<D> Dispatch<WpImageDescriptionV1, ImageDescriptionData, D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        state: &mut D,
        _client: &Client,
        _resource: &WpImageDescriptionV1,
        request: wp_image_description_v1::Request,
        data: &ImageDescriptionData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use wp_image_description_v1::{Error, Request};
        match request {
            Request::Destroy => {}
            Request::GetInformation { information } => {
                let Some(record) = data.record.as_ref() else {
                    data_init.post_error(
                        information,
                        Error::NotReady as u32,
                        "image description is not ready",
                    );
                    return;
                };
                if !data.info_allowed {
                    data_init.post_error(
                        information,
                        Error::NoInformation as u32,
                        "image description has no information",
                    );
                    return;
                }
                let info = data_init.init(information, ());
                let description = record.description;
                state
                    .color_management_state()
                    .pending_info
                    .push((info, description));
                state.information_queued();
            }
            // request enums are non_exhaustive; all v1 requests are handled above
            _ => {}
        }
    }
}

impl<D> Dispatch<WpImageDescriptionInfoV1, (), D> for ColorManagementState
where
    D: ColorManagementDispatch,
{
    fn request(
        _state: &mut D,
        _client: &Client,
        _resource: &WpImageDescriptionInfoV1,
        request: wp_image_description_info_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        // The info object has no requests.
        let _ = request;
    }
}

macro_rules! delegate_color_management {
    ($(@<$( $lt:tt $( : $clt:tt $(+ $dlt:tt )* )? ),+>)? $ty: ty) => {
        smithay::reexports::wayland_server::delegate_global_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_color_manager_v1::WpColorManagerV1: ()
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_color_manager_v1::WpColorManagerV1: ()
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_color_management_output_v1::WpColorManagementOutputV1: $crate::wayland::protocols::color_management::ColorOutputData
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_color_management_surface_v1::WpColorManagementSurfaceV1: $crate::wayland::protocols::color_management::ColorSurfaceData
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_color_management_surface_feedback_v1::WpColorManagementSurfaceFeedbackV1: $crate::wayland::protocols::color_management::ColorFeedbackData
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1: std::sync::Mutex<cosmic_comp_color::description::ImageDescriptionBuilder>
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_image_description_v1::WpImageDescriptionV1: $crate::wayland::protocols::color_management::ImageDescriptionData
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
        smithay::reexports::wayland_server::delegate_dispatch!($(@< $( $lt $( : $clt $(+ $dlt )* )? ),+ >)? $ty: [
            smithay::reexports::wayland_protocols::wp::color_management::v1::server::wp_image_description_info_v1::WpImageDescriptionInfoV1: ()
        ] => $crate::wayland::protocols::color_management::ColorManagementState);
    };
}
pub(crate) use delegate_color_management;
