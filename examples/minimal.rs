//! Minimal video player: `cargo run --release --example minimal -- film.mkv`

#[cfg(target_os = "windows")]
extern crate gpui_fast as gpui;
#[cfg(target_os = "windows")]
extern crate gpui_platform_fast as gpui_platform;

use gpui::{Context, Entity, Window, WindowOptions, div, prelude::*, rgb};
use gpui_mpv::{Player, VideoView};

struct Minimal {
    player: Entity<Player>,
}

impl Render for Minimal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.player.read(cx).state();
        let label = match (&state.error, state.paused) {
            (Some(error), _) => format!("Playback failed: {error}"),
            (None, true) => "Play".into(),
            (None, false) => "Pause".into(),
        };
        let button = div()
            .id("play")
            .absolute()
            .bottom_4()
            .left_4()
            .p_2()
            .rounded_md()
            .bg(rgb(0xffffff))
            // Keeps the mouse from reaching the video.
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| this.player.read(cx).toggle_pause()))
            .child(label);
        VideoView::new(&self.player).child(button)
    }
}

fn main() {
    let source = std::env::args_os()
        .nth(1)
        .expect("usage: minimal <file or URL>");
    gpui_platform::application().run(move |cx| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.open_window(WindowOptions::default(), |window, cx| {
            let player = Player::open(window, cx).unwrap_or_else(|error| panic!("{error}"));
            player
                .read(cx)
                .load(source)
                .expect("could not load the source");
            cx.new(|_| Minimal { player })
        })
        .detach();
    });
}
