//! A small player: a window, controls and keys. The same on every OS.
//!
//! `cargo run --release --example player -- film.mkv`, or `-` to read the source
//! from standard input, which keeps a private URL out of the process list.
//!
//! - `space`: play or pause. `left`, `right`: seek 10 seconds
//! - `s`, `a`: next subtitle, next audio track. `z`, `x`: subtitles earlier, later
//! - `f`: fullscreen. `i`: statistics. `q`: quit

#[cfg(target_os = "windows")]
extern crate gpui_fast as gpui;
#[cfg(target_os = "windows")]
extern crate gpui_platform_fast as gpui_platform;

use gpui::{
    App, AsyncWindowContext, Bounds, Context, Entity, FocusHandle, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Task, WeakEntity, Window, WindowBounds,
    WindowOptions, actions, canvas, div, prelude::*, px, relative, rgba, size,
};
use gpui_mpv::{
    PlaybackState, Player, PlayerEvent, PlayerOptions, PresentationStats, TrackKind, VideoView,
    Watch,
    settings::{MIXER_NAME, SUBTITLE_DELAY},
};
use std::{
    cell::Cell,
    ffi::OsString,
    process::ExitCode,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

actions!(
    player,
    [
        TogglePause,
        SeekBack,
        SeekForward,
        ToggleFullscreen,
        NextSubtitle,
        SubtitlesEarlier,
        SubtitlesLater,
        NextAudio,
        ToggleStats,
        Quit
    ]
);

const SEEK_STEP: f64 = 10.;
const DELAY_STEP: f64 = 0.1;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

struct PlayerView {
    player: Entity<Player>,
    focus: FocusHandle,
    show_stats: bool,
    /// Where the seek bar was last laid out.
    seek_bar: Rc<Cell<Bounds<Pixels>>>,
    /// The position being dragged to, as a fraction of the duration.
    dragging: Option<f64>,
    subtitle_delay: Watch<f64>,
    _stress_test: Option<Task<()>>,
}

impl PlayerView {
    fn new(player: Entity<Player>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.subscribe(&player, |_, _, event, _| match event {
            PlayerEvent::Failed { error, .. } => eprintln!("Playback failed: {error}"),
            PlayerEvent::Crashed(error) => eprintln!("The player crashed: {error}"),
            PlayerEvent::CommandFailed { command, error } => {
                eprintln!("mpv refused `{command}`: {error}");
            }
            _ => {}
        })
        .detach();
        let stress_test = std::env::var_os("GPUI_MPV_STRESS_TEST").map(|_| {
            cx.spawn_in(window, async move |this, cx| {
                stress_test(this, cx).await.ok();
            })
        });
        Self {
            subtitle_delay: player.read(cx).watch(SUBTITLE_DELAY),
            player,
            focus,
            show_stats: false,
            seek_bar: Rc::default(),
            dragging: None,
            _stress_test: stress_test,
        }
    }

    /// Selects the track after the selected one, and none after the last.
    fn next_track(&self, kind: TrackKind, cx: &App) {
        let player = self.player.read(cx);
        let state = player.state();
        let mut tracks = state.tracks_of(kind);
        let next = match state.selected_track(kind) {
            Some(_) => tracks.skip_while(|track| !track.selected).nth(1),
            None => tracks.next(),
        };
        match next {
            Some(track) => player.select_track(track),
            None => player.deselect_track(kind),
        }
    }

    fn delay_subtitles(&self, step: f64, cx: &App) {
        self.player.read(cx).adjust(SUBTITLE_DELAY, step);
    }

    fn toggle_stats(&mut self, _: &ToggleStats, _: &mut Window, cx: &mut Context<Self>) {
        self.show_stats = !self.show_stats;
        if self.show_stats {
            self.player.read(cx).reset_presentation_timing();
        }
        cx.notify();
    }

    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bar = self.seek_bar.get();
        if bar.size.width > px(0.) && self.player.read(cx).state().duration.is_some() {
            let fraction = (x - bar.left()) / bar.size.width;
            self.dragging = Some(f64::from(fraction).clamp(0., 1.));
            cx.notify();
        }
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(fraction) = self.dragging.take() {
            self.player.read(cx).seek_to_progress(fraction);
            cx.notify();
        }
    }

    fn render_controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.player.read(cx).state();
        let paused = state.paused;
        let duration = state.duration.unwrap_or(0.);
        let position = match self.dragging {
            Some(fraction) => fraction * duration,
            None => state.position.unwrap_or(0.),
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
                    .on_click(cx.listener(|this, _, _, cx| this.player.read(cx).toggle_pause()))
                    .child(if paused { "Play" } else { "Pause" }),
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

    fn render_stats(&self, cx: &App) -> impl IntoElement + use<> {
        let state = self.player.read(cx).state();
        let mpv = &state.diagnostics;
        let surface = self.player.read(cx).presentation_stats();
        let subtitle_delay = self.player.read(cx).get(&self.subtitle_delay).unwrap_or(0.);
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
                text(&mpv.mpv_version).to_string(),
                format!(
                    "video: {} {}x{} at {} fps",
                    text(&mpv.codec),
                    mpv.width.unwrap_or(0),
                    mpv.height.unwrap_or(0),
                    mpv.fps.unwrap_or(0.)
                ),
                format!("hwdec-current: {}", text(&mpv.hwdec)),
                format!(
                    "mpv dropped: {} vo, {} decoder",
                    mpv.vo_drops, mpv.decoder_drops
                ),
                format!(
                    "audio/video offset: {:.0} ms",
                    mpv.av_offset.unwrap_or(0.) * 1000.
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
                format!("audio: {}", selected(state, TrackKind::Audio)),
                format!(
                    "subtitles: {}, delayed by {subtitle_delay:.1} s",
                    selected(state, TrackKind::Subtitle)
                ),
            ])
    }
}

