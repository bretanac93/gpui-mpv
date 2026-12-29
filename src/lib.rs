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
//! # libmpv
//!
//! Needs mpv 0.40 or later as a shared library, or 0.42 on Windows. It is loaded
//! when a player opens, so it isn't needed to build. The first of these is used:
//!
//! 1. The path in the environment variable `GPUI_MPV_LIBMPV`.
//! 2. The path given to [`PlayerOptions::libmpv`].
//! 3. The one that comes with the app: `libmpv-2.dll` next to the program on
//!    Windows, `libmpv.2.dylib` in `Contents/Frameworks` on macOS, and
//!    `libmpv.so.2` in `lib` or `../lib` from the program on Linux.
//! 4. The system's, or Homebrew's.
//!
//! ## Shipping it with your app
//!
//! - It needs its own libraries too, such as FFmpeg's. On Linux and macOS they
//!   have to be found from where you put it, through a relative run path
//!   (`$ORIGIN` or `@loader_path`). On Linux, depending on the distribution's mpv
//!   package or a Flatpak is often easier.
//! - On macOS, sign it and its libraries along with the app. With the hardened
//!   runtime, macOS otherwise refuses to load them.
//! - **Its licence becomes your concern.** mpv and FFmpeg are GPL or LGPL,
//!   depending on how they were built. A GPL build puts the GPL's terms on what
//!   you ship. mpv's `-Dgpl=false` makes an LGPL one, which also needs an FFmpeg
//!   without GPL parts.
//!
//! mpv's own configuration, scripts and yt-dlp support are switched off. Its log
//! goes to the [`log`](https://docs.rs/log) crate under the target `mpv`,
//! without lines that contain a source's address or headers.
//!
//! # How to
//!
//! Resume a video from a server that wants a token:
//!
//! ```no_run
//! # use gpui_mpv::{Player, Source};
//! # fn example(player: &Player, url: &str, token: &str) -> gpui_mpv::Result<()> {
//! let source = Source::new(url)
//!     .start(754.)
//!     .header("Authorization", format!("Bearer {token}"));
//! player.load(source)?;
//! # Ok(())
//! # }
//! ```
//!
//! Load the next video at the end of one:
//!
//! ```no_run
//! # use gpui_mpv::{Player, PlayerEvent, gpui::*};
//! # fn example(player: &Entity<Player>, cx: &mut App) {
//! cx.subscribe(player, |player, event, cx| match event {
//!     PlayerEvent::Ended { .. } => {
//!         player.read(cx).load("next.mkv").ok();
//!     }
//!     PlayerEvent::Failed { error, .. } => eprintln!("can't play it: {error}"),
//!     _ => {}
//! })
//! .detach();
//! # }
//! ```
//!
//! Fill a subtitle menu, and act on a choice:
//!
//! ```no_run
//! # use gpui_mpv::{Player, TrackKind};
//! # fn example(player: &Player) {
//! for track in player.state().tracks_of(TrackKind::Subtitle) {
//!     println!("{track}{}", if track.selected { " ✓" } else { "" });
//! }
//! if let Some(track) = player.state().tracks_of(TrackKind::Subtitle).next() {
//!     player.select_track(track);
//! }
//! player.deselect_track(TrackKind::Subtitle);
//! # }
//! ```
//!
//! Change mpv's options during playback, with [`settings`]:
//!
//! ```no_run
//! # use gpui_mpv::{Player, settings::*};
//! # fn example(player: &Player) {
//! player.adjust(SUBTITLE_DELAY, 0.1);
//! player.set(SUBTITLE_SCALE, 1.5);
//! player.toggle(SUBTITLE_VISIBLE);
//! # }
//! ```
//!
//! For everything else that mpv can do there is [`Player::command`].
//!
//! # What the app has to do
//!
//! - Paint no background behind the view, not even the window's. On Linux it
//!   would hide the video, and the desktop shows wherever nothing is painted.
//! - On Windows, use gpui-fast in place of gpui. [`gpui`](mod@crate::gpui) is the
//!   right one on every system. Only deferred content shows above the video
//!   there. [`VideoView`] does that for its children.
//! - Set `inactive_frame_interval: None` in the window's options, for controls
//!   that stay smooth while the window is unfocused.
//!
//! # With GPUI Kit
//!
//! [GPUI Kit](https://github.com/longbridge/gpui-kit) 1.2 uses the same gpui. It
//! needs its `gpui-fast` feature on Windows, and only there:
//!
//! ```toml
//! [target.'cfg(not(target_os = "windows"))'.dependencies]
//! gpui-kit = "1.2"
//!
//! [target.'cfg(target_os = "windows")'.dependencies]
//! gpui-kit = { version = "1.2", default-features = false, features = ["gpui-fast", "component", "assets"] }
//! ```
//!
//! Its `Root` paints a background over the whole window. Open the window with
//! `cx.open_window` instead of `gpui_kit::open_window`, and give `Root` a
//! transparent one: `Root::new(view, window, cx).bg(transparent_black())`.
//!
//! On Windows its sheets open behind the video. Leave the [`VideoView`] out while
//! a sheet that overlaps it is open. Dialogs are fine.
//!
//! # Known limits
//!
//! - Linux needs Wayland. X11 is not supported.
//! - On Windows, a scrolling parent doesn't crop the video, and some test runs
//!   lost frames while the PC was in use.
//! - On macOS, new frames stop for about a third of a second when the window
//!   enters or leaves fullscreen.

#![warn(missing_docs)]

/// The gpui that this library uses, which is gpui-fast on Windows.
#[cfg(target_os = "windows")]
pub extern crate gpui_fast as gpui;
/// The gpui that this library uses, which is gpui-fast on Windows.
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
pub use player::{Player, PlayerEvent, PlayerOptions, Watch};
pub use source::{Source, SourceId};
pub use state::{Diagnostics, PlaybackState, PresentationStats, Track, TrackKind};
pub use view::VideoView;
