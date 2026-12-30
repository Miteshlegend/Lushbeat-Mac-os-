//! The window host: a GPUI application that owns the window, the input and the graphics-card presentation.
//! Lushbeat's own renderer draws every frame of the interface; GPUI puts that frame on screen through
//! DirectX 11 and feeds mouse, keyboard and file drops back to the app.

use crate::ui::{self, Key, KeyEvent};
use crate::{media, yt};
use gpui::{
    canvas, div, prelude::*, px, size, App, Bounds, Context, Corners, ExternalPaths, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, RenderImage, ScrollDelta, ScrollWheelEvent, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use image::{Frame, ImageBuffer, Rgba};
use rayon::prelude::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Host {
    app: ui::App,
    media: media::Media,
    focus: FocusHandle,
    /// The frame on screen, kept so an idle tick can show it again without redrawing.
    image: Option<Arc<RenderImage>>,
    /// Size of the drawing surface in physical pixels, and the display scale it was made for.
    surface: (u32, u32, f32),
    last: Instant,
    /// The pixels last sent to the graphics card.
    shown: Vec<u8>,
    next_frame: Instant,
    titlebar_done: bool,
    /// A one-shot redraw timer is already waiting.
    timer: bool,
}

impl Host {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (w, h, scale) = surface_of(window);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // a press interrupted by Alt+Tab must not fire on the way back
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.app.cancel_input();
            }
        })
        .detach();
        // Windows stops asking a minimized or hidden window to draw, but songs must still move on
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if this.update(cx, |host, cx| { host.background_tick(); cx.notify() }).is_err() {
                break;
            }
        })
        .detach();
        yt::log("display: gpui (DirectX 11)");
        Self {
            app: ui::App::new(w, h, scale),
            media: media::Media::new(),
            focus,
            image: None,
            surface: (w, h, scale),
            last: Instant::now(),
            shown: Vec::new(),
            next_frame: Instant::now(),
            titlebar_done: false,
            timer: false,
        }
    }

    fn media_keys(&mut self) {
        while let Some(key) = self.media.try_recv() {
            self.app.media_key(key);
        }
    }

    fn background_tick(&mut self) {
        self.media_keys();
        #[cfg(target_os = "macos")]
        self.media.sync(true, None, self.app.media_info());
        let now = Instant::now();
        if now.duration_since(self.last) > Duration::from_millis(200) {
            self.app.update((now - self.last).as_secs_f32().min(0.25));
            self.last = now;
        }
    }

    /// Input should be answered on the very next tick, not at the idle pace.
    fn wake(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if self.next_frame > now + Duration::from_millis(16) {
            self.next_frame = now;
        }
        cx.notify();
    }

    fn point(&self, p: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        (f32::from(p.x) * self.surface.2, f32::from(p.y) * self.surface.2)
    }

    /// Advances and redraws the app when its next frame is due.
    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hwnd = hwnd(window);
        #[cfg(target_os = "macos")]
        if !self.titlebar_done { mac::glass(window); }
        if !self.titlebar_done {
            self.titlebar_done = true;
            #[cfg(windows)]
            dark_titlebar(hwnd);
        }
        let surface = surface_of(window);
        let resized = surface != self.surface;
        if resized && surface.0 > 0 && surface.1 > 0 {
            self.surface = surface;
            self.app.resize(surface.0, surface.1, surface.2);
        }
        self.media_keys();
        // Every tick of the display while anything on screen moves: transitions, and the whole time a song
        // plays (lyrics, the artwork, the level bars). A frame rate capped below the display's own can only
        // land unevenly on its ticks, which is what made motion look choppy.
        let interval = if !window.is_window_active() {
            // behind another window
            Duration::from_micros(if self.app.playing { 33_333 } else { 100_000 })
        } else if self.app.busy() {
            // transitions, dragging, hovering: every tick of the display
            Duration::ZERO
        } else if self.app.player_open() {
            Duration::from_micros(if self.app.playing { 16_000 } else { 33_333 })
        } else {
            Duration::from_micros(if self.app.playing { 33_000 } else { 100_000 })
        };
        let now = Instant::now();
        self.media.sync(self.app.overlay_on(), hwnd, self.app.media_info());
        // a hair of slack: the display's ticks never land exactly on our cadence
        if !resized && self.image.is_some() && now + Duration::from_millis(2) < self.next_frame {
            return;
        }
        let next = self.next_frame + interval;
        self.next_frame = if next > now { next } else { now + interval };
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        self.app.update(dt);
        self.app.render();

        let (w, h) = (self.app.w, self.app.h);
        let src = self.app.cv.frame.data();
        if w == 0 || h == 0 || src.len() != (w * h * 4) as usize {
            return;
        }
        // a frame identical to the one on screen is not sent again
        if self.image.is_some() && !resized && self.shown == src {
            return;
        }
        self.shown.clear();
        self.shown.extend_from_slice(src);
        // the graphics card wants blue-green-red order
        let mut bgra = vec![0u8; src.len()];
        bgra.par_chunks_mut(w as usize * 4).zip(src.par_chunks(w as usize * 4)).for_each(|(d, s)| {
            for (d, s) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                // macOS: dark areas let the system glass through; bright text and art stay solid
                d[3] = if cfg!(target_os = "macos") { s[0].max(s[1]).max(s[2]).saturating_add(205) } else { 255 };
            }
        });
        let Some(buf) = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(w, h, bgra) else { return };
        let image = Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(buf)]));
        if let Some(old) = self.image.replace(image) {
            let _ = window.drop_image(old);
        }
    }
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // minimised, hidden or fully covered: draw nothing and ask for no frames
        if visible(window) {
            self.step(window, cx);
            let wait = self.next_frame.saturating_duration_since(Instant::now());
            if self.app.busy() || (self.app.playing && window.is_window_active()) {
                window.request_animation_frame();
            } else if !self.timer && (self.app.playing || window.is_window_active()) {
                // idle: sleep until the next frame is due instead of waking on every display tick
                self.timer = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait.max(Duration::from_millis(30))).await;
                    let _ = this.update(cx, |h, cx| { h.timer = false; cx.notify() });
                })
                .detach();
            }
        }
        let image = self.image.clone();
        let hand = self.app.hover.is_some();
        div()
            .id("lushbeat")
            .size_full()
            .when(cfg!(windows), |d| d.bg(gpui::black()))
            .track_focus(&self.focus)
            .when(hand, |d| d.cursor_pointer())
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let (x, y) = this.point(ev.position);
                this.app.mouse_move(x, y);
                this.wake(cx);
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !*inside {
                    this.app.mouse_move(-1.0, -1.0);
                    this.wake(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let (x, y) = this.point(ev.position);
                    this.app.mouse_move(x, y);
                    this.app.mouse_down();
                    this.wake(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.app.mouse_up();
                    this.wake(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.app.mouse_up();
                    this.wake(cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(l) => l.y * 80.0,
                    ScrollDelta::Pixels(p) => f32::from(p.y) * this.surface.2,
                };
                this.app.wheel(dy);
                this.wake(cx);
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                let key = match k.key.as_str() {
                    "escape" => Key::Escape,
                    "enter" => Key::Enter,
                    "backspace" => Key::Backspace,
                    "space" => Key::Space,
                    "left" => Key::Left,
                    "right" => Key::Right,
                    "up" => Key::Up,
                    "down" => Key::Down,
                    _ => Key::Other,
                };
                // shortcuts held with Ctrl or Alt are not typing
                let text = if k.modifiers.control || k.modifiers.alt || k.modifiers.platform { None } else { k.key_char.clone() };
                let event = KeyEvent { key, text };
                if !ev.is_held || this.app.repeats(&event) {
                    this.app.key(&event);
                    this.wake(cx);
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                for p in paths.paths() {
                    this.app.add_path(p.clone());
                }
                this.wake(cx);
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if let Some(image) = image {
                            let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
                        }
                    },
                )
                .size_full(),
            )
    }
}

