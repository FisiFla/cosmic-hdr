// SPDX-License-Identifier: GPL-3.0-only

use cosmic_comp_color::description::ImageDescription;
use smithay::{output::Output, reexports::wayland_server::protocol::wl_surface::WlSurface};

use crate::{
    backend::kms::{hdr, icc},
    state::State,
    wayland::protocols::color_management::{
        ColorManagementHandler, ColorManagementState, delegate_color_management,
    },
};

/// What an output expects: HDR10 once HDR signalling is confirmed; the
/// primaries of its ICC profile while frames are converted with one; sRGB
/// otherwise.
pub fn output_description(output: &Output) -> ImageDescription {
    match hdr::active(output) {
        Some(params) => {
            ImageDescription::hdr_output(params.sdr_nits as f64, params.peak_nits as f64)
        }
        None => match icc::active(output) {
            Some(profile) => profile.description(),
            None => ImageDescription::srgb(),
        },
    }
}

impl ColorManagementHandler for State {
    fn color_management_state(&mut self) -> &mut ColorManagementState {
        &mut self.common.color_management_state
    }

    fn output_image_description(&mut self, output: &Output) -> ImageDescription {
        output_description(output)
    }

    fn preferred_image_description(&mut self, surface: &WlSurface) -> ImageDescription {
        let shell = self.common.shell.read();
        if let Some(output) = shell.visible_output_for_surface(surface) {
            return output_description(output);
        }
        // Not on screen yet. Clients that pick their format once at startup
        // should be able to pick HDR, so answer for the most capable output:
        // one in HDR mode before one that only has a profile.
        shell
            .outputs()
            .find(|output| hdr::active(output).is_some())
            .map(output_description)
            .or_else(|| {
                shell
                    .outputs()
                    .map(output_description)
                    .find(|description| !description.is_default())
            })
            .unwrap_or_else(ImageDescription::srgb)
    }

    fn information_queued(&mut self) {
        self.common.event_loop_handle.insert_idle(|state| {
            state.common.color_management_state.flush_information();
        });
    }
}

delegate_color_management!(State);
