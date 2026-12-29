# gpui-mpv

Play video in [gpui](https://github.com/zed-industries/gpui) apps.
libmpv draws the video on a native surface. You draw your own controls
on top with gpui.

![The example player: its controls on top of a playing video](docs/player.jpg)

Hardware decoding is on by default, with software as the fallback.

| System | Status |
|---|---|
| Linux | Works on Wayland. Tested on Hyprland with NVIDIA. No X11 support. |
| Windows | Works with [gpui-fast](https://github.com/longbridge/gpui-fast). Some test runs lost frames while the PC was in use. |
| macOS | Tests pass in CI. The picture still has to be checked on a real Mac. Expect new frames to stop for about a third of a second when entering or leaving fullscreen. |

**Early days:** the API will change, and the crate isn't on crates.io yet.

## Install libmpv

You need the shared library from mpv 0.42 or later at runtime.
You can build the crate without it.

| System | Installation |
|---|---|
| Linux | Install your distribution's package containing `libmpv.so.2`. On Arch Linux, run `sudo pacman -S mpv`. Check the mpv version on other distributions. |
| macOS | Run `brew install mpv`. The library looks for `libmpv.2.dylib` in the usual Homebrew locations. |
| Windows | Get a shared build of libmpv and put `libmpv-2.dll` next to your executable. |

If the library isn't found, set `GPUI_MPV_LIBMPV` to the full path
of the shared library.

## Try it

From a checkout of this repository, play a file you already have.

```sh
cargo run --release --example minimal -- film.mkv
```

Replace `film.mkv` with a file path or a video URL.
The window has a play/pause button.

## Add it to your app

`Player` handles playback. `VideoView` shows the video and puts its
children on top.

Here is a complete app based on [examples/minimal.rs](examples/minimal.rs).
The same files work on all three platforms.

### Cargo.toml

```toml
[package]
name = "video-app"
version = "0.1.0"
edition = "2024"

[dependencies]
gpui-mpv = { git = "https://github.com/bretanac93/gpui-mpv" }

[target.'cfg(not(target_os = "windows"))'.dependencies]
gpui = "0.3.0"
gpui_platform = { version = "0.3.0", features = ["font-kit", "runtime_shaders"] }

[target.'cfg(target_os = "linux")'.dependencies]
gpui_platform = { version = "0.3.0", features = ["wayland"] }

[target.'cfg(target_os = "windows")'.dependencies]
gpui_fast = { package = "gpui-fast", version = "0.1.25" }
gpui_platform_fast = { package = "gpui-fast-platform", version = "0.1.25" }
```

Windows needs gpui-fast because upstream gpui can't put a native
video surface below its content there. The crate re-exports the
right version of gpui on each platform as `gpui_mpv::gpui`.

### src/main.rs

```rust
#[cfg(target_os = "windows")]
extern crate gpui_fast as gpui;
#[cfg(target_os = "windows")]
extern crate gpui_platform_fast as gpui_platform;

use gpui::{Context, Entity, Window, WindowOptions, div, prelude::*, rgb};
use gpui_mpv::{Player, VideoView};

struct VideoApp {
    player: Entity<Player>,
}

impl Render for VideoApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.player.read(cx).state();
        let label = match (&state.error, state.paused) {
            (Some(error), _) => format!("Can't play this: {error}"),
            (None, true) => "Play".into(),
            (None, false) => "Pause".into(),
        };

        let button = div()
            .id("play")
            .absolute()
            .bottom_4()
            .left_4()
            .p_2()
            .rounded_md()
            .bg(rgb(0xffffff))
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.player.read(cx).toggle_pause()
            }))
            .child(label);

        VideoView::new(&self.player).child(button)
    }
}

fn main() {
    let source = std::env::args().nth(1).expect("needs a file or URL");

    gpui_platform::application().run(move |cx| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();

        cx.open_window(WindowOptions::default(), |window, cx| {
            let player = Player::open(window, cx)
                .unwrap_or_else(|error| panic!("{error}"));
            player.read(cx).load(source).unwrap();
            cx.new(|_| VideoApp { player })
        })
        .detach();
    });
}
```

### Run it

```sh
cargo run --release -- film.mkv
```

Reading the player's state during `render` keeps the button up to
date. Playback errors that happen after `load` returns appear in
`state.error`.

## Layout and controls

- **Leave the area behind the video transparent.** On Linux, even
  the window's background can hide the video. Paint your other panels
  explicitly, or the desktop will show through unpainted areas.
- **Call `.occlude()` on interactive controls.** Otherwise the native
  video view can take the mouse on macOS.
- **On Windows, put overlays inside `VideoView`.** Only deferred
  content appears above the video. `VideoView` does this for its
  children. A scrolling parent won't crop the video.
- Set `inactive_frame_interval: None` in `WindowOptions` to keep
  controls smooth while the window is unfocused.

A player can show video in one view at a time, in its own window.
Removing the view hides the video but leaves playback running.
Pause it if you want playback to stop while the view is hidden.

## GPUI Kit

[GPUI Kit](https://github.com/longbridge/gpui-kit) 1.2 uses the same
gpui. Enable its `gpui-fast` feature only on Windows.

Add the following entries to the matching dependency tables in
your `Cargo.toml`.

```toml
[target.'cfg(not(target_os = "windows"))'.dependencies]
gpui-kit = "1.2"

[target.'cfg(target_os = "windows")'.dependencies]
gpui-kit = { version = "1.2", default-features = false, features = ["gpui-fast", "component", "assets"] }
```

Use `cx.open_window`
instead of `gpui_kit::open_window` so you can set the background
of Kit's `Root` yourself.

Inside the window builder, wrap your view in a transparent root.

```rust
use gpui::{Styled, transparent_black};
use gpui_kit::base::Root;

cx.new(|cx| Root::new(view, window, cx).bg(transparent_black()))
```

Give your other panels their own backgrounds.

On Windows, Kit's sheets appear behind the video. Leave `VideoView`
out of the layout while an overlapping sheet is open. Dialogs work
above the video.

## Playback and HTTP sources

`load` accepts a file path, a URL or a `Source` with a start
position, HTTP headers and settings for that video.

**HTTP headers follow redirects.** If the server redirects to
another host, that host receives the headers too. Only send
credentials if you trust the redirect destinations.

mpv's own configuration, scripts and yt-dlp support are switched off.
Its log goes to the [`log`](https://docs.rs/log) crate under the target
`mpv`, without lines that contain a source's address or headers.

See the [crate documentation](src/lib.rs) for examples of loading
sources, handling events, selecting tracks and changing settings.

To browse the full API locally, run this from the repository.

```sh
cargo doc --no-deps --open
```

## Player example

[examples/player.rs](examples/player.rs) adds a seek bar, keyboard
controls, track selection and playback statistics.

```sh
cargo run --release --example player -- film.mkv
```

Pass `-` instead of a file to read the source from standard input.
This keeps a private URL out of the process list.

| Key | Action |
|---|---|
| `Space` | Play or pause |
| `Left`, `Right` | Seek backward or forward 10 seconds |
| `f` | Toggle fullscreen |
| `s` | Next subtitle track |
| `a` | Next audio track |
| `z`, `x` | Move subtitles earlier or later by 0.1 seconds |
| `i` | Toggle playback statistics |
| `q` | Quit |

To generate sample videos, install FFmpeg and run the following
from the repository in a POSIX shell.

```sh
scripts/make-test-media.sh
cargo run --release --example player -- media/hevc-2160p60.mkv
```

The script writes the files to `./media`.

## Tests

Run the tests that don't need libmpv or sample videos.

```sh
cargo test
```

For the full suite, install libmpv and FFmpeg. Generate just the
files the tests need, then include the ignored tests.

```sh
scripts/make-test-media.sh 40 tests
cargo test -- --include-ignored
```

The tests use a stand-in video surface. Run an example to check
the picture on your system.

## Licence

[Apache-2.0](LICENSE).

libmpv is loaded at runtime and isn't included in this repository.
Its licence is GPL or LGPL, depending on how it was built.

This project is not affiliated with Zed Industries or mpv.
