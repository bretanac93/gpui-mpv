//! The native video surface beneath gpui's content. One implementation per OS.
//!
//! Each provides `Surface` with the same three functions:
//!
//! - `attach` creates the surface and starts rendering into it.
//! - `element` is the gpui element that the video shows through.
//! - `stats` says how presentation is going.
//! - `shut_down` stops rendering and frees mpv's render context.
//!
//! Each also provides `toggle_fullscreen`, because the way that keeps video
//! moving differs between systems.

use std::time::Duration;

/// Counted by us, because mpv only counts the frames that it drops itself.
#[derive(Clone, Copy, Default)]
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
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Surface, toggle_fullscreen};

#[cfg(not(target_os = "macos"))]
compile_error!("the PoC has no video surface for this OS yet");
