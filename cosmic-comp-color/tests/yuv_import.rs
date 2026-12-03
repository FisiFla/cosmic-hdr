//! Does a driver convert a YCbCr dmabuf with the matrix and range its import
//! names? `wp_color_representation_v1` rests on that: the compositor passes
//! what the client said to `EGL_EXT_image_dma_buf_import` as hints, and the
//! extension allows a driver to ignore them.
//!
//! On every render node an NV12 picture is made, imported with each matrix
//! and range, drawn with Smithay's own texture shader and read back. What
//! cannot be set up is reported and skipped. A driver that converts with
//! something else than it was told fails the test, with one exception: the
//! drivers of [`RANGE_HINT_IGNORED`] are known to convert every buffer as
//! limited range, and the test holds them to exactly that, so that it says
//! so when one of them changes.
//!
//! The picture: GBM hands out no YCbCr buffers, a decoder is not something a
//! test can ask for, and not every driver lets its buffers be mapped. NV12 is
//! two planes of bytes, so each plane is a single-channel buffer of its own
//! that the GPU draws the bytes into (the chroma plane as one of the full
//! width: Cb in the even columns, Cr in the odd ones).
//!
//! `HDR_TESTS_VERBOSE=1` prints what was read; `HDR_TESTS_REQUIRE_GPU=1`
//! fails the test when no driver could be tried.

mod common;

use std::ffi::CStr;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use half::f16;
use smithay::backend::allocator::dmabuf::{
    AsDmabuf, Dmabuf, DmabufFlags, YuvColorSpace, YuvHints, YuvRange,
};
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::{Buffer as _, Fourcc, Modifier};
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture, ffi};
use smithay::backend::renderer::{Bind, Color32F, Frame, ImportDma, Offscreen, Renderer};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};

/// Width of one band of a single colour.
const BAND: usize = 32;

/// Rows of the picture. NVIDIA lays its buffers out in blocks of up to 128
/// rows and uses smaller blocks for a buffer of fewer rows, and then a chroma
/// plane made as a buffer of its own is not laid out as the import of the
/// NV12 buffer expects: with 32 to 128 rows the chroma came out scrambled,
/// with 256 and 512 intact. Both planes are well above a block here.
const HEIGHT: usize = 512;

/// `GL_VENDOR` of the drivers that take the range hint and convert as
/// limited range all the same. NVIDIA: seen with 620.73 (the matrix hint is
/// honoured to 0.1 codes, a full range buffer is off by 20).
const RANGE_HINT_IGNORED: [&str; 1] = ["NVIDIA Corporation"];

/// Y, Cb, Cr of each band: black, white and grey of the limited range, the
/// BT.601 primaries, and two colours of no special meaning.
const BANDS: [[u8; 3]; 8] = [
    [16, 128, 128],
    [235, 128, 128],
    [126, 128, 128],
    [81, 90, 240],
    [145, 54, 34],
    [41, 240, 110],
    [180, 100, 160],
    [60, 170, 90],
];

const SPACES: [YuvColorSpace; 3] = [
    YuvColorSpace::Bt601,
    YuvColorSpace::Bt709,
    YuvColorSpace::Bt2020,
];
const RANGES: [YuvRange; 2] = [YuvRange::Limited, YuvRange::Full];

/// A driver may round as it likes; 2.5 codes of 8 bit.
const TOLERANCE: f64 = 2.5 / 255.0;

/// R'G'B' of a Y'CbCr triple (ITU-T H.273), clamped to what a display takes.
fn reference(yuv: [u8; 3], space: YuvColorSpace, range: YuvRange) -> [f64; 3] {
    let (kr, kb) = match space {
        YuvColorSpace::Bt601 => (0.299, 0.114),
        YuvColorSpace::Bt709 => (0.2126, 0.0722),
        YuvColorSpace::Bt2020 => (0.2627, 0.0593),
    };
    let kg = 1.0 - kr - kb;
    let [y, cb, cr] = yuv.map(f64::from);
    let (y, cb, cr) = match range {
        YuvRange::Limited => (
            (y - 16.0) / 219.0,
            (cb - 128.0) / 224.0,
            (cr - 128.0) / 224.0,
        ),
        YuvRange::Full => (y / 255.0, (cb - 128.0) / 255.0, (cr - 128.0) / 255.0),
    };
    let r = y + 2.0 * (1.0 - kr) * cr;
    let b = y + 2.0 * (1.0 - kb) * cb;
    let g = (y - kr * r - kb * b) / kg;
    [r, g, b].map(|c| c.clamp(0.0, 1.0))
}

