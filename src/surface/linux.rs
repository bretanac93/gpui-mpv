//! Linux: mpv's OpenGL render API into a Wayland subsurface that sits below
//! gpui's transparent window.
//!
//! gpui's thread owns the subsurface's position. The render thread owns EGL,
//! mpv's render context and every commit of the video. The subsurface is
//! desynchronized, so video frames reach the screen without waiting for gpui.

use super::placement::{Owner, Placed, follow};
use crate::{
    Error, PresentationStats,
    mpv::{
        engine::{Core, Link},
        ffi::{self, OpenGlFbo, OpenGlInitParams, RenderContext, RenderParam},
        lock,
    },
    player::SHUTDOWN_TIMEOUT,
};
use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{
    App, Bounds, EntityId, Global, IntoElement, Pixels, Window, WindowBackgroundAppearance,
};
use khronos_egl as egl;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor, wl_region::WlRegion, wl_registry::WlRegistry,
        wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
    },
};
use wayland_egl::WlEglSurface;
use wayland_protocols::wp::{
    idle_inhibit::zv1::client::{
        zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
        zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
    },
    presentation_time::client::{
        wp_presentation::WpPresentation,
        wp_presentation_feedback::{self, WpPresentationFeedback},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

type Egl = egl::DynamicInstance<egl::EGL1_5>;

const EGL_PLATFORM_WAYLAND: egl::Enum = 0x31D8;

/// Areas this thin are layout leftovers. A zero-sized viewport would even be a
/// protocol error, which ends gpui's connection.
const HIDDEN_BELOW: i32 = 3;

/// How long a hidden video stays on screen. It has to outlast the gpui frame
/// that no longer has a hole for it, or the desktop would show for a moment.
const HIDE_DELAY: Duration = Duration::from_millis(100);

/// Where the video goes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Geometry {
    /// In logical pixels, relative to gpui's surface.
    position: (i32, i32),
    /// In logical pixels.
    size: (i32, i32),
    /// In physical pixels.
    buffer: (i32, i32),
}

impl Default for Geometry {
    fn default() -> Self {
        Self::HIDDEN
    }
}

impl Geometry {
    /// Rounds outward, so that no gap can open at the edges.
    fn new(bounds: Bounds<Pixels>, scale: f32) -> Self {
        let (left, top) = (
            f32::from(bounds.left()).floor(),
            f32::from(bounds.top()).floor(),
        );
        let (width, height) = (
            f32::from(bounds.right()).ceil() - left,
            f32::from(bounds.bottom()).ceil() - top,
        );
        Self {
            position: (left as i32, top as i32),
            size: (width as i32, height as i32),
            buffer: (
                (width * scale).round() as i32,
                (height * scale).round() as i32,
            ),
        }
    }

    /// Nowhere, and as the same place each time, so that hiding twice is one change.
    const HIDDEN: Self = Self {
        position: (0, 0),
        size: (0, 0),
        buffer: (0, 0),
    };

    fn is_hidden(&self) -> bool {
        self.size.0 < HIDDEN_BELOW || self.size.1 < HIDDEN_BELOW
    }
}

/// What the render thread has to look at when it wakes up.
#[derive(Default)]
struct Requests {
    frame: bool,
    stop: bool,
    geometry: Geometry,
    /// The render thread has let go of gpui's display.
    finished: bool,
}

#[derive(Default)]
struct Timing {
    stats: PresentationStats,
    last_drawn: Option<Instant>,
    /// When the last new frame reached the screen, on the compositor's clock.
    last_shown: Option<Duration>,
}

#[derive(Default)]
struct Shared {
    requests: Mutex<Requests>,
    requested: Condvar,
    /// The surface has content, if only black.
    showing: AtomicBool,
    timing: Mutex<Timing>,
}

impl Shared {
    fn request(&self, change: impl FnOnce(&mut Requests)) {
        change(&mut lock(&self.requests));
        self.requested.notify_all();
    }

    /// Waits for the render thread, however long it takes.
    fn finish(&self) {
        let is_running = |requests: &mut Requests| !requests.finished;
        let (requests, result) = self
            .requested
            .wait_timeout_while(lock(&self.requests), SHUTDOWN_TIMEOUT, is_running)
            .expect("no thread panics while it holds the lock");
        if result.timed_out() {
            log::error!("waiting for the graphics driver to finish a frame");
        }
        drop(
            self.requested
                .wait_while(requests, is_running)
                .expect("no thread panics while it holds the lock"),
        );
    }
}

/// What a render thread keeps for as long as it runs, which can be longer than
/// its surface exists.
struct RenderThread {
    shared: Arc<Shared>,
    link: Link,
}

/// Every render thread of the app.
#[derive(Default)]
struct RenderThreads(Vec<Weak<RenderThread>>);

impl Global for RenderThreads {}

impl RenderThreads {
    fn add(thread: &Arc<RenderThread>, cx: &mut App) {
        if !cx.has_global::<Self>() {
            // gpui disconnects its display after this.
            cx.on_app_quit(|cx| {
                cx.global::<Self>().finish();
                async {}
            })
            .detach();
        }
        let threads = &mut cx.default_global::<Self>().0;
        threads.retain(|thread| thread.strong_count() > 0);
        threads.push(Arc::downgrade(thread));
    }

    /// Stops all of them before it waits for any, or the others would play on
    /// behind one that is stuck.
    fn finish(&self) {
        let running: Vec<_> = self.0.iter().filter_map(Weak::upgrade).collect();
        for thread in &running {
            thread.link.silence();
            thread.shared.request(|requests| requests.stop = true);
        }
        running.iter().for_each(|thread| thread.shared.finish());
    }
}

/// Tells that the render thread is done, even if it panicked.
struct Finish {
    shared: Arc<Shared>,
    _finished: Sender<()>,
}

impl Drop for Finish {
    fn drop(&mut self) {
        self.shared.request(|requests| requests.finished = true);
    }
}

impl Timing {
    fn drawn(&mut self, started: Instant, is_new: bool) {
        let now = Instant::now();
        self.stats.slowest_frame = self.stats.slowest_frame.max(now - started);
        if !is_new {
            return;
        }
        self.stats.drawn += 1;
        if let Some(last) = self.last_drawn.replace(now)
            && now - last > self.stats.longest_gap
        {
            self.stats.longest_gap = now - last;
            self.stats.longest_gap_frame = self.stats.drawn;
        }
    }
}

/// Receives the Wayland events of our own queue.
struct Events(Arc<Shared>);

impl Dispatch<WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// The user data says whether the commit held a new frame, and not a redraw.
impl Dispatch<WpPresentationFeedback, bool> for Events {
    fn event(
        events: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        is_new: &bool,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if !is_new {
            return;
        }
        let mut timing = lock(&events.0.timing);
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                ..
            } => {
                let seconds = u64::from(tv_sec_hi) << 32 | u64::from(tv_sec_lo);
                let now = Duration::new(seconds, tv_nsec);
                timing.stats.shown += 1;
                if let Some(last) = timing.last_shown.replace(now) {
                    let gap = now.saturating_sub(last);
                    timing.stats.longest_shown_gap = timing.stats.longest_shown_gap.max(gap);
                }
            }
            wp_presentation_feedback::Event::Discarded => timing.stats.discarded += 1,
            _ => {}
        }
    }
}