/// The window's drawing area in physical pixels, and its display scale.
fn surface_of(window: &Window) -> (u32, u32, f32) {
    let scale = window.scale_factor();
    let v = window.viewport_size();
    ((f32::from(v.width) * scale).round() as u32, (f32::from(v.height) * scale).round() as u32, scale)
}

#[cfg(windows)]
fn visible(_: &Window) -> bool { true }

#[cfg(target_os = "macos")]
fn visible(window: &Window) -> bool { mac::visible(window) }

#[cfg(target_os = "macos")]
fn hwnd(_: &Window) -> Option<isize> { None }

#[cfg(target_os = "macos")]
fn alert(text: &str) { eprintln!("{text}"); }

#[cfg(target_os = "macos")]
mod mac {
    use gpui::Window;
    use objc::{class, msg_send, runtime::{Class, Object}, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect { x: f64, y: f64, w: f64, h: f64 }

    fn ns_window(window: &Window) -> Option<*mut Object> {
        let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
        let view = h.ns_view.as_ptr() as *mut Object;
        let w: *mut Object = unsafe { msg_send![view, window] };
        (!w.is_null()).then_some(w)
    }

    pub fn visible(window: &Window) -> bool {
        ns_window(window).map_or(true, |w| {
            let state: u64 = unsafe { msg_send![w, occlusionState] };
            state & 2 != 0
        })
    }

    /// Apple's Liquid Glass (macOS 26+) behind the interface; frosted vibrancy on older systems.
    pub fn glass(window: &Window) {
        let Some(w) = ns_window(window) else { return };
        unsafe {
            let dark: *mut Object = msg_send![class!(NSString), stringWithUTF8String: b"NSAppearanceNameDarkAqua\0".as_ptr()];
            let look: *mut Object = msg_send![class!(NSAppearance), appearanceNamed: dark];
            let _: () = msg_send![w, setAppearance: look];
            let content: *mut Object = msg_send![w, contentView];
            let frame: Rect = msg_send![content, bounds];
            let liquid = Class::get("NSGlassEffectView");
            let cls = liquid.unwrap_or(class!(NSVisualEffectView));
            let v: *mut Object = msg_send![cls, alloc];
            let v: *mut Object = msg_send![v, initWithFrame: frame];
            if liquid.is_none() {
                let _: () = msg_send![v, setMaterial: 13i64]; // HUD window
                let _: () = msg_send![v, setState: 0i64]; // follows window focus
            }
            let _: () = msg_send![v, setAutoresizingMask: 18u64];
            let _: () = msg_send![content, addSubview: v positioned: -1i64 relativeTo: std::ptr::null_mut::<Object>()];
            let _: () = msg_send![v, release];
        }
    }
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(windows)]
/// Lushbeat is a dark app whatever the system theme: ask Windows 10 (1809 and later) and 11 for a dark title bar.
fn dark_titlebar(hwnd: Option<isize>) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: isize, attr: u32, value: *const core::ffi::c_void, size: u32) -> i32;
    }
    let Some(hwnd) = hwnd else { return };
    let on: i32 = 1;
    unsafe {
        // 20 is the documented attribute; 19 is what Windows 10 builds before 2004 listen to
        if DwmSetWindowAttribute(hwnd, 20, &on as *const i32 as *const _, 4) != 0 {
            DwmSetWindowAttribute(hwnd, 19, &on as *const i32 as *const _, 4);
        }
    }
}

#[cfg(windows)]
/// A plain Windows message box, for the one case where the app has no window to speak through.
fn alert(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (t, c) = (wide(text), wide("Lushbeat"));
    unsafe {
        MessageBoxW(0, t.as_ptr(), c.as_ptr(), 0x10);
    }
}

pub fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Lushbeat".into()), ..Default::default() }),
            window_min_size: Some(size(px(900.0), px(600.0))),
            #[cfg(target_os = "macos")]
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let opening = cx.open_window(options, |window, cx| cx.new(|cx| Host::new(window, cx)));
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                // without a window there is nothing to show the problem in: leave it in the log and stop
                yt::log(&format!("window could not be opened: {e:#}"));
                alert(&format!("Lushbeat could not open its window.\n\n{e:#}\n\nUpdating the graphics driver usually fixes this."));
                let _ = cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
