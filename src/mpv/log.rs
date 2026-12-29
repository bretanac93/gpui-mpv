//! Passes mpv's log on, without what could be secret.

/// The parts of mpv that decode and show what others have opened.
const SAFE: &[&str] = &["vo", "ao", "vd", "ad", "libmpv_render"];

/// Whether a line can't name what is played.
///
/// The other parts log addresses, headers, file names, playlists and the labels
/// of filters, in too many forms to look for each. So a part that isn't known to
/// be safe is left out as a whole.
pub fn is_safe(part: &str, text: &str) -> bool {
    let is_decoder = ["ffmpeg/video", "ffmpeg/audio"].contains(&part);
    let first = part.split('/').next().unwrap_or_default();
    (is_decoder || SAFE.contains(&first)) && !text.contains("://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_safe_parts_are_passed_on() {
        assert!(is_safe("vd", "Using hardware decoding (nvdec)."));
        assert!(is_safe("vo/gpu-next/libplacebo", "Spent 3 ms"));
        assert!(is_safe("ffmpeg/video", "h264: error while decoding"));
        assert!(!is_safe("vd", "https://media.example/x"));
        for part in [
            "cplayer",
            "file",
            "vf",
            "ffmpeg",
            "ffmpeg/demuxer",
            "voice",
            "",
        ] {
            assert!(!is_safe(part, "x"), "{part}");
        }
    }
}
