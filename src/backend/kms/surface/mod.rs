// SPDX-License-Identifier: GPL-3.0-only

use crate::{
    backend::render::{
        CLEAR_COLOR, CaptureShader, CursorMode, GlMultiError, GlMultiRenderer,
        PostprocessIccShader, PostprocessOutputConfig, PostprocessShader, PostprocessState,
        color::{self, TargetGuard, TargetLuminance},
        cursor::CursorRenderElement,
        element::{CosmicElement, DamageElement},
        init_shaders, output_elements,
    },
    config::ScreenFilter,
    shell::Shell,
    state::SurfaceDmabufFeedback,
    utils::prelude::*,
    wayland::{
        handlers::{
            compositor::recursive_frame_time_estimation,
            image_copy_capture::{FrameHolder, PendingImageCopyData, SessionData, submit_buffer},
        },
        protocols::color_management::refresh_preferred,
    },
};

use anyhow::{Context, Result};
use calloop::channel::Channel;
use cosmic_comp_config::output::comp::AdaptiveSync;
use smithay::{
    backend::{
        allocator::{
            Fourcc,
            format::FormatSet,
            gbm::{GbmAllocator, GbmBuffer},
        },
        drm::{
            DrmDeviceFd, DrmEventMetadata, DrmEventTime, DrmNode, VrrSupport,
            compositor::{
                BlitFrameResultError, FrameError, FrameFlags, PrimaryPlaneElement,
                RenderFrameResult,
            },
            exporter::gbm::GbmFramebufferExporter,
            gbm::GbmFramebuffer,
            output::DrmOutput,
        },
        egl::EGLContext,
        renderer::{
            Bind, Blit, BufferType, Frame, ImportDma, Offscreen, Renderer, RendererSuper, Texture,
            TextureFilter, buffer_dimensions, buffer_type,
            damage::Error as RenderError,
            element::{
                Element, Kind, RenderElementStates,
                memory::MemoryRenderBufferRenderElement,
                texture::TextureRenderElement,
                utils::{
                    ConstrainAlign, ConstrainScaleBehavior, Relocate, RelocateRenderElement,
                    RescaleRenderElement, constrain_render_elements,
                },
            },
            gles::{
                GlesFrame, GlesRenderbuffer, GlesRenderer, GlesTexture, Uniform, UniformValue,
                element::TextureShaderElement,
            },
            glow::GlowRenderer,
            multigpu::{ApiDevice, Error as MultiError, GpuManager},
            sync::SyncPoint,
            utils::with_renderer_surface_state,
        },
    },
    desktop::utils::OutputPresentationFeedback,
    output::{Output, OutputNoMode},
    reexports::{
        calloop::{
            EventLoop, LoopHandle, RegistrationToken,
            channel::{Event, Sender, channel},
            timer::{TimeoutAction, Timer},
        },
        drm::control::{connector, crtc},
        wayland_protocols::wp::{
            linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1,
            presentation_time::server::wp_presentation_feedback,
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Clock, Monotonic, Physical, Point, Rectangle, Transform},
    wayland::{
        dmabuf::{DmabufFeedbackBuilder, get_dmabuf},
        image_copy_capture::{
            CaptureFailureReason, Frame as ScreencopyFrame, SessionRef as ScreencopySessionRef,
        },
        presentation::Refresh,
        seat::WaylandFocus,
        shm::{shm_format_to_fourcc, with_buffer_contents},
    },
};
use tracing::{debug, error, info, trace, warn};

use std::{
    borrow::{Borrow, BorrowMut},
    collections::{HashMap, HashSet, hash_map},
    mem,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender},
    },
    thread::JoinHandle,
    time::Duration,
};

mod hdr_cursor;
mod timings;
pub use self::timings::Timings;

use super::{
    drm_helpers,
    hdr::{self, HdrParams},
    icc::{self, IccOutput},
    render::gles::GbmGlowBackend,
};
use cosmic_comp_color::pipeline::ICC_SHADER_MODE;
use smithay::backend::drm::ColorState;

#[cfg(feature = "debug")]
use smithay_egui::EguiState;

#[derive(Debug)]
pub struct Surface {
    pub(crate) connector: connector::Handle,
    pub(super) crtc: crtc::Handle,
    pub(crate) output: Output,
    known_nodes: HashSet<DrmNode>,

    active: Arc<AtomicBool>,
    pub feedback: HashMap<DrmNode, SurfaceDmabufFeedback>,
    pub(super) primary_plane_formats: FormatSet,
    overlay_plane_formats: Option<FormatSet>,

    loop_handle: LoopHandle<'static, State>,
    thread_command: Sender<ThreadCommand>,
    thread_token: RegistrationToken,
    thread: Option<JoinHandle<()>>,

    dpms: bool,
}

pub struct SurfaceThreadState {
    // rendering
    api: GpuManager<GbmGlowBackend<DrmDeviceFd>>,
    primary_node: Arc<RwLock<Option<DrmNode>>>,
    target_node: DrmNode,
    active: Arc<AtomicBool>,
    vrr_mode: AdaptiveSync,
    frame_flags: FrameFlags,
    compositor: Option<GbmDrmOutput>,

    state: QueueState,
    paused: bool,
    timings: Timings,
    frame_callback_seq: usize,
    thread_sender: Sender<SurfaceCommand>,

    output: Output,
    mirroring: Option<Output>,
    screen_filter: ScreenFilter,
    postprocess_textures: HashMap<DrmNode, PostprocessState>,
    hdr: HdrThreadState,
    icc: IccThreadState,
    /// The cursor as an HDR display gets it, for the cursor plane.
    hdr_cursor: hdr_cursor::HdrCursorState,
    /// HDR state of the output that the main thread was last told about:
    /// what it shows, and whether the last request was refused.
    hdr_told: (Option<HdrParams>, bool),

    shell: Arc<parking_lot::RwLock<Shell>>,

    loop_handle: LoopHandle<'static, Self>,
    clock: Clock<Monotonic>,

    #[cfg(feature = "debug")]
    egui: EguiState,

    last_sequence: Option<u32>,
    /// Tracy frame that goes from vblank to vblank.
    vblank_frame: Option<tracy_client::Frame>,
    /// Frame name for the VBlank frame.
    vblank_frame_name: tracy_client::FrameName,
    /// Plot name for the time since presentation plot.
    time_since_presentation_plot_name: tracy_client::PlotName,
    /// Plot name for the presentation misprediction plot.
    presentation_misprediction_plot_name: tracy_client::PlotName,
    sequence_delta_plot_name: tracy_client::PlotName,
}

pub type GbmDrmOutput = DrmOutput<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    Option<(
        OutputPresentationFeedback,
        Receiver<PendingImageCopyData>,
        Duration,
    )>,
    DrmDeviceFd,
>;

#[derive(Debug, Default)]
pub enum QueueState {
    #[default]
    Idle,
    /// A redraw is queued.
    Queued(RegistrationToken),
    /// We submitted a frame to the KMS and waiting for it to be presented.
    WaitingForVBlank { redraw_needed: bool },
    /// We did not submit anything to KMS and made a timer to fire at the estimated VBlank.
    WaitingForEstimatedVBlank(RegistrationToken),
    /// A redraw is queued on top of the above.
    WaitingForEstimatedVBlankAndQueued {
        estimated_vblank: RegistrationToken,
        queued_render: RegistrationToken,
    },
}

impl QueueState {
    fn tokens(&self) -> Vec<RegistrationToken> {
        match *self {
            QueueState::Idle | QueueState::WaitingForVBlank { .. } => Vec::new(),
            QueueState::Queued(token) | QueueState::WaitingForEstimatedVBlank(token) => {
                vec![token]
            }
            QueueState::WaitingForEstimatedVBlankAndQueued {
                estimated_vblank,
                queued_render,
            } => vec![estimated_vblank, queued_render],
        }
    }
}

#[derive(Debug)]
pub enum ThreadCommand {
    Suspend(SyncSender<()>),
    Pause(SyncSender<()>),
    Unpause(SyncSender<()>),
    Resume {
        compositor: GbmDrmOutput,
    },
    NodeAdded {
        node: DrmNode,
        gbm: GbmAllocator<DrmDeviceFd>,
        egl: EGLContext,
        sync: SyncSender<()>,
    },
    NodeRemoved {
        node: DrmNode,
        sync: SyncSender<()>,
    },
    UpdateMirroring(Option<Output>),
    UpdateScreenFilter(ScreenFilter),
    VBlank(Option<DrmEventMetadata>),
    ScheduleRender,
    AdaptiveSyncAvailable(SyncSender<Result<VrrSupport>>),
    UseAdaptiveSync(AdaptiveSync),
    HdrChanged,
    AllowFrameFlags(bool, FrameFlags),
    End,
    DpmsOff,
}

/// HDR state of the DRM surface a thread currently owns.
#[derive(Debug, Default)]
struct HdrThreadState {
    /// Signalling is part of the surface's pending or current state.
    params: Option<HdrParams>,
    /// A frame was submitted with it.
    confirmed: bool,
    /// Frames that failed in a row since `params` was applied.
    failures: u8,
    /// A request that did not work on this surface, not to be retried as is.
    rejected: Option<HdrParams>,
}

impl HdrThreadState {
    /// A frame was submitted to the display.
    fn frame_submitted(&mut self, output: &Output) {
        self.failures = 0;
        if self.params.is_some() && !self.confirmed {
            self.confirmed = true;
            hdr::set_confirmed(output);
            info!(target: "cosmic_comp::hdr", name = ?output.name(), params = ?self.params, "HDR is active");
        }
    }
}

/// What a thread does with the ICC profile of its output (`kms::icc`).
#[derive(Debug, Default)]
struct IccThreadState {
    /// Frames are converted with it. Never while the output is in HDR mode.
    profile: Option<Arc<IccOutput>>,
    /// A frame was submitted with it.
    confirmed: bool,
    /// Frames that failed in a row since `profile` was taken up.
    failures: u8,
    /// A profile no frame could be drawn with, not to be tried again as is.
    rejected: Option<Arc<IccOutput>>,
}

/// See `SurfaceThreadState::sync_hdr_clients`.
fn sync_hdr_clients(
    output: &Output,
    told: &mut (Option<HdrParams>, bool),
    sender: &Sender<SurfaceCommand>,
) {
    let reported = hdr::reported(output);
    if reported != *told {
        *told = reported;
        let _ = sender.send(SurfaceCommand::HdrStateChanged);
    }
}