delegate_noop!(Events: WlCompositor);
delegate_noop!(Events: WlSubcompositor);
delegate_noop!(Events: WlSubsurface);
delegate_noop!(Events: WlRegion);
delegate_noop!(Events: WpViewporter);
delegate_noop!(Events: WpViewport);
delegate_noop!(Events: ZwpIdleInhibitManagerV1);
delegate_noop!(Events: ZwpIdleInhibitorV1);
delegate_noop!(Events: ignore WlSurface);
delegate_noop!(Events: ignore WpPresentation);

/// The video's Wayland objects.
struct Video {
    connection: Connection,
    queue: EventQueue<Events>,
    /// gpui's.
    window: WlSurface,
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    presentation: WpPresentation,
    /// Not every compositor has it.
    idle: Option<ZwpIdleInhibitManagerV1>,
}

impl Video {
    /// # Safety
    ///
    /// `display` and `parent` must be gpui's live `wl_display` and `wl_surface`.
    /// The display must outlive the result.
    unsafe fn new(display: *mut c_void, parent: *mut c_void) -> Result<Self> {
        // SAFETY: The caller guarantees a live display that outlives this. A
        // foreign backend never closes it.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: The caller guarantees a live `wl_surface`.
        let parent = unsafe { ObjectId::from_ptr(WlSurface::interface(), parent.cast()) }?;
        let parent = WlSurface::from_id(&connection, parent)?;

        let (globals, queue) = registry_queue_init::<Events>(&connection)?;
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 4..=6, ())?;
        let subcompositor: WlSubcompositor = globals.bind(&handle, 1..=1, ())?;
        let viewporter: WpViewporter = globals.bind(&handle, 1..=1, ())?;
        let presentation: WpPresentation = globals.bind(&handle, 1..=1, ())?;

