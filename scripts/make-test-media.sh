#!/bin/sh
# Generates the test files into ./media (not tracked by git).
# Usage: scripts/make-test-media.sh [seconds [tests]]
# Pass `tests` to generate only the files required by `cargo test`.
set -eu

seconds="${1:-40}"
cd "$(dirname "$0")/.."
mkdir -p media

# encode NAME SIZE PIXEL_FORMAT ENCODER [ENCODER OPTIONS...]
encode() {
    name="$1" size="$2" format="$3" encoder="$4"
    shift 4
    out="media/$name.mkv"
    [ -s "$out" ] && { echo "exists: $out"; return; }
    echo "encoding: $out"
    ffmpeg -hide_banner -loglevel error -y \
        -f lavfi -i "testsrc2=size=$size:rate=60:duration=$seconds" \
        -f lavfi -i "sine=frequency=440:duration=$seconds" \
        -pix_fmt "$format" -c:v "$encoder" "$@" -g 120 -c:a aac -f matroska "$out.part"
    mv "$out.part" "$out"
}

encode h264-1080p60 1920x1080 yuv420p libx264 -preset veryfast -crf 20
# Only labelled as HDR, which is all that the tests look at.
encode hdr-540p60 960x540 yuv420p10le libx264 -preset veryfast -crf 26 \
    -vf setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc
if [ "${2:-}" != tests ]; then
    encode h264-2160p60 3840x2160 yuv420p libx264 -preset veryfast -crf 20
    encode hevc-1080p60 1920x1080 yuv420p libx265 -preset ultrafast -crf 22 -x265-params log-level=error
    encode hevc-2160p60 3840x2160 yuv420p libx265 -preset ultrafast -crf 22 -x265-params log-level=error
    encode hevc10-2160p60 3840x2160 yuv420p10le libx265 -preset ultrafast -crf 22 -x265-params log-level=error
fi

tracks="media/tracks-1080p60.mkv"
if [ ! -s "$tracks" ]; then
    echo "encoding: $tracks"
    i=0
    : > media/subtitle.srt
    while [ "$((i * 2))" -lt "$seconds" ]; do
        from="$((i * 2))" to="$((i * 2 + 2))"
        printf '%d\n00:%02d:%02d,000 --> 00:%02d:%02d,000\nEmbedded subtitle %d\n\n' \
            "$((i + 1))" "$((from / 60))" "$((from % 60))" "$((to / 60))" "$((to % 60))" "$((i + 1))" \
            >> media/subtitle.srt
        i="$((i + 1))"
    done
    ffmpeg -hide_banner -loglevel error -y -i media/h264-1080p60.mkv \
        -f lavfi -i "sine=frequency=880:duration=$seconds" -i media/subtitle.srt \
        -map 0:v -map 0:a -map 1:a -map 2:s \
        -c:v copy -c:a aac -c:s srt \
        -metadata:s:a:0 language=eng -metadata:s:a:0 title="Low tone, 440 Hz" \
        -metadata:s:a:1 language=spa -metadata:s:a:1 title="High tone, 880 Hz" \
        -metadata:s:s:0 language=eng -f matroska "$tracks.part"
    mv "$tracks.part" "$tracks"
fi
echo "done"
