# gpui-mpv

A proof of concept that plays video with libmpv inside a
[gpui](https://github.com/zed-industries/gpui) window, with gpui content drawn
on top. mpv draws into its own native surface below gpui's.

It is not a library yet. Today it is one small player for macOS, Wayland and
Windows, with a control bar and a stats overlay drawn over the video. See the
[conclusions](docs/poc/conclusions.md) for what works and what doesn't.

## Run

Needs Rust and mpv 0.42 or later, with its shared library.

```sh
scripts/make-test-media.sh        # needs ffmpeg; writes to ./media
cargo run --release -- media/hevc-2160p60.mkv
```

Set `GPUI_MPV_LIBMPV` to the full path of the library if it isn't found.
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

## Licence

Apache-2.0. libmpv is loaded at runtime and isn't part of this repository. Its
licence is GPL or LGPL, depending on how it was built.

This project is not affiliated with Zed Industries or mpv.
