// SPDX-License-Identifier: GPL-3.0-only

//! The cursor of an HDR output on the cursor plane.
//!
//! A cursor plane shows its pixels as they are, so nothing of what the output
//! shader does to a frame happens to them. Here the cursor is drawn through
//! that shader into a small buffer of its own and read back into main memory.
//! Smithay gets the result as an ordinary memory cursor: it puts it on the
//! cursor plane, or draws it into the frame unchanged where the plane does not
//! take it. The display gets the same pixels either way.
//!
//! The one difference to a cursor drawn into the frame before the output
//! shader: half-transparent pixels are mixed with what is under them in the
//! display's encoding (PQ) instead of the intermediate's (gamma 2.2), which
//! makes soft shadows somewhat darker.

use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen, TextureMapping,
            damage::OutputDamageTracker,
            element::{
                Kind,
                memory::MemoryRenderBuffer,
                texture::{TextureRenderBuffer, TextureRenderElement},
            },
            gles::{
                GlesRenderer, GlesTexProgram, GlesTexture, Uniform, element::TextureShaderElement,
            },
        },
    },
    utils::{Physical, Point, Rectangle, Size, Transform},
};
use tracing::{debug, warn};

use super::HdrParams;
use crate::config::ScreenFilter;

/// `COSMIC_HDR_SOFTWARE_CURSOR=1` keeps the cursor of HDR outputs in the frame.
static DISABLED: LazyLock<bool> =
    LazyLock::new(|| crate::utils::env::bool_var("COSMIC_HDR_SOFTWARE_CURSOR").unwrap_or(false));

/// Whether HDR outputs get their cursor as a separate, already encoded element.
pub fn enabled() -> bool {
    !*DISABLED
}

/// What the encoded pixels depend on besides the cursor image.
#[derive(Debug, Clone, PartialEq)]
pub struct Encoding {
    pub hdr: HdrParams,
    pub filter: ScreenFilter,
}

#[derive(Debug)]
struct Encoded {
    buffer: MemoryRenderBuffer,
    size: Size<i32, Physical>,
    encoding: Encoding,
}

/// The encoded cursor of one output, kept until the cursor or the encoding
/// changes.
#[derive(Debug, Default)]
pub struct HdrCursorState {
    current: Option<Encoded>,
    /// Encoding failed and the log said so.
    warned: bool,
}

impl HdrCursorState {
    /// There is no cursor image any more.
    pub fn clear(&mut self) {
        self.current = None;
    }

    /// The cursor in `texture` (the intermediate's encoding, `size` pixels) as
    /// `shader` with `uniforms` encodes it for the display.
    ///
    /// `changed`: the texture's contents are not those of the previous call.
    /// `None` when encoding failed; the caller draws the cursor with the
    /// shader then.
    #[allow(clippy::too_many_arguments)]
    pub fn buffer(
        &mut self,
        renderer: &mut GlesRenderer,
        texture: &TextureRenderBuffer<GlesTexture>,
        size: Size<i32, Physical>,
        changed: bool,
        encoding: Encoding,
        shader: GlesTexProgram,
        uniforms: Vec<Uniform<'_>>,
    ) -> Option<&MemoryRenderBuffer> {
        let reusable = !changed
            && self
                .current
                .as_ref()
                .is_some_and(|current| current.size == size && current.encoding == encoding);
        if !reusable {
            self.current = match encode(renderer, texture, size, shader, uniforms) {
                Ok(buffer) => Some(Encoded {
                    buffer,
                    size,
                    encoding,
                }),
                Err(err) => {
                    if !self.warned {
                        self.warned = true;
                        warn!(
                            target: "cosmic_comp::hdr",
                            ?err,
                            "cannot encode the cursor for the cursor plane, drawing it into the frame"
                        );
                    }
                    None
                }
            };
        }
        self.current.as_ref().map(|current| &current.buffer)
    }
}

