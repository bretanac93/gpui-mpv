use crate::{
    Error, PlaybackError, PlaybackState, PresentationStats, Result, Source, SourceId, Track,
    TrackKind,
    gpui::{
        AnyElement, App, AppContext as _, Context, Entity, EntityId, EventEmitter, IntoElement,
        Subscription, Task, Window,
    },
    mpv::engine::{Engine, Link},
    settings::{Number, Property, Setting, Value},
    surface::Surface,
};
use std::{ffi::OsStr, fmt, path::PathBuf, sync::Arc, time::Duration};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Plays one video at a time in a window. [`VideoView`](crate::VideoView) shows it.
///
/// Views that read it while rendering are rendered again when its
/// [`state`](Self::state) changes. Subscribe to it for [`PlayerEvent`]s.
///
/// The display stays on while a video plays.
///
/// Its functions return at once, and mpv acts on them a moment later. If mpv then
/// refuses, there is a [`PlayerEvent`]. Dropping the player stops playback, and so
/// does closing its window.
pub struct Player {
    link: Link,
    state: Arc<PlaybackState>,
    shows_through_window: bool,
    /// `None` once playback has been shut down.
    playback: Option<Playback>,
    _refresh: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// What a [`Player`] starts with.
#[derive(Clone, Default)]
pub struct PlayerOptions {
    settings: Vec<(String, String)>,
    libmpv: Option<PathBuf>,
}

impl PlayerOptions {
    /// No settings, so the player has its default ones.
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses the libmpv at this path, for an app that brings its own somewhere
    /// that isn't [looked at anyway](crate#libmpv). The environment variable
    /// `GPUI_MPV_LIBMPV` still wins, to try another one.
    pub fn libmpv(mut self, path: impl Into<PathBuf>) -> Self {
        self.libmpv = Some(path.into());
        self
    }

    /// Adds a setting. mpv refusing one is an error of [`Player::open_with`].
    pub fn with<T: Value>(mut self, setting: Setting<T>, value: impl Into<T>) -> Self {
        self.settings.push(setting.assign(value));
        self
    }
}

/// Something that happened once, unlike what [`PlaybackState`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayerEvent {
    /// A source has loaded, so its duration and tracks are known.
    Loaded {
        /// What [`Player::load`] returned.
        id: SourceId,
    },
    /// Playback has reached the end. A good time to load the next video.
    Ended {
        /// What [`Player::load`] returned.
        id: SourceId,
    },
    /// A source could not be played, or not to its end.
    Failed {
        /// What [`Player::load`] returned.
        id: SourceId,
        /// The same as in [`PlaybackState::error`].
        error: PlaybackError,
    },
    /// The player can't play anything any more. Open another one.
    Crashed(PlaybackError),
    /// mpv refused something that a function of [`Player`] asked for, such as a
    /// value that is out of range, or a subtitle file that doesn't exist.
    CommandFailed {
        /// The mpv command, such as `set sub-scale` or `sub-add`. Without the
        /// value or the file, which can be secret.
        command: String,
        /// Why, in mpv's words.
        error: String,
    },
}

impl EventEmitter<PlayerEvent> for Player {}

/// Keeps a value of mpv's up to date. From [`Player::watch`].
#[must_use = "the value is only kept up to date while this lives"]
pub struct Watch<T: Value> {
    link: Link,
    property: Property<T>,
}

impl<T: Value> Drop for Watch<T> {
    fn drop(&mut self) {
        self.link.unwatch(self.property.name());
    }
}

impl<T: Value> fmt::Debug for Watch<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Watch").field(&self.property.name()).finish()
    }
}

struct Playback {
    engine: Engine,
    surface: Surface,
}

impl Player {
    /// Starts mpv and gives it a surface in the window.
    ///
    /// On Linux this makes the window's background transparent, as the video is
    /// below the window. The desktop shows wherever the app paints nothing.
    pub fn open(window: &mut Window, cx: &mut App) -> Result<Entity<Self>> {
        Self::open_with(PlayerOptions::new(), window, cx)
    }

