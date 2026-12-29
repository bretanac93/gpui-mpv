/// Why a [`Player`](crate::Player) could not be opened, or refused a call.
///
/// Never contains the source of a video.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// libmpv is not installed, or not where this crate looks for it.
    #[error(
        "libmpv was not found (tried {}). Install mpv 0.42 or later, \
         or set GPUI_MPV_LIBMPV to the library's path.",
        .tried.join(", ")
    )]
    LibmpvNotFound {
        /// The names and paths that were tried.
        tried: Vec<String>,
    },
    /// libmpv is there, but its version doesn't fit.
    #[error("libmpv is too old: {found}. mpv 0.42 or a later one with the same API is needed.")]
    LibmpvUnsupported {
        /// Its version.
        found: String,
    },
    /// The window can't hold a native surface, as with X11.
    #[error("the window can't show video: {0}")]
    UnsupportedWindow(&'static str),
    /// A source or a command contained a NUL byte.
    #[error("the text contains a NUL byte")]
    NulByte(#[from] std::ffi::NulError),
    /// A header's name is empty or has a `:`, or it has a line break, which would
    /// make it two headers. Or its value ends with a backslash.
    #[error("an HTTP header is not valid")]
    InvalidHeader,
    /// The system or mpv refused something that should have worked.
    #[error("{0:#}")]
    Other(anyhow::Error),
}

/// A result with this library's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Finds the error again that went through a function returning `anyhow`'s.
impl From<anyhow::Error> for Error {
    fn from(error: anyhow::Error) -> Self {
        error.downcast().unwrap_or_else(Self::Other)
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
