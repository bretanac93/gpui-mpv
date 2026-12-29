//! What mpv says about playback, as plain values.

use std::collections::BTreeMap;

/// What mpv last said about playback.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct PlaybackState {
    /// In seconds. After an error, the last position that was known.
    pub position: Option<f64>,
    /// In seconds. `None` for a live stream, or before the source has loaded.
    pub duration: Option<f64>,
    /// In seconds, how far the source has been read ahead without a gap.
    pub buffered_to: Option<f64>,
    pub paused: bool,
    /// Playback has stopped to wait for the network.
    pub buffering: bool,
    /// Playback has reached the end. The last frame stays visible.
    pub ended: bool,
    /// In percent. 100 leaves the source's volume as it is.
    pub volume: f64,
    pub muted: bool,
    /// 1 is the normal speed.
    pub speed: f64,
    pub tracks: Vec<Track>,
    /// Why playback failed. Never contains the source.
    pub error: Option<String>,
    pub diagnostics: Diagnostics,
    /// What `Player::get` was asked for, by mpv's names.
    pub(crate) watched: BTreeMap<String, Option<String>>,
    /// The address of mpv's swapchain.
    #[cfg(target_os = "windows")]
    pub(crate) swapchain: Option<usize>,
}

impl PlaybackState {
    /// The picture is moving, or would be if it weren't waiting for the network.
    pub(crate) fn shows_motion(&self) -> bool {
        self.diagnostics.width.is_some() && !self.paused && !self.ended
    }

    pub fn tracks_of(&self, kind: TrackKind) -> impl Iterator<Item = &Track> + Clone {
        self.tracks.iter().filter(move |track| track.kind == kind)
    }

    pub fn selected_track(&self, kind: TrackKind) -> Option<&Track> {
        self.tracks_of(kind).find(|track| track.selected)
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

/// Details for a stats overlay or a bug report.
///
/// `None` while mpv has no value.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Diagnostics {
    pub mpv_version: Option<String>,
    pub codec: Option<String>,
    /// In pixels.
    pub width: Option<u32>,
    /// In pixels.
    pub height: Option<u32>,
    pub fps: Option<f64>,
    /// The hardware decoder in use, or `no`.
    pub hwdec: Option<String>,
    /// Frames that mpv dropped after decoding them.
    pub vo_drops: u64,
    /// Frames that mpv never decoded.
    pub decoder_drops: u64,
    /// Seconds that the video is ahead of the audio (negative) or behind it.
    pub av_offset: Option<f64>,
}

/// How frames reached the screen. mpv counts only the frames that it drops itself.
///
/// All zero on Windows, where mpv presents by itself.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct PresentationStats {
    /// New frames drawn.
    pub drawn: u64,
    /// New frames that the system never asked us to draw.
    pub skipped: u64,
    /// The longest time between two new frames. Pauses and seeks count too.
    pub longest_gap: std::time::Duration,
    /// The new frame that ended the longest gap, counted from 1.
    pub longest_gap_frame: u64,
    /// The longest that drawing and presenting one frame took.
    pub slowest_frame: std::time::Duration,
    /// New frames that the compositor says it showed. Zero where it can't say.
    pub shown: u64,
    /// New frames that the compositor says it never showed.
    pub discarded: u64,
    /// The longest time on screen between two new frames.
    pub longest_shown_gap: std::time::Duration,
}
