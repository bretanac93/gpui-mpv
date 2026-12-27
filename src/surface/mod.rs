//! The native video surface beneath gpui's content. One implementation per OS.
//!
//! Each provides `Surface` with the same functions:
//!
//! - `attach` creates the surface and starts rendering into it.
//! - `element` is the gpui element that the video shows through.
//! - `stats` says how presentation is going.
//! - `shut_down` stops rendering and frees mpv's render context.

use std::time::Duration;

/// How frames reached the screen. mpv counts only the frames that it drops itself.
///
/// All zero on Windows, where mpv presents by itself.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct Stats {
    /// New frames drawn.
    pub drawn: u64,
    /// New frames that the system never asked us to draw.
    pub skipped: u64,
    /// The longest time between two new frames. Pauses and seeks count too.
    pub longest_gap: Duration,
    /// The new frame that ended the longest gap, counted from 1.
    pub longest_gap_frame: u64,
    /// The longest that drawing and presenting one frame took.
    pub slowest_frame: Duration,
    /// New frames that the compositor says it showed. Zero where it can't say.
    pub shown: u64,
    /// New frames that the compositor says it never showed.
    pub discarded: u64,
    /// The longest time on screen between two new frames.
    pub longest_shown_gap: Duration,
}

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
