# Linux (Wayland) findings

Status: the subsurface route works on Hyprland with an NVIDIA GPU, without a
resize protocol. Other compositors in a session of their own are still open.

## Setup

| | |
|---|---|
| GPU, driver | NVIDIA RTX 4070 Ti SUPER, 620.85.02. An Intel iGPU is present and unused |
| Compositor | Hyprland 0.57.2, animations on, blur, rounding and shadows off |
| Display | 2560x1440 at 165 Hz, scale 1.25, SDR (HDR capable), VRR off |
| mpv | 0.42.0, client API 2.6, FFmpeg 9.1 |
| gpui | 0.3.0 |
| Rust | 1.100.1 |

## How it works

- gpui's window is transparent, and its root view paints no background. A second
  `wayland-client` connection object on gpui's display creates a subsurface
  below gpui's surface, with an empty input region and a `wp_viewport`.
- The surface gives the UI an element, as on macOS. Here it is an empty `canvas`
  that reports its bounds when it is painted.
- gpui's thread sets the position. The render thread owns EGL, mpv's render
  context and every commit of the video, with a swap interval of 0.
- The subsurface is always desynchronized. There is no resize protocol.
- No thread of our own reads Wayland events. gpui's loop reads the socket for
  every queue, and the render thread dispatches ours after each frame.
- mpv's `ADVANCED_CONTROL` is not used, which avoids its deadlock rules.

## Results on Hyprland

"Measured" means counted by the player, mpv, or the compositor's
presentation-time feedback. "Seen" means judged by eye.

| # | Test | Result |
|---|---|---|
| 1 | Steady playback, 30 s per file | Pass, measured: 0 or 1 of about 1,840 frames lost |
| 2 | Hardware decoding | Pass, measured: `nvdec` for every file, 10-bit included |
| 3 | Controls over the video | Pass, seen |
| 4 | 10 resizes in 6 s at 4K60 | Pass, measured: longest gap on screen 26 to 37 ms, tiled and floating, focused and unfocused. Resizing by hand showed no borders or gaps, seen |
| 5 | Fullscreen on and off | Pass, measured: longest gap on screen 22 to 27 ms. Hyprland focused the window each time, so unfocused is not covered |
| 6 | Display scaling | Pass at 1.25, seen. At 1, screenshots show sharp edges and no gap, and playback went on after the scale changed under it |
| 7 | Seek, audio and subtitle switching | Pass, seen for seeking and subtitles, and covered by an automated test |
| 8 | HTTPS URL that redirects | Pass, measured: a public URL with two redirects played, and three seeks landed |
| 9 | Quitting during playback | Pass: `SIGINT`, and three closes by the compositor, were all clean |
| 10 | Load at 4K60 | Measured: 3.5 to 4.5% of one CPU core, 850 to 908 MB resident. Whole system: 6% GPU, 11 to 25% decoder |

Per file, over about 30 s:

| File | mpv drops | Discarded | Longest gap on screen | CPU | Resident |
|---|---|---|---|---|---|
| H.264 1080p60 | 0 | 0 | 42 ms | 2.6% | 621 MB |
| H.264 2160p60 | 0 | 0 | 18 ms | 4.1% | 858 MB |
| HEVC 1080p60 | 0 | 0 | 24 ms | 4.2% | 554 MB |
| HEVC 2160p60 | 0 | 0 | 24 ms | 3.5% | 850 MB |
| HEVC 10-bit 2160p60 | 0 | 0 | 30 ms | 4.5% | 908 MB |
| H.264 1080p60, two audio tracks | 0 | 1 | 24 ms | 2.3% | 563 MB |

How it was measured:

- "Discarded" is what the compositor reported as never shown. The last frame of
  each run has no answer yet when the player quits, so it is not counted.
- `hyprctl` made the resizes, by 300 logical pixels every 0.6 s, with
  `GPUI_MPV_STRESS_TEST=external`. The player made the fullscreen changes.
- CPU is the process's own time over 27 s. GPU figures are the mean of nine
  `nvidia-smi` samples.

A streamed 4K Dolby Vision and HDR10+ film also played, tone-mapped to SDR, and
looked right by eye. That run had 7 of 706 frames discarded, with seeking in it.
The cause was not looked into.

**Hidden workspace:** the render thread kept running for 10 s while the window
was hidden, and playback resumed cleanly, seen. The compositor discards the
frames meanwhile, and the player still draws them, which is wasted work.

**Window effects,** checked in screenshots of a floating window, not by a person
watching: rounding clips the corners of the video, and opacity applies to the
video and the controls alike, with and without blur. No frames were discarded.
A shadow was on in one run, but was not visible enough to judge.

## sway

sway 1.12, nested in a Hyprland window: the same stress test had no discarded
frames and a longest gap of 30 ms. This only shows that it works. The timing
passes through Hyprland, and the output was too narrow for the full resizes.

## Shortcomings and workarounds

- **`gpui_platform` has no Linux window system by default.** Its `wayland`
  feature has to be enabled.
- **`on_app_quit` is too late to shut down when the compositor closes the
  window,** because gpui destroys its surface first. `on_window_closed` still
  runs before that, so the player shuts down there.
- **`Window::resize` does not ask the compositor.** gpui changes its own buffer
  even when the window is tiled. Read in gpui's source, not tested.

## Findings about the design

- The surface's shape from macOS, an element plus `stats` and `shut_down`, fits
  here unchanged.
- The planned resize protocol was not needed on this machine. It would add a
  bounded wait to gpui's thread. Without it, nothing guarantees that the video
  and gpui's content change size in the same frame.
- Shared code changed: the root view's background, the shutdown hook, and the
  statistics. **macOS needs tests 3, 4, 5 and 9 again.**

## Unknown

- Moving between displays, and how long the video pauses when the scale changes.
- How shadows look.
- GNOME, KDE, and sway in its own session.
- AMD and Intel GPUs, and VA-API.
- HDR output, and whether memory stays flat over a long playback.
