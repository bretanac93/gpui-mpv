//! The mpv core: options, commands and the playback state. The same on every OS.
//!
//! One thread makes every ordinary libmpv call. The UI sends it commands and
//! reads the latest state, so a slow libmpv call never blocks gpui.

use super::{
    ffi::{self, Api, Handle},
    log::Filter,
};
use crate::{
    Diagnostics, PlaybackError, PlaybackState, PlayerEvent, Source, SourceId, Track, TrackKind,
    settings::HARDWARE_DECODERS, source::address, state::Watched,
};
use anyhow::{Context as _, Result, bail};
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, NulError, OsStr, c_int},
    future::poll_fn,
    path::Path,
    str::FromStr,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    task::{Poll, Waker},
    thread,
    time::{Duration, Instant},
};

const STATE_INTERVAL: Duration = Duration::from_millis(200);

const OPTIONS: &[(&str, &str)] = &[
    ("hwdec", HARDWARE_DECODERS),
    ("keep-open", "yes"),
    // Or the next source would start paused.
    ("keep-open-pause", "no"),
    ("cache", "yes"),
    ("demuxer-max-bytes", "150MiB"),
    ("network-timeout", "30"),
    ("audio-channels", "auto"),
    ("sub-auto", "no"),
    ("subs-fallback", "no"),
    // They make up for a fault in one source, unlike the volume.
    ("reset-on-next-file", "audio-delay,sub-delay"),
    // The app owns input.
    ("input-default-bindings", "no"),
    ("input-media-keys", "no"),
    ("terminal", "no"),
    // Goes to the system's volume mixer, where any program can read it. By
    // default it has the source's name, or its URL's with the query.
    ("title", "${options/audio-client-name}"),
    // Defaults differ between mpv builds.
    ("tls-verify", "yes"),
    // Neither run nor read the user's own mpv setup.
    ("ytdl", "no"),
    ("load-scripts", "no"),
    ("config", "no"),
];

/// mpv draws where and when we tell it to.
#[cfg(not(target_os = "windows"))]
const OUTPUT: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    // The default of 50 ms makes the render call block until display time.
    ("video-timing-offset", "0"),
];

/// mpv draws into a swapchain of its own, which has no window.
#[cfg(target_os = "windows")]
const OUTPUT: &[(&str, &str)] = &[
    ("vo", "gpu-next"),
    ("gpu-context", "d3d11"),
    ("d3d11-output-mode", "composition"),
    ("d3d11-composition-size", "1280x720"),
    // Keeps the swapchain for as long as the player lives.
    ("force-window", "yes"),
];

/// The property that selects a track of this kind.
fn selector(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "vid",
        TrackKind::Audio => "aid",
        TrackKind::Subtitle => "sid",
    }
}

enum Request {
    Command(Vec<CString>),
    Load {
        id: SourceId,
        address: CString,
        options: CString,
        /// Must not be logged, and nor must the address.
        secrets: Vec<String>,
    },
    Watch(CString),
    Unwatch(CString),
    Stop,
    AddSubtitle(CString),
    /// The surface can take frames, so a source may load.
    SurfaceReady,
    #[cfg(not(target_os = "windows"))]
    SurfaceFailed(String),
    Quit,
}

/// The mpv handle and the functions to use it with.
pub struct Core {
    pub api: Api,
    pub handle: *mut Handle,
    /// Held while waking the player thread, which sets it to false before it
    /// destroys the handle.
    is_live: RwLock<bool>,
}

// SAFETY: libmpv's client API is thread-safe, and the handle is only destroyed
// by the player thread, after the surface has let go of it.
unsafe impl Send for Core {}
// SAFETY: As above.
unsafe impl Sync for Core {}

pub struct Engine {
    link: Link,
    finished: Receiver<()>,
}

/// Talks to the player thread. The surface has one too.
#[derive(Clone)]
pub struct Link {
    core: Arc<Core>,
    requests: Sender<Request>,
    shared: Arc<Shared>,
}

/// What the player thread tells the UI.
#[derive(Default)]
struct Shared {
    state: Mutex<Arc<PlaybackState>>,
    events: Mutex<Vec<PlayerEvent>>,
    changed: AtomicBool,
    /// The task that waits for `changed`.
    waker: Mutex<Option<Waker>>,
}

impl Shared {
    fn wake_ui(&self) {
        self.changed.store(true, Ordering::Release);
        if let Some(waker) = self.waker.lock().unwrap().take() {
            waker.wake();
        }
    }
}

