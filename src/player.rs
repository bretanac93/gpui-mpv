//! The mpv core: options, commands and the playback state. The same on every OS.
//!
//! One thread makes every ordinary libmpv call. The UI sends it commands and
//! reads the latest state, so a slow libmpv call never blocks gpui.

use crate::ffi::{self, Api, Handle};
use anyhow::{Context as _, Result, bail};
use std::{
    ffi::{CStr, CString},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const STATE_INTERVAL: Duration = Duration::from_millis(200);

const OPTIONS: &[(&str, &str)] = &[
    ("hwdec", HWDEC),
    ("keep-open", "yes"),
    ("cache", "yes"),
    ("demuxer-max-bytes", "150MiB"),
    ("network-timeout", "30"),
    ("audio-channels", "auto"),
    ("sub-auto", "no"),
    ("subs-fallback", "no"),
    // The app owns input.
    ("input-default-bindings", "no"),
    ("input-media-keys", "no"),
    ("terminal", "no"),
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

/// Hardware decoders without copy-back.
const HWDEC: &str = if cfg!(target_os = "macos") {
    "videotoolbox"
} else if cfg!(target_os = "windows") {
    "d3d11va"
} else {
    "nvdec,vaapi"
};

/// What mpv last said about playback.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct State {
    /// In seconds. After an error, the last position that was known.
    pub position: Option<f64>,
    /// In seconds. `None` for a live stream, or before the source has loaded.
    pub duration: Option<f64>,
    pub paused: bool,
    /// Playback has stopped to wait for the network.
    pub buffering: bool,
    /// Playback has reached the end. The last frame stays visible.
    pub ended: bool,
    /// In percent. 100 leaves the source's volume as it is.
    pub volume: f64,
    pub muted: bool,
    pub tracks: Vec<Track>,
    /// Why playback failed. Never contains the source.
    pub error: Option<String>,
    pub diagnostics: Diagnostics,
    /// The address of mpv's swapchain.
    #[cfg(target_os = "windows")]
    pub(crate) swapchain: Option<usize>,
}

/// A video, audio or subtitle track of the source.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Track {
    /// Unique among the tracks of the same kind.
    pub id: i64,
    pub kind: TrackKind,
    pub language: Option<String>,
    pub title: Option<String>,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

impl TrackKind {
    /// The property that selects a track of this kind.
    fn property(self) -> &'static CStr {
        match self {
            Self::Video => c"vid",
            Self::Audio => c"aid",
            Self::Subtitle => c"sid",
        }
    }
}

/// Details for a stats overlay or a bug report, as mpv words them.
///
/// Text is empty while mpv has no value for it.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Diagnostics {
    pub mpv_version: String,
    pub codec: String,
    pub width: String,
    pub height: String,
    pub fps: String,
    /// The hardware decoder in use, or `no`.
    pub hwdec: String,
    /// Frames that mpv dropped after decoding them.
    pub vo_drops: String,
    /// Frames that mpv never decoded.
    pub decoder_drops: String,
    /// Seconds that the video is ahead of the audio (negative) or behind it.
    pub av_offset: Option<f64>,
}

enum Request {
    Command(Vec<CString>),
    Load(CString),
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
}

// SAFETY: libmpv's client API is thread-safe, and the handle is only destroyed
// by the player thread, after the surface has let go of it.
unsafe impl Send for Core {}
// SAFETY: As above.
unsafe impl Sync for Core {}

pub struct Player {
    link: Link,
    finished: Receiver<()>,
}

/// Talks to the player thread. The surface has one too.
#[derive(Clone)]
pub struct Link {
    core: Arc<Core>,
    requests: Sender<Request>,
    state: Arc<Mutex<Arc<State>>>,
}

impl Link {
    #[cfg(not(target_os = "windows"))]
    pub fn core(&self) -> Arc<Core> {
        self.core.clone()
    }

    pub fn state(&self) -> Arc<State> {
        self.state.lock().unwrap().clone()
    }

    pub fn load(&self, source: &str) -> Result<()> {
        let source = CString::new(source).context("the source contains a NUL byte")?;
        self.send(Request::Load(source));
        Ok(())
    }

    /// Runs an mpv command. Its failure is only logged, as it runs later.
    pub fn command(&self, args: &[&str]) -> Result<()> {
        let args = args
            .iter()
            .map(|&arg| CString::new(arg))
            .collect::<Result<Vec<_>, _>>()
            .context("the command contains a NUL byte")?;
        self.send(Request::Command(args));
        Ok(())
    }

