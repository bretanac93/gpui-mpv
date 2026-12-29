//! The native video surface beneath gpui's content. One implementation per OS.
//!
//! Each provides `Surface` with the same functions:
//!
//! - `attach` creates the surface and starts rendering into it.
//! - `element` is the gpui element that the video shows in. The surface follows
//!   it, and hides when a frame doesn't paint it.
//! - `shows_through_window` says whether gpui must leave that area unpainted.
//! - `keep_awake` keeps the display on or lets it turn off. Called on a change.
//! - `stats` says how presentation is going.
//! - `shut_down` stops rendering and frees mpv's render context.

#[cfg(not(target_os = "macos"))]
mod placement;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Surface;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Surface;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::Surface;

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
compile_error!("gpui-mpv supports macOS, Linux and Windows");
