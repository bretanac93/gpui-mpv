//! What mpv says about playback, as plain values.

use crate::{PlaybackError, SourceId};
use std::{collections::BTreeMap, fmt};

/// What mpv last said about playback.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PlaybackState {
    /// The source that all of this is about. `None` before the first one, and
    /// after [`Player::stop`](crate::Player::stop).
    ///
    /// For a moment after [`Player::load`](crate::Player::load) this is still the
    /// one before.
    pub source: Option<SourceId>,
    /// In seconds. After an error, the last position that was known.
    pub position: Option<f64>,
    /// In seconds. `None` for a live stream, or before the source has loaded.
    pub duration: Option<f64>,
    /// In seconds, how far the source has been read ahead without a gap.
    pub buffered_to: Option<f64>,
    /// The player is paused. This stays so when another source loads.
    pub paused: bool,
    /// A source is on its way, and its duration and tracks are not known yet.
    pub loading: bool,
    /// Playback has stopped to wait for the network.
    pub buffering: bool,
    /// Playback has reached the end. The last frame stays visible.
    pub ended: bool,
    /// 100 leaves the source's volume as it is.
    pub volume_percent: f64,
    /// The sound is off, whatever the volume.
    pub muted: bool,
    /// 1 is the normal speed.
    pub speed: f64,
    /// All tracks of the source. Empty until it has loaded.
    pub tracks: Vec<Track>,
    /// Why playback failed.
    pub error: Option<PlaybackError>,
    /// Details for a stats overlay or a bug report.
    pub diagnostics: Diagnostics,
    pub(crate) watched: Watched,
    /// The address of mpv's swapchain.
    #[cfg(target_os = "windows")]
    pub(crate) swapchain: Option<usize>,
}

/// What [`Player::watch`](crate::Player::watch) was asked for, by mpv's names.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Watched(pub BTreeMap<String, Option<String>>);

/// Without the values, as one can be the source.
impl fmt::Debug for Watched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            source: None,
            position: None,
            duration: None,
            buffered_to: None,
            paused: false,
            loading: false,
            buffering: false,
            ended: false,
            volume_percent: 100.,
            muted: false,
            speed: 1.,
            tracks: Vec::new(),
            error: None,
            diagnostics: Diagnostics::default(),
            watched: Watched::default(),
            #[cfg(target_os = "windows")]
            swapchain: None,
        }
    }
}

impl PlaybackState {
    /// The position as a part of the duration, from 0 to 1, for a seek bar.
    /// `None` when either isn't known.
    pub fn progress(&self) -> Option<f64> {
        let duration = self.duration.filter(|&duration| duration > 0.)?;
        Some((self.position? / duration).clamp(0., 1.))
    }

    /// The picture is moving, or would be if it weren't waiting for the network.
    pub(crate) fn shows_motion(&self) -> bool {
        self.diagnostics.width.is_some() && !self.paused && !self.ended
    }

    /// The tracks of one kind, such as for a subtitle menu.
    pub fn tracks_of(&self, kind: TrackKind) -> impl Iterator<Item = &Track> + Clone {
        self.tracks.iter().filter(move |track| track.kind == kind)
    }

    /// The track of a kind that plays, if any.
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
    /// What the track holds.
    pub kind: TrackKind,
    /// As the source has it, which is mostly a code such as `eng`.
    pub language: Option<String>,
    /// The name that the source gives it.
    pub title: Option<String>,
    /// It is the one of its kind that plays.
    pub selected: bool,
}

/// Reads like `Commentary (eng)`, for a menu.
impl fmt::Display for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.title, &self.language) {
            (Some(title), Some(language)) => write!(f, "{title} ({language})"),
            (Some(text), None) | (None, Some(text)) => f.write_str(text),
            (None, None) => write!(f, "Track {}", self.id),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// What a [`Track`] holds.
#[non_exhaustive]
pub enum TrackKind {
    /// Pictures.
    Video,
    /// Sound.
    Audio,
    /// Text or images over the video.
    Subtitle,
}

/// Details for a stats overlay or a bug report.
///
/// `None` while mpv has no value.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Diagnostics {
    /// The version of the libmpv in use.
    pub mpv_version: Option<String>,
    /// The video's codec, such as `hevc`.
    pub codec: Option<String>,
    /// In pixels.
    pub width: Option<u32>,
    /// In pixels.
    pub height: Option<u32>,
    /// Frames per second, as the source says.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_needs_a_position_and_a_duration() {
        let state = |position, duration| PlaybackState {
            position,
            duration,
            ..Default::default()
        };
        assert_eq!(state(Some(5.), Some(20.)).progress(), Some(0.25));
        assert_eq!(state(Some(21.), Some(20.)).progress(), Some(1.));
        assert_eq!(state(Some(5.), Some(0.)).progress(), None);
        assert_eq!(state(Some(5.), None).progress(), None);
        assert_eq!(state(None, Some(20.)).progress(), None);
    }

    #[test]
    fn tracks_have_a_readable_name() {
        let name = |title: Option<&str>, language: Option<&str>| {
            Track {
                id: 3,
                kind: TrackKind::Audio,
                language: language.map(Into::into),
                title: title.map(Into::into),
                selected: false,
            }
            .to_string()
        };
        assert_eq!(name(Some("Commentary"), Some("eng")), "Commentary (eng)");
        assert_eq!(name(Some("Commentary"), None), "Commentary");
        assert_eq!(name(None, Some("eng")), "eng");
        assert_eq!(name(None, None), "Track 3");
    }
}
