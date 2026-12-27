# Windows findings

Status: route A works on a real PC, with hardware decoding. One problem is open:
**video frames were lost, for up to 2 seconds, in runs where the mouse or
keyboard was used.** Several checks by eye were not made.

## Setup

| | Virtual machine | PC |
|---|---|---|
| Used for | Building, stacking, input, sizes | Speed, decoding, load |
| GPU, driver | None, Direct3D in software | NVIDIA RTX 4070 Ti SUPER, 32.0.16.1088. An Intel iGPU is present |
| Display | 1280x800, scale 100% | 2560x1440 at 164 Hz. Scale and HDR state not recorded |

Both ran Windows 11 build 26200, the same mpv development build
(`v0.42.0-269-gafd386480`, client API 2.7), `gpui-fast` 0.1.24 and Rust 1.101.0.

## How it works

- mpv makes a swapchain without a window (`d3d11-output-mode=composition`) and
  presents to it by itself, with `vo=gpu-next`.
- `display-swapchain` gives its address, which goes to `SetContent` on the
  visual that gpui-fast keeps between its base content and its deferred content.
- Each layout sets the visual's bounds, and `d3d11-composition-size` when the
  size changes. There is no render thread of our own.
- `force-window=yes` keeps the swapchain for as long as the player lives.
- Cargo gives gpui-fast another name on Windows, and `main.rs` renames it back.

## Results

"Measured" means counted by PresentMon 2.6.1, mpv or Windows on the PC.
"Screenshot" means checked in screenshots of the virtual machine. A person who
used the player on the PC noticed nothing wrong, but did not go through the
checks one by one.

| # | Test | Result |
|---|---|---|
| 1 | Steady playback, 30 s per file | **Not a clean pass**, measured: 4 of 6 files under 1% lost. The other two lost 4.3% and 21.6%, and had input during the run. See below |
| 2 | Hardware decoding | Pass, measured: `d3d11va` for every test file, 10-bit included |
| 3 | Controls over the video | Pass, screenshot: on top, translucent, and they take the mouse |
| 4 | 10 resizes in 6 s at 4K60 | Pass for stalls, measured: longest gap on screen 97 ms, against a limit of 100 ms. Sizes are right afterwards, screenshot. Stretched frames in between, and unfocused, not covered |
| 5 | Fullscreen on and off | Pass for stalls, measured: longest gap on screen 79 ms. Unfocused not covered |
| 6 | Display scaling | **Not tested** |
| 7 | Seek, audio, subtitles | Seeking and subtitles work, screenshot. Audio switching not confirmed |
| 8 | HTTPS URL that redirects | Playback passes, measured. Seeking in it not tested |
| 9 | Quitting during playback | Closing the window was clean in all 9 runs. `Ctrl+C` not confirmed |
| 10 | Load at 4K60 HEVC | Measured: 4.2% of one CPU core, 412 MB resident, 11% decoder |

Per file, on the PC, from 4 s after the start:

| File | mpv drops | Not shown | Longest gap on screen | CPU | Input during the run |
|---|---|---|---|---|---|
| H.264 1080p60 | 0 | 14 of 1,743 | 249 ms | 6.6% | Yes |
| H.264 2160p60 | 0 | 72 of 1,692 | 479 ms | 4.5% | Yes |
| HEVC 1080p60 | 0 | 0 of 1,695 | 18 ms | 6.1% | None |
| HEVC 2160p60 | 0 | 1 of 1,692 | 30 ms | 4.2% | A little |
| HEVC 10-bit 2160p60 | 0 | 367 of 1,696 | 2,141 ms | 21.2% | The most |
| H.264 1080p60, two audio tracks | 0 | 2 of 1,716 | 30 ms | 2.5% | At the start |

## Open problem: frames lost during input

- Every gap over 100 ms came while the PC was being used and the interface was
  redrawing 70 to 350 times per second, instead of 6 to 10.
- mpv kept presenting 60 frames per second through nearly all of it. One 300 ms
  pause in mpv, in the H.264 2160p60 run, may be a seek. The rest was lost
  between mpv and the screen.
- During the gaps Windows was switching the video between its own hardware plane
  and ordinary composition. The 10-bit run switched 197 times.
- That run also kept losing 5 to 11 frames per second for 9 s after the input
  stopped, which this does not explain.

The likely cause is that mouse movement makes gpui redraw, and those redraws
disturb the video. **This is not proven:** the input was not recorded in detail,
and PresentMon may count wrongly while Windows switches between the two ways.
A repeat with scripted mouse movement would settle it. If it is confirmed, first
try limiting how often the interface redraws, then route B.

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

- The open problem above, and everything marked as not tested or not confirmed.
- Unfocused resizing. The script's helper window did not take the focus.
- Recovery after the graphics device is lost. The library attaches the swapchain
  to gpui-fast's new visual, but that has not been tried, nor how mpv reacts.
- Whether the video and the controls resize in the same frame.
- Route B, the Direct3D 11 render API, which was not tried.
- AMD and Intel GPUs, and memory over a long playback.
- HDR. mpv can't read the display's HDR capabilities in this mode.