/// Failed frames in a row after which unconfirmed HDR signalling is taken back.
const HDR_MAX_FAILURES: u8 = 3;

#[derive(Debug)]
pub enum SurfaceCommand {
    SendFrames(usize),
    RenderStates(RenderElementStates),
    /// What clients and the `hdr_state` key may know about the output's HDR
    /// state has changed.
    HdrStateChanged,
}

#[derive(Debug, Default)]
struct PrePostprocessData {
    states: Option<RenderElementStates>,
    texture: Option<GlesTexture>,
    cursor_texture: Option<GlesTexture>,
    cursor_geometry: Option<Rectangle<i32, Physical>>,
}

impl Surface {
    pub fn new(
        output: &Output,
        crtc: crtc::Handle,
        connector: connector::Handle,
        primary_node: Arc<RwLock<Option<DrmNode>>>,
        dev_node: DrmNode,
        target_node: DrmNode,
        evlh: &LoopHandle<'static, State>,
        screen_filter: ScreenFilter,
        shell: Arc<parking_lot::RwLock<Shell>>,
        startup_done: Arc<AtomicBool>,
    ) -> Result<Self> {
        let (tx, rx) = channel::<ThreadCommand>();
        let (tx2, rx2) = channel::<SurfaceCommand>();
        let active = Arc::new(AtomicBool::new(false));

        let active_clone = active.clone();
        let output_clone = output.clone();

        let thread = std::thread::Builder::new()
            .name(format!("surface-{}", output.name()))
            .spawn(move || {
                if let Err(err) = surface_thread(
                    output_clone,
                    primary_node,
                    target_node,
                    shell,
                    active_clone,
                    screen_filter,
                    tx2,
                    rx,
                    startup_done,
                ) {
                    error!("Surface thread crashed: {}", err);
                }
            })
            .context("Failed to spawn surface thread")?;

        let output_clone = output.clone();
        let thread_token = evlh
            .insert_source(rx2, move |command, _, state| match command {
                Event::Msg(SurfaceCommand::SendFrames(sequence)) => {
                    if output_clone.mirroring().is_some() {
                        return;
                    }
                    state.common.send_frames(&output_clone, Some(sequence));
                }
                Event::Msg(SurfaceCommand::HdrStateChanged) => {
                    state
                        .common
                        .color_management_state
                        .output_description_changed(&output_clone);
                    refresh_preferred(state, None);
                    state.backend.kms().publish_hdr_state();
                }
                Event::Msg(SurfaceCommand::RenderStates(states)) => {
                    if output_clone.mirroring().is_some() {
                        return;
                    }
                    state.common.update_primary_output(&output_clone, &states);
                    let kms = state.backend.kms();
                    let surface = &mut kms
                        .drm_devices
                        .get_mut(&dev_node)
                        .unwrap()
                        .inner
                        .surfaces
                        .get_mut(&crtc)
                        .unwrap();

                    state
                        .common
                        .send_dmabuf_feedback(&output_clone, &states, |source_node| {
                            if let Some(cached_feedback) = surface.feedback.get(&source_node) {
                                Some(cached_feedback.clone())
                            } else {
                                // If we have freed the node, because it didn't have any active buffers/surfaces,
                                // we might not be able to evaluate surface feedback yet.
                                let render_formats =
                                    kms.api.single_renderer(&source_node).ok()?.dmabuf_formats();
                                // In contrast we must have the target node, if we have an active surface
                                let target_formats = kms
                                    .api
                                    .single_renderer(&target_node)
                                    .unwrap()
                                    .dmabuf_formats();
                                let feedback = get_surface_dmabuf_feedback(
                                    source_node,
                                    target_node,
                                    render_formats,
                                    target_formats,
                                    surface.primary_plane_formats.clone(),
                                    surface.overlay_plane_formats.clone(),
                                );
                                surface.feedback.insert(source_node, feedback.clone());
                                Some(feedback)
                            }
                        });
                }
                Event::Closed => {}
            })
            .map_err(|_| anyhow::anyhow!("Failed to establish channel to surface thread"))?;

        Ok(Surface {
            connector,
            crtc,
            output: output.clone(),
            known_nodes: HashSet::new(),
            active,
            feedback: HashMap::new(),
            primary_plane_formats: FormatSet::default(),
            overlay_plane_formats: None,
            loop_handle: evlh.clone(),
            thread_command: tx,
            thread_token,
            thread: Some(thread),
            dpms: true,
        })
    }

    pub fn known_nodes(&self) -> &HashSet<DrmNode> {
        &self.known_nodes
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn add_node(&mut self, node: DrmNode, gbm: GbmAllocator<DrmDeviceFd>, egl: EGLContext) {
        self.known_nodes.insert(node);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = self.thread_command.send(ThreadCommand::NodeAdded {
            node,
            gbm,
            egl,
            sync: tx,
        });
        let _ = rx.recv();
    }

    pub fn remove_node(&mut self, node: DrmNode) {
        self.known_nodes.remove(&node);
        self.feedback.remove(&node);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = self
            .thread_command
            .send(ThreadCommand::NodeRemoved { node, sync: tx });
        // Block so we can be sure the file descriptor is closed
        // (which is relevant for the udev device_removed callback).
        let _ = rx.recv();
    }

    pub fn on_vblank(&self, metadata: Option<DrmEventMetadata>) {
        let _ = self.thread_command.send(ThreadCommand::VBlank(metadata));
    }

    pub fn schedule_render(&self) {
        if self.dpms {
            let _ = self.thread_command.send(ThreadCommand::ScheduleRender);
        }
    }

    pub fn set_mirroring(&mut self, output: Option<Output>) {
        let _ = self
            .thread_command
            .send(ThreadCommand::UpdateMirroring(output));
    }

    pub fn set_screen_filter(&mut self, config: ScreenFilter) {
        let _ = self
            .thread_command
            .send(ThreadCommand::UpdateScreenFilter(config));
    }

    pub fn adaptive_sync_support(&self) -> Result<VrrSupport> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = self
            .thread_command
            .send(ThreadCommand::AdaptiveSyncAvailable(tx));
        rx.recv().context("Surface thread died")?
    }

    pub fn use_adaptive_sync(&mut self, vrr: AdaptiveSync) {
        let _ = self
            .thread_command
            .send(ThreadCommand::UseAdaptiveSync(vrr));
    }

    pub fn hdr_changed(&mut self) {
        // HdrChanged queues a frame, which would undo DpmsOff. On wake we
        // read the latest config once, including any changes made while off.
        if self.dpms {
            let _ = self.thread_command.send(ThreadCommand::HdrChanged);
        }
    }

    pub fn allow_frame_flags(&mut self, flag: bool, flags: FrameFlags) {
        let _ = self
            .thread_command
            .send(ThreadCommand::AllowFrameFlags(flag, flags));
    }

    pub fn suspend(&mut self) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = self.thread_command.send(ThreadCommand::Suspend(tx));
        let _ = rx.recv();
    }

    pub fn pause(&self) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = self.thread_command.send(ThreadCommand::Pause(tx));
        let _ = rx.recv();
    }

    pub fn unpause(&self) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = self.thread_command.send(ThreadCommand::Unpause(tx));
        let _ = rx.recv();
    }

    pub fn resume(
        &mut self,
        compositor: GbmDrmOutput,
        primary_plane_formats: FormatSet,
        overlay_plane_formats: Option<FormatSet>,
    ) {
        self.primary_plane_formats = primary_plane_formats;
        self.overlay_plane_formats = overlay_plane_formats;
        self.feedback.clear();
        self.active.store(true, Ordering::SeqCst);
        self.dpms = true;

        let _ = self
            .thread_command
            .send(ThreadCommand::Resume { compositor });
    }

    pub fn get_dpms(&self) -> bool {
        self.dpms
    }

    pub fn set_dpms(&mut self, on: bool) {
        if self.dpms != on {
            self.dpms = on;
            if on {
                self.hdr_changed();
            } else {
                let _ = self.thread_command.send(ThreadCommand::DpmsOff);
            }
        }
    }

    pub fn drop_and_join(mut self) {
        let thread = self.thread.take();
        std::mem::drop(self);
        if let Some(thread) = thread {
            let name = thread.thread().name().unwrap().to_string();
            let _ = thread.join();
            info!("Thread {} terminated.", name)
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // The DRM surface goes with the thread, and with it whatever the output
        // was signalling. Without this the output would still count as HDR for
        // as long as it has no surface, and clients would never hear otherwise.
        self.active.store(false, Ordering::SeqCst);
        let was_active =
            hdr::active(&self.output).is_some() | icc::set_active(&self.output, None, false);
        hdr::set_engaged(&self.output, None, false);
        hdr::set_refused(&self.output, false);
        let output = self.output.clone();
        self.loop_handle.insert_idle(move |state| {
            if was_active {
                state
                    .common
                    .color_management_state
                    .output_description_changed(&output);
                refresh_preferred(state, None);
            }
            if let crate::state::BackendData::Kms(kms) = &mut state.backend {
                kms.publish_hdr_state();
            }
        });

        let _ = self.thread_command.send(ThreadCommand::End);
        self.loop_handle.remove(self.thread_token);
        if let Some(thread) = self.thread.take() {
            let _ = thread;
            // We want to do this, but this currently deadlocks on `apply_config_for_outputs`.
            /*
                let name = thread.thread().name().unwrap().to_string();
                let _ = thread.join();
                info!("Thread {} terminated.", name)
            */
        }
    }
}