/// The largest difference of a channel between what was read and the
/// reference. A driver may or may not clamp what lies outside the RGB cube;
/// the comparison is of the clamped values.
fn distance(read: &[[f32; 3]], space: YuvColorSpace, range: YuvRange) -> f64 {
    read.iter()
        .zip(BANDS)
        .flat_map(|(read, yuv)| {
            let expected = reference(yuv, space, range);
            (0..3).map(move |i| (f64::from(read[i]).clamp(0.0, 1.0) - expected[i]).abs())
        })
        .fold(0.0, f64::max)
}

struct Node {
    path: PathBuf,
    vendor: String,
    allocator: GbmAllocator<File>,
    renderer: GlesRenderer,
}

fn open(path: &Path) -> Result<Node, String> {
    // Render nodes only; no KMS node is touched.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("open failed: {e}"))?;
    // a second handle on the node for the allocations: the display takes the first
    let second = file
        .try_clone()
        .map_err(|e| format!("cannot duplicate the node's handle: {e}"))?;
    let allocator = GbmAllocator::new(
        GbmDevice::new(second).map_err(|e| format!("gbm: {e}"))?,
        GbmBufferFlags::RENDERING,
    );
    let gbm = GbmDevice::new(file).map_err(|e| format!("gbm: {e}"))?;
    // SAFETY: the display owns the GBM device it is given.
    let display = unsafe { EGLDisplay::new(gbm) }.map_err(|e| format!("egl display: {e}"))?;
    let context = EGLContext::new(&display).map_err(|e| format!("egl context: {e}"))?;
    // SAFETY: the context is new and current nowhere else.
    let mut renderer =
        unsafe { GlesRenderer::new(context) }.map_err(|e| format!("gles renderer: {e}"))?;
    let vendor = renderer
        .with_context(|gl| unsafe {
            let vendor = gl.GetString(ffi::VENDOR);
            if vendor.is_null() {
                String::new()
            } else {
                CStr::from_ptr(vendor.cast()).to_string_lossy().into_owned()
            }
        })
        .map_err(|e| format!("no GL context: {e}"))?;
    Ok(Node {
        path: path.to_owned(),
        vendor,
        allocator,
        renderer,
    })
}

/// A single-channel buffer of `height` rows whose column `x` holds
/// `value(x)`, drawn by the GPU and read back to make sure.
fn plane(
    node: &mut Node,
    height: usize,
    modifiers: &[Modifier],
    value: impl Fn(usize) -> u8,
) -> Result<Dmabuf, String> {
    let width = BAND * BANDS.len();
    let buffer = node
        .allocator
        .create_buffer_with_flags(
            width as u32,
            height as u32,
            Fourcc::R8,
            modifiers,
            GbmBufferFlags::RENDERING,
        )
        .map_err(|e| format!("no R8 buffer from GBM: {e}"))?;
    let mut dmabuf = buffer
        .export()
        .map_err(|e| format!("the R8 buffer does not export: {e}"))?;
    if dmabuf.num_planes() != 1 {
        return Err(format!("an R8 buffer of {} planes", dmabuf.num_planes()));
    }

    let size: Size<i32, Physical> = Size::from((width as i32, height as i32));
    let mut read = vec![0u8; width * 4];
    {
        let renderer = &mut node.renderer;
        let mut target = renderer
            .bind(&mut dmabuf)
            .map_err(|e| format!("cannot draw to the R8 buffer: {e}"))?;
        let mut frame = renderer
            .render(&mut target, size, Transform::Normal)
            .map_err(|e| format!("render failed: {e}"))?;
        for x in 0..width {
            let column =
                Rectangle::<i32, Physical>::new((x as i32, 0).into(), (1, height as i32).into());
            let level = f32::from(value(x)) / 255.0;
            frame
                .clear(Color32F::new(level, 0.0, 0.0, 1.0), &[column])
                .map_err(|e| format!("clear failed: {e}"))?;
        }
        frame
            .with_context(|gl| unsafe {
                gl.ReadPixels(
                    0,
                    height as i32 / 2,
                    width as i32,
                    1,
                    ffi::RGBA,
                    ffi::UNSIGNED_BYTE,
                    read.as_mut_ptr() as *mut _,
                );
            })
            .map_err(|e| format!("read back failed: {e}"))?;
        let _ = frame.finish().map_err(|e| format!("finish failed: {e}"))?;
    }
    if let Some(x) = (0..width).find(|x| read[x * 4] != value(*x)) {
        return Err(format!(
            "the R8 buffer does not hold what was drawn: {} for {} in column {x}",
            read[x * 4],
            value(x)
        ));
    }
    Ok(dmabuf)
}

