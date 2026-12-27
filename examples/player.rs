//! The PoC player: a window, controls and keys. The same on every OS.

#[cfg(target_os = "windows")]
extern crate gpui_fast as gpui;
#[cfg(target_os = "windows")]
extern crate gpui_platform_fast as gpui_platform;

// Windows does not use the render API so far.
#[cfg_attr(target_os = "windows", allow(dead_code))]
mod ffi;
mod player;
mod surface;

use gpui::{
    AnyElement, App, AsyncWindowContext, Bounds, Context, FocusHandle, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Task, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, canvas, deferred, div,
    prelude::*, px, relative, rgba, size,
};
use player::{Command, Player, Snapshot};
use std::{
    cell::{Cell, RefCell},
    process::ExitCode,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use surface::{Stats, Surface};

actions!(
    player,
    [
        TogglePause,
        SeekBack,
        SeekForward,
        ToggleFullscreen,
        NextSubtitle,
        NextAudio,
        ToggleStats,
        Quit
    ]
);

const SEEK_STEP: f64 = 10.;
const REFRESH_INTERVAL: Duration = Duration::from_millis(100);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// What has to be torn down, in order, before the process ends.
struct Playback {
    surface: Option<Surface>,
    player: Player,
}

type SharedPlayback = Rc<RefCell<Option<Playback>>>;

struct PlayerView {
    playback: SharedPlayback,
    state: Arc<Snapshot>,
    focus: FocusHandle,
    show_stats: bool,
    /// Where the seek bar was last laid out.
    seek_bar: Rc<Cell<Bounds<Pixels>>>,
    /// The position being dragged to, as a fraction of the duration.
    dragging: Option<f64>,
    _refresh: Task<()>,
    _stress_test: Option<Task<()>>,
}

impl PlayerView {
    fn new(playback: SharedPlayback, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                if INTERRUPTED.load(Ordering::Relaxed) {
                    cx.update(|cx| cx.quit());
                    break;
                }
                if this.update(cx, Self::refresh).is_err() {
                    break;
                }
            }
        });
        let stress_test = std::env::var_os("GPUI_MPV_STRESS_TEST").map(|_| {
            cx.spawn_in(window, async move |this, cx| {
                stress_test(this, cx).await.ok();
            })
        });
        Self {
            playback,
            state: Arc::default(),
            focus,
            show_stats: false,
            seek_bar: Rc::default(),
            dragging: None,
            _refresh: refresh,
            _stress_test: stress_test,
        }
    }

    /// Redraws only when the player has published a new snapshot.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.borrow();
        let Some(playback) = playback.as_ref() else {
            return;
        };
        let state = playback.player.snapshot();
        if !Arc::ptr_eq(&state, &self.state) {
            if state.error.is_some() && state.error != self.state.error {
                eprintln!("{}", error_text(&state));
            }
            self.state = state;
            cx.notify();
        }
    }

    fn send(&self, command: Command) {
        if let Some(playback) = self.playback.borrow().as_ref() {
            playback.player.send(command);
        }
    }

    fn toggle_stats(&mut self, _: &ToggleStats, _: &mut Window, cx: &mut Context<Self>) {
        self.show_stats = !self.show_stats;
        if self.show_stats {
            self.with_surface(Surface::reset_timing);
        }
        cx.notify();
    }

    fn with_surface<R>(&self, body: impl FnOnce(&Surface) -> R) -> Option<R> {
        let playback = self.playback.borrow();
        playback.as_ref()?.surface.as_ref().map(body)
    }

    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bar = self.seek_bar.get();
        if bar.size.width > px(0.) && self.state.duration.is_some() {
            let fraction = (x - bar.left()) / bar.size.width;
            self.dragging = Some(f64::from(fraction).clamp(0., 1.));
            cx.notify();
        }
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if let (Some(fraction), Some(duration)) = (self.dragging.take(), self.state.duration) {
            self.send(Command::SeekTo(fraction * duration));
            cx.notify();
        }
    }

    fn render_controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let duration = self.state.duration.unwrap_or(0.);
        let position = match self.dragging {
            Some(fraction) => fraction * duration,
            None => self.state.position.unwrap_or(0.),
        };
        div()
            .id("controls")
            // Keeps the mouse from reaching the video's native view.
            .occlude()
            .absolute()
            .left(px(24.))
            .right(px(24.))
            .bottom(px(24.))
            .p_3()
            .flex()
            .items_center()
            .gap_4()
            .rounded_lg()
            .bg(rgba(0x111827aa))
            .text_color(gpui::white())
            .child(
                div()
                    .id("play")
                    .w(px(64.))
                    .py_1()
                    .flex()
                    .justify_center()
                    .rounded_md()
                    .bg(rgba(0xffffff22))
                    .hover(|style| style.bg(rgba(0xffffff44)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, _| this.send(Command::TogglePause)))
                    .child(if self.state.paused { "Play" } else { "Pause" }),
            )
            .child(format_time(position))
            .child(self.render_seek_bar(position, duration, cx))
            .child(format_time(duration))
    }

    fn render_seek_bar(
        &self,
        position: f64,
        duration: f64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let played = if duration > 0. {
            (position / duration).clamp(0., 1.) as f32
        } else {
            0.
        };
        let bounds = self.seek_bar.clone();
        let view = cx.entity();
        div()
            .id("seek-bar")
            .relative()
            .flex_1()
            .h(px(24.))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag_to(event.position.x, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .bg(rgba(0xffffff33))
                    .child(
                        div()
                            .h_full()
                            .w(relative(played))
                            .rounded_full()
                            .bg(rgba(0x60a5faff)),
                    ),
            )
            .child(
                // Listens on the whole window, so that a drag can leave the bar.
                canvas(
                    move |laid_out, _, _| bounds.set(laid_out),
                    move |_, (), window, _| {
                        window.on_mouse_event({
                            let view = view.clone();
                            move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase.bubble() && view.read(cx).dragging.is_some() {
                                    view.update(cx, |this, cx| this.drag_to(event.position.x, cx));
                                }
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase.bubble() && event.button == MouseButton::Left {
                                view.update(cx, |this, cx| this.finish_drag(cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
    }

    fn render_stats(&self) -> impl IntoElement + use<> {
        let state = &self.state;
        let surface = self.with_surface(Surface::stats).unwrap_or_default();
        div()
            .absolute()
            .top(px(24.))
            .left(px(24.))
            .p_3()
            .rounded_lg()
            .bg(rgba(0x111827aa))
            .text_color(gpui::white())
            .text_sm()
            .children([
                state.mpv_version.clone(),
                format!(
                    "video: {} {}x{} at {} fps",
                    state.codec, state.width, state.height, state.fps
                ),
                format!("hwdec-current: {}", state.hwdec),
                format!(
                    "mpv dropped: {} vo, {} decoder",
                    state.vo_drops, state.decoder_drops
                ),
                format!(
                    "audio/video offset: {:.0} ms",
                    state.av_offset.unwrap_or(0.) * 1000.
                ),
                format!("drawn: {}, skipped: {}", surface.drawn, surface.skipped),
                format!(
                    "since opened: longest gap {} ms, slowest frame {} ms",
                    surface.longest_gap.as_millis(),
                    surface.slowest_frame.as_millis()
                ),
                format!(
                    "compositor: {} shown, {} discarded, longest gap {} ms",
                    surface.shown,
                    surface.discarded,
                    surface.longest_shown_gap.as_millis()
                ),
                format!("audio: {}", or_none(&state.audio)),
                format!("subtitles: {}", or_none(&state.subtitle)),
            ])
    }
}

impl Render for PlayerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let video = self.with_surface(Surface::element);
        let error = self.state.error.is_some().then(|| {
            div()
                .absolute()
                .top_1_2()
                .w_full()
                .flex()
                .justify_center()
                .text_color(gpui::white())
                .child(error_text(&self.state))
        });
        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TogglePause, _, _| this.send(Command::TogglePause)))
            .on_action(cx.listener(|this, _: &SeekBack, _, _| {
                this.send(Command::SeekBy(-SEEK_STEP));
            }))
            .on_action(cx.listener(|this, _: &SeekForward, _, _| {
                this.send(Command::SeekBy(SEEK_STEP));
            }))
            .on_action(cx.listener(|this, _: &NextSubtitle, _, _| {
                this.send(Command::NextSubtitle);
            }))
            .on_action(cx.listener(|this, _: &NextAudio, _, _| this.send(Command::NextAudio)))
            .on_action(cx.listener(Self::toggle_stats))
            .on_action(|_: &ToggleFullscreen, window, _| window.toggle_fullscreen())
            .on_action(|_: &Quit, _, cx| cx.quit())
            .size_full()
            .relative()
            // A background would hide a video that sits below gpui's content.
            .when(video.is_none(), |root| root.bg(gpui::black()))
            .children(video)
            .children(error.map(above_video))
            .children(self.show_stats.then(|| above_video(self.render_stats())))
            .child(above_video(self.render_controls(cx)))
    }
}

/// Draws over the video. On Windows, gpui-fast puts only deferred content there.
fn above_video(content: impl IntoElement) -> AnyElement {
    if cfg!(target_os = "windows") {
        deferred(content).into_any_element()
    } else {
        content.into_any_element()
    }
}

/// Resizes the window ten times in six seconds, then goes fullscreen and back,
/// and prints how frames were presented during each. The same on every OS.
async fn stress_test(
    view: WeakEntity<PlayerView>,
    cx: &mut AsyncWindowContext,
) -> anyhow::Result<()> {
    let wait =
        |cx: &AsyncWindowContext, ms| cx.background_executor().timer(Duration::from_millis(ms));
    let start = |view: &WeakEntity<PlayerView>, cx: &mut AsyncWindowContext| {
        view.update(cx, |view, _| {
            view.with_surface(|surface| {
                surface.reset_timing();
                surface.stats()
            })
            .unwrap_or_default()
        })
    };
    let report =
        |view: &WeakEntity<PlayerView>, cx: &mut AsyncWindowContext, name, before: Stats| {
            view.update_in(cx, |view, window, _| {
                let after = view.with_surface(Surface::stats).unwrap_or_default();
                eprintln!(
                    "{name}: {} drawn, {} skipped, longest gap {} ms, slowest frame {} ms, \
                 {} shown, {} discarded, longest gap on screen {} ms, window {} by {}, {}",
                    after.drawn - before.drawn,
                    after.skipped - before.skipped,
                    after.longest_gap.as_millis(),
                    after.slowest_frame.as_millis(),
                    after.shown - before.shown,
                    after.discarded - before.discarded,
                    after.longest_shown_gap.as_millis(),
                    window.bounds().size.width,
                    window.bounds().size.height,
                    if window.is_window_active() {
                        "focused"
                    } else {
                        "unfocused"
                    },
                );
            })
        };

    // On Wayland only the compositor can really resize a window, so there a
    // script does it, starting when it reads the line below.
    let external = std::env::var("GPUI_MPV_STRESS_TEST").is_ok_and(|value| value == "external");
    wait(cx, 4_000).await;
    let before = start(&view, cx)?;
    eprintln!("stress test: resizing");
    for step in 0..10 {
        let shrink = if step % 2 == 0 { 300. } else { 0. };
        if !external {
            cx.update(|window, _| window.resize(size(px(1280. - shrink), px(720. - shrink / 2.))))?;
        }
        wait(cx, 600).await;
    }
    report(&view, cx, "resize", before)?;

    let before = start(&view, cx)?;
    for _ in 0..2 {
        cx.update(|window, _| window.toggle_fullscreen())?;
        wait(cx, 2_500).await;
    }
    report(&view, cx, "fullscreen", before)
}

/// Never includes the source, which can be a secret URL.
fn error_text(state: &Snapshot) -> String {
    let error = state.error.as_deref().unwrap_or_default();
    match state.position {
        Some(position) => format!("Playback failed at {}: {error}", format_time(position)),
        None => format!("Playback failed: {error}"),
    }
}

fn or_none(text: &str) -> &str {
    if text.is_empty() { "none" } else { text }
}

/// `m:ss`, or `h:mm:ss` from one hour.
fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.) as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn shut_down(playback: &SharedPlayback) {
    let Some(playback) = playback.borrow_mut().take() else {
        return;
    };
    let state = playback.player.snapshot();
    eprintln!(
        "mpv: hwdec {}, dropped {} vo and {} decoder, at {:.1} s",
        or_none(&state.hwdec),
        or_none(&state.vo_drops),
        or_none(&state.decoder_drops),
        state.position.unwrap_or(0.),
    );
    // mpv requires its render context to be freed before the core.
    if let Some(surface) = playback.surface
        && !surface.shut_down(SHUTDOWN_TIMEOUT)
    {
        eprintln!("shutdown: the render thread did not stop in time");
        return;
    }
    if playback.player.shut_down(SHUTDOWN_TIMEOUT) {
        eprintln!("shutdown: clean");
    } else {
        eprintln!("shutdown: mpv did not stop in time");
    }
}

/// The source from the command line, or from standard input for `-`, which
/// keeps a secret URL out of the process list.
fn read_source() -> Option<String> {
    let mut args = std::env::args().skip(1);
    let (Some(source), None) = (args.next(), args.next()) else {
        return None;
    };
    if source != "-" {
        return Some(source);
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_string())
}

fn main() -> ExitCode {
    let Some(source) = read_source() else {
        eprintln!(
            "usage: gpui-mpv <file or URL>\n       gpui-mpv -   (reads it from standard input)"
        );
        return ExitCode::FAILURE;
    };
    let player = match Player::new(source) {
        Ok(player) => player,
        Err(error) => {
            eprintln!("error: {error:#}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed)) {
        eprintln!("Ctrl+C will not shut down cleanly: {error}");
    }

    gpui_platform::application().run(move |cx: &mut App| {
        let playback: SharedPlayback = Rc::new(RefCell::new(Some(Playback {
            surface: None,
            player,
        })));
        cx.on_app_quit({
            let playback = playback.clone();
            move |_| {
                shut_down(&playback);
                async {}
            }
        })
        .detach();
        cx.on_window_closed({
            let playback = playback.clone();
            move |cx, _| {
                // `on_app_quit` comes too late: gpui destroys the window first.
                shut_down(&playback);
                cx.quit();
            }
        })
        .detach();
        cx.bind_keys([
            KeyBinding::new("space", TogglePause, None),
            KeyBinding::new("left", SeekBack, None),
            KeyBinding::new("right", SeekForward, None),
            KeyBinding::new("f", ToggleFullscreen, None),
            KeyBinding::new("s", NextSubtitle, None),
            KeyBinding::new("a", NextAudio, None),
            KeyBinding::new("i", ToggleStats, None),
            KeyBinding::new("q", Quit, None),
        ]);

        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // Video plays on while the window is unfocused, and so must the
            // controls over it.
            inactive_frame_interval: None,
            // On Linux the video shows through the window. macOS cuts a hole.
            window_background: if cfg!(target_os = "linux") {
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Opaque
            },
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            if let Some(playback) = playback.borrow_mut().as_mut() {
                let (core, starter) = (playback.player.core(), playback.player.starter());
                match Surface::attach(core, starter, window, cx) {
                    Ok(surface) => playback.surface = Some(surface),
                    Err(error) => eprintln!("video: {error:#}"),
                }
            }
            cx.new(|cx| PlayerView::new(playback.clone(), window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("error: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::format_time;

    #[test]
    fn formats_times() {
        assert_eq!(format_time(0.), "0:00");
        assert_eq!(format_time(59.9), "0:59");
        assert_eq!(format_time(61.), "1:01");
        assert_eq!(format_time(3_725.), "1:02:05");
        assert_eq!(format_time(-1.), "0:00");
    }
}
