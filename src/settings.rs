//! mpv's options with their types.
//!
//! A [`Setting`] works at three moments:
//!
//! ```no_run
//! # use gpui_mpv::{Player, PlayerOptions, Source, settings::*, gpui::*};
//! # fn example(window: &mut Window, cx: &mut App) -> gpui_mpv::Result<()> {
//! // For the player.
//! let options = PlayerOptions::new().with(HWDEC, HardwareDecoding::Off);
//! let player = Player::open_with(options, window, cx)?;
//! // For one video. What it was before comes back afterwards.
//! let source = Source::new("film.mkv").with(DEINTERLACE, Deinterlace::Auto);
//! player.read(cx).load(source)?;
//! // During playback.
//! player.read(cx).set(SUBTITLE_DELAY, -0.5);
//! # Ok(())
//! # }
//! ```
//!
//! This module has the common ones. Declare others from
//! [mpv's manual](https://mpv.io/manual/stable/#options) in the same way:
//!
//! ```
//! use gpui_mpv::settings::Setting;
//! const GAMMA: Setting<f64> = Setting::new("gamma");
//! ```

use std::{borrow::Cow, marker::PhantomData};

/// An mpv option that can be read and changed.
///
/// The type is what the caller says it is. If mpv refuses a value, as when it
/// is out of range, the setting stays as it was, with a
/// [`PlayerEvent::CommandFailed`](crate::PlayerEvent::CommandFailed).
///
/// See [`Player::set`](crate::Player::set), [`watch`](crate::Player::watch),
/// [`adjust`](crate::Player::adjust) and [`toggle`](crate::Player::toggle).
#[derive(Clone, Debug)]
pub struct Setting<T> {
    name: Cow<'static, str>,
    value: PhantomData<fn() -> T>,
}

/// A value of mpv's that can only be read, with [`Player::watch`](crate::Player::watch).
#[derive(Clone, Debug)]
pub struct Property<T> {
    name: Cow<'static, str>,
    value: PhantomData<fn() -> T>,
}

impl<T: Value> Setting<T> {
    /// Declares a setting by its name in mpv's manual.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            value: PhantomData,
        }
    }

    /// Its name in mpv.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn assign(&self, value: impl Into<T>) -> (String, String) {
        (self.name.to_string(), value.into().to_mpv())
    }
}

impl<T: Value> Property<T> {
    /// Declares a property by its name in [mpv's manual](https://mpv.io/manual/stable/#property-list).
    pub const fn new(name: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            value: PhantomData,
        }
    }

    /// For a name that has a number in it, such as `chapter-list/2/title`.
    pub fn from_name(name: String) -> Self {
        Self {
            name: Cow::Owned(name),
            value: PhantomData,
        }
    }

    /// Its name in mpv.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<T> From<Setting<T>> for Property<T> {
    fn from(setting: Setting<T>) -> Self {
        Self {
            name: setting.name,
            value: PhantomData,
        }
    }
}

/// A type that mpv's text can be turned into, and back.
pub trait Value: Sized {
    /// The text that mpv takes for this value.
    fn to_mpv(&self) -> String;
    /// The value for a text of mpv's. `None` if it isn't one of this type.
    fn from_mpv(text: &str) -> Option<Self>;
}

/// A [`Value`] that can go up and down, with [`Player::adjust`](crate::Player::adjust).
pub trait Number: Value {}

macro_rules! number {
    ($($number:ty)*) => {$(
        impl Number for $number {}

        impl Value for $number {
            fn to_mpv(&self) -> String {
                self.to_string()
            }

            fn from_mpv(text: &str) -> Option<Self> {
                text.parse().ok()
            }
        }
    )*};
}
number!(f64 i64);

impl Value for String {
    fn to_mpv(&self) -> String {
        self.clone()
    }

    fn from_mpv(text: &str) -> Option<Self> {
        Some(text.into())
    }
}

/// Declares an enum whose variants each stand for one text of mpv's.
macro_rules! choices {
    ($($(#[$doc:meta])* $name:ident { $($(#[$variant_doc:meta])* $variant:ident = $text:expr,)* })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $($(#[$variant_doc])* $variant,)*
        }

        impl Value for $name {
            fn to_mpv(&self) -> String {
                match self {
                    $(Self::$variant => $text.into(),)*
                }
            }

            fn from_mpv(text: &str) -> Option<Self> {
                [$(Self::$variant),*]
                    .into_iter()
                    .find(|choice| choice.to_mpv() == text)
            }
        }
    )*};
}

/// Hardware decoders without copy-back.
pub(crate) const HARDWARE_DECODERS: &str = if cfg!(target_os = "macos") {
    "videotoolbox"
} else if cfg!(target_os = "windows") {
    "d3d11va"
} else {
    "nvdec,vaapi"
};