        let idle = globals.bind(&handle, 1..=1, ()).ok();
        if idle.is_none() {
            log::warn!("the compositor has no idle-inhibit protocol, so the display may turn off");
        }

        let surface = compositor.create_surface(&handle, ());
        let subsurface = subcompositor.get_subsurface(&surface, &parent, &handle, ());
        subsurface.place_below(&parent);
        subsurface.set_desync();
        // Leaves the mouse to gpui.
        let nothing = compositor.create_region(&handle, ());
        surface.set_input_region(Some(&nothing));
        nothing.destroy();
        let viewport = viewporter.get_viewport(&surface, &handle, ());
        viewporter.destroy();
        Ok(Self {
            connection,
            queue,
            window: parent,
            surface,
            subsurface,
            viewport,
            presentation,
            idle,
        })
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.subsurface.destroy();
        self.surface.destroy();
        self.presentation.destroy();
        if let Some(idle) = &self.idle {
            idle.destroy();
        }
        self.connection.flush().ok();
    }
}

/// An OpenGL context, and the surface that it draws into once there is one.
struct GlContext {
    egl: Egl,
    display: egl::Display,
    context: egl::Context,
    surface: Option<egl::Surface>,
}

/// An OpenGL context that draws into the video surface. The fields drop in
/// order: EGL's surface has to go before the window that it is for.
struct Gl {
    context: GlContext,
    window: WlEglSurface,
}

impl Gl {
    /// Makes the context current on this thread.
    ///
    /// # Safety
    ///
    /// `display` must be the live `wl_display` that `surface` belongs to, and
    /// both must outlive the result.
    unsafe fn new(display: *mut c_void, surface: &WlSurface, size: (i32, i32)) -> Result<Self> {
        // SAFETY: Loading the system's EGL library has no preconditions.
        let egl = unsafe { Egl::load_required() }.map_err(|e| anyhow!("no EGL 1.5: {e}"))?;
        // SAFETY: The caller guarantees a live `wl_display`.
        let display = unsafe {
            egl.get_platform_display(EGL_PLATFORM_WAYLAND, display, &[egl::ATTRIB_NONE])
        }?;
        egl.initialize(display)?;
        egl.bind_api(egl::OPENGL_API)?;

        let attributes = [
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_BIT,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::NONE,
        ];
        let mut configs = Vec::with_capacity(64);
        egl.choose_config(display, &attributes, &mut configs)?;
        // Exactly 8 bits and no alpha: EGL lists deeper formats first, and the
        // compositor would blend a surface that has an alpha channel.
        let has = |config, name, bits| {
            egl.get_config_attrib(display, config, name)
                .is_ok_and(|found| found == bits)
        };
        let config = configs
            .iter()
            .copied()
            .find(|&config| has(config, egl::RED_SIZE, 8) && has(config, egl::ALPHA_SIZE, 0))
            .context("EGL has no opaque 8-bit OpenGL format")?;
        let version = [
            egl::CONTEXT_MAJOR_VERSION,
            3,
            egl::CONTEXT_MINOR_VERSION,
            3,
            egl::NONE,
        ];
        let mut context = GlContext {
            context: egl.create_context(display, config, None, &version)?,
            egl,
            display,
            surface: None,
        };
        let egl = &context.egl;
        let window = WlEglSurface::new(surface.id(), size.0, size.1)?;
        // SAFETY: `window` is a live `wl_egl_window`, which is what the
        // Wayland platform expects. The EGL surface is destroyed first.
        let surface = unsafe {
            egl.create_platform_window_surface(
                display,
                config,
                window.ptr().cast_mut(),
                &[egl::ATTRIB_NONE],
            )
        }?;
        context.surface = Some(surface);
        // From here on, as only this drops the two in the right order.
        let gl = Self { context, window };
        let GlContext { egl, context, .. } = &gl.context;
        egl.make_current(display, Some(surface), Some(surface), Some(*context))?;
        // mpv paces the frames. Waiting for the compositor as well would stall
        // this thread whenever the window is out of view.
        egl.swap_interval(display, 0)?;
        Ok(gl)
    }

