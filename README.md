# gpui-mpv

Video for [gpui](https://github.com/zed-industries/gpui) apps, played by libmpv.
mpv draws into a native surface below gpui's content, with hardware decoding and
no copies through the CPU. Your app draws its own controls on top.

**Early days:** the API will change, and it isn't on crates.io yet.

| System | State |
|---|---|
| Linux, Wayland | Works. Tested on Hyprland with NVIDIA. X11 is not supported |
| macOS | Worked as a proof of concept. The library has only been type-checked there |
| Windows | Works through [gpui-fast](https://github.com/longbridge/gpui-fast). Frames were lost in some runs while the PC was being used |

The [proof of concept's conclusions](docs/poc/conclusions.md) have the details.

## Use

`Player` is an entity that plays, and `VideoView` is the element that shows it:

```rust
let player = Player::open(window, cx)?;
player.read(cx).load("film.mkv")?;

// In a view's `render`:
VideoView::new(&self.player).child(my_controls)
```

- `Player` plays, pauses, seeks, stops, sets the volume and speed, selects
  tracks and adds subtitle files.
  `command` is for everything else that mpv can do.
- `player.read(cx).state()` has the position, duration, how much is buffered, the
  tracks and errors. Views that read it stay up to date by themselves.
- The display stays on while a video plays.
- `player.set(AUDIO_DELAY, 0.2)` changes any of mpv's options, `adjust` moves one
  up or down, `toggle` flips one, and `get` reads one. The [`settings`](src/settings.rs) have types, and you can declare
  more.
- `load` also takes a `Source`, which has a start position, HTTP headers and
  settings for that video only. If a server redirects, the next one gets the
  headers too.
- mpv's log goes to the `log` crate under the target `mpv`, without lines that
  have an address or a header in them.
- `cx.subscribe` to the player for `PlayerEvent`s, such as the end of a video.
- `VideoView` can go anywhere in a layout, and is styled like any other element.
  The video hides when its view isn't painted, such as on another tab, and
  plays on until you pause it.
- Dropping the player, or closing its window, stops playback.

What to look out for:

- Paint no background behind the view, not even the window's. On Linux it would
  hide the video, and the desktop shows wherever nothing is painted.
- Call `occlude()` on controls, or on macOS the video takes the mouse.
- On Windows, a scrolling parent doesn't crop the video.

[`examples/minimal.rs`](examples/minimal.rs) is the least that you need, and
[`examples/player.rs`](examples/player.rs) is a complete player.

### With GPUI Kit

[GPUI Kit](https://github.com/longbridge/gpui-kit) 1.2 uses the same gpui. It
needs its `gpui-fast` feature on Windows, and only there:

```toml
[target.'cfg(not(target_os = "windows"))'.dependencies]
gpui-kit = "1.2"

[target.'cfg(target_os = "windows")'.dependencies]
gpui-kit = { version = "1.2", default-features = false, features = ["gpui-fast", "component", "assets"] }
```

Its `Root` paints a background over the whole window. Open the window with
`cx.open_window` instead of `gpui_kit::open_window`, give `Root` a transparent
background, and paint the background of your own panels:

```rust
cx.new(|cx| Root::new(view, window, cx).bg(transparent_black()))
```

On Windows, GPUI Kit's sheets open behind the video, as only deferred content
shows above it. Dialogs are fine. Leave the `VideoView` out while a sheet that
overlaps it is open.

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
| `z`, `x` | Subtitles earlier, later |
| `i` | Stats |
| `q` | Quit |

`cargo test -- --include-ignored` also runs the tests that need libmpv and the
test files.

## Licence

Apache-2.0. libmpv is loaded at runtime and isn't part of this repository. Its
licence is GPL or LGPL, depending on how it was built.

This project is not affiliated with Zed Industries or mpv.
