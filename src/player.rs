//! The mpv core: options, commands and a state snapshot. The same on every OS.
//!
//! One thread makes every ordinary libmpv call. The UI sends it commands and
//! reads the latest snapshot, so a slow libmpv call never blocks gpui.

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

const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(200);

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

/// What the UI knows about playback.
///
/// Text fields are empty while mpv has no value for them.
#[derive(Clone, Default)]
pub struct Snapshot {
    /// Seconds. After an error, the last position that was known.
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub paused: bool,
    pub audio: String,
    pub subtitle: String,
    pub codec: String,
    pub width: String,
    pub height: String,
    pub hwdec: String,
    pub fps: String,
    pub vo_drops: String,
    pub decoder_drops: String,
    /// Seconds that the video is ahead of the audio (negative) or behind it.
    pub av_offset: Option<f64>,
    pub mpv_version: String,
    pub error: Option<String>,
    /// The address of mpv's swapchain.
    #[cfg(target_os = "windows")]
    pub swapchain: Option<usize>,
}

pub enum Command {
    TogglePause,
    SeekBy(f64),
    SeekTo(f64),
    NextAudio,
    NextSubtitle,
    Load,
    /// Sets the size of mpv's swapchain, in physical pixels.
    #[cfg(target_os = "windows")]
    Resize(i32, i32),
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
    core: Arc<Core>,
    commands: Sender<Command>,
    snapshot: Arc<Mutex<Arc<Snapshot>>>,
    finished: Receiver<()>,
}

/// Starts playback once the surface can take frames.
pub struct Starter {
    core: Arc<Core>,
    commands: Sender<Command>,
    #[cfg(target_os = "windows")]
    snapshot: Arc<Mutex<Arc<Snapshot>>>,
}

impl Starter {
    #[cfg(not(target_os = "windows"))]
    pub fn start(self) {
        send(&self.core, &self.commands, Command::Load);
    }

    #[cfg(target_os = "windows")]
    pub fn send(&self, command: Command) {
        send(&self.core, &self.commands, command);
    }

    #[cfg(target_os = "windows")]
    pub fn swapchain(&self) -> Option<usize> {
        self.snapshot.lock().unwrap().swapchain
    }
}

impl Player {
    /// Creates the mpv core. Call before gpui starts, as it can take a moment.
    pub fn new(source: String) -> Result<Self> {
        let source = CString::new(source).context("the source contains a NUL byte")?;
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

        let snapshot = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
        let (commands, received) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        thread::Builder::new().name("mpv-player".into()).spawn({
            let core = core.clone();
            let snapshot = snapshot.clone();
            move || {
                run(&core, &source, &received, &snapshot);
                // SAFETY: The surface is gone, so nothing uses the handle after this.
                unsafe { (core.api.terminate_destroy)(core.handle) };
                finish.send(()).ok();
            }
        })?;
        Ok(Self {
            core,
            commands,
            snapshot,
            finished,
        })
    }

    pub fn core(&self) -> Arc<Core> {
        self.core.clone()
    }

    pub fn starter(&self) -> Starter {
        Starter {
            core: self.core.clone(),
            commands: self.commands.clone(),
            #[cfg(target_os = "windows")]
            snapshot: self.snapshot.clone(),
        }
    }

    pub fn send(&self, command: Command) {
        send(&self.core, &self.commands, command);
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshot.lock().unwrap().clone()
    }

    /// Destroys the core, and reports whether that finished within `timeout`.
    ///
    /// The surface must have been shut down first: libmpv requires its render
    /// context to be freed before the core.
    pub fn shut_down(self, timeout: Duration) -> bool {
        self.send(Command::Quit);
        self.finished.recv_timeout(timeout).is_ok()
    }
}

fn send(core: &Core, commands: &Sender<Command>, command: Command) {
    if commands.send(command).is_ok() {
        // SAFETY: The player thread was still receiving, so the handle is live.
        // It destroys the handle only after `Quit`, which is the last command.
        unsafe { (core.api.wakeup)(core.handle) };
    }
}