    fn swap_buffers(&self) -> Result<()> {
        let GlContext {
            egl,
            display,
            surface,
            ..
        } = &self.context;
        let surface = surface.context("the video has no EGL surface")?;
        Ok(egl.swap_buffers(*display, surface)?)
    }
}

impl Drop for GlContext {
    fn drop(&mut self) {
        // Errors are ignored during cleanup. The display is not terminated,
        // because EGL shares it with every other user of `wl_display`.
        self.egl.make_current(self.display, None, None, None).ok();
        if let Some(surface) = self.surface {
            self.egl.destroy_surface(self.display, surface).ok();
        }
        self.egl.destroy_context(self.display, self.context).ok();
        self.egl.release_thread().ok();
    }
}

unsafe extern "C" fn get_proc_address(egl: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `create_mpv_context` passes a live `Egl`, and mpv a
    // NUL-terminated name.
    let (egl, name) = unsafe { (&*egl.cast::<Egl>(), CStr::from_ptr(name)) };
    name.to_str()
        .ok()
        .and_then(|name| egl.get_proc_address(name))
        .map_or(ptr::null_mut(), |function| function as *mut c_void)
}

/// mpv's update callback. It must not call libmpv.
unsafe extern "C" fn frame_is_due(shared: *mut c_void) {
    // SAFETY: `Renderer` keeps the value alive for as long as the callback is set.
    let shared = unsafe { &*shared.cast::<Shared>() };
    shared.request(|requests| requests.frame = true);
}

/// mpv's render context. The fields drop in order: the context first, then EGL.
struct Renderer {
    mpv: MpvContext,
    gl: Gl,
}

struct MpvContext {
    core: Arc<Core>,
    context: *mut RenderContext,
    /// The update callback points to this.
    _shared: Arc<Shared>,
}

impl MpvContext {
    /// Needs `gl`'s context to be current, now and for every later use.
    fn new(core: Arc<Core>, gl: &Gl, wl_display: *mut c_void, shared: Arc<Shared>) -> Result<Self> {
        let mut init = OpenGlInitParams {
            get_proc_address,
            get_proc_address_ctx: ptr::from_ref(&gl.context.egl).cast_mut().cast(),
        };
        let mut params = [
            RenderParam {
                kind: ffi::RENDER_PARAM_API_TYPE,
                data: c"opengl".as_ptr().cast_mut().cast(),
            },
            RenderParam::new(ffi::RENDER_PARAM_OPENGL_INIT_PARAMS, &mut init),
            // VA-API needs it to share its frames with OpenGL.
            RenderParam {
                kind: ffi::RENDER_PARAM_WL_DISPLAY,
                data: wl_display,
            },
            RenderParam::END,
        ];
        let mut context = ptr::null_mut();
        // SAFETY: The handle is live and has no render context yet. mpv looks
        // functions up during this call only, while `gl` is borrowed.
        let status = unsafe {
            (core.api.render_context_create)(&mut context, core.handle, params.as_mut_ptr())
        };
        core.api
            .check(status)
            .context("mpv could not start its OpenGL renderer")?;
        // SAFETY: The context is live, and `_shared` outlives it.
        unsafe {
            (core.api.render_context_set_update_callback)(
                context,
                Some(frame_is_due),
                Arc::as_ptr(&shared).cast_mut().cast(),
            );
        }
        Ok(Self {
            core,
            context,
            _shared: shared,
        })
    }

    fn has_new_frame(&self) -> bool {
        // SAFETY: The context is live, and only the render thread uses it.
        let flags = unsafe { (self.core.api.render_context_update)(self.context) };
        flags & ffi::RENDER_UPDATE_FRAME != 0
    }

