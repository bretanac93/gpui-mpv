/// Why a [`Player`](crate::Player) could not be opened, or refused a call.
///
/// Never contains the source of a video.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// libmpv is not installed, or not where this crate looks for it.
    #[error(
        "libmpv was not found (tried {}). Install mpv, \
         or set GPUI_MPV_LIBMPV to the library's path.",
        .tried.join(", ")
    )]
    LibmpvNotFound {
        /// The names and paths that were tried.
        tried: Vec<String>,
    },
    /// libmpv is there, but its version doesn't fit.
    #[error("libmpv does not fit: {found}. mpv 0.40 or later is needed, and on Windows 0.42.")]
    LibmpvUnsupported {
        /// Its version.
        found: String,
    },
    /// The window can't hold a native surface, as with X11.
    #[error("the window can't show video: {0}")]
    UnsupportedWindow(&'static str),
    /// A source or a command contains a NUL byte, or on Windows a path isn't
    /// valid Unicode.
    #[error("the text contains something that mpv can't take")]
    InvalidText,
    /// The player's window has closed.
    #[error("the player has shut down")]
    Closed,
    /// A header's name is empty or has a `:`, or it has a line break, which would
    /// make it two headers. Or its value ends with a backslash.
    #[error("an HTTP header is not valid")]
    InvalidHeader,
    /// The system or mpv refused something that should have worked.
    #[error("{0}")]
    Other(String),
}

/// A result with this library's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Finds the error again that went through a function returning `anyhow`'s.
    /// Not a `From`, which would make `anyhow` part of the API.
    pub(crate) fn from_internal(error: anyhow::Error) -> Self {
        error
            .downcast()
            .unwrap_or_else(|error| Self::Other(format!("{error:#}")))
    }
}

/// Without the text, which can be secret.
impl From<std::ffi::NulError> for Error {
    fn from(_: std::ffi::NulError) -> Self {
        Self::InvalidText
    }
}

/// Why a source could not be played, or stopped playing.
///
/// Never contains the source.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlaybackError {
    /// It doesn't exist, may not be read, or its server didn't give it.
    #[error("it could not be opened")]
    Unreadable,
    /// It is not a video or audio file that mpv knows.
    #[error("its format is not known")]
    UnknownFormat,
    /// It has no video or audio that can be played.
    #[error("it has nothing to play")]
    NothingToPlay,
    /// The window's video surface failed, so there won't be video at all.
    #[error("the video surface failed: {0}")]
    Surface(String),
    /// Another reason, in mpv's words.
    #[error("{0}")]
    Other(String),
}