fn encode(
    renderer: &mut GlesRenderer,
    texture: &TextureRenderBuffer<GlesTexture>,
    size: Size<i32, Physical>,
    shader: GlesTexProgram,
    uniforms: Vec<Uniform<'_>>,
) -> Result<MemoryRenderBuffer> {
    ensure!(size.w > 0 && size.h > 0, "empty cursor");
    let buffer_size = size.to_logical(1).to_buffer(1, Transform::Normal);

    // the cursor texture has scale 1: one texel per pixel of the target
    let element = TextureShaderElement::new(
        TextureRenderElement::from_texture_render_buffer(
            Point::<f64, Physical>::from((0., 0.)),
            texture,
            None,
            None,
            None,
            Kind::Unspecified,
        ),
        shader,
        uniforms,
    );

    let mut target =
        Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, buffer_size)
            .context("no buffer to encode into")?;
    let mut framebuffer = renderer.bind(&mut target)?;
    OutputDamageTracker::new(size, 1.0, Transform::Normal)
        .render_output(
            renderer,
            &mut framebuffer,
            0,
            &[element],
            [0.0, 0.0, 0.0, 0.0],
        )
        .map_err(|err| anyhow::anyhow!("drawing failed: {err:?}"))?;

    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size(buffer_size),
            Fourcc::Abgr8888,
        )
        .context("reading back failed")?;
    // `flipped`: flipped against GL's bottom row first, so the top row first
    let top_first = mapping.flipped();
    let pixels = renderer.map_texture(&mapping)?;
    let argb = to_argb8888(pixels, size.w as usize, size.h as usize, top_first)
        .context("read-back is smaller than the cursor")?;

    // Seen in debug builds only. Not under the `cosmic_comp::hdr` target: the
    // logger keeps that one at info.
    debug!(
        width = size.w,
        height = size.h,
        brightest = ?brightest(&argb),
        "cursor encoded for the cursor plane"
    );

    Ok(MemoryRenderBuffer::from_slice(
        &argb,
        Fourcc::Argb8888,
        (size.w, size.h),
        1,
        Transform::Normal,
        None,
    ))
}

/// A read-back (bytes R, G, B, A; top row first if `top_first`, else bottom
/// row first) as the cursor plane's ARGB8888 (bytes B, G, R, A; top row first).
///
/// Smithay's read-backs say `flipped()` when they are top row first: flipped
/// against GL's own order. Its screenshot and screen-copy code write the rows
/// out as they come for that reason. Turning such a read-back over once more
/// put the pointer on the cursor plane upside down (found by the user,
/// 2026-12-03).
fn to_argb8888(rgba: &[u8], width: usize, height: usize, top_first: bool) -> Option<Vec<u8>> {
    let stride = width * 4;
    if rgba.len() < stride * height {
        return None;
    }

    let mut argb = Vec::with_capacity(stride * height);
    for row in 0..height {
        let source = if top_first { row } else { height - 1 - row };
        for pixel in rgba[source * stride..(source + 1) * stride].chunks_exact(4) {
            argb.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    Some(argb)
}

/// The opaque pixel with the highest green value, as [r, g, b]: for a cursor
/// with white in it, what SDR white was encoded to.
fn brightest(argb: &[u8]) -> Option<[u8; 3]> {
    argb.chunks_exact(4)
        .filter(|pixel| pixel[3] == 255)
        .max_by_key(|pixel| pixel[1])
        .map(|pixel| [pixel[2], pixel[1], pixel[0]])
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2 x 2, bytes R, G, B, A
    const RGBA: [u8; 16] = [
        1, 2, 3, 255, 4, 5, 6, 128, // first row
        7, 8, 9, 0, 10, 11, 12, 255, // second row
    ];

    #[test]
    fn hdr_cursor_read_back_becomes_argb8888() {
        // what smithay's read-backs are: the rows stay in their order
        assert_eq!(
            to_argb8888(&RGBA, 2, 2, true).unwrap(),
            [
                3, 2, 1, 255, 6, 5, 4, 128, //
                9, 8, 7, 0, 12, 11, 10, 255,
            ]
        );
    }

    #[test]
    fn hdr_cursor_bottom_first_read_back_is_turned_over() {
        assert_eq!(
            to_argb8888(&RGBA, 2, 2, false).unwrap(),
            [
                9, 8, 7, 0, 12, 11, 10, 255, //
                3, 2, 1, 255, 6, 5, 4, 128,
            ]
        );
    }

    #[test]
    fn hdr_cursor_short_read_back_is_refused() {
        assert_eq!(to_argb8888(&RGBA[..12], 2, 2, true), None);
        // more than needed is fine: rows may be padded at the end
        assert!(to_argb8888(&RGBA, 2, 1, true).is_some());
    }

    #[test]
    fn hdr_cursor_brightest_ignores_transparent_pixels() {
        let argb = to_argb8888(&RGBA, 2, 2, true).unwrap();
        // the half-transparent and the transparent pixel do not count
        assert_eq!(brightest(&argb), Some([10, 11, 12]));
        assert_eq!(brightest(&[0, 0, 0, 0]), None);
    }
}