    fn render(&self, params: &mut [RenderParam]) {
        // SAFETY: As above. The callers end the list with `END`.
        unsafe { (self.core.api.render_context_render)(self.context, params.as_mut_ptr()) };
    }

    fn draw(&self, size: (i32, i32)) {
        let mut target = OpenGlFbo {
            fbo: 0,
            w: size.0,
            h: size.1,
            internal_format: 0,
        };
        let (mut flip, mut depth, mut block) = (1, 8 as c_int, 0 as c_int);
        self.render(&mut [
            RenderParam::new(ffi::RENDER_PARAM_OPENGL_FBO, &mut target),
            RenderParam::new::<c_int>(ffi::RENDER_PARAM_FLIP_Y, &mut flip),
            RenderParam::new(ffi::RENDER_PARAM_DEPTH, &mut depth),
            RenderParam::new(ffi::RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &mut block),
            RenderParam::END,
        ]);
    }

    /// Takes the frame without drawing it, which keeps mpv on time.
    fn skip(&self) {
        let mut skip: c_int = 1;
        self.render(&mut [
            RenderParam::new(ffi::RENDER_PARAM_SKIP_RENDERING, &mut skip),
            RenderParam::END,
        ]);
    }

    /// Without this, mpv holds the next frame back for up to 200 ms.
    fn report_swap(&self) {
        // SAFETY: As above.
        unsafe { (self.core.api.render_context_report_swap)(self.context) };
    }
}

impl Drop for MpvContext {
    fn drop(&mut self) {
        // SAFETY: The context is live and freed once. The OpenGL context is
        // still current, as `Renderer` drops it later.
        unsafe { (self.core.api.render_context_free)(self.context) };
    }
}

/// gpui's `wl_display`, for the render thread.
struct DisplayPointer(*mut c_void);

// SAFETY: libwayland's display is made for use from several threads. gpui
// disconnects it only after the app has quit, which waits for the render thread.
unsafe impl Send for DisplayPointer {}

/// The surface as gpui's elements see it.
struct Placement {
    shared: Arc<Shared>,
    subsurface: WlSubsurface,
}

impl Placed for Placement {
    fn place(&self, bounds: Bounds<Pixels>, window: &Window) {
        let geometry = Geometry::new(bounds, window.scale_factor());
        if lock(&self.shared.requests).geometry == geometry {
            return;
        }
        // Takes effect with gpui's next commit, which ends this frame.
        let (x, y) = geometry.position;
        self.subsurface.set_position(x, y);
        self.shared.request(|requests| requests.geometry = geometry);
    }

    fn hide(&self) {
        self.shared
            .request(|requests| requests.geometry = Geometry::HIDDEN);
    }
}

/// Asks the compositor to keep the display on, which it does only while the
/// video is visible.
struct Awake {
    manager: ZwpIdleInhibitManagerV1,
    surface: WlSurface,
    queue: QueueHandle<Events>,
    connection: Connection,
    inhibitor: Option<ZwpIdleInhibitorV1>,
}

impl Awake {
    fn set(&mut self, awake: bool) {
        if awake == self.inhibitor.is_some() {
            return;
        }
        match self.inhibitor.take() {
            Some(inhibitor) => inhibitor.destroy(),
            None => {
                let inhibitor = self
                    .manager
                    .create_inhibitor(&self.surface, &self.queue, ());
                self.inhibitor = Some(inhibitor);
            }
        }
        self.connection.flush().ok();
    }
}

pub struct Surface {
    awake: Option<Awake>,
    shared: Arc<Shared>,
    placement: Rc<Placement>,
    owner: Owner,
    finished: Receiver<()>,
}