fn surface_thread(
    output: Output,
    primary_node: Arc<RwLock<Option<DrmNode>>>,
    target_node: DrmNode,
    shell: Arc<parking_lot::RwLock<Shell>>,
    active: Arc<AtomicBool>,
    screen_filter: ScreenFilter,
    thread_sender: Sender<SurfaceCommand>,
    thread_receiver: Channel<ThreadCommand>,
    startup_done: Arc<AtomicBool>,
) -> Result<()> {
    let name = output.name();
    profiling::register_thread!(&format!("Surface Thread {}", name));

    let mut event_loop = EventLoop::try_new().unwrap();

    let api = GpuManager::new(GbmGlowBackend::<DrmDeviceFd>::default())
        .context("Failed to initialize rendering api")?;

    #[cfg(feature = "debug")]
    let egui = {
        let state =
            smithay_egui::EguiState::new(smithay::utils::Rectangle::from_size((400, 800).into()));
        let visuals = egui::style::Visuals {
            window_shadow: egui::Shadow::NONE,
            ..Default::default()
        };
        state.context().set_visuals(visuals);
        state
    };

    let vblank_frame_name = tracy_client::FrameName::new_leak(format!("vblank on {name}"));
    let time_since_presentation_plot_name =
        tracy_client::PlotName::new_leak(format!("{name} time since presentation, ms"));
    let presentation_misprediction_plot_name =
        tracy_client::PlotName::new_leak(format!("{name} presentation misprediction, ms"));
    let sequence_delta_plot_name =
        tracy_client::PlotName::new_leak(format!("{name} sequence delta"));

    let mut state = SurfaceThreadState {
        api,
        primary_node,
        target_node,
        active,
        compositor: None,
        frame_flags: FrameFlags::DEFAULT,
        vrr_mode: AdaptiveSync::Disabled,

        state: QueueState::Idle,
        paused: false,
        timings: Timings::new(None, None, false, target_node),
        frame_callback_seq: 0,
        thread_sender,

        output,
        mirroring: None,
        screen_filter,
        postprocess_textures: HashMap::new(),
        hdr: HdrThreadState::default(),
        icc: IccThreadState::default(),
        hdr_cursor: Default::default(),
        hdr_told: (None, false),

        shell,
        loop_handle: event_loop.handle(),
        clock: Clock::new(),
        #[cfg(feature = "debug")]
        egui,

        last_sequence: None,
        vblank_frame: None,
        vblank_frame_name,
        time_since_presentation_plot_name,
        presentation_misprediction_plot_name,
        sequence_delta_plot_name,
    };

    let signal = event_loop.get_signal();
    event_loop
        .handle()
        .insert_source(thread_receiver, move |command, _, state| match command {
            Event::Msg(ThreadCommand::Suspend(tx)) => state.suspend(tx),
            Event::Msg(ThreadCommand::Pause(sync)) => {
                state.pause();
                let _ = sync.send(());
            }
            Event::Msg(ThreadCommand::Unpause(sync)) => {
                state.unpause();
                let _ = sync.send(());
            }
            Event::Msg(ThreadCommand::Resume { compositor }) => {
                state.resume(compositor);
            }
            Event::Msg(ThreadCommand::NodeAdded {
                node,
                gbm,
                egl,
                sync,
            }) => {
                if let Err(err) = state.node_added(node, gbm, egl) {
                    warn!(?err, ?node, "Failed to add node to surface-thread");
                }
                let _ = sync.send(());
            }
            Event::Msg(ThreadCommand::NodeRemoved { node, sync }) => {
                state.node_removed(node);
                let _ = sync.send(());
            }
            Event::Msg(ThreadCommand::VBlank(metadata)) => {
                state.on_vblank(metadata);
            }
            Event::Msg(ThreadCommand::ScheduleRender) => {
                if !startup_done.load(Ordering::SeqCst) {
                    return;
                }

                state.queue_redraw(false);
            }
            Event::Msg(ThreadCommand::UpdateMirroring(mirroring_output)) => {
                state.update_mirroring(mirroring_output);
            }
            Event::Msg(ThreadCommand::UpdateScreenFilter(filter_config)) => {
                state.update_screen_filter(filter_config);
            }
            Event::Msg(ThreadCommand::AdaptiveSyncAvailable(result)) => {
                if let Some(compositor) = state.compositor.as_mut() {
                    let _ = result.send(
                        compositor
                            .with_compositor(|c| {
                                c.vrr_supported(c.pending_connectors().into_iter().next().unwrap())
                            })
                            .map_err(Into::into),
                    );
                } else {
                    let _ = result.send(Err(anyhow::anyhow!("Set vrr with inactive surface")));
                }
            }
            Event::Msg(ThreadCommand::UseAdaptiveSync(vrr)) => {
                state.vrr_mode = vrr;
            }
            Event::Msg(ThreadCommand::HdrChanged) => {
                // A request that failed is tried again once this output's config
                // asked for something else in between, not because another
                // output's settings changed.
                if hdr::desired(&state.output) != state.hdr.rejected {
                    state.hdr.rejected = None;
                }
                state.update_hdr();
                state.update_icc();
                state.sync_hdr_clients();
                if startup_done.load(Ordering::SeqCst) {
                    state.queue_redraw(true);
                }
            }
            Event::Msg(ThreadCommand::DpmsOff) => {
                if let Some(compositor) = state.compositor.as_mut() {
                    if let Err(err) = compositor.with_compositor(|c| c.clear()) {
                        error!("Failed to set DPMS off: {:?}", err);
                    }
                    // Waking up is a modeset with the colour state again, and it
                    // has to be able to fall back like the first one.
                    state.hdr.confirmed = false;
                    state.hdr.failures = 0;
                    match std::mem::replace(&mut state.state, QueueState::Idle) {
                        QueueState::Idle => {}
                        QueueState::Queued(token)
                        | QueueState::WaitingForEstimatedVBlank(token) => {
                            state.loop_handle.remove(token);
                        }
                        QueueState::WaitingForVBlank { .. } => {
                            state.timings.discard_current_frame()
                        }
                        QueueState::WaitingForEstimatedVBlankAndQueued {
                            estimated_vblank,
                            queued_render,
                        } => {
                            state.loop_handle.remove(estimated_vblank);
                            state.loop_handle.remove(queued_render);
                        }
                    };
                }
            }
            Event::Msg(ThreadCommand::AllowFrameFlags(flag, mut flags)) => {
                if crate::utils::env::bool_var("COSMIC_DISABLE_DIRECT_SCANOUT").unwrap_or(false) {
                    flags.remove(FrameFlags::ALLOW_SCANOUT);
                }
                if crate::utils::env::bool_var("COSMIC_DISABLE_OVERLAY_SCANOUT").unwrap_or(false) {
                    flags.remove(FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT);
                }

                if flag {
                    state.frame_flags.insert(flags);
                } else {
                    state.frame_flags.remove(flags);
                }
            }
            Event::Closed | Event::Msg(ThreadCommand::End) => {
                signal.stop();
                signal.wakeup();
            }
        })
        .map_err(|insert_error| insert_error.error)
        .context("Failed to listen for events")?;

    event_loop.run(None, &mut state, |_| {}).map_err(Into::into)
}

impl SurfaceThreadState {
    fn suspend(&mut self, tx: SyncSender<()>) {
        self.active.store(false, Ordering::SeqCst);
        let _ = self.compositor.take();
        // the colour state lived in the surface that was just dropped
        self.hdr = HdrThreadState::default();
        hdr::set_engaged(&self.output, None, false);
        self.icc = IccThreadState::default();
        self.update_icc();
        self.sync_hdr_clients();
        self.postprocess_textures.clear();

        match std::mem::replace(&mut self.state, QueueState::Idle) {
            QueueState::Idle => {}
            QueueState::Queued(token) | QueueState::WaitingForEstimatedVBlank(token) => {
                self.loop_handle.remove(token);
            }
            QueueState::WaitingForVBlank { .. } => self.timings.discard_current_frame(),
            QueueState::WaitingForEstimatedVBlankAndQueued {
                estimated_vblank,
                queued_render,
            } => {
                self.loop_handle.remove(estimated_vblank);
                self.loop_handle.remove(queued_render);
            }
        };

        let _ = tx.send(());
    }

    fn pause(&mut self) {
        self.paused = true;
        for token in self.state.tokens() {
            let _ = self.loop_handle.disable(&token);
        }
    }

    fn unpause(&mut self) {
        self.paused = false;
        for token in self.state.tokens() {
            let _ = self.loop_handle.enable(&token);
        }
    }

    fn resume(&mut self, compositor: GbmDrmOutput) {
        let (mode, min_hz) = compositor.with_compositor(|c| {
            (
                c.surface().pending_mode(),
                drm_helpers::get_minimum_refresh_rate(
                    c.surface(),
                    c.pending_connectors().into_iter().next().unwrap(),
                )
                .ok()
                .flatten(),
            )
        });
        let interval =
            Duration::from_secs_f64(1_000. / drm_helpers::calculate_refresh_rate(mode) as f64);
        self.timings.set_refresh_interval(Some(interval));

        const SAFETY_MARGIN: u32 = 2; // Magic two frames margin taken from kwin to not trigger low-framerate-compensation
        let min_min_refresh_interval = Duration::from_secs_f64(1. / 30.); // 30Hz
        self.timings.set_min_refresh_interval(Some(
            min_hz
                .map(|min| Duration::from_secs_f64(1. / (min + SAFETY_MARGIN) as f64))
                .unwrap_or(min_min_refresh_interval) // alternatively use 30Hz
                .max(min_min_refresh_interval),
        ));

        if crate::utils::env::bool_var("COSMIC_DISABLE_DIRECT_SCANOUT").unwrap_or(false) {
            self.frame_flags.remove(FrameFlags::ALLOW_SCANOUT);
        } else if crate::utils::env::bool_var("COSMIC_DISABLE_OVERLAY_SCANOUT").unwrap_or(false) {
            self.frame_flags
                .remove(FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT);
        }
        self.compositor = Some(compositor);

        // a new surface starts out as SDR
        self.hdr = HdrThreadState::default();
        hdr::set_engaged(&self.output, None, false);
        self.icc = IccThreadState::default();
        self.postprocess_textures.clear();
        self.update_hdr();
        self.update_icc();
        self.sync_hdr_clients();
    }

    /// Brings what frames are converted with in line with the config and with
    /// the output's HDR state: a profile is for the display in SDR mode, in
    /// HDR mode it says nothing about what the display does.
    ///
    /// To be called after `update_hdr`.
    fn update_icc(&mut self) {
        // not for a surface that is gone or that the main thread is dropping
        let usable = self.compositor.is_some() && self.active.load(Ordering::SeqCst);
        let configured = usable.then(|| icc::desired(&self.output)).flatten();
        // What did not work is not tried again. Anything else is: another
        // file, or the same one read again after the config named none.
        if !icc::same(self.icc.rejected.as_ref(), configured.as_ref()) {
            self.icc.rejected = None;
        }
        let refused = self.icc.rejected.is_some();
        let desired = configured.filter(|_| !refused && self.hdr.params.is_none());
        if !icc::same(self.icc.profile.as_ref(), desired.as_ref()) {
            info!(
                target: "cosmic_comp::hdr",
                name = ?self.output.name(),
                profile = ?desired.as_ref().map(|profile| &profile.description),
                "Changing ICC profile"
            );
            self.icc = IccThreadState {
                profile: desired,
                rejected: self.icc.rejected.take(),
                ..Default::default()
            };
            // the intermediate buffer has a different format with and without
            self.postprocess_textures.clear();
        }
        if icc::set_active(&self.output, self.icc.profile.as_ref(), refused) {
            let _ = self.thread_sender.send(SurfaceCommand::HdrStateChanged);
        }
    }