    /// Like [`open`](Self::open), with other settings than the default ones.
    pub fn open_with(
        options: PlayerOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Entity<Self>> {
        let engine = Engine::new(&options.settings, options.libmpv.as_deref())
            .map_err(Error::from_internal)?;
        let link = engine.link().clone();
        let surface = match Surface::attach(link.clone(), window, cx) {
            Ok(surface) => surface,
            Err(error) => {
                engine.shut_down(SHUTDOWN_TIMEOUT);
                return Err(Error::from_internal(error));
            }
        };
        let window = window.window_handle().window_id();
        let changes = link.clone();
        Ok(cx.new(|cx| Self {
            link,
            state: Arc::default(),
            shows_through_window: false,
            playback: Some(Playback { engine, surface }),
            _refresh: cx.spawn(async move |this, cx| {
                loop {
                    changes.changed().await;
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
        let events = self.link.take_events();
        let state = self.link.state();
        if let Some(playback) = &mut self.playback
            && state.shows_motion() != self.state.shows_motion()
        {
            playback.surface.keep_awake(state.shows_motion());
        }
        let shows_through_window = self
            .playback
            .as_ref()
            .is_some_and(|playback| playback.surface.shows_through_window());
        if !Arc::ptr_eq(&state, &self.state) || shows_through_window != self.shows_through_window {
            self.state = state;
            self.shows_through_window = shows_through_window;
            cx.notify();
        }
        for event in events {
            cx.emit(event);
        }
    }

    fn shut_down(&mut self) {
        let Some(Playback { engine, surface }) = self.playback.take() else {
            return;
        };
        self.shows_through_window = false;
        // mpv requires its render context to be freed before the core.
        if !surface.shut_down(SHUTDOWN_TIMEOUT) {
            log::error!("the video surface did not stop in time");
        } else if !engine.shut_down(SHUTDOWN_TIMEOUT) {
            log::error!("mpv did not stop in time");
        } else {
            log::debug!("mpv stopped");
        }
    }

    /// Plays a file or URL in place of the current one. A paused player stays
    /// paused.
    ///
    /// Takes a path or URL as text, or a [`Source`] for more control. Problems
    /// that come up later, such as a missing file, are in
    /// [`PlaybackState::error`]. The address is never logged.
    ///
    /// The events about it have the id that this returns. A source that another
    /// one replaces has no more events.
    pub fn load(&self, source: impl Into<Source>) -> Result<SourceId> {
        self.check_open()?;
        self.link.load(&source.into())
    }

    /// Unloads the source, which leaves the view black. The player can load
    /// another one.
    pub fn stop(&self) {
        self.link.stop();
    }

    /// Adds subtitles from a file or URL to the current source, and selects
    /// them. They then are one of [`PlaybackState::tracks`].
    ///
    /// This can come right after [`load`](Self::load). If mpv can't read them,
    /// there is a [`PlayerEvent::CommandFailed`].
    pub fn add_subtitle(&self, source: impl AsRef<OsStr>) -> Result<()> {
        self.check_open()?;
        self.link.add_subtitle(source.as_ref())
    }

    fn check_open(&self) -> Result<()> {
        match self.playback {
            Some(_) => Ok(()),
            None => Err(Error::Closed),
        }
    }

    /// What playback is doing now. A view that reads this while rendering is
    /// rendered again when it changes.
    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    /// Plays on after a pause. A new source plays by itself, unless the player is
    /// paused.
    pub fn play(&self) {
        self.link.set("pause", "no");
    }

    /// Pauses, and lets the display turn off. The frame stays visible.
    pub fn pause(&self) {
        self.link.set("pause", "yes");
    }

    /// Pauses, or plays on.
    pub fn toggle_pause(&self) {
        self.command(&["cycle", "pause"]).ok();
    }

    /// Seeks to a position in seconds. A negative one is the start.
    pub fn seek_to(&self, position: f64) {
        // mpv would count it from the end.
        let position = if position < 0. { 0. } else { position };
        self.command(&["seek", &format!("{position:.3}"), "absolute+exact"])
            .ok();
    }

    /// Seeks by a number of seconds, backwards if it is negative.
    pub fn seek_by(&self, offset: f64) {
        self.command(&["seek", &format!("{offset:.3}"), "relative+exact"])
            .ok();
    }

    /// 1 is the normal speed. The pitch of the sound stays the same.
    pub fn set_speed(&self, speed: f64) {
        self.link.set("speed", &speed.to_string());
    }

    /// 100 leaves the source's volume as it is, and 0 is silent.
    pub fn set_volume_percent(&self, percent: f64) {
        self.link.set("volume", &percent.to_string());
    }

    /// Turns the sound off or on, and keeps the volume.
    pub fn set_muted(&self, muted: bool) {
        self.link.set("mute", if muted { "yes" } else { "no" });
    }

    /// Seeks to a part of the duration, from 0 to 1, for a seek bar. Does nothing
    /// while the duration isn't known.
    pub fn seek_to_progress(&self, progress: f64) {
        if let Some(duration) = self.state.duration {
            self.seek_to(progress.clamp(0., 1.) * duration);
        }
    }

    /// Selects one of [`PlaybackState::tracks`] in place of the one of its kind.
    pub fn select_track(&self, track: &Track) {
        self.link.select_track(track.kind, Some(track.id));
    }

    /// Selects no track of a kind, as to turn subtitles off.
    pub fn deselect_track(&self, kind: TrackKind) {
        self.link.select_track(kind, None);
    }

    /// Changes one of mpv's [`settings`](crate::settings), for this source and
    /// the next ones.
    pub fn set<T: Value>(&self, setting: Setting<T>, value: impl Into<T>) {
        let (name, value) = setting.assign(value);
        self.link.set(&name, &value);
    }

    /// Moves a setting up, or down if `by` is negative, such as for a key that
    /// makes subtitles later. Stops at the ends of its range.
    pub fn adjust<T: Number>(&self, setting: Setting<T>, by: impl Into<T>) {
        let (name, by) = setting.assign(by);
        self.link.change("add", &name, &by);
    }

    /// Turns a setting on if it is off, and off if it is on.
    pub fn toggle(&self, setting: Setting<bool>) {
        self.link.change("cycle", setting.name(), "up");
    }

    /// Keeps up with one of mpv's [`settings`](crate::settings) or properties,
    /// for as long as the result lives. Read it with [`get`](Self::get).
    ///
    /// ```no_run
    /// # use gpui_mpv::{Player, Watch, settings::SUBTITLE_DELAY};
    /// # fn example(player: &Player) {
    /// // Keep it in your view.
    /// let delay: Watch<f64> = player.watch(SUBTITLE_DELAY);
    /// // In `render`.
    /// let seconds: Option<f64> = player.get(&delay);
    /// # }
    /// ```
    pub fn watch<T: Value>(&self, property: impl Into<Property<T>>) -> Watch<T> {
        let property = property.into();
        self.link.watch(property.name());
        Watch {
            link: self.link.clone(),
            property,
        }
    }

    /// The value of a setting or property that is being watched. It is part of
    /// the player's state, so a view that reads it while rendering is rendered
    /// again when it changes.
    ///
    /// `None` until mpv has answered for the first time, and while it has no
    /// such value.
    pub fn get<T: Value>(&self, watch: &Watch<T>) -> Option<T> {
        let value = self.state.watched.0.get(watch.property.name())?;
        value.as_deref().and_then(T::from_mpv)
    }

    /// Runs any [mpv command](https://mpv.io/manual/stable/#list-of-input-commands),
    /// for what this type has no function for, such as `["add", "chapter", "1"]`.
    ///
    /// If mpv refuses it, there is a [`PlayerEvent::CommandFailed`].
    ///
    /// **mpv takes these as they are**, so they can get in this type's way. Play
    /// sources with [`load`](Self::load): one from `loadfile` has no events, and
    /// can end up in the log. `quit` ends the player for good.
    pub fn command(&self, args: &[&str]) -> Result<()> {
        self.check_open()?;
        self.link.command(args).map_err(Error::from)
    }

    /// How frames reached the screen, for a stats overlay or a measurement.
    pub fn presentation_stats(&self) -> PresentationStats {
        self.playback
            .as_ref()
            .map(|playback| playback.surface.stats())
            .unwrap_or_default()
    }

    /// Starts the longest gaps and the slowest frame in [`PresentationStats`] over.
    pub fn reset_presentation_timing(&self) {
        if let Some(playback) = &self.playback {
            playback.surface.reset_timing();
        }
    }

    #[cfg(test)]
    pub(crate) fn surface(&self) -> &Surface {
        &self.playback.as_ref().unwrap().surface
    }

    pub(crate) fn surface_element(&self, id: EntityId) -> Option<AnyElement> {
        let playback = self.playback.as_ref()?;
        Some(playback.surface.element(id).into_any_element())
    }

    pub(crate) fn shows_through_window(&self) -> bool {
        self.shows_through_window
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shut_down();
    }
}