impl Surface {
    pub fn attach(link: Link, window: &mut Window, cx: &mut App) -> Result<Self> {
        let handles = (
            HasDisplayHandle::display_handle(window)?.as_raw(),
            HasWindowHandle::window_handle(window)?.as_raw(),
        );
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(parent)) = handles else {
            bail!(Error::UnsupportedWindow("it is not a Wayland window"));
        };
        let display = DisplayPointer(display.display.as_ptr());
        let shared = Arc::new(Shared::default());
        // SAFETY: gpui just gave us both. The display stays connected until the
        // app has quit, which `RenderThreads` holds up for the render thread.
        let video = unsafe { Video::new(display.0, parent.surface.as_ptr()) }?;
        let subsurface = video.subsurface.clone();
        // The video is below the window, so the window has to let it through.
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);

        let awake = video.idle.clone().map(|manager| Awake {
            manager,
            // KDE takes no notice of a subsurface.
            surface: video.window.clone(),
            queue: video.queue.handle(),
            connection: video.connection.clone(),
            inhibitor: None,
        });

        // The window's size, until the first layout.
        let area = Bounds::new(Default::default(), window.viewport_size());
        let (width, height) = Geometry::new(area, window.scale_factor()).buffer;
        let size = (width.max(1), height.max(1));
        let (sender, finished) = mpsc::channel();
        let running = Arc::new(RenderThread {
            shared: shared.clone(),
            link,
        });
        RenderThreads::add(&running, cx);
        thread::Builder::new().name("mpv-render".into()).spawn({
            let finish = Finish {
                shared: shared.clone(),
                _finished: sender,
            };
            move || {
                let _finish = finish;
                let RenderThread { shared, link } = &*running;
                if let Err(error) = render(link, &display, video, shared, size) {
                    link.surface_failed(&error);
                }
            }
        })?;
        Ok(Self {
            awake,
            placement: Rc::new(Placement {
                shared: shared.clone(),
                subsurface,
            }),
            shared,
            owner: Owner::default(),
            finished,
        })
    }

    pub fn element(&self, id: EntityId) -> impl IntoElement + use<> {
        follow(id, &self.owner, self.placement.clone())
    }

    /// While there is no frame, the desktop would show there instead.
    pub fn shows_through_window(&self) -> bool {
        self.shared.showing.load(Ordering::Relaxed)
    }

    pub fn keep_awake(&mut self, awake: bool) {
        if let Some(control) = &mut self.awake {
            control.set(awake);
        }
    }

    pub fn stats(&self) -> PresentationStats {
        lock(&self.shared.timing).stats
    }

    /// Starts the longest gaps and the slowest frame over.
    pub fn reset_timing(&self) {
        let mut timing = lock(&self.shared.timing);
        timing.stats.longest_gap = Duration::ZERO;
        timing.stats.longest_gap_frame = 0;
        timing.stats.longest_shown_gap = Duration::ZERO;
        timing.stats.slowest_frame = Duration::ZERO;
        timing.last_drawn = None;
        timing.last_shown = None;
    }

    /// Stops the render thread. If that takes longer than `timeout`, returns what
    /// tells when it has finished.
    pub fn shut_down(mut self, timeout: Duration) -> Result<(), Receiver<()>> {
        // Before the window goes, which it belongs to.
        self.keep_awake(false);
        self.shared.request(|requests| requests.stop = true);
        match self.finished.recv_timeout(timeout) {
            Err(RecvTimeoutError::Timeout) => Err(self.finished),
            // Disconnected means that the thread is done.
            _ => Ok(()),
        }
    }
}

