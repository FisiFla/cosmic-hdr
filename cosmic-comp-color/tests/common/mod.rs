//! GPU read-back harness: runs a custom texture fragment shader through Smithay's
//! GLES renderer on a render node and reads the half-float result back.
//!
//! Shared by integration tests via `mod common;`. Not every test uses every item.
#![allow(dead_code)]

use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use half::f16;
use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::gbm::GbmDevice;
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture, ffi};
pub use smithay::backend::renderer::gles::{Uniform, UniformName, UniformType, UniformValue};
use smithay::backend::renderer::{Bind, Color32F, Frame, ImportMem, Offscreen, Renderer};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};

/// Serialises GL work across test threads. Each test takes this lock, then
/// creates its own `Gpu`, which is dropped before the lock is released.
pub static GL_LOCK: Mutex<()> = Mutex::new(());

pub fn lock() -> MutexGuard<'static, ()> {
    GL_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Gpu {
    renderer: GlesRenderer,
}

/// Every GPU skip goes through here. Normally it prints "SKIPPED: <reason>" and
/// returns None. With `HDR_TESTS_REQUIRE_GPU=1` it panics instead, so a machine
/// without a GPU cannot produce a green run that proves nothing.
fn skip(reason: &str) -> Option<Gpu> {
    if std::env::var("HDR_TESTS_REQUIRE_GPU").is_ok_and(|v| v == "1") {
        panic!("HDR_TESTS_REQUIRE_GPU=1 but GPU unavailable: {reason}");
    }
    eprintln!("SKIPPED: {reason}");
    None
}

impl Gpu {
    /// None when no usable render node / EGL / half-float render target
    /// exists; tests then print "SKIPPED: <reason>" to stderr and return.
    /// See [`skip`] for `HDR_TESTS_REQUIRE_GPU`.
    pub fn new() -> Option<Gpu> {
        let nodes = match Gpu::nodes() {
            Ok(nodes) => nodes,
            Err(reason) => return skip(&reason),
        };
        let mut reasons = Vec::new();
        for node in &nodes {
            match Gpu::open(node) {
                Ok(gpu) => {
                    eprintln!("harness: using render node {}", node.display());
                    return Some(gpu);
                }
                Err(e) => reasons.push(format!("{}: {e}", node.display())),
            }
        }
        skip(&format!("no usable render node: {}", reasons.join("; ")))
    }