/// The bands of [`BANDS`] side by side as an NV12 buffer.
fn picture(node: &mut Node) -> Result<Dmabuf, String> {
    // every layout the driver draws single-channel buffers in; the chroma
    // plane then has to be of the one the luma plane got
    let modifiers: Vec<Modifier> = node
        .renderer
        .egl_context()
        .dmabuf_render_formats()
        .iter()
        .filter(|format| format.code == Fourcc::R8 && format.modifier != Modifier::Invalid)
        .map(|format| format.modifier)
        .collect();
    if modifiers.is_empty() {
        return Err("the driver draws to no R8 buffer".into());
    }
    let modifiers = if modifiers.contains(&Modifier::Linear) {
        vec![Modifier::Linear]
    } else {
        modifiers
    };
    let luma = plane(node, HEIGHT, &modifiers, |x| BANDS[x / BAND][0])?;
    let modifier = luma.format().modifier;
    if modifier == Modifier::Invalid {
        return Err("the R8 buffer does not say how it is laid out".into());
    }
    if std::env::var_os("HDR_TESTS_VERBOSE").is_some() {
        eprintln!(
            "{}: planes of layout {:#x}",
            node.path.display(),
            u64::from(modifier)
        );
    }
    let chroma = plane(node, HEIGHT / 2, &[modifier], |x| {
        BANDS[x / BAND][1 + x % 2]
    })?;
    if chroma.format().modifier != modifier {
        return Err("the two planes are not laid out alike".into());
    }

    let mut nv12 = Dmabuf::builder(
        ((BAND * BANDS.len()) as i32, HEIGHT as i32),
        Fourcc::Nv12,
        modifier,
        DmabufFlags::empty(),
    );
    for plane in [&luma, &chroma] {
        let fd = plane
            .handles()
            .next()
            .unwrap()
            .try_clone_to_owned()
            .map_err(|e| format!("cannot duplicate a buffer's handle: {e}"))?;
        nv12.add_plane(
            fd,
            plane.offsets().next().unwrap(),
            plane.strides().next().unwrap(),
        );
    }
    Ok(nv12.build().unwrap())
}