/// The render thread. `video` drops last, after EGL has let go of its surface.
fn render(
    link: &Link,
    display: &DisplayPointer,
    mut video: Video,
    shared: &Arc<Shared>,
    size: (i32, i32),
) -> Result<()> {
    let mut events = Events(shared.clone());
    let handle = video.queue.handle();

    // Before the first layout, as an app can wait for a source to load before it
    // shows the view.
    // SAFETY: gpui's display outlives this thread, and `video`, which owns the
    // surface, outlives `renderer`.
    let gl = unsafe { Gl::new(display.0, &video.surface, size) }?;
    let mpv = MpvContext::new(link.core(), &gl, display.0, shared.clone())?;
    let renderer = Renderer { mpv, gl };
    let Renderer { mpv, gl } = &renderer;
    link.surface_ready();

    let mut current = Geometry::HIDDEN;
    loop {
        let (frame, geometry) = {
            let requests = lock(&shared.requests);
            let mut requests = shared
                .requested
                .wait_while(requests, |r| !r.stop && !r.frame && r.geometry == current)
                .expect("no thread panics while it holds the lock");
            if requests.stop {
                break;
            }
            (std::mem::take(&mut requests.frame), requests.geometry)
        };
        let hidden = geometry.is_hidden();
        if hidden && !current.is_hidden() {
            // Cut short when the video is shown again, or has to stop.
            let requests = lock(&shared.requests);
            let (mut requests, _) = shared
                .requested
                .wait_timeout_while(requests, HIDE_DELAY, |requests| {
                    !requests.stop && requests.geometry == geometry
                })
                .expect("no thread panics while it holds the lock");
            if requests.geometry != geometry {
                requests.frame |= frame;
                continue;
            }
        }
        let resized = std::mem::replace(&mut current, geometry) != geometry;

        if resized && hidden {
            shared.showing.store(false, Ordering::Relaxed);
            link.surface_changed();
            video.surface.attach(None, 0, 0);
            video.surface.commit();
            video.connection.flush().ok();
        } else if resized {
            gl.window.resize(geometry.buffer.0, geometry.buffer.1, 0, 0);
            video
                .viewport
                .set_destination(geometry.size.0, geometry.size.1);
        }

        let is_new = frame && mpv.has_new_frame();
        if hidden {
            if is_new {
                mpv.skip();
                mpv.report_swap();
                lock(&shared.timing).stats.skipped += 1;
            }
            continue;
        }
        if !is_new && !resized {
            continue;
        }
        let started = Instant::now();
        mpv.draw(geometry.buffer);
        // Applies to the commit that the swap makes.
        video.presentation.feedback(&video.surface, &handle, is_new);
        gl.swap_buffers()?;
        if !shared.showing.swap(true, Ordering::Relaxed) {
            link.surface_changed();
        }
        if is_new {
            mpv.report_swap();
        }
        lock(&shared.timing).drawn(started, is_new);
        // gpui's event loop reads the socket for every queue, ours included.
        video.queue.dispatch_pending(&mut events)?;
    }

    drop(renderer);
    log::debug!("{:?}", lock(&shared.timing).stats);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpv::engine::Engine;
    use gpui::{bounds, point, px, size};

    #[test]
    fn the_video_covers_every_pixel_it_touches() {
        let area = bounds(point(px(10.4), px(20.)), size(px(99.8), px(50.5)));
        let geometry = Geometry::new(area, 1.5);
        assert_eq!(geometry.position, (10, 20));
        assert_eq!(geometry.size, (101, 51));
        assert_eq!(geometry.buffer, (152, 77));
        assert!(!geometry.is_hidden());
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn quitting_stops_every_player_and_waits() {
        let engines = [(); 2].map(|_| Engine::new(&[("ao".into(), "null".into())], None).unwrap());
        let running = engines.each_ref().map(|engine| {
            Arc::new(RenderThread {
                shared: Arc::default(),
                link: engine.link().clone(),
            })
        });
        let [stuck, other] = running.clone();
        let thread = thread::spawn(move || {
            // Here, so that a failure below doesn't leave the test waiting.
            let [stuck, finish] = [&stuck, &other].map(|thread| Finish {
                shared: thread.shared.clone(),
                _finished: mpsc::channel().0,
            });
            // The first one is stuck until the second one is silent.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !other.link.state().muted {
                assert!(Instant::now() < deadline, "it plays on");
                thread::sleep(Duration::from_millis(5));
            }
            assert!(lock(&other.shared.requests).stop);
            drop(finish);
            thread::sleep(Duration::from_millis(50));
            let now = Instant::now();
            drop(stuck);
            now
        });
        RenderThreads(running.iter().map(Arc::downgrade).collect()).finish();
        let end = Instant::now();
        assert!(end >= thread.join().unwrap(), "it did not wait");
    }

    #[test]
    fn leftovers_of_a_layout_are_hidden() {
        let area = |width, height| bounds(point(px(0.), px(0.)), size(px(width), px(height)));
        assert!(Geometry::new(area(100., 0.), 1.).is_hidden());
        assert!(Geometry::new(area(2., 100.), 1.).is_hidden());
        assert!(!Geometry::new(area(3., 3.), 1.).is_hidden());
        assert!(Geometry::HIDDEN.is_hidden());
    }
}
