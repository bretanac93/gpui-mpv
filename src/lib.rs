//! Video for [gpui](https://github.com/zed-industries/gpui) apps, played by
//! libmpv on a native surface below gpui's content. The app draws its own
//! controls on top.
//!
//! ```no_run
//! use gpui_mpv::{Video, above_video, gpui};
//! use gpui::{Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div};
//!
//! struct Player {
//!     video: Entity<Video>,
//! }
//!
//! impl Render for Player {
//!     fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
//!         let video = self.video.read(cx);
//!         let position = video.state().position.unwrap_or(0.);
//!         div()
//!             .size_full()
//!             .relative()
//!             .child(video.element())
//!             .child(above_video(div().absolute().child(format!("{position:.0} s"))))
//!     }
//! }
//! ```
//!
//! What the app has to do:
//!
//! - Open its window with [`window_background`], and paint no background behind
//!   the video. Either would hide it.
//! - Wrap everything that goes over the video in [`above_video`].
//! - Call `occlude` on controls, or on macOS the video takes the mouse.
//! - Set `inactive_frame_interval: None` in the window's options, for controls
//!   that stay smooth while the window is unfocused.
//! - On Windows, use gpui-fast in place of gpui. [`gpui`](mod@crate::gpui) is the
//!   right one on every system.

#[cfg(target_os = "windows")]
pub extern crate gpui_fast as gpui;
#[cfg(not(target_os = "windows"))]
pub use ::gpui;

// Windows does not use the render API.
#[cfg_attr(target_os = "windows", allow(dead_code))]
mod ffi;
mod player;
mod surface;

pub use player::{Diagnostics, State, Track, TrackKind};
pub use surface::Stats;

use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, Subscription, Task, Window,
    WindowBackgroundAppearance,
};
use player::{Link, Player};
use std::{sync::Arc, time::Duration};
use surface::Surface;

const REFRESH_INTERVAL: Duration = Duration::from_millis(100);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// A video in a window.
///
/// Views that read it while rendering are rendered again when its [`State`]
/// changes. Dropping it stops playback, and so does closing its window.
pub struct Video {
    link: Link,
    state: Arc<State>,
    /// `None` once playback has been shut down.
    playback: Option<Playback>,
    _refresh: Task<()>,
    _subscriptions: [Subscription; 2],
}

struct Playback {
    player: Player,
    surface: Surface,
}

impl Video {
    /// Starts mpv and gives it a surface in the window.
    ///
    /// Fails if libmpv is missing or too old, or if the window can't hold a
    /// native surface, such as an X11 window.
    pub fn open(window: &mut Window, cx: &mut App) -> Result<Entity<Self>> {
        let player = Player::new()?;
        let link = player.link().clone();
        let surface = match Surface::attach(link.clone(), window, cx) {
            Ok(surface) => surface,
            Err(error) => {
                player.shut_down(SHUTDOWN_TIMEOUT);
                return Err(error);
            }
        };
        let window = window.window_handle().window_id();
        Ok(cx.new(|cx| Self {
            link,
            state: Arc::default(),
            playback: Some(Playback { player, surface }),
            _refresh: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH_INTERVAL).await;
                    if this.update(cx, Self::refresh).is_err() {
                        break;
                    }
                }
            }),
            _subscriptions: [
                cx.on_app_quit(|this, _| {
                    this.shut_down();
                    async {}
                }),
                // The last moment before gpui destroys the native window, which
                // the surface must not outlive. `on_app_quit` comes later.
                (**cx).on_window_closed({
                    let this = cx.weak_entity();
                    move |cx, closed| {
                        if closed == window {
                            this.update(cx, |this, _| this.shut_down()).ok();
                        }
                    }
                }),
            ],
        }))
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.link.state();
        if !Arc::ptr_eq(&state, &self.state) {
            self.state = state;
            cx.notify();
        }
    }

    fn shut_down(&mut self) {
        let Some(Playback { player, surface }) = self.playback.take() else {
            return;
        };
        // mpv requires its render context to be freed before the core.
        if !surface.shut_down(SHUTDOWN_TIMEOUT) {
            log::error!("the video surface did not stop in time");
        } else if !player.shut_down(SHUTDOWN_TIMEOUT) {
            log::error!("mpv did not stop in time");
        } else {
            log::debug!("mpv stopped");
        }
    }

    /// Plays a file or URL in place of the current one. A paused video stays
    /// paused.
    ///
    /// Errors that come up later, such as a missing file, are in
    /// [`State::error`]. The source is never logged.
    pub fn load(&self, source: &str) -> Result<()> {
        self.link.load(source)
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The element that the video shows through. It fills its parent, and the
    /// video keeps its aspect ratio inside it.
    pub fn element(&self) -> AnyElement {
        match &self.playback {
            Some(playback) => playback.surface.element().into_any_element(),
            None => gpui::Empty.into_any_element(),
        }
    }

    pub fn play(&self) {
        self.link.set(c"pause", "no");
    }

    pub fn pause(&self) {
        self.link.set(c"pause", "yes");
    }

    pub fn toggle_pause(&self) {
        self.command(&["cycle", "pause"]).ok();
    }

    /// Seeks to a position in seconds.
    pub fn seek_to(&self, position: f64) {
        self.command(&["seek", &format!("{position:.3}"), "absolute+exact"])
            .ok();
    }

    /// Seeks by a number of seconds, backwards if it is negative.
    pub fn seek_by(&self, offset: f64) {
        self.command(&["seek", &format!("{offset:.3}"), "relative+exact"])
            .ok();
    }

    /// In percent. 100 leaves the source's volume as it is.
    pub fn set_volume(&self, volume: f64) {
        self.link.set(c"volume", &volume.to_string());
    }

    pub fn set_muted(&self, muted: bool) {
        self.link.set(c"mute", if muted { "yes" } else { "no" });
    }

    /// Selects one of [`State::tracks`], or none.
    pub fn select_track(&self, kind: TrackKind, id: Option<i64>) {
        self.link.select_track(kind, id);
    }

    /// Runs any [mpv command](https://mpv.io/manual/stable/#list-of-input-commands),
    /// for what this type has no function for, such as `["set", "speed", "1.5"]`.
    ///
    /// It runs later, so only an argument with a NUL byte is an error here. If
    /// mpv refuses the command, its name is logged, but not its arguments.
    pub fn command(&self, args: &[&str]) -> Result<()> {
        self.link.command(args)
    }

    /// How frames reached the screen, for a stats overlay or a measurement.
    pub fn stats(&self) -> Stats {
        self.playback
            .as_ref()
            .map(|playback| playback.surface.stats())
            .unwrap_or_default()
    }

    /// Starts the longest gaps and the slowest frame in [`Stats`] over.
    pub fn reset_timing(&self) {
        if let Some(playback) = &self.playback {
            playback.surface.reset_timing();
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// Draws content over the video.
///
/// On Windows, gpui-fast puts only deferred content there. Elsewhere this
/// changes nothing.
pub fn above_video(content: impl IntoElement) -> AnyElement {
    #[cfg(target_os = "windows")]
    return gpui::deferred(content).into_any_element();
    #[cfg(not(target_os = "windows"))]
    content.into_any_element()
}

/// The background that a window with video needs. On Linux the video shows
/// through the window.
pub fn window_background() -> WindowBackgroundAppearance {
    if cfg!(target_os = "linux") {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    }
}