impl Link {
    #[cfg(not(target_os = "windows"))]
    pub fn core(&self) -> Arc<Core> {
        self.core.clone()
    }

    pub fn state(&self) -> Arc<PlaybackState> {
        self.shared.state.lock().unwrap().clone()
    }

    /// Waits until the state, the events or the surface have changed since the
    /// last time. For one task only.
    pub fn changed(&self) -> impl Future<Output = ()> + use<> {
        let shared = self.shared.clone();
        poll_fn(move |cx| {
            // Before the check, or a change in between would wake nobody.
            *shared.waker.lock().unwrap() = Some(cx.waker().clone());
            match shared.changed.swap(false, Ordering::Acquire) {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
    }

    /// For what the surface says about itself, which is not part of the state.
    #[cfg(target_os = "linux")]
    pub fn surface_changed(&self) {
        self.shared.wake_ui();
    }

    /// The events since the last call. Read the state after this, and it is
    /// at least as new as they are.
    pub fn take_events(&self) -> Vec<PlayerEvent> {
        std::mem::take(&mut self.shared.events.lock().unwrap())
    }

    pub fn load(&self, source: &Source) -> crate::Result<SourceId> {
        let id = SourceId::next();
        let secrets = source.headers.iter().map(|(_, value)| value.clone());
        self.send(Request::Load {
            id,
            address: address(&source.address)?,
            options: CString::new(source.options()?)?,
            secrets: secrets.collect(),
        });
        Ok(id)
    }

    /// Makes a value of mpv's part of the state, until `unwatch` was called as
    /// often as this.
    pub fn watch(&self, name: &str) {
        match CString::new(name) {
            Ok(name) => self.send(Request::Watch(name)),
            Err(e) => log::warn!("not a name of mpv's: {e}"),
        }
    }

    pub fn unwatch(&self, name: &str) {
        if let Ok(name) = CString::new(name) {
            self.send(Request::Unwatch(name));
        }
    }

    pub fn stop(&self) {
        self.send(Request::Stop);
    }

    pub fn add_subtitle(&self, source: &OsStr) -> crate::Result<()> {
        self.send(Request::AddSubtitle(address(source)?));
        Ok(())
    }

    /// Runs an mpv command. Its failure is an event, as it runs later.
    pub fn command(&self, args: &[&str]) -> Result<(), NulError> {
        let args = args
            .iter()
            .map(|&arg| CString::new(arg))
            .collect::<Result<_, _>>()?;
        self.send(Request::Command(args));
        Ok(())
    }

    pub fn select_track(&self, kind: TrackKind, id: Option<i64>) {
        let id = id.map_or_else(|| "no".to_string(), |id| id.to_string());
        self.set(selector(kind), &id);
    }

    pub fn set(&self, property: &str, value: &str) {
        self.change("set", property, value);
    }

    /// Runs `set`, `add` or `cycle`.
    pub fn change(&self, command: &str, property: &str, value: &str) {
        if self.command(&[command, property, value]).is_err() {
            log::warn!("the value for {property:?} contains a NUL byte");
        }
    }

    pub fn surface_ready(&self) {
        self.send(Request::SurfaceReady);
    }

    /// Lets the app know, as there will be no video.
    #[cfg(not(target_os = "windows"))]
    pub fn surface_failed(&self, error: &anyhow::Error) {
        log::error!("the video surface failed: {error:#}");
        self.send(Request::SurfaceFailed(format!("{error:#}")));
    }

    fn send(&self, request: Request) {
        let is_live = self.core.is_live.read().unwrap();
        if *is_live && self.requests.send(request).is_ok() {
            // SAFETY: The handle is live for as long as `is_live` is held.
            unsafe { (self.core.api.wakeup)(self.core.handle) };
        }
    }
}

impl Engine {
    pub fn new(settings: &[(String, String)], libmpv: Option<&Path>) -> Result<Self> {
        let api = Api::load(libmpv)?;
        // SAFETY: The function has no preconditions.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            bail!("libmpv could not create a player");
        }
        let core = Arc::new(Core {
            api,
            handle,
            is_live: RwLock::new(true),
        });
        if let Err(error) = core.initialize(settings) {
            // SAFETY: Nothing else uses the handle yet, and nothing will.
            unsafe { (core.api.terminate_destroy)(handle) };
            return Err(error);
        }

        let shared = Arc::<Shared>::default();
        let (requests, received) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        thread::Builder::new().name("mpv-player".into()).spawn({
            let core = core.clone();
            let shared = shared.clone();
            move || {
                run(&core, &received, &shared);
                *core.is_live.write().unwrap() = false;
                // SAFETY: The surface is gone, so nothing uses the handle after this.
                unsafe { (core.api.terminate_destroy)(core.handle) };
                finish.send(()).ok();
            }
        })?;
        Ok(Self {
            link: Link {
                core,
                requests,
                shared,
            },
            finished,
        })
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// Destroys the core, and reports whether that finished within `timeout`.
    ///
    /// The surface must have been shut down first: libmpv requires its render
    /// context to be freed before the core.
    pub fn shut_down(self, timeout: Duration) -> bool {
        self.link.send(Request::Quit);
        self.finished.recv_timeout(timeout).is_ok()
    }
}

fn failed(source: Option<SourceId>, error: &Option<PlaybackError>) -> Option<PlayerEvent> {
    Some(PlayerEvent::Failed {
        id: source?,
        error: error.clone()?,
    })
}

fn command_failed(command: &str, error: &anyhow::Error) -> PlayerEvent {
    PlayerEvent::CommandFailed {
        command: command.into(),
        error: error.to_string(),
    }
}

fn run(core: &Core, requests: &Receiver<Request>, shared: &Shared) {
    let mut source = None;
    // Of the source, in mpv's playlist. More than one if it is a playlist.
    let mut entries = 0..0;
    let mut started = 0;
    let mut error = None;
    // Told to the UI along with a state that is no older.
    let mut events = Vec::new();
    let mut ended = false;
    let mut position = None;
    let mut tracks = TrackList::default();
    // mpv would open a window of its own for a file that loads too early.
    let mut surface_ready = false;
    let mut waiting = None;
    // mpv takes subtitles only for a source that has loaded.
    let mut loaded = false;
    let mut loading = false;
    let mut subtitles = Vec::new();
    let mut watched = BTreeMap::new();
    let mut filter = Filter::default();
    let mut next_state = Instant::now();
    loop {
        // SAFETY: This is the only thread that waits for events.
        let event = unsafe { &*(core.api.wait_event)(core.handle, 0.1) };
        match event.event_id {
            ffi::EVENT_SHUTDOWN => {
                // The app sent mpv's `quit`. The surface still uses the handle,
                // so it has to stay until the player shuts down.
                let error = PlaybackError::Other("mpv has quit".into());
                *shared.state.lock().unwrap() = Arc::new(PlaybackState {
                    error: Some(error.clone()),
                    ..Default::default()
                });
                events.push(PlayerEvent::Crashed(error));
                shared.events.lock().unwrap().append(&mut events);
                shared.wake_ui();
                while requests
                    .recv()
                    .is_ok_and(|request| !matches!(request, Request::Quit))
                {}
                return;
            }
            ffi::EVENT_START_FILE => {
                // SAFETY: libmpv sets `data` to this struct for this event, and
                // it is valid until the next `wait_event`.
                started = unsafe { &*event.data.cast::<ffi::EventStartFile>() }.playlist_entry_id;
            }
            // Of a source that another one has replaced by now.
            ffi::EVENT_FILE_LOADED if !entries.contains(&started) => {}
            ffi::EVENT_FILE_LOADED => {
                error = None;
                ended = false;
                tracks = TrackList::default();
                loaded = true;
                loading = false;
                events.extend(source.map(|id| PlayerEvent::Loaded { id }));
            }
            ffi::EVENT_END_FILE => {
                // SAFETY: libmpv sets `data` to this struct for this event, and
                // it is valid until the next `wait_event`.
                let end = unsafe { &*event.data.cast::<ffi::EventEndFile>() };
                next_state = Instant::now();
                if entries.contains(&end.playlist_entry_id) {
                    loaded = false;
                    let inserted = i64::from(end.playlist_insert_num_entries);
                    if end.reason == ffi::END_FILE_REASON_REDIRECT && inserted > 0 {
                        // It was a playlist, and these take its place.
                        entries = end.playlist_insert_id..end.playlist_insert_id + inserted;
                    }
                    if end.reason == ffi::END_FILE_REASON_ERROR {
                        loading = false;
                        error = core.playback_error(end.error);
                        events.extend(failed(source, &error));
                    }
                }
            }
            ffi::EVENT_LOG_MESSAGE => {
                // SAFETY: libmpv sets `data` to this struct for this event, and
                // its strings are valid until the next `wait_event`.
                let (message, prefix, text) = unsafe {
                    let message = &*event.data.cast::<ffi::EventLogMessage>();
                    let text = CStr::from_ptr(message.text).to_string_lossy();
                    let prefix = CStr::from_ptr(message.prefix).to_string_lossy();
                    (message, prefix, text)
                };
                if filter.allows(&text) {
                    let level = match message.log_level {
                        ffi::LOG_LEVEL_WARN => log::Level::Warn,
                        ffi::LOG_LEVEL_INFO => log::Level::Info,
                        level if level > ffi::LOG_LEVEL_INFO => log::Level::Debug,
                        _ => log::Level::Error,
                    };
                    log::log!(target: "mpv", level, "{prefix}: {}", text.trim_end());
                }
            }
            ffi::EVENT_COMMAND_REPLY => {
                // Only subtitles are added this way.
                if let Err(e) = core.api.check(event.error) {
                    log::warn!("mpv could not add the subtitles: {e}");
                    events.push(command_failed("sub-add", &e));
                }
            }
            _ => {}
        }
        while let Ok(request) = requests.try_recv() {
            next_state = Instant::now();
            match request {
                Request::Command(args) => {
                    let args: Vec<_> = args.iter().map(CString::as_c_str).collect();
                    if let Err(e) = core.command(&args) {
                        // No other arguments, as one can hold a secret URL.
                        let changes = args
                            .first()
                            .is_some_and(|name| [c"set", c"add", c"cycle"].contains(name));
                        let names = if changes { 2 } else { 1 };
                        let names = args.iter().take(names).map(|name| name.to_string_lossy());
                        let command = names.collect::<Vec<_>>().join(" ");
                        log::warn!("mpv refused {command:?}: {e}");
                        events.push(command_failed(&command, &e));
                    }
                }
                Request::Load {
                    id,
                    address,
                    options,
                    secrets,
                } => {
                    secrets.iter().for_each(|secret| filter.add(secret));
                    filter.add_address(&address.to_string_lossy());
                    waiting = Some((address, options));
                    source = Some(id);
                    entries = 0..0;
                    position = None;
                    error = None;
                    loaded = false;
                    loading = true;
                    subtitles.clear();
                }
                Request::Stop => {
                    waiting = None;
                    source = None;
                    entries = 0..0;
                    loaded = false;
                    loading = false;
                    subtitles.clear();
                    error = None;
                    position = None;
                    core.command(&[c"stop"]).ok();
                }
                Request::AddSubtitle(source) => {
                    filter.add_address(&source.to_string_lossy());
                    subtitles.push(source);
                }
                Request::Watch(name) => {
                    *watched.entry(name).or_insert(0) += 1;
                }
                Request::Unwatch(name) => {
                    if let Some(count) = watched.get_mut(&name) {
                        *count -= 1;
                    }
                    watched.retain(|_, count: &mut usize| *count > 0);
                }
                Request::SurfaceReady => surface_ready = true,
                #[cfg(not(target_os = "windows"))]
                Request::SurfaceFailed(e) => {
                    let e = PlaybackError::Surface(e);
                    loading = false;
                    error = Some(e.clone());
                    events.push(PlayerEvent::Crashed(e));
                }
                Request::Quit => return,
            }
            if surface_ready && let Some((address, options)) = waiting.take() {
                error = core
                    .command(&[c"loadfile", &address, c"replace", c"-1", &options])
                    .err()
                    .map(|e| PlaybackError::Other(e.to_string()));
                loading = error.is_none();
                events.extend(failed(source, &error));
                // `replace` leaves only this one in mpv's playlist.
                if let Some(entry) = core.parsed::<i64>(c"playlist/0/id") {
                    entries = entry..entry + 1;
                }
            }
        }
        if loaded {
            for subtitle in subtitles.drain(..) {
                if let Err(e) = core.add_subtitle(&subtitle) {
                    log::warn!("mpv could not add the subtitles: {e}");
                    events.push(command_failed("sub-add", &e));
                }
            }
        }
        if !events.is_empty() || Instant::now() >= next_state {
            next_state = Instant::now() + STATE_INTERVAL;
            // Until then mpv still has the values of the one before.
            if loaded {
                position = core.parsed(c"time-pos").or(position);
                tracks.update(core);
            } else {
                tracks = TrackList::default();
            }
            let current = PlaybackState {
                source,
                position,
                duration: core.parsed(c"duration").filter(|_| loaded),
                buffered_to: core.parsed(c"demuxer-cache-time").filter(|_| loaded),
                paused: core.flag(c"pause"),
                loading,
                buffering: core.flag(c"paused-for-cache"),
                ended: loaded && core.flag(c"eof-reached"),
                volume_percent: core.parsed(c"volume").unwrap_or(100.),
                muted: core.flag(c"mute"),
                speed: core.parsed(c"speed").unwrap_or(1.),
                tracks: tracks.tracks.clone(),
                error: error.clone(),
                watched: Watched(
                    watched
                        .keys()
                        .map(|name: &CString| (name.to_string_lossy().into(), core.text(name)))
                        .collect(),
                ),
                diagnostics: Diagnostics {
                    mpv_version: core.text(c"mpv-version"),
                    codec: core.text(c"video-format"),
                    width: core.parsed(c"width").filter(|_| loaded),
                    height: core.parsed(c"height"),
                    fps: core.parsed(c"container-fps"),
                    hwdec: core.text(c"hwdec-current"),
                    vo_drops: core.parsed(c"frame-drop-count").unwrap_or(0),
                    decoder_drops: core.parsed(c"decoder-frame-drop-count").unwrap_or(0),
                    av_offset: core.parsed(c"avsync"),
                },
                #[cfg(target_os = "windows")]
                swapchain: core.parsed(c"display-swapchain"),
            };
            // An unchanged state keeps its address, which tells the UI so.
            if !std::mem::replace(&mut ended, current.ended) && ended {
                events.extend(source.map(|id| PlayerEvent::Ended { id }));
            }
            let mut state = shared.state.lock().unwrap();
            let changed = **state != current;
            if changed {
                *state = Arc::new(current);
            }
            drop(state);
            if changed || !events.is_empty() {
                shared.events.lock().unwrap().append(&mut events);
                shared.wake_ui();
            }
        }
    }
}

/// The tracks, read again only when their number or the selection changes: a
/// film can have dozens, and each takes several calls.
#[derive(Default)]
struct TrackList {
    key: [String; 4],
    tracks: Vec<Track>,
}

impl TrackList {
    fn update(&mut self, core: &Core) {
        let key = [c"track-list/count", c"vid", c"aid", c"sid"].map(|name| core.property(name));
        if key == self.key {
            return;
        }
        let count = key[0].parse().unwrap_or(0);
        self.key = key;
        self.tracks = (0..count).filter_map(|index| core.track(index)).collect();
    }
}

impl Core {
    /// The settings can replace our defaults, but not where the video goes.
    fn initialize(&self, settings: &[(String, String)]) -> Result<()> {
        for (name, value) in OPTIONS {
            self.set_option(name, value)?;
        }
        for (name, value) in settings {
            self.set_option(name, value)?;
        }
        for (name, value) in OUTPUT {
            self.set_option(name, value)?;
        }
        let level = match log::max_level() {
            log::LevelFilter::Off => c"no",
            log::LevelFilter::Error => c"error",
            log::LevelFilter::Warn => c"warn",
            log::LevelFilter::Info => c"info",
            _ => c"v",
        };
        // SAFETY: The handle is live, for both calls.
        unsafe {
            self.api
                .check((self.api.request_log_messages)(self.handle, level.as_ptr()))?;
            self.api
                .check((self.api.initialize)(self.handle))
                .context("libmpv could not start")
        }
    }

    fn set_option(&self, name: &str, value: &str) -> Result<()> {
        let (c_name, c_value) = (CString::new(name)?, CString::new(value)?);
        // SAFETY: The handle is live and both strings outlive the call.
        let status =
            unsafe { (self.api.set_option_string)(self.handle, c_name.as_ptr(), c_value.as_ptr()) };
        self.api
            .check(status)
            .with_context(|| format!("libmpv rejected a value for the option {name}"))
    }

    fn playback_error(&self, status: c_int) -> Option<PlaybackError> {
        let error = self.api.check(status).err()?;
        Some(match status {
            ffi::ERROR_LOADING_FAILED => PlaybackError::Unreadable,
            ffi::ERROR_UNKNOWN_FORMAT => PlaybackError::UnknownFormat,
            ffi::ERROR_NOTHING_TO_PLAY => PlaybackError::NothingToPlay,
            _ => PlaybackError::Other(error.to_string()),
        })
    }

    fn command(&self, args: &[&CStr]) -> Result<()> {
        let mut args: Vec<_> = args.iter().map(|arg| arg.as_ptr()).collect();
        args.push(std::ptr::null());
        // SAFETY: The handle is live, and the array is null-terminated and
        // outlives the call along with its strings.
        self.api
            .check(unsafe { (self.api.command)(self.handle, args.as_mut_ptr()) })
    }

    /// Doesn't wait for the file, which can come from a slow server. The reply
    /// is an event.
    fn add_subtitle(&self, source: &CStr) -> Result<()> {
        let mut args = [
            c"sub-add".as_ptr(),
            source.as_ptr(),
            c"select".as_ptr(),
            std::ptr::null(),
        ];
        // SAFETY: The handle is live, the array is null-terminated, and mpv
        // copies the strings before it returns.
        let status = unsafe { (self.api.command_async)(self.handle, 0, args.as_mut_ptr()) };
        self.api.check(status)
    }

    fn parsed<T: FromStr>(&self, name: &CStr) -> Option<T> {
        self.property(name).parse().ok()
    }

    fn text(&self, name: &CStr) -> Option<String> {
        Some(self.property(name)).filter(|value| !value.is_empty())
    }

    fn flag(&self, name: &CStr) -> bool {
        self.property(name) == "yes"
    }

    /// `None` for a kind of track that this crate doesn't know.
    fn track(&self, index: usize) -> Option<Track> {
        let field = |name| {
            let name = CString::new(format!("track-list/{index}/{name}")).ok()?;
            self.text(&name)
        };
        Some(Track {
            id: field("id")?.parse().ok()?,
            kind: match field("type")?.as_str() {
                "video" => TrackKind::Video,
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Subtitle,
                _ => return None,
            },
            language: field("lang"),
            title: field("title"),
            selected: field("selected").as_deref() == Some("yes"),
        })
    }

    /// The property as text, or an empty string while it has no value.
    fn property(&self, name: &CStr) -> String {
        // SAFETY: The handle is live and the name outlives the call.
        let value = unsafe { (self.api.get_property_string)(self.handle, name.as_ptr()) };
        if value.is_null() {
            return String::new();
        }
        // SAFETY: libmpv returned a NUL-terminated string that we own.
        let text = unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: The string came from libmpv and is freed once.
        unsafe { (self.api.free)(value.cast()) };
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AUDIO_DELAY, CONTRAST, SUBTITLE_SCALE};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    /// Works without a sound card, where mpv would select no audio track.
    fn silent(settings: &[(String, String)]) -> Result<Engine> {
        // Without a picture, a paused position is off by what is buffered.
        let silence = [("ao", "null"), ("ao-null-buffer", "0.02")];
        let silence = silence.map(|(name, value)| (name.into(), value.into()));
        Engine::new(&[&silence, settings].concat(), None)
    }

    /// Polls the state until `done` holds, for up to five seconds.
    fn wait_for(engine: &Engine, what: &str, mut done: impl FnMut(&PlaybackState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&engine.link().state()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn selected(state: &PlaybackState, kind: TrackKind) -> Option<i64> {
        state.selected_track(kind).map(|track| track.id)
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn quit_leaves_the_handle_to_the_surface() {
        let engine = silent(&[]).unwrap();
        engine.link().command(&["quit"]).unwrap();
        wait_for(&engine, "the error", |s| s.error.is_some());
        assert_eq!(
            engine.finished.recv_timeout(Duration::from_millis(200)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "destroyed while the surface can use it"
        );
        let link = engine.link().clone();
        assert!(engine.shut_down(Duration::from_secs(5)));
        // Must not touch the handle, which is gone.
        link.set("pause", "yes");
    }

    /// Runs without a surface, so mpv plays the audio and shows no video.
    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn commands_change_playback() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        let id = link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(link.state().duration, None, "loaded before the surface");
        assert!(link.state().loading);
        link.surface_ready();
        wait_for(&engine, "playback", |s| s.position > Some(0.2));
        let state = link.state();
        assert!(!state.loading);
        assert_eq!(selected(&state, TrackKind::Audio), Some(1));
        let audio = state.tracks_of(TrackKind::Audio);
        let languages: Vec<_> = audio.map(|t| t.language.as_deref()).collect();
        assert_eq!(languages, [Some("eng"), Some("spa")]);

        assert_eq!(state.source, Some(id));
        assert_eq!(link.take_events(), [PlayerEvent::Loaded { id }]);

        link.set("pause", "yes");
        wait_for(&engine, "pause", |s| s.paused);
        link.command(&["seek", "20", "absolute+exact"]).unwrap();
        wait_for(&engine, "an absolute seek", |s| {
            s.position.is_some_and(|p| (p - 20.).abs() < 0.1)
        });
        link.command(&["seek", "-10", "relative+exact"]).unwrap();
        wait_for(&engine, "a relative seek", |s| {
            s.position.is_some_and(|p| (p - 10.).abs() < 0.1)
        });
        link.select_track(TrackKind::Audio, Some(2));
        wait_for(&engine, "the second audio track", |s| {
            selected(s, TrackKind::Audio) == Some(2)
        });
        link.select_track(TrackKind::Subtitle, Some(1));
        wait_for(&engine, "a subtitle", |s| {
            selected(s, TrackKind::Subtitle) == Some(1)
        });
        link.select_track(TrackKind::Subtitle, None);
        wait_for(&engine, "no subtitle", |s| {
            selected(s, TrackKind::Subtitle).is_none()
        });
        link.set("volume", "40");
        wait_for(&engine, "the volume", |s| s.volume_percent == 40.);

        let id = link.load(&"media/does-not-exist.mkv".into()).unwrap();
        wait_for(&engine, "an error", |s| s.error.is_some());
        assert_eq!(link.state().error, Some(PlaybackError::Unreadable));
        let error = PlaybackError::Unreadable;
        assert_eq!(link.take_events(), [PlayerEvent::Failed { id, error }]);
        let id = link
            .load(&Source::new("media/h264-1080p60.mkv").start(12.))
            .unwrap();
        link.add_subtitle("media/subtitle.srt".as_ref()).unwrap();
        wait_for(&engine, "recovery at the start position", |s| {
            s.error.is_none() && s.position.is_some_and(|p| (p - 12.).abs() < 0.1)
        });
        wait_for(&engine, "an external subtitle", |s| {
            selected(s, TrackKind::Subtitle) == Some(1)
        });
        assert!(link.state().buffered_to > Some(12.));
        link.set("speed", "1.5");
        wait_for(&engine, "the speed", |s| s.speed == 1.5);

        link.command(&["seek", "100", "absolute-percent"]).unwrap();
        link.set("pause", "no");
        wait_for(&engine, "the end", |s| s.ended);
        thread::sleep(Duration::from_millis(500));
        assert_eq!(
            link.take_events(),
            [PlayerEvent::Loaded { id }, PlayerEvent::Ended { id }]
        );

        link.stop();
        wait_for(&engine, "nothing to be loaded", |s| {
            s.position.is_none() && s.duration.is_none() && s.tracks.is_empty() && !s.ended
        });
        thread::sleep(Duration::from_millis(500));
        assert_eq!(link.state().position, None);
        assert_eq!(link.take_events(), []);

        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_replaced_source_has_no_more_events() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        // One that fails and one that loads, each replaced at any moment of it.
        for step in 0..120 {
            let first = ["media/does-not-exist.mkv", "media/tracks-1080p60.mkv"][step % 2];
            link.load(&first.into()).unwrap();
            thread::sleep(Duration::from_micros(step as u64 * 150));
            let last = link.load(&"media/h264-1080p60.mkv".into()).unwrap();
            let mut events = Vec::new();
            wait_for(&engine, "the last one", |s| {
                events.extend(link.take_events());
                s.source == Some(last) && s.position.is_some()
            });
            assert_eq!(link.state().tracks.len(), 2, "not its tracks");
            events.extend(link.take_events());
            events.retain(|event| {
                let (PlayerEvent::Loaded { id }
                | PlayerEvent::Ended { id }
                | PlayerEvent::Failed { id, .. }) = event
                else {
                    panic!("{event:?}");
                };
                *id == last
            });
            assert_eq!(events, [PlayerEvent::Loaded { id: last }], "step {step}");
        }
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn settings_are_for_the_player_a_source_or_now() {
        let watch = |link: &Link, names: &[&str]| names.iter().for_each(|name| link.watch(name));
        let value =
            |state: &PlaybackState, name: &str| state.watched.0.get(name).cloned().flatten();
        let is = |name: &'static str, expected: &'static str| {
            move |state: &PlaybackState| {
                value(state, name).and_then(|v| v.parse::<f64>().ok()) == expected.parse().ok()
            }
        };

        assert!(silent(&[SUBTITLE_SCALE.assign(-5.)]).is_err());
        let engine = silent(&[SUBTITLE_SCALE.assign(1.5)]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        watch(&link, &["sub-scale", "audio-delay", "contrast", "chapters"]);
        let first = Source::new("media/tracks-1080p60.mkv")
            .with(CONTRAST, 20.)
            .with(AUDIO_DELAY, 0.25);
        link.load(&first).unwrap();
        wait_for(&engine, "the player's setting", is("sub-scale", "1.5"));
        wait_for(&engine, "the source's settings", |s| {
            is("contrast", "20")(s) && is("audio-delay", "0.25")(s) && is("chapters", "0")(s)
        });

        link.set("audio-delay", "-0.5");
        link.set("sub-scale", "2");
        wait_for(&engine, "a change during playback", |s| {
            is("audio-delay", "-0.5")(s) && is("sub-scale", "2")(s)
        });
        link.take_events();
        link.set("contrast", "1000");
        link.add_subtitle("media/secret.srt".as_ref()).unwrap();
        let mut failed = Vec::new();
        wait_for(&engine, "both to be refused", |_| {
            failed.extend(link.take_events());
            failed.len() == 2
        });
        for (event, expected) in failed.iter().zip(["set contrast", "sub-add"]) {
            let PlayerEvent::CommandFailed { command, error } = event else {
                panic!("{event:?}");
            };
            assert_eq!(command, expected);
            assert!(
                !error.contains("secret") && !error.contains("1000"),
                "{error}"
            );
        }

        watch(&link, &["contrast"]);
        link.unwatch("contrast");
        link.unwatch("chapters");
        wait_for(&engine, "one watch less", |s| {
            !s.watched.0.contains_key("chapters")
        });
        assert!(
            link.state().watched.0.contains_key("contrast"),
            "still has one"
        );

        // `Source::with` says that this is not an error.
        let invalid = Source::new("media/h264-1080p60.mkv").with(CONTRAST, 1000.);
        let id = link.load(&invalid).unwrap();
        wait_for(&engine, "it to play anyway", |s| {
            s.source == Some(id) && s.position.is_some()
        });
        assert_eq!(link.take_events(), [PlayerEvent::Loaded { id }]);

        link.load(&"media/h264-1080p60.mkv".into()).unwrap();
        wait_for(
            &engine,
            "the next source without the old one's settings",
            |s| is("contrast", "0")(s) && is("audio-delay", "0")(s) && is("sub-scale", "2")(s),
        );
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    struct Log(Mutex<Vec<String>>);
    static LOG: Log = Log(Mutex::new(Vec::new()));

    impl log::Log for Log {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            let line = format!("{}: {}", record.target(), record.args());
            self.0.lock().unwrap().push(line);
        }

        fn flush(&self) {}
    }

    /// Answers every request, with a redirect if `location` is given, and
    /// passes on what was asked.
    fn serve(location: Option<String>) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let (send, requests) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                while !request.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut request).unwrap() == 0 {
                        break;
                    }
                }
                let head = match &location {
                    Some(location) => format!("302 Found\r\nLocation: {location}"),
                    None => "404 Not Found".into(),
                };
                write!(stream, "HTTP/1.1 {head}\r\nContent-Length: 0\r\n\r\n").unwrap();
                if send.send(request).is_err() {
                    break;
                }
            }
        });
        (address, requests)
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn headers_go_only_with_their_source_and_are_not_logged() {
        log::set_logger(&LOG).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
        let timeout = Duration::from_secs(5);
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        let (other, other_requests) = serve(None);
        let (first, requests) = serve(Some(other));
        let source = Source::new(format!("{first}films/My%20Film.mkv?key=hush-hush"))
            .header("X-Token", r"a, b\,c; d%20=\e")
            .header("X-Second", "2")
            .header("Authorization", "Bearer do-not-tell");
        link.load(&source).unwrap();
        let request = requests.recv_timeout(timeout).unwrap();
        let has = |request: &str, line: &str| request.lines().any(|l| l == line);
        assert!(has(&request, r"X-Token: a, b\,c; d%20=\e"), "{request}");
        assert!(has(&request, "X-Second: 2"), "{request}");
        // `Source::header` warns about this.
        let redirected = other_requests.recv_timeout(timeout).unwrap();
        assert!(has(&redirected, "X-Second: 2"), "{redirected}");

        wait_for(&engine, "the server's answer", |s| s.error.is_some());
        let (second, requests) = serve(None);
        link.load(&second.as_str().into()).unwrap();
        let request = requests.recv_timeout(timeout).unwrap();
        assert!(!request.contains("X-"), "{request}");

        let logged = LOG.0.lock().unwrap().join("\n");
        assert!(logged.contains("mpv: cplayer: "), "mpv logged nothing");
        for secret in [
            "http://",
            "127.0.0.1",
            "My Film",
            "My%20",
            "hush",
            "do-not",
            "1080p60",
        ] {
            assert!(!logged.contains(secret), "{secret} in {logged}");
        }
        assert!(engine.shut_down(timeout));
    }
}
