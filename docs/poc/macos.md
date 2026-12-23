# macOS findings

Status: route A (OpenGL) works, with one limit: native fullscreen misses its
target. Route B (`gpu-next` through MoltenVK) has not been tried.

## Setup

| | |
|---|---|
| Machine | Apple M2 Pro, 32 GB |
| OS | macOS 27.2.1 |
| Displays | Built-in XDR (2x scale), external 2560x1440 at 144 Hz (1x scale) |
| mpv | 0.42.0 from Homebrew, client API 2.6, FFmpeg 9.1 |
| gpui | 0.3.0 |
| Rust | 1.100.1 |

HDR state was not recorded.

## How it works

- gpui's `NativeView` keeps an `NSView` below gpui's content and clears gpui's
  own pixels above it. The window does not need to be transparent.
- The view hosts a `CAOpenGLLayer`. mpv's OpenGL render API draws into it.
- A render thread shows each new frame. When the layer changes size, Core
  Animation draws on the main thread instead, so that the new size and its
  first frame appear together.
- One other thread makes all ordinary libmpv calls and publishes snapshots.
- libmpv is loaded at runtime through a small hand-written FFI. The `libmpv2`
  crate (7.0.1) was not used: it is LGPL-2.1, it links at build time, and its
  framebuffer struct lacks a field that mpv reads.

## Results for route A

"Measured" means counted by the player or mpv. "Seen" means judged by eye.

| # | Test | Result |
|---|---|---|
| 1 | Steady playback, 30 s per file | Pass, measured: 0 or 1 of about 1,900 frames lost |
| 2 | Hardware decoding | Pass, measured: `videotoolbox` for every file, 10-bit included |
| 3 | Controls over the video | Pass, seen |
| 4 | 10 resizes in 6 s at 4K60 | Pass, measured: longest gap 29 to 38 ms, focused and unfocused. Resizing by hand also looked right |
| 5 | Fullscreen on and off | **Fail**, measured: 316 to 344 ms without a new frame each way. It looked fine by eye, and audio and video stay in sync |
| 6 | Display scaling | Pass, seen: sharp on the 1x and 2x displays. macOS has no fractional window scale to test |
| 7 | Seek, audio and subtitle switching | Pass, seen, and covered by an automated test |
| 8 | HTTPS URL that redirects | Pass in parts: HTTPS playback and seeking, seen; an HTTP redirect, measured. The HTTPS URL that was tried did not redirect |
| 9 | Quitting during playback | Pass for closing the window and for `SIGINT`: clean every time |
| 10 | Load at 4K60 | Measured: 46 to 53% of one CPU core, 430 MB resident, 29 to 41% GPU for the whole system |

Per file, over about 31 s:

| File | mpv drops | Skipped | Longest gap |
|---|---|---|---|
| H.264 1080p60 | 0 | 0 | 38 ms |
| HEVC 1080p60 | 1 | 0 | 45 ms |
| H.264 2160p60 | 0 | 0 | 80 ms |
| HEVC 2160p60 | 0 | 0 | 32 ms |
| HEVC 10-bit 2160p60 | 0 | 0 | 31 ms |

How it was measured:

- Drops come from mpv's `frame-drop-count` and `decoder-frame-drop-count`.
- "Skipped" frames are ones that Core Animation never asked for. "Gap" is the
  time between two new frames being drawn. Neither proves that a frame reached
  the screen: macOS gives no such feedback here.
- The resizes were made by the program. They are not the same as a live drag.
- A self-signed certificate was refused by the player. mpv's own command line,
  using the same library, refused it with `tls-verify=yes` and accepted it with
  `tls-verify=no`.

Run test 4 and 5 with `GPUI_MPV_STRESS_TEST=1`.

## Shortcomings and workarounds

- **Every new frame must be reported with `mpv_render_context_report_swap`,**
  including one that a resize draws on the main thread. mpv otherwise waits up
  to 200 ms before it sends another. Before this was fixed, resizing caused
  gaps of about 330 ms and 26 to 88 dropped frames per run.
- **Native fullscreen stops new frames for about a third of a second** each
  way, because Core Animation does not ask for any during the animation. Audio
  and video stay in sync: mpv's `avsync` stayed within about 5 ms throughout.
- **gpui's borderless `toggle_simple_fullscreen` is not a safe replacement.** It
  avoids the freeze, with gaps of 41 to 49 ms. But to a tiling window manager
  the window is still an ordinary one: AeroSpace moved the enlarged window back
  to its tile's corner, so its right and bottom edges were off the screen. The
  player keeps native fullscreen. A library should leave the choice to the app.
- gpui needs Xcode's separately installed Metal toolchain. Its
  `runtime_shaders` feature avoids that.

## Findings about the design

- gpui owns the view's position, so the surface hands the UI an element. A
  shared "set bounds" function would do nothing here.
- `NativeView` takes the mouse wherever nothing blocks it, so controls have to
  call `occlude`.

## Unknown

- One early run had a single 875 ms gap, and another a 133 ms gap. Both were
  before the fix above, and neither has come back, but the cause was not proven.
- Whether memory stays flat over a long playback.
- HDR. The layer uses 8-bit buffers. mpv's own macOS layer has a 16-bit float
  mode, which has not been tried here.
- Whether OpenGL, which Apple has deprecated, will stay available.