/// Imports `dmabuf` as it is, draws it 1:1 and returns one row of the result.
fn read_back(
    renderer: &mut GlesRenderer,
    dmabuf: &Dmabuf,
    row: i32,
) -> Result<Vec<[f32; 3]>, String> {
    let (width, height) = (dmabuf.width() as i32, dmabuf.height() as i32);
    let texture = renderer
        .import_dmabuf(dmabuf, None)
        .map_err(|e| format!("import failed: {e}"))?;
    let buffer_size: Size<i32, Buffer> = Size::from((width, height));
    let mut output: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr16161616f, buffer_size)
        .map_err(|e| format!("no RGBA16F render target: {e}"))?;
    let mut target = renderer
        .bind(&mut output)
        .map_err(|e| format!("bind failed: {e}"))?;
    let size: Size<i32, Physical> = Size::from((width, height));
    let dst = Rectangle::<i32, Physical>::from_size(size);
    let src = Rectangle::<f64, Buffer>::from_size(Size::from((width as f64, height as f64)));

    let mut raw = vec![0u16; width as usize * 4];
    let mut frame = renderer
        .render(&mut target, size, Transform::Normal)
        .map_err(|e| format!("render failed: {e}"))?;
    frame
        .clear(Color32F::TRANSPARENT, &[dst])
        .map_err(|e| format!("clear failed: {e}"))?;
    frame
        .render_texture_from_to(
            &texture,
            src,
            dst,
            &[dst],
            &[],
            Transform::Normal,
            1.0,
            None,
            &[],
        )
        .map_err(|e| format!("draw failed: {e}"))?;
    frame
        .with_context(|gl| unsafe {
            gl.ReadPixels(
                0,
                row,
                width,
                1,
                ffi::RGBA,
                ffi::HALF_FLOAT,
                raw.as_mut_ptr() as *mut _,
            );
        })
        .map_err(|e| format!("read back failed: {e}"))?;
    let _ = frame.finish().map_err(|e| format!("finish failed: {e}"))?;

    Ok(raw
        .chunks_exact(4)
        .map(|texel| [0, 1, 2].map(|i| f16::from_bits(texel[i]).to_f32()))
        .collect())
}

/// The colour in the middle of each band of the NV12 picture.
fn read_bands(renderer: &mut GlesRenderer, nv12: &Dmabuf) -> Result<Vec<[f32; 3]>, String> {
    let row = read_back(renderer, nv12, HEIGHT as i32 / 2)?;
    Ok((0..BANDS.len())
        .map(|band| row[band * BAND + BAND / 2])
        .collect())
}

/// The conversion `read` is closest to, and how far from it.
fn nearest(read: &[[f32; 3]]) -> (String, f64) {
    SPACES
        .into_iter()
        .flat_map(|space| RANGES.map(|range| (space, range)))
        .map(|(space, range)| (name(space, range), distance(read, space, range)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
}

fn name(space: YuvColorSpace, range: YuvRange) -> String {
    format!("{space:?} {range:?}")
}

/// What a driver does with the hints.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Converts with the matrix and the range it is told.
    Honoured,
    /// Converts with the matrix it is told, as limited range whatever the range.
    RangeIgnored,
    /// Anything else, in words.
    Wrong(String),
}

/// Imports the picture on `node` with every matrix and range. `Err`: could
/// not be tried, and why.
fn check(node: &mut Node, dmabuf: &Dmabuf) -> Result<Outcome, String> {
    let verbose = std::env::var_os("HDR_TESTS_VERBOSE").is_some();
    let path = node.path.display().to_string();

    // Without hints first: says whether the driver takes NV12 at all, whether
    // the picture arrives as one, and what the driver does when told nothing.
    dmabuf.set_yuv_hints(YuvHints::default());
    let untold = read_bands(&mut node.renderer, dmabuf)?;
    let (default, off) = nearest(&untold);
    if verbose {
        eprintln!("  told nothing: {untold:?}");
    }
    if off > TOLERANCE {
        return Err(format!(
            "the picture does not arrive as NV12 (nearest: {default}, off by {:.1} codes)",
            off * 255.0
        ));
    }
    eprintln!("{path}: told nothing, converts as {default}");

    let mut wrong = Vec::new();
    let mut as_limited = 0;
    for space in SPACES {
        for range in RANGES {
            // the same buffer again: the renderer has to import it anew
            dmabuf.set_yuv_hints(YuvHints {
                color_space: Some(space),
                range: Some(range),
                ..Default::default()
            });
            let read = read_bands(&mut node.renderer, dmabuf)
                .map_err(|e| format!("{}: {e}", name(space, range)))?;
            let off = distance(&read, space, range);
            if verbose {
                eprintln!("  {}: off by {:.1} codes", name(space, range), off * 255.0);
            }
            if off > TOLERANCE {
                if range == YuvRange::Full && distance(&read, space, YuvRange::Limited) <= TOLERANCE
                {
                    as_limited += 1;
                }
                wrong.push(format!(
                    "told {}, it converts as {}",
                    name(space, range),
                    nearest(&read).0
                ));
            }
        }
    }
    Ok(if wrong.is_empty() {
        Outcome::Honoured
    } else if wrong.len() == SPACES.len() && as_limited == SPACES.len() {
        Outcome::RangeIgnored
    } else {
        Outcome::Wrong(wrong.join(", "))
    })
}

#[test]
fn the_references_tell_the_conversions_apart() {
    // Otherwise the test below could not see a driver that ignores its hints.
    let all: Vec<(YuvColorSpace, YuvRange)> = SPACES
        .into_iter()
        .flat_map(|space| RANGES.map(|range| (space, range)))
        .collect();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            let read: Vec<[f32; 3]> = BANDS
                .iter()
                .map(|yuv| reference(*yuv, a.0, a.1).map(|c| c as f32))
                .collect();
            assert!(
                distance(&read, b.0, b.1) > 4.0 * TOLERANCE,
                "{a:?} and {b:?} are too close"
            );
        }
    }
}