    /// A frame could not be rendered or submitted.
    ///
    /// Nothing about a profile changes what the display is sent to interpret,
    /// but drawing with one needs a half-float buffer and a shader of its
    /// own. An output that never shows a frame that way is drawn without.
    fn icc_frame_failed(&mut self) {
        if self.icc.profile.is_none() || self.icc.confirmed {
            return;
        }
        self.icc.failures += 1;
        if self.icc.failures < HDR_MAX_FAILURES {
            return;
        }
        error!(
            name = ?self.output.name(),
            "Output does not come up with its ICC profile, drawing without it"
        );
        self.icc = IccThreadState {
            rejected: self.icc.profile.take(),
            ..Default::default()
        };
        self.postprocess_textures.clear();
    }

    /// Tells the main thread when the HDR state clients may know about is no
    /// longer the one they were last told.
    fn sync_hdr_clients(&mut self) {
        // Once the main thread is dropping this surface it has reset the
        // output's state, and a refusal of this surface says nothing about
        // the next one.
        let refused = self.hdr.rejected.is_some();
        if !refused || self.active.load(Ordering::SeqCst) {
            hdr::set_refused(&self.output, refused);
        }
        sync_hdr_clients(&self.output, &mut self.hdr_told, &self.thread_sender);
    }

    /// Brings the colour state of the surface in line with the config.
    ///
    /// Only makes the change pending, the next frame carries it out.
    fn update_hdr(&mut self) {
        let Some(compositor) = self.compositor.as_mut() else {
            return;
        };

        // The main thread is dropping this surface and has reset the output's state.
        if !self.active.load(Ordering::SeqCst) {
            return;
        }

        let name = self.output.name();
        let desired = hdr::desired(&self.output);
        // A rejected request leaves the output as it is, HDR with the previous
        // parameters included.
        if desired == self.hdr.params || (desired.is_some() && desired == self.hdr.rejected) {
            return;
        }

        let color = desired
            .map(|params| params.color_state())
            .unwrap_or_default();
        let format = compositor.format();
        let res = compositor.with_compositor(|c| {
            if color == c.color_state() {
                return Ok(());
            }
            if desired.is_some() && !c.color_state_supported(color.colorspace) {
                anyhow::bail!("connector has no BT2020_RGB colorspace or no HDR_OUTPUT_METADATA");
            }
            match c.use_color_state(color) {
                Ok(()) => Ok(()),
                Err(err) => {
                    // The test uses a plain 8-bit buffer, which a driver may refuse
                    // together with HDR signalling. The real frame decides.
                    debug!(?name, "Colour state test failed, trying without: {}", err);
                    c.use_color_state_untested(color)
                        .map_err(|err| anyhow::format_err!("{}", err))
                }
            }
        });

        match res {
            Ok(()) => {
                if desired.is_some() && !hdr::format_is_deep(format) {
                    warn!(
                        ?name,
                        ?format,
                        "HDR on a scanout format with less than 10 bits per channel, expect banding"
                    );
                }
                info!(target: "cosmic_comp::hdr", ?name, ?desired, "Changing HDR state");
                // Clients are told the output is HDR only once a frame was shown,
                // and that it is SDR again before the signal leaves HDR. While
                // it stays in HDR they go straight from the old values to the
                // new ones.
                let stays_hdr = desired.is_some() && self.hdr.params.is_some();
                // The connector state is the same, there is nothing to confirm.
                let signal_unchanged = desired.is_some()
                    && self.hdr.params.map(|params| params.color_state()) == Some(color);
                hdr::set_engaged(&self.output, desired, stays_hdr);
                self.hdr = HdrThreadState {
                    params: desired,
                    confirmed: signal_unchanged && self.hdr.confirmed,
                    ..Default::default()
                };
            }
            Err(err) => {
                warn!(?name, ?desired, "Unable to change HDR state: {}", err);
                self.hdr.rejected = desired;
            }
        }
        // the intermediate buffer has a different format with and without HDR
        self.postprocess_textures.clear();
    }

    /// A frame could not be rendered or submitted.
    fn hdr_frame_failed(&mut self) {
        if self.hdr.params.is_none() || self.hdr.confirmed {
            return;
        }

        self.hdr.failures += 1;
        if self.hdr.failures < HDR_MAX_FAILURES {
            return;
        }

        // Smithay has no rollback for a failing commit and would retry it with
        // every frame, leaving the output dead. Go back to SDR.
        let name = self.output.name();
        error!(
            ?name,
            "Output does not come up with HDR signalling, falling back to SDR"
        );
        self.hdr = HdrThreadState {
            rejected: self.hdr.params,
            ..Default::default()
        };
        hdr::set_engaged(&self.output, None, false);
        self.postprocess_textures.clear();
        if let Some(compositor) = self.compositor.as_mut() {
            let res = compositor.with_compositor(|c| {
                let res = c.use_color_state_untested(ColorState::default());
                c.reset_buffers();
                res.map_err(|err| anyhow::format_err!("{}", err))
            });
            if let Err(err) = res {
                error!(?name, "Unable to go back to SDR signalling: {}", err);
            }
        }
    }

    fn node_added(
        &mut self,
        node: DrmNode,
        gbm: GbmAllocator<DrmDeviceFd>,
        egl: EGLContext,
    ) -> Result<()> {
        let mut renderer =
            unsafe { GlowRenderer::new(egl) }.context("Failed to create renderer")?;
        init_shaders(renderer.borrow_mut()).context("Failed to initialize shaders")?;

        self.api.as_mut().add_node(node, gbm, renderer);

        Ok(())
    }

    fn node_removed(&mut self, node: DrmNode) {
        self.api.as_mut().remove_node(&node);
        // force enumeration
        let _ = self.api.devices();
    }

    #[profiling::function]
    fn on_vblank(&mut self, metadata: Option<DrmEventMetadata>) {
        let Some(compositor) = self.compositor.as_mut() else {
            return;
        };

        // handle edge-cases right after resume
        if !matches!(
            self.state,
            QueueState::WaitingForVBlank { .. } | QueueState::Idle
        ) {
            match mem::replace(&mut self.state, QueueState::Idle) {
                QueueState::WaitingForVBlank { .. } | QueueState::Idle => unreachable!(),
                QueueState::Queued(token) | QueueState::WaitingForEstimatedVBlank(token) => {
                    self.loop_handle.remove(token);
                }
                QueueState::WaitingForEstimatedVBlankAndQueued {
                    estimated_vblank,
                    queued_render,
                } => {
                    self.loop_handle.remove(estimated_vblank);
                    self.loop_handle.remove(queued_render);
                }
            }
        }
        if matches!(self.state, QueueState::Idle) {
            return;
        }

        let now = self.clock.now();
        let presentation_time = match metadata.as_ref().map(|data| &data.time) {
            Some(DrmEventTime::Monotonic(tp)) => Some(*tp),
            _ => None,
        };
        let sequence = metadata.as_ref().map(|data| data.sequence).unwrap_or(0);

        // finish tracy frame
        let _ = self.vblank_frame.take();

        // mark last frame completed
        if let Ok(Some(Some((mut feedback, frames, estimated_presentation_time)))) =
            compositor.frame_submitted()
            && self.mirroring.is_none()
        {
            let name = self.output.name();
            let message = if let Some(presentation_time) = presentation_time {
                let misprediction_s =
                    presentation_time.as_secs_f64() - estimated_presentation_time.as_secs_f64();
                tracy_client::Client::running().unwrap().plot(
                    self.presentation_misprediction_plot_name,
                    misprediction_s * 1000.,
                );

                let now = Duration::from(now);
                if presentation_time > now {
                    let diff = presentation_time - now;
                    tracy_client::Client::running().unwrap().plot(
                        self.time_since_presentation_plot_name,
                        -diff.as_secs_f64() * 1000.,
                    );
                    format!("vblank on {name}, presentation is {diff:?} later")
                } else {
                    let diff = now - presentation_time;
                    tracy_client::Client::running().unwrap().plot(
                        self.time_since_presentation_plot_name,
                        diff.as_secs_f64() * 1000.,
                    );
                    format!("vblank on {name}, presentation was {diff:?} ago")
                }
            } else {
                format!("vblank on {name}, presentation time unknown")
            };
            tracy_client::Client::running()
                .unwrap()
                .message(&message, 0);

            let (clock, flags) = if let Some(tp) = presentation_time {
                (
                    tp.into(),
                    wp_presentation_feedback::Kind::Vsync
                        | wp_presentation_feedback::Kind::HwClock
                        | wp_presentation_feedback::Kind::HwCompletion,
                )
            } else {
                (
                    now,
                    wp_presentation_feedback::Kind::Vsync
                        | wp_presentation_feedback::Kind::HwCompletion,
                )
            };

            let rate = self
                .output
                .current_mode()
                .map(|mode| Duration::from_secs_f64(1_000.0 / mode.refresh as f64));
            let refresh = match rate {
                Some(rate)
                    if self
                        .compositor
                        .as_ref()
                        .is_some_and(|comp| comp.with_compositor(|c| c.vrr_enabled())) =>
                {
                    Refresh::Variable(rate)
                }
                Some(rate) => Refresh::Fixed(rate),
                None => Refresh::Unknown,
            };

            if let Some(last_sequence) = self.last_sequence {
                let delta = sequence as f64 - last_sequence as f64;
                tracy_client::Client::running()
                    .unwrap()
                    .plot(self.sequence_delta_plot_name, delta);
            }
            self.last_sequence = Some(sequence);

            feedback.presented(clock, refresh, sequence as u64, flags);

            self.timings.presented(clock);

            while let Ok(pending_image_copy_data) = frames.recv() {
                pending_image_copy_data.send_success_when_ready(
                    self.output.current_transform(),
                    &self.loop_handle,
                    clock,
                );
            }
        }

        let redraw_needed = match mem::replace(&mut self.state, QueueState::Idle) {
            QueueState::Idle => unreachable!(),
            QueueState::Queued(_) => unreachable!(),
            QueueState::WaitingForVBlank { redraw_needed } => redraw_needed,
            QueueState::WaitingForEstimatedVBlank(_) => unreachable!(),
            QueueState::WaitingForEstimatedVBlankAndQueued { .. } => unreachable!(),
        };

        if redraw_needed || self.shell.read().animations_going() {
            let vblank_frame = tracy_client::Client::running()
                .unwrap()
                .non_continuous_frame(self.vblank_frame_name);
            self.vblank_frame = Some(vblank_frame);

            self.queue_redraw(false);
        }
        self.send_frame_callbacks();
    }

