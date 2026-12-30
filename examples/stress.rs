//! Measures how frames reach the screen while the window resizes, and while it
//! goes fullscreen and back, on Linux and macOS: `cargo run --release --example stress -- film.mkv`

#[cfg(target_os = "windows")]
extern crate gpui_fast as gpui;
#[cfg(target_os = "windows")]
extern crate gpui_platform_fast as gpui_platform;

use gpui::{
    App, AsyncWindowContext, Bounds, Context, Entity, Window, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use gpui_mpv::{Player, VideoView};
use std::time::Duration;

struct Video {
    player: Entity<Player>,
}

impl Render for Video {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        VideoView::new(&self.player)
    }
}

async fn wait(cx: &AsyncWindowContext, milliseconds: u64) {
    let time = Duration::from_millis(milliseconds);
    cx.background_executor().timer(time).await;
}

async fn measure(player: &Entity<Player>, cx: &mut AsyncWindowContext) -> anyhow::Result<()> {
    // Until it plays, and then until the window has settled.
    let mut attempts = 0;
    while player.read_with(cx, |player, _| player.presentation_stats().drawn) == 0 {
        if let Some(error) = player.read_with(cx, |player, _| player.state().error.clone()) {
            return Err(error.into());
        }
        anyhow::ensure!(attempts < 100, "no frame was drawn within 20 seconds");
        attempts += 1;
        wait(cx, 200).await;
    }
    wait(cx, 3_000).await;
    for name in ["resize", "fullscreen"] {
        let before = player.read_with(cx, |player, _| {
            player.reset_presentation_timing();
            player.presentation_stats()
        });
        if name == "resize" {
            for step in 0..10 {
                let width = if step % 2 == 0 { 980. } else { 1280. };
                cx.update(|window, _| window.resize(size(px(width), px(width * 0.5625))))?;
                wait(cx, 600).await;
            }
        } else {
            for _ in 0..2 {
                cx.update(|window, _| window.toggle_fullscreen())?;
                wait(cx, 2_500).await;
            }
        }
        let after = player.read_with(cx, |player, _| player.presentation_stats());
        let state = player.read_with(cx, |player, _| player.state().clone());
        if let Some(error) = state.error {
            return Err(error.into());
        }
        anyhow::ensure!(after.drawn > before.drawn, "no frames were reported");
        println!(
            "{name}: {} drawn, {} skipped, longest gap {:?}, slowest frame {:?}, \
             {} shown, {} discarded, longest gap on screen {:?}",
            after.drawn - before.drawn,
            after.skipped - before.skipped,
            after.longest_gap,
            after.slowest_frame,
            after.shown - before.shown,
            after.discarded - before.discarded,
            after.longest_shown_gap,
        );
    }
    Ok(())
}

fn main() {
    let source = std::env::args_os()
        .nth(1)
        .expect("usage: stress <file or URL>");
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let player = Player::open(window, cx).expect("could not open the player");
            player
                .read(cx)
                .load(source)
                .expect("could not load the source");
            let measured = player.clone();
            window
                .spawn(cx, async move |cx| {
                    if let Err(error) = measure(&measured, cx).await {
                        eprintln!("could not measure: {error}");
                    }
                    cx.update(|_, cx| cx.quit()).ok();
                })
                .detach();
            cx.new(|_| Video { player })
        })
        .detach();
    });
}