impl Render for PlayerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.player.read(cx).state();
        let error = error_text(state).map(|text| {
            div()
                .absolute()
                .top_1_2()
                .w_full()
                .flex()
                .justify_center()
                .text_color(gpui::white())
                .child(text)
        });
        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TogglePause, _, cx| {
                this.player.read(cx).toggle_pause();
            }))
            .on_action(cx.listener(|this, _: &SeekBack, _, cx| {
                this.player.read(cx).seek_by(-SEEK_STEP);
            }))
            .on_action(cx.listener(|this, _: &SeekForward, _, cx| {
                this.player.read(cx).seek_by(SEEK_STEP);
            }))
            .on_action(cx.listener(|this, _: &NextSubtitle, _, cx| {
                this.next_track(TrackKind::Subtitle, cx);
            }))
            .on_action(cx.listener(|this, _: &NextAudio, _, cx| {
                this.next_track(TrackKind::Audio, cx);
            }))
            .on_action(cx.listener(|this, _: &SubtitlesEarlier, _, cx| {
                this.delay_subtitles(-DELAY_STEP, cx);
            }))
            .on_action(cx.listener(|this, _: &SubtitlesLater, _, cx| {
                this.delay_subtitles(DELAY_STEP, cx);
            }))
            .on_action(cx.listener(Self::toggle_stats))
            .on_action(|_: &ToggleFullscreen, window, _| window.toggle_fullscreen())
            .on_action(|_: &Quit, _, cx| cx.quit())
            .size_full()
            .child(
                VideoView::new(&self.player)
                    .children(error)
                    .children(self.show_stats.then(|| self.render_stats(cx)))
                    .child(self.render_controls(cx)),
            )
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
        view.update(cx, |view, cx| {
            let player = view.player.read(cx);
            player.reset_presentation_timing();
            player.presentation_stats()
        })
    };
    let report = |view: &WeakEntity<PlayerView>,
                  cx: &mut AsyncWindowContext,
                  name,
                  before: PresentationStats| {
        view.update_in(cx, |view, window, cx| {
            let after = view.player.read(cx).presentation_stats();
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
fn error_text(state: &PlaybackState) -> Option<String> {
    let error = state.error.as_ref()?;
    Some(match state.position {
        Some(position) => format!("Playback failed at {}: {error}", format_time(position)),
        None => format!("Playback failed: {error}"),
    })
}

fn selected(state: &PlaybackState, kind: TrackKind) -> String {
    state
        .selected_track(kind)
        .map_or_else(|| "none".into(), ToString::to_string)
}

fn text(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or_default()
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

/// The source from the command line, or from standard input for `-`, which
/// keeps a secret URL out of the process list.
fn read_source() -> Option<OsString> {
    let mut args = std::env::args_os().skip(1);
    let (Some(source), None) = (args.next(), args.next()) else {
        return None;
    };
    if source != "-" {
        return Some(source);
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let line = line.trim();
    (!line.is_empty()).then(|| line.into())
}

fn main() -> ExitCode {
    let Some(source) = read_source() else {
        eprintln!("usage: player <file or URL>\n       player -   (reads it from standard input)");
        return ExitCode::FAILURE;
    };
    if let Err(error) = ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed)) {
        eprintln!("Ctrl+C will not shut down cleanly: {error}");
    }

    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.spawn(async |cx| {
            while !INTERRUPTED.load(Ordering::Relaxed) {
                let timer = cx.background_executor().timer(Duration::from_millis(100));
                timer.await;
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
        cx.bind_keys([
            KeyBinding::new("space", TogglePause, None),
            KeyBinding::new("left", SeekBack, None),
            KeyBinding::new("right", SeekForward, None),
            KeyBinding::new("f", ToggleFullscreen, None),
            KeyBinding::new("s", NextSubtitle, None),
            KeyBinding::new("z", SubtitlesEarlier, None),
            KeyBinding::new("x", SubtitlesLater, None),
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
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            let options = PlayerOptions::new().with(MIXER_NAME, "gpui-mpv example");
            let player = Player::open_with(options, window, cx).and_then(|player| {
                player.read(cx).load(source)?;
                Ok(player)
            });
            match player {
                Ok(player) => cx.new(|cx| PlayerView::new(player, window, cx)),
                Err(error) => {
                    eprintln!("error: {error}");
                    std::process::exit(1);
                }
            }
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