    #[profiling::function]
    fn on_estimated_vblank(&mut self, force: bool) {
        match mem::replace(&mut self.state, QueueState::Idle) {
            QueueState::Idle => unreachable!(),
            QueueState::Queued(_) => unreachable!(),
            QueueState::WaitingForVBlank { .. } => unreachable!(),
            QueueState::WaitingForEstimatedVBlank(_) => (),
            // The timer fired just in front of a redraw.
            QueueState::WaitingForEstimatedVBlankAndQueued { queued_render, .. } => {
                self.state = QueueState::Queued(queued_render);
                return;
            }
        }

        self.frame_callback_seq = self.frame_callback_seq.wrapping_add(1);

        if force || self.shell.read().animations_going() {
            self.queue_redraw(false);
        }
        self.send_frame_callbacks();
    }

    fn queue_redraw(&mut self, force: bool) {
        let Some(_compositor) = self.compositor.as_mut() else {
            return;
        };

        if let QueueState::WaitingForVBlank { .. } = &self.state {
            // We're waiting for VBlank, request a redraw afterwards.
            self.state = QueueState::WaitingForVBlank {
                redraw_needed: true,
            };
            return;
        }

        if !force {
            match &self.state {
                QueueState::Idle | QueueState::WaitingForEstimatedVBlank(_) => {}

                // A redraw is already queued.
                QueueState::Queued(_) | QueueState::WaitingForEstimatedVBlankAndQueued { .. } => {
                    return;
                }
                _ => unreachable!(),
            };
        }

        let estimated_presentation = self.timings.next_presentation_time(&self.clock);
        let render_start = self.timings.next_render_time(&self.clock);

        let timer = if render_start.is_zero() {
            trace!("Running late for frame.");
            // TODO triple buffering
            Timer::immediate()
        } else {
            Timer::from_duration(render_start)
        };

        let token = self
            .loop_handle
            .insert_source(timer, move |_time, _, state| {
                if let Err(err) = state.redraw(estimated_presentation) {
                    let name = state.output.name();
                    warn!(?name, "Failed to submit rendering: {:?}", err);
                    state.hdr_frame_failed();
                    state.icc_frame_failed();
                    // also when HDR was just taken back: the profile is for
                    // the display in SDR mode
                    state.update_icc();
                    state.sync_hdr_clients();
                    state.queue_redraw(true);
                }
                TimeoutAction::Drop
            })
            .expect("Failed to schedule render");
        if self.paused {
            let _ = self.loop_handle.disable(&token);
        }

        match &self.state {
            QueueState::Idle => {
                self.state = QueueState::Queued(token);
            }
            QueueState::WaitingForEstimatedVBlank(estimated_vblank) => {
                self.state = QueueState::WaitingForEstimatedVBlankAndQueued {
                    estimated_vblank: *estimated_vblank,
                    queued_render: token,
                };
            }
            QueueState::Queued(old_token) if force => {
                self.loop_handle.remove(*old_token);
                self.state = QueueState::Queued(token);
            }
            QueueState::WaitingForEstimatedVBlankAndQueued {
                estimated_vblank,
                queued_render,
            } if force => {
                self.loop_handle.remove(*queued_render);
                self.state = QueueState::WaitingForEstimatedVBlankAndQueued {
                    estimated_vblank: *estimated_vblank,
                    queued_render: token,
                };
            }
            _ => unreachable!(),
        }
    }

