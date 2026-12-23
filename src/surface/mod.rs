//! The native video surface beneath gpui's content. One implementation per OS.
//!
//! Each provides `Surface` with the same three functions:
//!
//! - `attach` creates the surface and starts rendering into it.
//! - `element` is the gpui element that the video shows through.
//! - `shut_down` stops rendering and frees mpv's render context.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Surface;

#[cfg(not(target_os = "macos"))]
compile_error!("the PoC has no video surface for this OS yet");
