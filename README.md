# gpui-mpv

Play video in [gpui](https://github.com/zed-industries/gpui) apps with
libmpv and draw your own controls on top.

![Example player with controls over a video](docs/player.jpg)

**Early days.** The API will change.

| System | Status |
|---|---|
| Linux | Wayland only. Tested on Hyprland with NVIDIA, and on GNOME and KDE in a virtual machine. |
| Windows | Works with gpui-fast. Some tests dropped frames while the PC was in use. |
| macOS | Tests pass in CI. The picture is still unchecked on a real Mac. |

## Requirements

You need the shared library from mpv 0.40 or later at runtime, or 0.42
on Windows. You can build without it.

- **Linux**: Install the package providing `libmpv.so.2` (`mpv` on Arch).
- **macOS**: `brew install mpv`
- **Windows**: Put `libmpv-2.dll` next to your executable.

Your app can also [bring its own](src/lib.rs). To try another one, set
`GPUI_MPV_LIBMPV` to its full path.

## Try it

From a checkout of this repository, pass a file path or video URL.

```sh
cargo run --release --example minimal -- film.mkv
```

## Usage

The crate isn't on crates.io yet. Add it from Git.

```toml
[dependencies]
gpui-mpv = { git = "https://github.com/bretanac93/gpui-mpv" }
```

Windows needs [gpui-fast](https://github.com/longbridge/gpui-fast)
instead of gpui. See [Cargo.toml](Cargo.toml) and the [examples](examples/)
for the dependencies and imports on each platform.

Open a player once and keep it in your view.

```rust
use gpui_mpv::{Player, VideoView};

let player = Player::open(window, cx)?;
player.read(cx).load("film.mkv")?;
```

In `render`, put your controls inside the video view.

```rust
VideoView::new(&self.player).child(controls)
```

- Leave the area behind the video transparent. On Linux, even the
  window background can hide it.
- Call `.occlude()` on interactive controls so they receive mouse
  events on macOS.
- On Windows, put overlays inside `VideoView` so they appear above
  the video.

See [examples/minimal.rs](examples/minimal.rs) for a complete app
and the [crate documentation](src/lib.rs) for the API.

## Licence

[Apache-2.0](LICENSE).

libmpv is loaded at runtime and isn't included in this repository.
Its licence is GPL or LGPL, depending on how it was built.

This project is not affiliated with Zed Industries or mpv.
