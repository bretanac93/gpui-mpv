use crate::{
    Player, TrackKind,
    gpui::{
        AnyElement, App, Entity, IntoElement, ParentElement, Refineable as _, RenderOnce,
        StyleRefinement, Styled, Window, black, div, prelude::FluentBuilder as _,
    },
};

/// The element that shows a [`Player`]'s video, with its children on top.
///
/// It fills its parent unless it is given a size. The video keeps its aspect
/// ratio inside it, with black bars around it.
///
/// ```no_run
/// # use gpui_mpv::{Player, VideoView, gpui::{self, prelude::*, *}};
/// # fn view(player: &Entity<Player>, controls: Div) -> impl IntoElement {
/// VideoView::new(player)
///     .h(px(400.))
///     .child(controls.absolute().bottom_4().occlude())
/// # }
/// ```
///
/// - Children are positioned within the view. Call `occlude` on those that take
///   the mouse, or on macOS the video takes it instead. To get clicks and mouse
///   moves on the video itself, add a child that covers it and occludes.
/// - Paint no background behind it. On Linux the video shows through the
///   window, so anything there would hide it.
/// - The video hides while no view of it is painted, and plays on. Only one
///   view can show it at a time, and only in the player's own window.
#[derive(IntoElement)]
pub struct VideoView {
    player: Entity<Player>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl VideoView {
    /// Shows the video of this player, which has to be in the same window.
    pub fn new(player: &Entity<Player>) -> Self {
        Self {
            player: player.clone(),
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }
}

impl Styled for VideoView {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for VideoView {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for VideoView {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let player = self.player.read(cx);
        let mut view = div()
            .relative()
            .size_full()
            .when(!player.shows_through_window(), |view| view.bg(black()))
            .children(player.surface_element(self.player.entity_id()));
        view.style().refine(&self.style);
        // mpv leaves the last frame up when a source has gone.
        let stale = player.state().selected_track(TrackKind::Video).is_none();
        if self.children.is_empty() && !stale {
            return view;
        }
        let overlay = div()
            .absolute()
            .inset_0()
            .when(stale, |overlay| overlay.bg(black()))
            .children(self.children);
        // On Windows, gpui-fast puts only deferred content above the video.
        #[cfg(target_os = "windows")]
        let overlay = crate::gpui::deferred(overlay);
        view.child(overlay)
    }
}
