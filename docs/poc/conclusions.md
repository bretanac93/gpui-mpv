# Conclusions

**Build the library as planned.** Video on a native surface below gpui's content
works on all three systems, with hardware decoding on each. Windows has one open
problem that should be settled before its support is called ready.

The details are in the [macOS](macos.md), [Linux](linux.md) and
[Windows](windows.md) findings. Each system was tried on one GPU only.

## Results

| # | Test | macOS | Linux (Hyprland) | Windows |
|---|---|---|---|---|
| 1 | Steady playback | Pass | Pass | **Open:** up to 21.6% lost in runs with input, 0 to 0.1% in the rest |
| 2 | Hardware decoding | Pass | Pass | Pass |
| 3 | Controls over the video | Pass * | Pass | Pass, in a virtual machine |
| 4 | Resizing, longest gap | Pass, 38 ms * | Pass, 37 ms | Pass, 97 ms. Unfocused not covered |
| 5 | Fullscreen, longest gap | **Fail**, 344 ms * | Pass, 27 ms | Pass, 79 ms |
| 6 | Display scaling | Pass, 1x and 2x | Pass, 1 and 1.25 | Not tested |
| 7 | Seek, audio, subtitles | Pass | Pass | Seek and subtitles pass, audio not confirmed |
| 8 | HTTPS with a redirect | Pass in parts | Pass | Plays, seeking not tested |
| 9 | Quitting | Pass * | Pass | Window close passes, `Ctrl+C` not confirmed |
| 10 | CPU at 4K60, of one core | 46 to 53% | 3.5 to 4.5% | 4.2% for HEVC |

\* Shared code changed after this was measured, so it needs another run.

The gaps are not measured the same way. macOS counts frames drawn; Linux and
Windows count frames that reached the screen.

## Verdict per system

- **macOS: works, with a limit.** Native fullscreen stops new frames for a third
  of a second each way. Audio stays in sync, and it looked fine by eye.
- **Linux: works** on Hyprland with NVIDIA. GNOME, KDE, AMD and Intel are untested.
- **Windows: works, with limits.** Frames were lost while the PC was being used,
  probably because gpui's redraws disturb the video. The cause is not proven,
  and nobody confirmed the picture by eye.

## Approach per system

| | Where the video goes | Who presents |
|---|---|---|
| macOS | `CAOpenGLLayer` in gpui's `NativeView` | We do, through mpv's OpenGL render API |
| Linux | Wayland subsurface below gpui's surface | We do, through mpv's OpenGL render API |
| Windows | DirectComposition visual from gpui-fast | mpv does, into its own swapchain |

**One shared design holds.** On each system the surface gives the UI an element,
plus `stats` and `shut_down`. Three things differ and should stay visible:

- mpv's output options are set per system.
- On Windows, controls have to be drawn as deferred content.
- On Windows we can't count frames ourselves, because mpv presents them.

## Changes needed in mpv and gpui

- **mpv: none.** The library needs 0.42 or later.
- **gpui on macOS and Linux: none.**
- **gpui on Windows:** official gpui has no way to put a surface below its
  content. gpui-fast is a fork that does. The lasting fix is an upstream proposal
  for the same feature. No patch of our own is needed meanwhile.

**gpui-fast is needed only on Windows.** The cost is that a Windows app must use
it in place of official gpui, renamed in Cargo. It is pinned to an exact version,
because a fork can fall behind or change.

## HDR

Nothing found so far blocks it, and nothing was tested.

- **Windows:** mpv can't read the display's HDR capabilities in this mode, so the
  library would have to read them and pass them on.
- **Linux:** the video has its own surface, so it could carry its own colour
  description. That also needs a 10-bit or float buffer.
- **macOS:** try the 16-bit float layer first. The alternative is `gpu-next`
  through MoltenVK, also untried.

## A separate surface crate

**Not yet.** The macOS surface is built on gpui's `NativeView` and the Windows one
on gpui-fast's visual, so a crate that knows nothing about gpui would hold little
more than the Linux code. The libmpv bindings and the player already know nothing
about gpui. Keeping them that way makes a later split cheap.

## Before calling the library ready

1. Repeat steady playback on Windows with scripted mouse movement. If frames are
   lost, limit how often the interface redraws, then try route B.
2. Finish the Windows checks: by eye, scaling, audio and `Ctrl+C`.
3. Attach the video again after Windows loses the graphics device.
4. Run tests 3, 4, 5 and 9 again on macOS.
5. Try GNOME, KDE, and AMD or Intel GPUs.
6. Decide how apps get libmpv. Whether a build is GPL or LGPL matters to
   closed-source apps.