fn run(core: &Core, source: &CStr, commands: &Receiver<Command>, snapshot: &Mutex<Arc<Snapshot>>) {
    let mut error = None;
    let mut position = None;
    let mut next_snapshot = Instant::now();
    loop {
        // SAFETY: This is the only thread that waits for events.
        let event = unsafe { &*(core.api.wait_event)(core.handle, 0.1) };
        match event.event_id {
            ffi::EVENT_SHUTDOWN => return,
            ffi::EVENT_FILE_LOADED => error = None,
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
        while let Ok(command) = commands.try_recv() {
            next_snapshot = Instant::now();
            let result = match command {
                Command::TogglePause => core.command(&[c"cycle", c"pause"]),
                Command::SeekBy(seconds) => core.seek(seconds, c"relative+exact"),
                Command::SeekTo(seconds) => core.seek(seconds, c"absolute+exact"),
                Command::NextAudio => core.command(&[c"cycle", c"audio"]),
                Command::NextSubtitle => core.command(&[c"cycle", c"sub"]),
                Command::Load => {
                    let result = core.command(&[c"loadfile", source]);
                    error = result.as_ref().err().map(ToString::to_string);
                    result
                }
                #[cfg(target_os = "windows")]
                Command::Resize(width, height) => CString::new(format!("{width}x{height}"))
                    .map_err(Into::into)
                    .and_then(|size| core.command(&[c"set", c"d3d11-composition-size", &size])),
                Command::Quit => return,
            };
            if let Err(e) = result {
                eprintln!("mpv refused a command: {e}");
            }
        }
        if Instant::now() >= next_snapshot {
            next_snapshot = Instant::now() + SNAPSHOT_INTERVAL;
            position = core.number(c"time-pos").or(position);
            let current = Arc::new(Snapshot {
                position,
                duration: core.number(c"duration"),
                paused: core.property(c"pause") == "yes",
                audio: core.track("audio"),
                subtitle: core.track("sub"),
                hwdec: core.property(c"hwdec-current"),
                codec: core.property(c"video-format"),
                width: core.property(c"width"),
                height: core.property(c"height"),
                vo_drops: core.property(c"frame-drop-count"),
                decoder_drops: core.property(c"decoder-frame-drop-count"),
                fps: core.property(c"container-fps"),
                av_offset: core.number(c"avsync"),
                mpv_version: core.property(c"mpv-version"),
                error: error.clone(),
                #[cfg(target_os = "windows")]
                swapchain: core.property(c"display-swapchain").parse().ok(),
            });
            *snapshot.lock().unwrap() = current;
        }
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

    fn seek(&self, seconds: f64, mode: &CStr) -> Result<()> {
        let seconds = CString::new(format!("{seconds:.3}"))?;
        self.command(&[c"seek", &seconds, mode])
    }

    fn number(&self, name: &CStr) -> Option<f64> {
        self.property(name).parse().ok()
    }

    /// Describes the selected track of a kind, such as `2 spa High tone`.
    fn track(&self, kind: &str) -> String {
        ["id", "lang", "title"]
            .iter()
            .filter_map(|field| CString::new(format!("current-tracks/{kind}/{field}")).ok())
            .map(|name| self.property(&name))
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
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

    /// Polls the snapshot until `done` holds, for up to five seconds.
    fn wait_for(player: &Player, what: &str, done: impl Fn(&Snapshot) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&player.snapshot()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs without a surface, so mpv plays the audio and shows no video.
    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn commands_change_playback() {
        let player = Player::new("media/tracks-1080p60.mkv".into()).unwrap();
        player.starter().start();
        wait_for(&player, "playback", |s| s.position > Some(0.2));
        assert!(player.snapshot().audio.starts_with("1 eng"));

        player.send(Command::TogglePause);
        wait_for(&player, "pause", |s| s.paused);
        player.send(Command::SeekTo(20.));
        wait_for(&player, "an absolute seek", |s| {
            s.position.is_some_and(|p| (p - 20.).abs() < 0.1)
        });
        player.send(Command::SeekBy(-10.));
        wait_for(&player, "a relative seek", |s| {
            s.position.is_some_and(|p| (p - 10.).abs() < 0.1)
        });
        player.send(Command::NextAudio);
        wait_for(&player, "the next audio track", |s| {
            s.audio.starts_with("2 spa")
        });
        let before = player.snapshot().subtitle.clone();
        player.send(Command::NextSubtitle);
        wait_for(&player, "the next subtitle", |s| s.subtitle != before);

        assert!(player.shut_down(Duration::from_secs(3)));
    }
}