#[test]
fn reference_values() {
    // BT.601 limited: the primaries of the test bands, and the range ends
    let close = |yuv, expected: [f64; 3]| {
        let got = reference(yuv, YuvColorSpace::Bt601, YuvRange::Limited);
        for i in 0..3 {
            assert!((got[i] - expected[i]).abs() < 0.01, "{yuv:?}: {got:?}");
        }
    };
    close([16, 128, 128], [0.0, 0.0, 0.0]);
    close([235, 128, 128], [1.0, 1.0, 1.0]);
    close([81, 90, 240], [1.0, 0.0, 0.0]);
    close([145, 54, 34], [0.0, 1.0, 0.0]);
    close([41, 240, 110], [0.0, 0.0, 1.0]);
    // full range: 255 is white, whatever the matrix
    for space in SPACES {
        assert_eq!(reference([255, 128, 128], space, YuvRange::Full), [1.0; 3]);
    }
}

#[test]
fn ycbcr_import_uses_the_named_matrix_and_range() {
    let _guard = common::lock();
    let mut paths: Vec<PathBuf> = fs::read_dir("/dev/dri")
        .map(|entries| {
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("renderD"))
                })
                .collect()
        })
        .unwrap_or_default();
    paths.sort();

    let mut nodes = Vec::new();
    for path in &paths {
        match open(path) {
            Ok(node) => nodes.push(node),
            Err(reason) => eprintln!("SKIPPED: {}: {reason}", path.display()),
        }
    }

    let mut tried = 0;
    let mut failures = Vec::new();
    for node in &mut nodes {
        let path = node.path.display().to_string();
        let outcome = match picture(node).and_then(|picture| check(node, &picture)) {
            Ok(outcome) => outcome,
            Err(reason) => {
                eprintln!("SKIPPED: {path}: {reason}");
                continue;
            }
        };
        tried += 1;
        let known = RANGE_HINT_IGNORED.contains(&node.vendor.as_str());
        match (outcome, known) {
            (Outcome::Honoured, false) => {
                eprintln!("{path}: converts with the matrix and range it is told")
            }
            (Outcome::RangeIgnored, true) => eprintln!(
                "{path}: converts with the matrix it is told and ignores the range, \
                 as {} is known to",
                node.vendor
            ),
            (Outcome::Honoured, true) => failures.push(format!(
                "{path}: {} converts with the range it is told now: take it off \
                 RANGE_HINT_IGNORED and out of the known limits",
                node.vendor
            )),
            (Outcome::RangeIgnored, false) => failures.push(format!(
                "{path}: {} converts every buffer as limited range",
                node.vendor
            )),
            (Outcome::Wrong(what), _) => {
                failures.push(format!("{path}: does not convert as told: {what}"))
            }
        }
    }
    if tried == 0 {
        if std::env::var("HDR_TESTS_REQUIRE_GPU").is_ok_and(|v| v == "1") {
            panic!("HDR_TESTS_REQUIRE_GPU=1 but no driver here could be given an NV12 buffer");
        }
        eprintln!("SKIPPED: no driver here could be given an NV12 buffer");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
