//! A video player for [gpui](https://github.com/zed-industries/gpui) apps.
//! libmpv draws on a native surface below gpui's content, and the app puts its
//! own controls on top.
//!
//! [`Player`] is an entity that plays. [`VideoView`] is the element that shows it.
//!
//! ```no_run
//! use gpui_mpv::{Player, VideoView, gpui};
//! use gpui::{Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div};
//!
//! struct Cinema {
//!     player: Entity<Player>,
//! }
//!
//! impl Cinema {
//!     fn new(window: &mut Window, cx: &mut Context<Self>) -> gpui_mpv::Result<Self> {
//!         let player = Player::open(window, cx)?;
//!         player.read(cx).load("film.mkv")?;
//!         Ok(Self { player })
//!     }
//! }
//!
//! impl Render for Cinema {
//!     fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
//!         let position = self.player.read(cx).state().position.unwrap_or(0.);
//!         VideoView::new(&self.player)
//!             .child(div().absolute().bottom_4().child(format!("{position:.0} s")))
//!     }
//! }
//! ```
//!
//! # What the app has to do
//!
//! - Paint no background behind the view, not even the window's. On Linux it
//!   would hide the video. GPUI Kit's `Root` paints one, so there give it a
//!   transparent one: `Root::new(view, window, cx).bg(transparent_black())`.
//! - On Windows, use gpui-fast in place of gpui. [`gpui`](mod@crate::gpui) is the
//!   right one on every system. Only deferred content shows above the video
//!   there. [`VideoView`] does that for its children.
//! - Set `inactive_frame_interval: None` in the window's options, for controls
//!   that stay smooth while the window is unfocused.

#[cfg(target_os = "windows")]
pub extern crate gpui_fast as gpui;
#[cfg(not(target_os = "windows"))]
pub use ::gpui;

mod error;
mod mpv;
mod player;
pub mod settings;
mod source;
mod state;
mod surface;
#[cfg(test)]
mod tests;
mod view;

pub use error::{Error, PlaybackError, Result};
pub use player::{Player, PlayerEvent, PlayerOptions};
pub use source::Source;
pub use state::{Diagnostics, PlaybackState, PresentationStats, Track, TrackKind};
pub use view::VideoView;