    pub fn select_track(&self, kind: TrackKind, id: Option<i64>) {
        let id = id.map_or_else(|| "no".to_string(), |id| id.to_string());
        self.set(kind.property(), &id);
    }

    /// Sets a property to a value that never contains a NUL byte.
    pub fn set(&self, property: &CStr, value: &str) {
        let value = CString::new(value).unwrap_or_default();
        self.send(Request::Command(vec![
            c"set".into(),
            property.into(),
            value,
        ]));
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
        if self.requests.send(request).is_ok() {
            // SAFETY: The player thread was still receiving, so the handle is
            // live. It destroys the handle only after `Quit`, the last request.
            unsafe { (self.core.api.wakeup)(self.core.handle) };
        }
    }
}

impl Player {
    pub fn new() -> Result<Self> {
        let api = Api::load()?;
        // SAFETY: The function has no preconditions.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            bail!("libmpv could not create a player");
        }
        let core = Arc::new(Core { api, handle });
        for (name, value) in OPTIONS.iter().chain(OUTPUT) {
            core.set_option(name, value)?;
        }
        // SAFETY: The handle is live and not yet initialized.
        core.api
            .check(unsafe { (core.api.initialize)(core.handle) })
            .context("libmpv could not start")?;

        let state = Arc::new(Mutex::new(Arc::new(State::default())));
        let (requests, received) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        thread::Builder::new().name("mpv-player".into()).spawn({
            let core = core.clone();
            let state = state.clone();
            move || {
                run(&core, &received, &state);
                // SAFETY: The surface is gone, so nothing uses the handle after this.
                unsafe { (core.api.terminate_destroy)(core.handle) };
                finish.send(()).ok();
            }
        })?;
        Ok(Self {
            link: Link {
                core,
                requests,
                state,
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

fn run(core: &Core, requests: &Receiver<Request>, state: &Mutex<Arc<State>>) {
    let mut error = None;
    let mut position = None;
    let mut tracks = TrackList::default();
    // mpv would open a window of its own for a file that loads too early.
    let mut surface_ready = false;
    let mut waiting = None;
    let mut next_state = Instant::now();
    loop {
        // SAFETY: This is the only thread that waits for events.
        let event = unsafe { &*(core.api.wait_event)(core.handle, 0.1) };
        match event.event_id {
            ffi::EVENT_SHUTDOWN => return,
            ffi::EVENT_FILE_LOADED => {
                error = None;
                tracks = TrackList::default();
            }
            ffi::EVENT_END_FILE => {
                // SAFETY: libmpv sets `data` to this struct for this event, and
                // it is valid until the next `wait_event`.
                let end = unsafe { &*event.data.cast::<ffi::EventEndFile>() };
                if end.reason == ffi::END_FILE_REASON_ERROR {
                    error = core.api.check(end.error).err().map(|e| e.to_string());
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
                        // Only the name, as an argument can hold a secret URL.
                        log::warn!("mpv refused the command {:?}: {e}", args.first());
                    }
                }
                Request::Load(source) => waiting = Some(source),
                Request::SurfaceReady => surface_ready = true,
                #[cfg(not(target_os = "windows"))]
                Request::SurfaceFailed(e) => error = Some(e),
                Request::Quit => return,
            }
            if surface_ready && let Some(source) = waiting.take() {
                position = None;
                error = core
                    .command(&[c"loadfile", &source])
                    .err()
                    .map(|e| e.to_string());
            }
        }
        if Instant::now() >= next_state {
            next_state = Instant::now() + STATE_INTERVAL;
            position = core.number(c"time-pos").or(position);
            tracks.update(core);
            let current = State {
                position,
                duration: core.number(c"duration"),
                paused: core.flag(c"pause"),
                buffering: core.flag(c"paused-for-cache"),
                ended: core.flag(c"eof-reached"),
                volume: core.number(c"volume").unwrap_or(100.),
                muted: core.flag(c"mute"),
                tracks: tracks.tracks.clone(),
                error: error.clone(),
                diagnostics: Diagnostics {
                    mpv_version: core.property(c"mpv-version"),
                    codec: core.property(c"video-format"),
                    width: core.property(c"width"),
                    height: core.property(c"height"),
                    fps: core.property(c"container-fps"),
                    hwdec: core.property(c"hwdec-current"),
                    vo_drops: core.property(c"frame-drop-count"),
                    decoder_drops: core.property(c"decoder-frame-drop-count"),
                    av_offset: core.number(c"avsync"),
                },
                #[cfg(target_os = "windows")]
                swapchain: core.property(c"display-swapchain").parse().ok(),
            };
            // An unchanged state keeps its address, which tells the UI so.
            let mut state = state.lock().unwrap();
            if **state != current {
                *state = Arc::new(current);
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
    fn set_option(&self, name: &str, value: &str) -> Result<()> {
        let (c_name, c_value) = (CString::new(name)?, CString::new(value)?);
        // SAFETY: The handle is live and both strings outlive the call.
        let status =
            unsafe { (self.api.set_option_string)(self.handle, c_name.as_ptr(), c_value.as_ptr()) };
        self.api
            .check(status)
            .with_context(|| format!("libmpv rejected the option {name}={value}"))
    }

    fn command(&self, args: &[&CStr]) -> Result<()> {
        let mut args: Vec<_> = args.iter().map(|arg| arg.as_ptr()).collect();
        args.push(std::ptr::null());
        // SAFETY: The handle is live, and the array is null-terminated and
        // outlives the call along with its strings.
        self.api
            .check(unsafe { (self.api.command)(self.handle, args.as_mut_ptr()) })
    }

    fn number(&self, name: &CStr) -> Option<f64> {
        self.property(name).parse().ok()
    }

    fn flag(&self, name: &CStr) -> bool {
        self.property(name) == "yes"
    }

    /// `None` for a kind of track that this crate doesn't know.
    fn track(&self, index: usize) -> Option<Track> {
        let field = |name| {
            let name = CString::new(format!("track-list/{index}/{name}")).ok()?;
            Some(self.property(&name)).filter(|value| !value.is_empty())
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

    /// Polls the state until `done` holds, for up to five seconds.
    fn wait_for(player: &Player, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&player.link().state()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn selected(state: &State, kind: TrackKind) -> Option<i64> {
        let mut tracks = state.tracks.iter();
        tracks
            .find(|track| track.kind == kind && track.selected)
            .map(|track| track.id)
    }

    /// Runs without a surface, so mpv plays the audio and shows no video.
    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn commands_change_playback() {
        let player = Player::new().unwrap();
        let link = player.link().clone();
        link.load("media/tracks-1080p60.mkv").unwrap();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(link.state().duration, None, "loaded before the surface");
        link.surface_ready();
        wait_for(&player, "playback", |s| s.position > Some(0.2));
        let state = link.state();
        assert_eq!(selected(&state, TrackKind::Audio), Some(1));
        let audio = state.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
        let languages: Vec<_> = audio.map(|t| t.language.as_deref()).collect();
        assert_eq!(languages, [Some("eng"), Some("spa")]);

        link.set(c"pause", "yes");
        wait_for(&player, "pause", |s| s.paused);
        link.command(&["seek", "20", "absolute+exact"]).unwrap();
        wait_for(&player, "an absolute seek", |s| {
            s.position.is_some_and(|p| (p - 20.).abs() < 0.1)
        });
        link.command(&["seek", "-10", "relative+exact"]).unwrap();
        wait_for(&player, "a relative seek", |s| {
            s.position.is_some_and(|p| (p - 10.).abs() < 0.1)
        });
        link.select_track(TrackKind::Audio, Some(2));
        wait_for(&player, "the second audio track", |s| {
            selected(s, TrackKind::Audio) == Some(2)
        });
        link.select_track(TrackKind::Subtitle, Some(1));
        wait_for(&player, "a subtitle", |s| {
            selected(s, TrackKind::Subtitle) == Some(1)
        });
        link.select_track(TrackKind::Subtitle, None);
        wait_for(&player, "no subtitle", |s| {
            selected(s, TrackKind::Subtitle).is_none()
        });
        link.set(c"volume", "40");
        wait_for(&player, "the volume", |s| s.volume == 40.);

        link.load("media/does-not-exist.mkv").unwrap();
        wait_for(&player, "an error", |s| s.error.is_some());
        let error = link.state().error.clone().unwrap();
        assert!(
            !error.contains("does-not-exist"),
            "the error names the source"
        );
        link.load("media/h264-1080p60.mkv").unwrap();
        wait_for(&player, "recovery", |s| {
            s.error.is_none() && s.position.is_some()
        });

        link.command(&["seek", "100", "absolute-percent"]).unwrap();
        link.set(c"pause", "no");
        wait_for(&player, "the end", |s| s.ended);

        assert!(player.shut_down(Duration::from_secs(3)));
    }
}