    /// The render nodes there are, in order.
    fn nodes() -> Result<Vec<PathBuf>, String> {
        let entries = fs::read_dir("/dev/dri").map_err(|e| format!("cannot read /dev/dri: {e}"))?;
        let mut nodes: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("renderD"))
            })
            .collect();
        nodes.sort();
        if nodes.is_empty() {
            return Err("no /dev/dri/renderD* node present".into());
        }
        Ok(nodes)
    }

    /// Runs `test` on every render node that can be used, one after the
    /// other, for what depends on the driver. Returns how many there were;
    /// with none, the same skip as [`Gpu::new`].
    #[allow(dead_code)]
    pub fn on_every_node(mut test: impl FnMut(&str, &mut Gpu)) -> usize {
        let nodes = match Gpu::nodes() {
            Ok(nodes) => nodes,
            Err(reason) => {
                skip(&reason);
                return 0;
            }
        };
        let (mut count, mut reasons) = (0, Vec::new());
        for node in &nodes {
            match Gpu::open(node) {
                Ok(mut gpu) => {
                    test(&node.display().to_string(), &mut gpu);
                    count += 1;
                }
                Err(e) => reasons.push(format!("{}: {e}", node.display())),
            }
        }
        if count == 0 {
            skip(&format!("no usable render node: {}", reasons.join("; ")));
        } else {
            for reason in reasons {
                eprintln!("SKIPPED: {reason}");
            }
        }
        count
    }

    fn open(path: &PathBuf) -> Result<Gpu, String> {
        // Render nodes are opened read-write only; no KMS/card node is touched.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("open failed: {e}"))?;
        let gbm = GbmDevice::new(file).map_err(|e| format!("gbm: {e}"))?;
        // SAFETY: the GBM device is owned by the EGL display we create here and
        // lives as long as the renderer (smithay keeps it alive internally).
        let display = unsafe { EGLDisplay::new(gbm) }.map_err(|e| format!("egl display: {e}"))?;
        let context = EGLContext::new(&display).map_err(|e| format!("egl context: {e}"))?;
        // SAFETY: the context is freshly created and not current elsewhere.
        let mut renderer =
            unsafe { GlesRenderer::new(context) }.map_err(|e| format!("gles renderer: {e}"))?;
        // Probe that a half-float render target can be created.
        let probe: Result<GlesTexture, _> =
            renderer.create_buffer(Fourcc::Abgr16161616f, Size::from((1, 1)));
        probe.map_err(|e| format!("no RGBA16F render target: {e}"))?;
        Ok(Gpu { renderer })
    }

    /// Single-float-uniform form of [`Gpu::run_texture_shader_with`].
    /// Every uniform is `_1f`.
    pub fn run_texture_shader(
        &mut self,
        frag_src: &str,
        uniforms: &[(&str, f32)],
        input: &[[f32; 4]],
    ) -> Vec<[f32; 4]> {
        let names: Vec<UniformName<'static>> = uniforms
            .iter()
            .map(|(n, _)| UniformName::new(n.to_string(), UniformType::_1f))
            .collect();
        let values: Vec<Uniform<'static>> = uniforms
            .iter()
            .map(|(n, v)| Uniform::new(n.to_string(), UniformValue::_1f(*v)))
            .collect();
        self.run_texture_shader_with(frag_src, &names, &values, input)
    }

    /// Uploads `input` as a (input.len() x 1) RGBA half-float texture,
    /// draws it 1:1 with the fragment shader `frag_src`, declaring the uniforms
    /// `names` and setting `uniforms`, into a half-float render target of the
    /// same size cleared to transparent black, and returns the RGBA result per
    /// texel as f32. A discarded texel reads back as `[0, 0, 0, 0]`.
    pub fn run_texture_shader_with(
        &mut self,
        frag_src: &str,
        names: &[UniformName<'static>],
        uniforms: &[Uniform<'static>],
        input: &[[f32; 4]],
    ) -> Vec<[f32; 4]> {
        assert!(!input.is_empty(), "run_texture_shader: empty input");
        let w = input.len() as i32;

        // Input texture: RGBA16F, row-major, texel 0 first.
        let mut bytes = Vec::with_capacity(input.len() * 8);
        for texel in input {
            for c in texel {
                bytes.extend_from_slice(&f16::from_f32(*c).to_le_bytes());
            }
        }
        let buf_size: Size<i32, Buffer> = Size::from((w, 1));
        let tex_in = self
            .renderer
            .import_memory(&bytes, Fourcc::Abgr16161616f, buf_size, false)
            .expect("import_memory of RGBA16F input failed");

        let program = self
            .renderer
            .compile_custom_texture_shader(frag_src, names)
            .expect("shader compilation failed");

        let mut tex_out: GlesTexture = self
            .renderer
            .create_buffer(Fourcc::Abgr16161616f, buf_size)
            .expect("RGBA16F render target creation failed");
        let mut target = self
            .renderer
            .bind(&mut tex_out)
            .expect("binding RGBA16F target failed");

        let out_size: Size<i32, Physical> = Size::from((w, 1));
        let dst = Rectangle::<i32, Physical>::from_size(out_size);
        let src = Rectangle::<f64, Buffer>::from_size(Size::from((w as f64, 1.0)));

        let mut raw = vec![0u16; input.len() * 4];
        let mut frame = self
            .renderer
            .render(&mut target, out_size, Transform::Normal)
            .expect("render failed");
        // Transparent black, so a discarded texel reads back as zeros.
        frame
            .clear(Color32F::TRANSPARENT, &[dst])
            .expect("clear of render target failed");
        frame
            .render_texture_from_to(
                &tex_in,
                src,
                dst,
                &[dst],
                &[],
                Transform::Normal,
                1.0,
                Some(&program),
                uniforms,
            )
            .expect("render_texture_from_to failed");
        // Read back while the render target is still bound.
        frame
            .with_context(|gl| unsafe {
                gl.ReadPixels(
                    0,
                    0,
                    w,
                    1,
                    ffi::RGBA,
                    ffi::HALF_FLOAT,
                    raw.as_mut_ptr() as *mut _,
                );
            })
            .expect("with_context(ReadPixels) failed");
        // glReadPixels already blocked until the draw completed, so the sync point is unused.
        let _ = frame.finish().expect("frame finish failed");

        raw.chunks_exact(4)
            .map(|c| [0, 1, 2, 3].map(|i| f16::from_bits(c[i]).to_f32()))
            .collect()
    }
}