choices! {
    /// See [`HWDEC`].
    HardwareDecoding {
        /// Where the hardware can, and in software otherwise.
        On = HARDWARE_DECODERS,
        /// Always in software.
        Off = "no",
    }

    /// See [`DEINTERLACE`].
    Deinterlace {
        /// Never.
        Off = "no",
        /// For every frame.
        On = "yes",
        /// Only for frames that are marked as interlaced.
        Auto = "auto",
    }
    /// See [`REPEAT`].
    Repeat {
        /// Stops at the end.
        Off = "no",
        /// Starts again at the end, without a [`PlayerEvent::Ended`](crate::PlayerEvent::Ended).
        Forever = "inf",
    }
    /// See [`AUDIO_CHANNELS`].
    AudioChannels {
        /// All of the source's channels, if the device says it takes them.
        Auto = "auto",
        /// Only layouts that are sure to work, which can mean stereo.
        AutoSafe = "auto-safe",
        /// Two channels, with the others mixed in.
        Stereo = "stereo",
    }
    /// See [`SUBTITLE_STYLE`].
    SubtitleStyle {
        /// Exactly as the source has it. [`SUBTITLE_SCALE`] does nothing.
        Original = "no",
        /// As the source has it, but scaled.
        Scaled = "scale",
        /// The player's, whatever the source has.
        Forced = "force",
        /// Plain text.
        Stripped = "strip",
    }
}

impl Value for bool {
    fn to_mpv(&self) -> String {
        if *self { "yes" } else { "no" }.into()
    }

    fn from_mpv(text: &str) -> Option<Self> {
        match text {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }
}

/// In seconds. More makes the sound later. Back to 0 for each new source.
pub const AUDIO_DELAY: Setting<f64> = Setting::new("audio-delay");
/// Which speakers to use.
pub const AUDIO_CHANNELS: Setting<AudioChannels> = Setting::new("audio-channels");
/// What the system's volume mixer calls the app. For [`PlayerOptions`](crate::PlayerOptions).
pub const MIXER_NAME: Setting<String> = Setting::new("audio-client-name");

/// In seconds. More makes subtitles later. Back to 0 for each new source.
pub const SUBTITLE_DELAY: Setting<f64> = Setting::new("sub-delay");
/// 1 is the normal size.
pub const SUBTITLE_SCALE: Setting<f64> = Setting::new("sub-scale");
/// In percent of the height, from 0 at the top to 150. 100 is the normal place.
pub const SUBTITLE_POSITION: Setting<f64> = Setting::new("sub-pos");
/// Whether subtitles show. The track stays selected.
pub const SUBTITLE_VISIBLE: Setting<bool> = Setting::new("sub-visibility");
/// How much of a styled (ASS) subtitle's own look to keep.
pub const SUBTITLE_STYLE: Setting<SubtitleStyle> = Setting::new("sub-ass-override");

/// Whether the graphics hardware decodes the video. On by default.
pub const HWDEC: Setting<HardwareDecoding> = Setting::new("hwdec");
/// Removes the comb pattern of old interlaced video.
pub const DEINTERLACE: Setting<Deinterlace> = Setting::new("deinterlace");
/// How much of the black bars to crop away, from 0 to 1.
pub const CROP_BARS: Setting<f64> = Setting::new("panscan");
/// From -100 to 100.
pub const BRIGHTNESS: Setting<f64> = Setting::new("brightness");
/// From -100 to 100.
pub const CONTRAST: Setting<f64> = Setting::new("contrast");

/// What to do at the end of the source.
pub const REPEAT: Setting<Repeat> = Setting::new("loop-file");
/// The current chapter, counted from 0. Setting it jumps there.
pub const CHAPTER: Setting<i64> = Setting::new("chapter");
/// How many chapters the source has.
pub const CHAPTER_COUNT: Property<i64> = Property::new("chapters");
/// The source's own title, or its file name if it has none.
pub const MEDIA_TITLE: Property<String> = Property::new("media-title");
/// In bits per second.
pub const VIDEO_BITRATE: Property<i64> = Property::new("video-bitrate");
/// In bits per second.
pub const AUDIO_BITRATE: Property<i64> = Property::new("audio-bitrate");
/// What the player calls itself to web servers.
pub const USER_AGENT: Setting<String> = Setting::new("user-agent");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_way_to_mpv_and_back() {
        fn check<T: Value + PartialEq + std::fmt::Debug>(value: T, text: &str) {
            assert_eq!(value.to_mpv(), text);
            assert_eq!(T::from_mpv(text), Some(value));
        }
        check(-0.25, "-0.25");
        check(true, "yes");
        check(HardwareDecoding::On, HARDWARE_DECODERS);
        check(Repeat::Forever, "inf");
        assert_eq!(bool::from_mpv("maybe"), None);
    }
}
