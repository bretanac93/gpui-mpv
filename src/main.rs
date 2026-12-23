//! Smallest proof: mpv video in a native surface, below one gpui rectangle.

mod ffi;
mod player;
mod surface;

use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, Task, Window, WindowBounds, WindowOptions,
    actions, div, prelude::*, px, rgba, size,
};
use player::Player;
use std::{
    cell::RefCell,
    process::ExitCode,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use surface::Surface;

actions!(player, [Quit]);

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// What has to be torn down, in order, before the process ends.
struct Playback {
    surface: Option<Surface>,
    player: Player,
}

type SharedPlayback = Rc<RefCell<Option<Playback>>>;

struct Proof {
    playback: SharedPlayback,
    focus: FocusHandle,
    clicks: usize,
    _refresh: Task<()>,
}

impl Proof {
    fn new(playback: SharedPlayback, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let refresh = cx.spawn(async move |this, cx| {
            let mut ticks = 0_u32;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let interrupted = INTERRUPTED.load(Ordering::Relaxed);
                let updated = this.update(cx, |this, cx| {
                    if interrupted {
                        cx.quit();
                    }
                    if ticks.is_multiple_of(8) {
                        eprintln!("{}", this.status());
                    }
                    cx.notify();
                });
                if updated.is_err() || interrupted {
                    break;
                }
                ticks += 1;
            }
        });
        Self {
            playback,
            focus,
            clicks: 0,
            _refresh: refresh,
        }
    }

    fn status(&self) -> String {
        let playback = self.playback.borrow();
        let Some(playback) = playback.as_ref() else {
            return "closing".into();
        };
        let state = playback.player.snapshot();
        if let Some(error) = &state.error {
            return format!("error: {error}");
        }
        format!(
            "{} {}x{}  hwdec: {}  dropped: {} vo, {} decoder  at {} s",
            state.codec,
            state.width,
            state.height,
            state.hwdec,
            state.vo_drops,
            state.decoder_drops,
            state.position,
        )
    }
}

impl Render for Proof {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let video = self
            .playback
            .borrow()
            .as_ref()
            .and_then(|playback| playback.surface.as_ref())
            .map(Surface::element);
        div()
            .track_focus(&self.focus)
            .on_action(|_: &Quit, _, cx| cx.quit())
            .size_full()
            .relative()
            .children(video)
            .child(
                div()
                    .id("rectangle")
                    .occlude()
                    .absolute()
                    .left(px(40.))
                    .right(px(40.))
                    .bottom(px(40.))
                    .p_4()
                    .rounded_lg()
                    .bg(rgba(0x1e3a8a99))
                    .hover(|style| style.bg(rgba(0xb91c1c99)))
                    .text_color(gpui::white())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clicks += 1;
                        cx.notify();
                    }))
                    .child(format!("gpui rectangle, clicked {} times", self.clicks))
                    .child(self.status()),
            )
    }
}

fn shut_down(playback: &SharedPlayback) {
    let Some(playback) = playback.borrow_mut().take() else {
        return;
    };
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

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(source), None) = (args.next(), args.next()) else {
        eprintln!("usage: gpui-mpv <file or URL>");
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
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.bind_keys([KeyBinding::new("q", Quit, None)]);

        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            inactive_frame_interval: None,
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
            cx.new(|cx| Proof::new(playback.clone(), window, cx))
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
