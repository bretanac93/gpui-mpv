//! Windows: mpv's own swapchain in a DirectComposition visual that gpui-fast
//! keeps between its base content and its deferred content.
//!
//! mpv draws and presents by itself. This only hands its swapchain to the
//! visual and passes the size on.

use super::Stats;
use crate::player::{Command, Core, Starter};
use anyhow::{Result, anyhow};
use gpui::{App, Bounds, IntoElement, Pixels, Styled, Window, WindowCompositionSurface, canvas};
use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};
use windows::{
    Win32::Graphics::DirectComposition::IDCompositionVisual,
    core::{IUnknown, Interface},
};

pub struct Surface(Rc<Inner>);

struct Inner {
    surface: WindowCompositionSurface,
    player: Starter,
    size: Cell<(i32, i32)>,
    /// The swapchain that the visual shows.
    attached: Cell<Option<usize>>,
}

impl Surface {
    pub fn attach(_: Arc<Core>, player: Starter, window: &mut Window, _: &mut App) -> Result<Self> {
        let surface = window
            .enable_window_composition()?
            .create_native_surface()?;
        surface.platform_surface()?.set_visible(false)?;
        player.send(Command::Load);
        Ok(Self(Rc::new(Inner {
            surface,
            player,
            size: Cell::default(),
            attached: Cell::default(),
        })))
    }

    pub fn element(&self) -> impl IntoElement + use<> {
        let inner = self.0.clone();
        canvas(
            move |bounds, window, _| {
                if let Err(error) = inner.place(bounds, window.scale_factor()) {
                    eprintln!("video: {error:#}");
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// mpv presents by itself, so nothing is counted here.
    pub fn stats(&self) -> Stats {
        Stats::default()
    }

    pub fn reset_timing(&self) {}

    /// Lets go of the swapchain, so that mpv can destroy it.
    pub fn shut_down(self, _: Duration) -> bool {
        self.0.show(None).is_ok()
    }
}

impl Inner {
    fn place(&self, bounds: Bounds<Pixels>, scale: f32) -> Result<()> {
        let bounds = bounds.to_device_pixels(scale);
        self.surface.platform_surface()?.set_bounds(bounds)?;
        let size = (bounds.size.width.0, bounds.size.height.0);
        if size.0 > 0 && size.1 > 0 && self.size.replace(size) != size {
            self.player.send(Command::Resize(size.0, size.1));
        }
        let swapchain = self.player.swapchain().filter(|&address| address != 0);
        if swapchain.is_some() && swapchain != self.attached.get() {
            self.show(swapchain)?;
        }
        Ok(())
    }

    fn show(&self, swapchain: Option<usize>) -> Result<()> {
        let platform = self.surface.platform_surface()?;
        let visual = platform
            .platform_handle()?
            .downcast::<IUnknown>()
            .map_err(|_| anyhow!("gpui-fast gave no DirectComposition visual"))?
            .cast::<IDCompositionVisual>()?;
        let address = swapchain.unwrap_or_default() as *mut _;
        // SAFETY: mpv published the address of its live swapchain. It keeps it
        // while `force-window` is set, until the player quits, which is after
        // `shut_down`. The visual takes a reference of its own.
        unsafe { visual.SetContent(IUnknown::from_raw_borrowed(&address)) }?;
        self.attached.set(swapchain);
        // Also makes gpui-fast commit the change to the visual.
        platform.set_visible(swapchain.is_some())
    }
}
