//! Reference colour maths for an HDR compositor.
//!
//! GLSL shaders are checked numerically against these functions, so they favour
//! exactness and simplicity over speed. Everything is `f64`.

#![forbid(unsafe_code)]

pub mod description;
pub mod edid;
pub mod icc;
pub mod matrix;
pub mod pipeline;
pub mod primaries;
pub mod shader;
pub mod tf;
pub mod tonemap;

/// Linear or encoded RGB triple.
pub type Rgb = [f64; 3];
