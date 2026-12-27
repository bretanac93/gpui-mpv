# Windows findings

Status: route A works in a virtual machine without a GPU. That shows that the
design holds. **Performance, hardware decoding and real drivers are untested,**
so there is no verdict on Windows yet.

## Setup

| | |
|---|---|
| Machine | QEMU virtual machine, 12 cores, 16 GB, no GPU. Direct3D runs in software |
| OS | Windows 11, build 26200, 1280x800, scale 100% |
| mpv | Development build `v0.42.0-269-gafd386480`, client API 2.7 |
| gpui | `gpui-fast` 0.1.24 |
| Rust | 1.101.0 |

## How it works

- mpv makes a swapchain without a window (`d3d11-output-mode=composition`) and
  presents to it by itself, with `vo=gpu-next`.
- `display-swapchain` gives its address, which goes to `SetContent` on the
  visual that gpui-fast keeps between its base content and its deferred content.
- Each layout sets the visual's bounds, and `d3d11-composition-size` when the
  size changes. There is no render thread of our own.
- `force-window=yes` keeps the swapchain for as long as the player lives.
- Cargo gives gpui-fast another name on Windows, and `main.rs` renames it back.

## Results in the virtual machine

Judged from screenshots and the player's log, with mouse and key input sent to
the desktop. A person has not checked them.

| # | Test | Result |
|---|---|---|
| 1 | Steady playback | Not tested. Software rendering dropped many frames |
| 2 | Hardware decoding | Not tested, no GPU |
| 3 | Controls over the video | Pass: on top, translucent, and they take the mouse |
| 4 | Resizing | Correct size after single and quick resizes. Stalls and stretched frames in between not tested |
| 5 | Fullscreen on and off | Correct picture. Stalls not tested |
| 6 | Display scaling | Not tested |
| 7 | Seek, audio, subtitles | Seeking and subtitles work. No sound device, so audio is not tested |
| 8 | HTTPS URL that redirects | Not tested |
| 9 | Quitting during playback | Closing the window was clean each time. `Ctrl+C` not tested |
| 10 | Load at 4K60 | Not tested |

## Findings about the design

- Only deferred content shows above the video, so shared code now wraps the
  controls, stats and errors in `above_video`. It does nothing on other systems.
- The surface's shape, an element plus `stats` and `shut_down`, still fits.
  `stats` is empty here, because mpv presents by itself. PresentMon has to
  measure it.
- mpv owns the renderer here, but on macOS and Linux we do. Output options are
  therefore set per system.
- Release builds need `fxc.exe`, so they have to be made on Windows.
  `cargo check` works on Linux.

## Unknown

- Everything marked as not tested above.
- Recovery after the graphics device is lost. gpui-fast then makes a new visual,
  and the player does not yet attach the swapchain to it.
- Whether the video and the controls resize in the same frame.
- Route B, the Direct3D 11 render API. Route A has given no reason to try it.
- HDR. mpv can't read the display's HDR capabilities in this mode.
