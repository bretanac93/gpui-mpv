# gpui-mpv

Video for [gpui](https://github.com/zed-industries/gpui) apps, played by libmpv.
mpv draws into a native surface below gpui's content, with hardware decoding and
no copies through the CPU. Your app draws its own controls on top.

**Early days:** the API will change, and it isn't on crates.io yet.

| System | State |
|---|---|
| Linux, Wayland | Works. Tested on Hyprland with NVIDIA. X11 is not supported |
| macOS | Worked as a proof of concept. The library itself has only been type-checked there |
| Windows | Works through [gpui-fast](https://github.com/longbridge/gpui-fast). Frames were lost in some runs while the PC was being used |

The [proof of concept's conclusions](docs/poc/conclusions.md) have the details.

## Use

```rust
let video = Video::open(window, cx)?;
video.read(cx).load("film.mkv")?;
```

`Video` is a gpui entity. It has functions to play, pause, seek, set the volume
and select tracks, and `command` for everything else that mpv can do. Its state
has the position, duration, tracks and errors, and views that read it stay up to
date by themselves. Dropping it, or closing its window, stops playback.

To put it in a view:

- Open the window with `window_background()`, and paint no background behind the
  video. On Linux the desktop shows through wherever nothing is painted.
- Add `video.element()`, and wrap what goes over it in `above_video(...)`.
- Call `occlude()` on controls, or on macOS the video takes the mouse.
- On Windows, build your app with gpui-fast in place of gpui.

[`examples/player.rs`](examples/player.rs) is a complete player.

## libmpv

Needs mpv 0.42 or later as a shared library, which is loaded at runtime. Set
`GPUI_MPV_LIBMPV` to its full path if it isn't found. On Windows, `libmpv-2.dll`
can sit next to your program.

mpv's own configuration, scripts and yt-dlp support are switched off, and the
source of a video is never logged.

## Run the example

```sh
scripts/make-test-media.sh        # needs ffmpeg; writes to ./media
cargo run --release --example player -- media/hevc-2160p60.mkv
```

Pass `-` instead of a file to read the source from standard input, which keeps
a private URL out of the process list.

| Key | Action |
|---|---|
| `space` | Play or pause |
| `left`, `right` | Seek 10 seconds |
| `f` | Fullscreen |
| `s`, `a` | Next subtitle, next audio track |
| `i` | Stats |
| `q` | Quit |

`cargo test -- --include-ignored` also runs the tests that need libmpv and the
test files.

## Licence

Apache-2.0. libmpv is loaded at runtime and isn't part of this repository. Its
licence is GPL or LGPL, depending on how it was built.

This project is not affiliated with Zed Industries or mpv.
