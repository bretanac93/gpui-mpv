//! Everything that calls libmpv, apart from drawing.

pub mod engine;
// Windows does not use the render API.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub mod ffi;
mod log;