    #[profiling::function]
    fn redraw(&mut self, estimated_presentation: Duration) -> Result<()> {
        let Some(compositor) = self.compositor.as_mut() else {
            return Ok(());
        };

        let render_node = render_node_for_output(
            self.mirroring.as_ref().unwrap_or(&self.output),
            self.primary_node
                .read()
                .unwrap()
                .as_ref()
                .unwrap_or(&self.target_node),
            &self.target_node,
            &self.shell.read(),
        );

        // Acquiring a renderer can fail transiently when the underlying DRM
        // device is lost (e.g. after a GPU reset).
        let mut renderer = if render_node != self.target_node {
            self.api
                .renderer(&render_node, &self.target_node, compositor.format())
                .map_err(|err| anyhow::format_err!("Failed to create renderer: {:?}", err))?
        } else {
            self.api
                .single_renderer(&self.target_node)
                .map_err(|err| anyhow::format_err!("Failed to create renderer: {:?}", err))?
        };

        self.timings.start_render(&self.clock);

        let mut additional_frame_flags = FrameFlags::empty();
        let mut remove_frame_flags = FrameFlags::empty();

        let (has_active_fullscreen, fullscreen_drives_refresh_rate, animations_going) = {
            let shell = self.shell.read();
            let animations_going = shell.animations_going();
            let output = self.mirroring.as_ref().unwrap_or(&self.output);
            if let Some((_, workspace)) = shell.workspaces.active(output) {
                let seat = shell.seats.last_active();
                if let Some(fullscreen_surface) = workspace.get_fullscreen(seat) {
                    const _30_FPS: Duration = Duration::from_nanos(1_000_000_000 / 30);
                    (
                        true,
                        fullscreen_surface
                            .surface
                            .wl_surface()
                            .is_some_and(|surface| {
                                recursive_frame_time_estimation(&self.clock, &surface)
                                    .is_some_and(|dur| dur <= _30_FPS)
                            }),
                        animations_going,
                    )
                } else {
                    (false, false, animations_going)
                }
            } else {
                (false, false, animations_going)
            }
        };

        if has_active_fullscreen || animations_going {
            // skip overlay plane assign if we have a fullscreen surface or dynamic contents to save on tests
            remove_frame_flags |= FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT;
        }

        let mut vrr = matches!(self.vrr_mode, AdaptiveSync::Force);

        if self.vrr_mode == AdaptiveSync::Enabled {
            vrr = has_active_fullscreen;
        }

        color::watch_hdr_content(self.hdr.params.map_or(1.0, |p| p.headroom() as f64));
        let mut elements = output_elements(
            Some(&render_node),
            &mut renderer,
            &self.shell,
            self.clock.now(),
            self.mirroring.as_ref().unwrap_or(&self.output),
            CursorMode::All,
            #[cfg(not(feature = "debug"))]
            None,
            #[cfg(feature = "debug")]
            Some((&self.egui, &self.timings)),
            Some(self.target_node),
        )
        .map_err(|err| {
            anyhow::format_err!("Failed to accumulate elements for rendering: {:?}", err)
        })?;
        // A capture ends at SDR white. With HDR content on an HDR output the
        // frame is rolled off into that range for it, from the brightest the
        // content gets here; without, the frame is within the range already
        // and is copied as it is.
        let capture_roll_off = self.hdr.params.and_then(|params| {
            let content = color::brightest_hdr_content()? as f32 * params.sdr_nits;
            let peak = content.min(params.peak_nits);
            (peak > params.sdr_nits).then_some((params.sdr_nits, peak))
        });

        if vrr && fullscreen_drives_refresh_rate && !self.timings.past_min_render_time(&self.clock)
        {
            additional_frame_flags |= FrameFlags::SKIP_CURSOR_ONLY_UPDATES;
        };
        self.timings.set_vrr(vrr);
        self.timings.elements_done(&self.clock);

        // we can't use the elements after `compositor.render_frame`,
        // so let's collect everything we need for screencopy now
        let mut has_cursor_mode_none = false;
        let frames = if self.mirroring.is_none() {
            take_screencopy_frames(
                &self.output,
                &elements,
                &mut has_cursor_mode_none,
                capture_roll_off,
            )
        } else {
            Default::default()
        };

        // actual rendering
        // In HDR mode everything goes through the intermediate buffer and the output
        // shader, which is the only thing that knows how to encode for the display.
        let hdr = self.hdr.params;
        // The same goes for an SDR output with an ICC profile: the shader
        // converts for the display the profile describes.
        let icc = self.icc.profile.clone().filter(|_| hdr.is_none());
        let managed = hdr.is_some() || icc.is_some();
        // what surfaces with an image description are tone-mapped to
        let _target = TargetGuard::set(match hdr {
            Some(params) => TargetLuminance {
                sdr_nits: params.sdr_nits as f64,
                peak_nits: params.peak_nits as f64,
                extended: true,
                primaries: params.primaries(),
            },
            // No headroom, but colours outside of BT.709 that the display
            // may well show are kept until the shader has converted them.
            None if icc.is_some() => TargetLuminance {
                extended: true,
                ..TargetLuminance::SDR
            },
            None => TargetLuminance::SDR,
        });
        let offscreen_format = if managed {
            Fourcc::Abgr16161616f
        } else {
            compositor.format()
        };
        let source_output = self
            .mirroring
            .as_ref()
            .or((!self.screen_filter.is_noop() || managed).then_some(&self.output))
            .filter(|output| {
                PostprocessOutputConfig::for_output_untransformed(output)
                    != PostprocessOutputConfig::for_output(&self.output)
                    || !self.screen_filter.is_noop()
                    || managed
            });

        let mut pre_postprocess_data = PrePostprocessData::default();

        let res = if let Some(source_output) = source_output {
            let offscreen_output_config =
                PostprocessOutputConfig::for_output_untransformed(source_output);
            let postprocess_state = match self.postprocess_textures.entry(self.target_node) {
                hash_map::Entry::Occupied(occupied) => {
                    let postprocess_state = occupied.into_mut();
                    // If output config is different, re-create offscreen state
                    if postprocess_state.output_config != offscreen_output_config {
                        *postprocess_state = PostprocessState::new_with_renderer(
                            &mut renderer,
                            offscreen_format,
                            offscreen_output_config,
                        )?
                    }
                    postprocess_state
                }
                hash_map::Entry::Vacant(vacant) => {
                    vacant.insert(PostprocessState::new_with_renderer(
                        &mut renderer,
                        offscreen_format,
                        offscreen_output_config,
                    )?)
                }
            };

            // An HDR output's cursor is kept out of the frame, so that it can
            // go on the cursor plane (see `hdr_cursor`).
            let cursor_plane = hdr.is_some() && hdr_cursor::enabled();
            let mut cursor_changed = false;
            if (has_cursor_mode_none || cursor_plane) && self.mirroring.is_none() {
                // TODO: use `extract_if` once stablized
                let cursor_element_count = elements
                    .iter()
                    .take_while(|elem| elem.kind() == Kind::Cursor)
                    .count();
                let cursor_elements = elements.drain(..cursor_element_count).collect::<Vec<_>>();
                let scale = source_output.current_scale().fractional_scale().into();

                let geometry: Option<Rectangle<i32, Physical>> =
                    cursor_elements.iter().fold(None, |acc, elem| {
                        let geometry = elem.geometry(scale);
                        if let Some(acc) = acc {
                            Some(acc.merge(geometry))
                        } else {
                            Some(geometry)
                        }
                    });

                if let Some(geometry) = geometry {
                    let cursor_elements = cursor_elements
                        .into_iter()
                        .map(|elem| {
                            RelocateRenderElement::from_element(
                                elem,
                                Point::from((-geometry.loc.x, -geometry.loc.y)),
                                Relocate::Relative,
                            )
                        })
                        .collect::<Vec<_>>();

                    postprocess_state.track_cursor(
                        &mut renderer,
                        Fourcc::Abgr8888,
                        geometry.size,
                        scale,
                    )?;

                    postprocess_state
                        .cursor_texture
                        .as_mut()
                        .unwrap()
                        .render()
                        .draw::<_, <GlMultiRenderer as RendererSuper>::Error>(|tex| {
                            if self.mirroring.is_none() {
                                pre_postprocess_data.cursor_geometry = Some(geometry);
                                pre_postprocess_data.cursor_texture = Some(tex.clone());
                            }

                            let mut fb = renderer.bind(tex)?;
                            let res = match postprocess_state
                                .cursor_damage_tracker
                                .as_mut()
                                .unwrap()
                                .render_output(
                                    &mut renderer,
                                    &mut fb,
                                    1,
                                    &cursor_elements,
                                    [0.0, 0.0, 0.0, 0.0],
                                ) {
                                Ok(res) => res,
                                Err(RenderError::Rendering(err)) => return Err(err),
                                Err(RenderError::OutputNoMode(_)) => unreachable!(),
                            };

                            if self.mirroring.is_none() {
                                pre_postprocess_data.states = Some(res.states);
                            }

                            renderer.wait(&res.sync)?;
                            std::mem::drop(fb);

                            let transform = source_output.current_transform();
                            let area = tex.size().to_logical(1, transform);

                            let damage = res
                                .damage
                                .cloned()
                                .map(|v| {
                                    v.into_iter()
                                        .map(|r| r.to_logical(1).to_buffer(1, transform, &area))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            cursor_changed = !damage.is_empty();
                            Ok(damage)
                        })
                        .context("Failed to draw to offscreen render target")?;
                } else {
                    // No cursor on this output: the texture of the last one
                    // must not be drawn.
                    postprocess_state.remove_cursor();
                }
            } else {
                postprocess_state.remove_cursor();
            }

            postprocess_state
                .texture
                .render()
                .draw::<_, <GlMultiRenderer as RendererSuper>::Error>(|tex| {
                    if self.mirroring.is_none() {
                        pre_postprocess_data.texture = Some(tex.clone());
                    }

                    let mut fb = renderer.bind(tex)?;
                    let res = match postprocess_state.damage_tracker.render_output(
                        &mut renderer,
                        &mut fb,
                        1,
                        &elements,
                        CLEAR_COLOR,
                    ) {
                        Ok(res) => res,
                        Err(RenderError::Rendering(err)) => return Err(err),
                        Err(RenderError::OutputNoMode(_)) => unreachable!(),
                    };

                    if self.mirroring.is_none() {
                        if let Some(states) = pre_postprocess_data.states.as_mut() {
                            states.states.extend(res.states.states);
                        } else {
                            pre_postprocess_data.states = Some(res.states);
                        }
                    }

                    renderer.wait(&res.sync)?;
                    std::mem::drop(fb);

                    let transform = source_output.current_transform();
                    let area = tex.size().to_logical(1, transform);

                    Ok(res
                        .damage
                        .cloned()
                        .map(|v| {
                            v.into_iter()
                                .map(|r| r.to_logical(1).to_buffer(1, transform, &area))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default())
                })
                .context("Failed to draw to offscreen render target")?;

            renderer = self
                .api
                .single_renderer(&self.target_node)
                .map_err(|err| anyhow::format_err!("Failed to create renderer: {:?}", err))?;

            elements = postprocess_elements(
                &mut renderer,
                &self.output,
                &pre_postprocess_data,
                postprocess_state,
                &self.screen_filter,
                hdr,
                icc.as_deref(),
                (cursor_plane && self.mirroring.is_none()).then_some(&mut self.hdr_cursor),
                cursor_changed,
            );

            if let Err(err) = compositor.with_compositor(|c| c.use_vrr(vrr)) {
                warn!("Unable to set adaptive VRR state: {}", err);
            }
            compositor.render_frame(
                &mut renderer,
                &elements,
                [0.0, 0.0, 0.0, 0.0],
                self.frame_flags
                    .union(additional_frame_flags)
                    .difference(remove_frame_flags),
            )
        } else {
            self.hdr_cursor.clear();
            if let Err(err) = compositor.with_compositor(|c| c.use_vrr(vrr)) {
                warn!("Unable to set adaptive VRR state: {}", err);
            }
            compositor.render_frame(
                &mut renderer,
                &elements,
                CLEAR_COLOR, // TODO use a theme neutral color
                self.frame_flags
                    .union(additional_frame_flags)
                    .difference(remove_frame_flags),
            )
        };
        self.timings.draw_done(&self.clock);

        match res {
            Ok(frame_result) => {
                let (tx, rx) = std::sync::mpsc::channel();

                let feedback = if !frame_result.is_empty && self.mirroring.is_none() {
                    Some((
                        self.shell
                            .read()
                            .take_presentation_feedback(&self.output, &frame_result.states),
                        rx,
                        estimated_presentation,
                    ))
                } else {
                    None
                };

                if frame_result.needs_sync()
                    && let PrimaryPlaneElement::Swapchain(elem) = &frame_result.primary_element
                {
                    elem.sync.wait()?;
                }

                match compositor.queue_frame(feedback) {
                    x @ Ok(()) | x @ Err(FrameError::EmptyFrame) => {
                        self.timings.submitted_for_presentation(&self.clock);

                        // Update `state` after `queue_frame`, before any early return from errors
                        if x.is_ok() {
                            self.hdr.frame_submitted(&self.output);
                            if icc.is_some() {
                                self.icc.confirmed = true;
                                self.icc.failures = 0;
                            }
                            // the renderer still borrows `self.api`
                            sync_hdr_clients(&self.output, &mut self.hdr_told, &self.thread_sender);
                            let new_state = QueueState::WaitingForVBlank {
                                redraw_needed: false,
                            };
                            match mem::replace(&mut self.state, new_state) {
                                QueueState::Idle => unreachable!(),
                                QueueState::Queued(_) => (),
                                QueueState::WaitingForVBlank { .. } => unreachable!(),
                                QueueState::WaitingForEstimatedVBlank(estimated_vblank)
                                | QueueState::WaitingForEstimatedVBlankAndQueued {
                                    estimated_vblank,
                                    ..
                                } => {
                                    self.loop_handle.remove(estimated_vblank);
                                }
                            };
                        }

                        let now = self.clock.now();
                        for (session, frame, res) in frames {
                            if let Err(err) = send_screencopy_result(
                                &mut renderer,
                                &self.output,
                                &mut pre_postprocess_data,
                                &tx,
                                &frame_result,
                                &elements,
                                (&session, frame, res),
                                now.into(),
                                capture_roll_off,
                            ) {
                                tracing::warn!(?err, "Failed to screencopy");
                            }
                        }

                        if self.mirroring.is_none() {
                            // If postprocessing, use states from first render
                            let states = pre_postprocess_data.states.unwrap_or(frame_result.states);
                            self.send_dmabuf_feedback(states);
                        }

                        if x.is_ok() {
                            if self.mirroring.is_none() {
                                self.frame_callback_seq = self.frame_callback_seq.wrapping_add(1);
                                self.send_frame_callbacks();
                            }
                        } else {
                            // we don't expect a vblank
                            let _ = self.vblank_frame.take();

                            self.queue_estimated_vblank(
                                estimated_presentation,
                                // Make sure we redraw to reevaluate, if we intentionally missed content
                                additional_frame_flags
                                    .contains(FrameFlags::SKIP_CURSOR_ONLY_UPDATES),
                            );
                        }
                    }
                    Err(err) => {
                        for (_session, frame, _) in frames {
                            frame.fail(CaptureFailureReason::Unknown);
                        }
                        return Err(err).with_context(|| "Failed to submit result for display");
                    }
                };
            }
            Err(err) => {
                compositor.reset_buffers();
                anyhow::bail!("Rendering failed: {}", err);
            }
        }

        for device in self.api.devices_mut()? {
            device.renderer_mut().cleanup_texture_cache()?;
        }

        Ok(())
    }

    fn queue_estimated_vblank(&mut self, target_presentation_time: Duration, force: bool) {
        match mem::take(&mut self.state) {
            QueueState::Idle => unreachable!(),
            QueueState::Queued(_) => (),
            QueueState::WaitingForVBlank { .. } => unreachable!(),
            QueueState::WaitingForEstimatedVBlank(token)
            | QueueState::WaitingForEstimatedVBlankAndQueued {
                estimated_vblank: token,
                ..
            } => {
                self.state = QueueState::WaitingForEstimatedVBlank(token);
                return;
            }
        }

        let now = self.clock.now();
        let mut duration = target_presentation_time.saturating_sub(now.into());

        // No use setting a zero timer, since we'll send frame callbacks anyway right after the call to
        // render(). This can happen for example with unknown presentation time from DRM.
        if duration.is_zero() {
            duration += self.timings.refresh_interval();
        }

        trace!("queueing estimated vblank timer to fire in {duration:?}");

        let timer = Timer::from_duration(duration);
        let token = self
            .loop_handle
            .insert_source(timer, move |_, _, data| {
                data.on_estimated_vblank(force);
                TimeoutAction::Drop
            })
            .unwrap();
        self.state = QueueState::WaitingForEstimatedVBlank(token);
    }

    fn update_mirroring(&mut self, mirroring_output: Option<Output>) {
        self.mirroring = mirroring_output;
        self.postprocess_textures.clear();
    }

    fn update_screen_filter(&mut self, filter_config: ScreenFilter) {
        self.screen_filter = filter_config;
        self.postprocess_textures.clear();
    }

    fn send_frame_callbacks(&mut self) {
        if self.mirroring.is_none() {
            let _ = self
                .thread_sender
                .send(SurfaceCommand::SendFrames(self.frame_callback_seq));
        }
    }

    fn send_dmabuf_feedback(&mut self, states: RenderElementStates) {
        let _ = self
            .thread_sender
            .send(SurfaceCommand::RenderStates(states));
    }
}

fn source_node_for_surface(w: &WlSurface) -> Option<DrmNode> {
    with_renderer_surface_state(w, |state| {
        state
            .buffer()
            .and_then(|buffer| get_dmabuf(buffer).ok().and_then(|dmabuf| dmabuf.node()))
    })
    .flatten()
}

// TODO: Introduce can_shared_dmabuf_framebuffer for cases where we might select another gpu
//  and composite on target if not possible to finally get rid of "primary"
#[profiling::function]
fn render_node_for_output(
    output: &Output,
    primary_node: &DrmNode,
    target_node: &DrmNode,
    shell: &Shell,
) -> DrmNode {
    if target_node == primary_node {
        return *target_node;
    }

    let Some(workspace) = shell.active_space(output) else {
        return *target_node;
    };
    let fullscreens: Vec<_> = workspace
        .get_fullscreen_surfaces()
        .map(|f| f.surface.clone())
        .collect();
    let nodes = if !fullscreens.is_empty() {
        fullscreens
    } else {
        workspace
            .mapped()
            .map(|mapped| mapped.active_window())
            .collect::<Vec<_>>()
    }
    .into_iter()
    .flat_map(|w| w.wl_surface().and_then(|s| source_node_for_surface(&s)))
    .collect::<Vec<_>>();

    if nodes.contains(target_node) || nodes.is_empty() {
        *target_node
    } else {
        *primary_node
    }
}

fn get_surface_dmabuf_feedback(
    render_node: DrmNode,
    target_node: DrmNode,
    render_formats: FormatSet,
    target_formats: FormatSet,
    primary_plane_formats: FormatSet,
    overlay_plane_formats: Option<FormatSet>,
) -> SurfaceDmabufFeedback {
    // We limit the scan-out trache to formats we can also render from
    // so that there is always a fallback render path available in case
    // the supplied buffer can not be scanned out directly

    let primary_plane_formats = primary_plane_formats
        .intersection(&render_formats)
        .cloned()
        .collect::<FormatSet>();
    let overlay_plane_formats = overlay_plane_formats.map(|formats| {
        formats
            .intersection(&render_formats)
            .cloned()
            .collect::<FormatSet>()
    });

    let mut builder = DmabufFeedbackBuilder::new(render_node.dev_id(), render_formats.clone());

    if target_node != render_node {
        builder = builder.add_preference_tranche(
            target_node.dev_id(),
            zwp_linux_dmabuf_feedback_v1::TrancheFlags::Sampling,
            target_formats,
            6..=6,
        );
    };
    let render_feedback = builder.clone().build().unwrap();

    let primary_scanout_feedback = builder
        .clone()
        .add_preference_tranche(
            target_node.dev_id(),
            zwp_linux_dmabuf_feedback_v1::TrancheFlags::Scanout,
            primary_plane_formats,
            4..=6,
        )
        .build()
        .unwrap();
    let overlay_scanout_feedback = overlay_plane_formats.map(|formats| {
        builder
            .add_preference_tranche(
                target_node.dev_id(),
                zwp_linux_dmabuf_feedback_v1::TrancheFlags::Scanout,
                formats,
                4..=6,
            )
            .build()
            .unwrap()
    });

    SurfaceDmabufFeedback {
        render_feedback,
        overlay_scanout_feedback,
        primary_scanout_feedback,
    }
}

fn take_screencopy_frames(
    output: &Output,
    elements: &[CosmicElement<GlMultiRenderer>],
    has_cursor_mode_none: &mut bool,
    roll_off: Option<(f32, f32)>,
) -> Vec<(
    ScreencopySessionRef,
    ScreencopyFrame,
    Result<(Option<Vec<Rectangle<i32, Physical>>>, RenderElementStates), OutputNoMode>,
)> {
    output
        .take_pending_frames()
        .into_iter()
        .map(|(session, frame)| {
            let additional_damage = frame.damage();
            let session_data = session.user_data().get::<SessionData>().unwrap();
            let mut damage_tracking = session_data.lock().unwrap();

            let buffer = frame.buffer();
            let age = if matches!(buffer_type(&buffer), Some(BufferType::Shm)) {
                // TODO re-use offscreen buffer to damage track screencopy to shm
                0
            } else if damage_tracking.roll_off != roll_off {
                // what the buffer holds was drawn with another roll-off:
                // parts that are kept would not match the parts drawn now
                0
            } else {
                1
            };
            damage_tracking.roll_off = roll_off;

            if !additional_damage.is_empty() {
                let area = output
                    .current_mode()
                    .unwrap()
                    /* TODO: Mode is Buffer..., why is this Physical in the first place */
                    .size
                    .to_logical(1)
                    .to_buffer(1, Transform::Normal)
                    .to_f64();

                let additional_damage_elements: Vec<_> = additional_damage
                    .into_iter()
                    .map(|rect| {
                        rect.to_f64()
                            .to_logical(
                                output.current_scale().fractional_scale(),
                                output.current_transform(),
                                &area,
                            )
                            .to_i32_round()
                    })
                    .map(DamageElement::new)
                    .collect();
                let _ = damage_tracking
                    .dt
                    .damage_output(age, &additional_damage_elements);
            };

            let res = damage_tracking.dt.damage_output(age, elements);

            if !session.draw_cursor() {
                *has_cursor_mode_none = true;
            }

            let res = res.map(|(a, b)| (a.cloned(), b));
            std::mem::drop(damage_tracking);
            (session, frame, res)
        })
        .collect()
}

fn send_screencopy_result<'a>(
    renderer: &mut GlMultiRenderer<'a>,
    output: &Output,
    pre_postprocess_data: &mut PrePostprocessData,
    tx: &std::sync::mpsc::Sender<PendingImageCopyData>,
    frame_result: &RenderFrameResult<GbmBuffer, GbmFramebuffer, CosmicElement<GlMultiRenderer<'a>>>,
    elements: &[CosmicElement<GlMultiRenderer<'a>>],
    (session, frame, res): (
        &ScreencopySessionRef,
        ScreencopyFrame,
        Result<(Option<Vec<Rectangle<i32, Physical>>>, RenderElementStates), OutputNoMode>,
    ),
    presentation_time: Duration,
    roll_off: Option<(f32, f32)>,
) -> Result<()> {
    let (damage, _) = res?;

    let mut sync = SyncPoint::default();
    let mut dmabuf_clone;
    let mut render_buffer;
    let buffer = frame.buffer();
    let mut shm_buffer = false;
    let buffer_size = buffer_dimensions(&buffer).ok_or(RenderError::<
        <GlMultiRenderer as RendererSuper>::Error,
    >::Rendering(
        MultiError::ImportFailed
    ))?;
    let mut fb = if let Ok(dmabuf) = get_dmabuf(&buffer) {
        dmabuf_clone = dmabuf.clone();
        Some(
            renderer
                .bind(&mut dmabuf_clone)
                .map_err(RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering)?,
        )
    } else {
        shm_buffer = true;
        let format = with_buffer_contents(&buffer, |_, _, data| shm_format_to_fourcc(data.format))
            .map_err(|_| OutputNoMode)? // eh, we have to do some error
            .expect("We should be able to convert all hardcoded shm screencopy formats");

        if pre_postprocess_data
            .texture
            .as_ref()
            .is_some_and(|tex| tex.format() == Some(format))
            && (!session.draw_cursor() || pre_postprocess_data.cursor_texture.is_none())
            && roll_off.is_none()
        {
            None
        } else {
            render_buffer =
                Offscreen::<GlesRenderbuffer>::create_buffer(renderer, format, buffer_size)
                    .map_err(RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering)?;
            Some(
                renderer
                    .bind(&mut render_buffer)
                    .map_err(RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering)?,
            )
        }
    };

    if let Some(ref damage) = damage {
        let (output_size, output_scale, output_transform) = (
            output.current_mode().ok_or(OutputNoMode)?.size,
            output.current_scale().fractional_scale(),
            output.current_transform(),
        );

        let filter = (!session.draw_cursor())
            .then(|| {
                elements.iter().filter_map(|elem| {
                    if let CosmicElement::Cursor(_) = elem {
                        Some(elem.id().clone())
                    } else {
                        None
                    }
                })
            })
            .into_iter()
            .flatten();

        // If the screen is rotated, we must convert damage to match output.
        let adjusted = damage
            .iter()
            .copied()
            .map(|rect| {
                let logical = rect.to_logical(1);
                logical
                    .to_buffer(
                        1,
                        output_transform.invert(),
                        &buffer_size.to_logical(1, output_transform),
                    )
                    .to_logical(1, Transform::Normal, &buffer_size)
                    .to_physical(1)
            })
            .collect::<Vec<_>>();

        if let Some(tex) = pre_postprocess_data.texture.as_mut() {
            if let Some(fb) = fb.as_mut() {
                let program = roll_off.and_then(|_| {
                    Borrow::<GlesRenderer>::borrow(renderer.as_ref())
                        .egl_context()
                        .user_data()
                        .get::<CaptureShader>()
                        .and_then(|shader| shader.0.clone())
                });
                if let (Some((sdr_nits, peak_nits)), Some(program)) = (roll_off, program) {
                    // The frame of an HDR output with HDR content: through the
                    // capture shader, which brings it into the buffer's range.
                    // Texel for texel as the copy below.
                    let size = buffer_size.to_logical(1, Transform::Normal).to_physical(1);
                    let mut frame = renderer.render(fb, size, Transform::Normal).map_err(
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                    )?;
                    BorrowMut::<GlesFrame>::borrow_mut(frame.as_mut())
                        .render_texture_from_to(
                            tex,
                            Rectangle::from_size(tex.size().to_f64()),
                            Rectangle::from_size(size),
                            &adjusted,
                            // a copy, as the blit is: nothing of what the
                            // buffer held before is blended in
                            &[Rectangle::from_size(size)],
                            Transform::Normal,
                            1.0,
                            Some(&program),
                            &[
                                Uniform::new("sdr_nits", sdr_nits),
                                Uniform::new("peak_nits", peak_nits),
                            ],
                        )
                        .map_err(GlMultiError::Render)
                        .map_err(
                            RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                        )?;
                    sync = frame.finish().map_err(
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                    )?;
                } else {
                    let tex_fb = renderer.bind(tex).map_err(
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                    )?;
                    for rect in adjusted.iter().copied() {
                        // TODO: On Vulkan, may need to combine sync points instead of just using latest?
                        sync = renderer
                            .blit(&tex_fb, fb, rect, rect, TextureFilter::Linear)
                            .map_err(
                                RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                            )?;
                    }
                }
                if let Some(cursor_geometry) = pre_postprocess_data
                    .cursor_geometry
                    .as_ref()
                    .filter(|_| session.draw_cursor())
                {
                    let cursor_damage = adjusted
                        .iter()
                        .filter_map(|rect| cursor_geometry.intersection(*rect))
                        .map(|rect| Rectangle::new(rect.loc - cursor_geometry.loc, rect.size))
                        .collect::<Vec<_>>();
                    let mut frame = renderer.render(fb, output_size, output_transform).map_err(
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                    )?;
                    frame
                        .as_mut()
                        .render_texture_from_to(
                            pre_postprocess_data.cursor_texture.as_ref().unwrap(),
                            Rectangle::new(
                                Point::from((0., 0.)),
                                cursor_geometry
                                    .size
                                    .to_logical(1)
                                    .to_buffer(1, Transform::Normal)
                                    .to_f64(),
                            ),
                            *cursor_geometry,
                            &cursor_damage,
                            // a cursor is not opaque (and regions are relative
                            // to the cursor, not to the output)
                            &[],
                            Transform::Normal,
                            1.0,
                        )
                        .map_err(GlMultiError::Render)
                        .map_err(
                            RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                        )?;
                    let sync = frame.finish().map_err(
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                    )?;
                    renderer.wait(&sync).map_err(
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                    )?;
                }
            } else {
                fb = Some(renderer.bind(tex).map_err(
                    RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering,
                )?);
            }
        } else {
            sync = frame_result
                .blit_frame_result(
                    output_size,
                    output_transform,
                    output_scale,
                    renderer,
                    fb.as_mut().unwrap(),
                    adjusted,
                    filter,
                )
                .map_err(|err| match err {
                    BlitFrameResultError::Rendering(err) => {
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering(err)
                    }
                    BlitFrameResultError::Export(_) => {
                        RenderError::<<GlMultiRenderer as RendererSuper>::Error>::Rendering(
                            MultiError::DeviceMissing,
                        )
                    }
                })?;
        };
    }

    let transform = output.current_transform();

    if let Some(data) = submit_buffer(
        frame,
        renderer,
        shm_buffer.then_some(fb.as_mut().unwrap()),
        transform,
        damage.as_deref(),
        sync,
        // Don't reference `Buffer`s since we blit from framebuffer/postprocess buffer
        vec![],
    )? {
        if frame_result.is_empty {
            data.frame
                .success(transform, data.damage, presentation_time);
        } else {
            let _ = tx.send(data);
        }
    }

    Ok(())
}

/// `cursor_plane`: where the cursor of an HDR output is kept in the display's
/// encoding, when it is to go on the cursor plane. `cursor_changed`: the cursor
/// texture was drawn to for this frame.
#[allow(clippy::too_many_arguments)]
fn postprocess_elements<'a>(
    renderer: &mut GlMultiRenderer<'a>,
    output: &Output,
    pre_postprocess_data: &PrePostprocessData,
    postprocess_state: &PostprocessState,
    screen_filter: &ScreenFilter,
    hdr: Option<HdrParams>,
    icc: Option<&IccOutput>,
    mut cursor_plane: Option<&mut hdr_cursor::HdrCursorState>,
    cursor_changed: bool,
) -> Vec<CosmicElement<GlMultiRenderer<'a>>> {
    let (plain_shader, icc_shader) = {
        let data = Borrow::<GlesRenderer>::borrow(renderer.as_ref())
            .egl_context()
            .user_data();
        (
            data.get::<PostprocessShader>()
                .expect("OffscreenShader should be available through `init_shaders`")
                .0
                .clone(),
            data.get::<PostprocessIccShader>()
                .and_then(|shader| shader.0.clone()),
        )
    };
    // The ICC stage is in a program of its own and only that one has the
    // `hdr_mode` and the table for it. Without the program (which
    // `icc::desired` rules out) the frame is shown as it is.
    let icc = icc.filter(|_| hdr.is_none()).zip(icc_shader);
    let gamut_matrix = match (hdr, &icc) {
        (Some(params), _) => params.gamut_matrix(),
        (None, Some((profile, _))) => profile.matrix,
        (None, None) => [1., 0., 0., 0., 1., 0., 0., 0., 1.],
    };
    let hdr_mode = match (hdr, &icc) {
        (Some(params), _) => params.signal.shader_mode(),
        (None, Some(_)) => ICC_SHADER_MODE,
        (None, None) => 0.,
    };
    let icc_lut = icc.as_ref().map(|(profile, _)| &profile.lut);
    let postprocess_texture_shader = match &icc {
        Some((_, program)) => program.clone(),
        None => plain_shader,
    };
    let uniforms = || {
        let mut uniforms = vec![
            Uniform::new("invert", if screen_filter.inverted { 1. } else { 0. }),
            Uniform::new(
                "color_mode",
                screen_filter
                    .color_filter
                    .map(|val| val as u8 as f32)
                    .unwrap_or(0.),
            ),
            Uniform::new("hdr_mode", hdr_mode),
            Uniform::new(
                "hlg_gamma",
                hdr.map(|params| params.hlg_gamma()).unwrap_or(1.2),
            ),
            Uniform::new("sdr_nits", hdr.map(|params| params.sdr_nits).unwrap_or(0.)),
            Uniform::new(
                "peak_nits",
                hdr.map(|params| params.peak_nits).unwrap_or(0.),
            ),
            Uniform::new(
                "gamut_matrix",
                UniformValue::Matrix3x3 {
                    matrices: vec![gamut_matrix],
                    transpose: false,
                },
            ),
        ];
        if let Some(lut) = icc_lut {
            uniforms.push(Uniform::new(
                "icc_lut",
                UniformValue::Matrix3x3 {
                    matrices: lut.clone(),
                    transpose: false,
                },
            ));
        }
        uniforms
    };

    let cursor = postprocess_state
        .cursor_texture
        .as_ref()
        .zip(pre_postprocess_data.cursor_geometry);
    if cursor.is_none()
        && let Some(state) = cursor_plane.as_deref_mut()
    {
        state.clear();
    }

    let mut plane_cursor = None;
    let mut elements: [Option<TextureShaderElement>; 2] = [None, None];
    if let Some((cursor_texture, cursor_geometry)) = cursor {
        let cursor_size = cursor_geometry
            .size
            .to_f64()
            .to_logical(output.current_scale().fractional_scale())
            .to_i32_round();

        // In the display's encoding and in main memory, for the cursor plane
        if let Some((state, params)) = cursor_plane.zip(hdr)
            && let Some(buffer) = state.buffer(
                BorrowMut::<GlesRenderer>::borrow_mut(renderer.as_mut()),
                cursor_texture,
                cursor_geometry.size,
                cursor_changed,
                hdr_cursor::Encoding {
                    hdr: params,
                    filter: screen_filter.clone(),
                },
                postprocess_texture_shader.clone(),
                uniforms(),
            )
        {
            plane_cursor = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                cursor_geometry.loc.to_f64(),
                buffer,
                None,
                // All of the buffer: without a source, `cursor_size` would also
                // be the part shown, cutting the cursor off at any scale but 1.
                Some(Rectangle::from_size(
                    cursor_geometry.size.to_logical(1).to_f64(),
                )),
                Some(cursor_size),
                Kind::Cursor,
            )
            .inspect_err(|err| {
                debug!(?err, "Failed to import the encoded cursor");
            })
            .ok();
        }

        if plane_cursor.is_none() {
            let texture_elem = TextureRenderElement::from_texture_render_buffer(
                cursor_geometry.loc.to_f64(),
                cursor_texture,
                None,
                Some(Rectangle::new(
                    Point::from((0., 0.)),
                    cursor_geometry.size.to_logical(1).to_f64(),
                )),
                Some(cursor_size),
                Kind::Cursor,
            );

            elements[0] = Some(TextureShaderElement::new(
                texture_elem,
                postprocess_texture_shader.clone(),
                uniforms(),
            ));
        }
    }

    let texture_elem = TextureRenderElement::from_texture_render_buffer(
        (0., 0.),
        &postprocess_state.texture,
        None,
        Some(Rectangle::new(
            Point::from((0., 0.)),
            postprocess_state.output_config.size.to_logical(1).to_f64(),
        )),
        Some(
            postprocess_state
                .output_config
                .size
                .to_f64()
                .to_logical(postprocess_state.output_config.fractional_scale)
                .to_i32_round(),
        ),
        Kind::Unspecified,
    );
    elements[1] = Some(TextureShaderElement::new(
        texture_elem,
        postprocess_texture_shader,
        uniforms(),
    ));

    // Already where and how the display gets it: none of the wrapping does
    // anything, it only makes it the type of a cursor.
    let plane_cursor = plane_cursor.map(|elem| {
        CosmicElement::Cursor(RescaleRenderElement::from_element(
            RescaleRenderElement::from_element(
                RelocateRenderElement::from_element(
                    CursorRenderElement::Static(elem),
                    Point::from((0, 0)),
                    Relocate::Relative,
                ),
                Point::from((0, 0)),
                1.0,
            ),
            Point::from((0, 0)),
            1.0,
        ))
    });

    let rest = constrain_render_elements(
        elements.into_iter().flatten(),
        (0, 0),
        Rectangle::from_size(
            output
                .geometry()
                .size
                .as_logical()
                .to_physical_precise_round(output.current_scale().fractional_scale()),
        ),
        Rectangle::new(Point::from((0, 0)), postprocess_state.output_config.size),
        ConstrainScaleBehavior::Fit,
        ConstrainAlign::CENTER,
        postprocess_state.output_config.fractional_scale,
    )
    .map(CosmicElement::<GlMultiRenderer>::Postprocess);

    plane_cursor.into_iter().chain(rest).collect::<Vec<_>>()
}
