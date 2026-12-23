//! Native synchronous macOS titlebar dragging and double-click zoom.
//!
//! Tauri's default `drag.js` sends `mousedown` through `WKWebView` -> JS -> IPC
//! -> Rust -> `tao::Window::drag_window()` -> `[NSApp currentEvent]`. That async
//! hop takes ~15-40 ms, causing unfocused or fast drags to drop or stall, and
//! `drag.js` requires zero pointer jitter for double-click maximize.
//!
//! Furthermore, `AppKit`'s `-[NSWindow performWindowDragWithEvent:]` delegates
//! to `SkyLight` window dragging which polls physical mouse-button state and
//! aborts immediately under macOS Three-Finger Drag (`TrackpadThreeFingerDrag`).
//!
//! Instead, this module installs an `AppKit` local event monitor for
//! `LeftMouseDown | LeftMouseDragged | LeftMouseUp` and drives window movement
//! synchronously via `setFrameOrigin` from global `NSEvent::mouseLocation()`
//! deltas. This works identically at `t = 0 ms` for physical click-and-drag,
//! Three-Finger Drag, tap-to-drag, unfocused drags, and multi-monitor drags,
//! while supporting 6 pt pointer jitter tolerance for titlebar double-click.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    #[cfg(any(target_os = "macos", test))]
    fn contains(&self, x: f64, y: f64) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && x >= self.x
            && x <= self.x + self.width
            && y >= self.y
            && y <= self.y + self.height
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitlebarRegionsPayload {
    pub drag_rects: Vec<Rect>,
    pub exclude_rects: Vec<Rect>,
    pub viewport_width: f64,
    pub viewport_height: f64,
    #[serde(default)]
    pub paused: bool,
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{Rect, TitlebarRegionsPayload};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSWindow,
        NSWindowButton, NSWindowStyleMask,
    };
    use objc2_foundation::{ns_string, NSPoint, NSUserDefaults};
    use std::collections::HashMap;
    use std::ptr::NonNull;
    use std::sync::{LazyLock, Mutex, Once};
    use tauri::WebviewWindow;

    /// Maximum pointer drift (in screen points) allowed between two clicks of a
    /// titlebar double-click. Matches generous human hand jitter (~6 pt).
    const DOUBLE_CLICK_SLOP_PT: f64 = 6.0;
    /// Movement threshold above which click #1 counts as a drag rather than a
    /// stationary tap that can start a double-click.
    const DRAG_MOVED_THRESHOLD_PT: f64 = 2.0;
    /// Leave the top 2 pt border to macOS's native top-edge vertical resize.
    const TOP_RESIZE_EDGE_PT: f64 = 2.0;
    /// Padding around macOS standard traffic-light buttons so we never steal
    /// clicks near close / minimize / zoom.
    const TRAFFIC_LIGHT_PAD_PT: f64 = 4.0;

    #[derive(Debug, Clone, Copy)]
    struct LastClick {
        timestamp_secs: f64,
        screen_x: f64,
        screen_y: f64,
    }

    #[derive(Debug, Clone, Copy)]
    struct ActiveDrag {
        win_num: isize,
        start_mouse_x: f64,
        start_mouse_y: f64,
        start_origin_x: f64,
        start_origin_y: f64,
        start_time_secs: f64,
        moved: bool,
    }

    #[derive(Debug, Default)]
    struct WindowDragState {
        drag_rects: Vec<Rect>,
        exclude_rects: Vec<Rect>,
        viewport_width: f64,
        viewport_height: f64,
        paused: bool,
        last_click: Option<LastClick>,
    }

    #[derive(Debug, Default)]
    struct TitlebarState {
        windows: HashMap<isize, WindowDragState>,
        active_drag: Option<ActiveDrag>,
    }

    static STATE: LazyLock<Mutex<TitlebarState>> =
        LazyLock::new(|| Mutex::new(TitlebarState::default()));
    static MONITOR_ONCE: Once = Once::new();

    #[allow(unsafe_code)]
    fn window_number_of(window: &WebviewWindow) -> Option<isize> {
        let raw = window.ns_window().ok()?;
        let ns_window = raw.cast::<NSWindow>();
        // SAFETY: Tauri guarantees `ns_window()` returns a valid `NSWindow*`
        // for the lifetime of the call on macOS.
        unsafe { ns_window.as_ref().map(|w| w.windowNumber()) }
    }

    pub fn update_regions(window: &WebviewWindow, payload: TitlebarRegionsPayload) {
        let Some(win_num) = window_number_of(window) else {
            return;
        };
        if let Ok(mut guard) = STATE.lock() {
            let entry = guard.windows.entry(win_num).or_default();
            entry.drag_rects = payload.drag_rects;
            entry.exclude_rects = payload.exclude_rects;
            entry.viewport_width = payload.viewport_width;
            entry.viewport_height = payload.viewport_height;
            entry.paused = payload.paused;
        }
    }

    pub fn remove_window(window: &tauri::Window) {
        #[allow(unsafe_code)]
        let win_num = window.ns_window().ok().and_then(|raw| {
            let ns_window = raw.cast::<NSWindow>();
            // SAFETY: Valid `NSWindow*` during window destroy notification.
            unsafe { ns_window.as_ref().map(|w| w.windowNumber()) }
        });
        if let Some(win_num) = win_num {
            if let Ok(mut guard) = STATE.lock() {
                guard.windows.remove(&win_num);
                if guard.active_drag.is_some_and(|d| d.win_num == win_num) {
                    guard.active_drag = None;
                }
            }
        }
    }

    #[allow(unsafe_code)]
    fn hits_traffic_lights(ns_window: &NSWindow, loc_in_window: NSPoint) -> bool {
        for button_kind in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = ns_window.standardWindowButton(button_kind) {
                let frame = button.frame();
                // SAFETY: `button` is a valid standard button belonging to `ns_window`
                // on the main thread; `None` converts into window coordinates.
                let origin = unsafe { button.convertPoint_toView(NSPoint::new(0.0, 0.0), None) };
                let min_x = origin.x - TRAFFIC_LIGHT_PAD_PT;
                let max_x = origin.x + frame.size.width + TRAFFIC_LIGHT_PAD_PT;
                let min_y = origin.y - TRAFFIC_LIGHT_PAD_PT;
                let max_y = origin.y + frame.size.height + TRAFFIC_LIGHT_PAD_PT;
                if loc_in_window.x >= min_x
                    && loc_in_window.x <= max_x
                    && loc_in_window.y >= min_y
                    && loc_in_window.y <= max_y
                {
                    return true;
                }
            }
        }
        false
    }

    #[allow(unsafe_code)]
    fn perform_titlebar_double_click(ns_window: &NSWindow) {
        // SAFETY: Standard Cocoa user defaults lookup on the main thread.
        let action = unsafe {
            let defaults = NSUserDefaults::standardUserDefaults();
            defaults
                .stringForKey(ns_string!("AppleActionOnDoubleClick"))
                .map(|s| s.to_string())
        };
        match action.as_deref() {
            Some("Minimize") => ns_window.miniaturize(None),
            Some("None") => {}
            _ => ns_window.zoom(None),
        }
    }

    #[allow(unsafe_code)]
    fn handle_left_mouse_down(
        event_ptr: NonNull<NSEvent>,
        event: &NSEvent,
        app: &NSApplication,
    ) -> *mut NSEvent {
        // Control+click is macOS secondary/context click; never hijack it.
        // SAFETY: Main-thread `NSEvent` property read.
        let modifiers = unsafe { event.modifierFlags() };
        if modifiers.contains(NSEventModifierFlags::Control) {
            return event_ptr.as_ptr();
        }

        // SAFETY: Main-thread `NSEvent` / `NSApplication` queries.
        let (win_num, ns_window) = unsafe {
            let num = event.windowNumber();
            (num, app.windowWithWindowNumber(num))
        };
        let Some(ns_window) = ns_window else {
            return event_ptr.as_ptr();
        };

        // Never drag or zoom a macOS native fullscreen window.
        if ns_window
            .styleMask()
            .contains(NSWindowStyleMask::FullScreen)
        {
            return event_ptr.as_ptr();
        }

        let Some(content_view) = ns_window.contentView() else {
            return event_ptr.as_ptr();
        };

        // SAFETY: Main-thread `NSEvent` property read.
        let loc_in_window = unsafe { event.locationInWindow() };
        if hits_traffic_lights(&ns_window, loc_in_window) {
            return event_ptr.as_ptr();
        }

        let loc_in_view = content_view.convertPoint_fromView(loc_in_window, None);
        let bounds = content_view.bounds();
        let content_w = bounds.size.width;
        let content_h = bounds.size.height;
        if content_w <= 0.0 || content_h <= 0.0 {
            return event_ptr.as_ptr();
        }

        let top_y_pt = if content_view.isFlipped() {
            loc_in_view.y
        } else {
            content_h - loc_in_view.y
        };
        let x_pt = loc_in_view.x;

        if top_y_pt < TOP_RESIZE_EDGE_PT || x_pt < 0.0 || x_pt > content_w || top_y_pt > content_h {
            return event_ptr.as_ptr();
        }

        // SAFETY: Main-thread `NSEvent` class/instance property reads.
        let (now_secs, screen_loc, double_click_interval, click_count) = unsafe {
            (
                event.timestamp(),
                NSEvent::mouseLocation(),
                NSEvent::doubleClickInterval(),
                event.clickCount(),
            )
        };

        let origin = ns_window.frame().origin;

        // Hit-test against synced CSS rects (scaled to handle WebView zoom).
        let is_double_click = {
            let Ok(mut guard) = STATE.lock() else {
                return event_ptr.as_ptr();
            };
            guard.active_drag = None;

            let Some(state) = guard.windows.get_mut(&win_num) else {
                return event_ptr.as_ptr();
            };
            if state.paused || state.drag_rects.is_empty() {
                return event_ptr.as_ptr();
            }

            let scale_x = if state.viewport_width > 0.0 {
                content_w / state.viewport_width
            } else {
                1.0
            };
            let scale_y = if state.viewport_height > 0.0 {
                content_h / state.viewport_height
            } else {
                1.0
            };
            let x_css = x_pt / scale_x;
            let y_css = top_y_pt / scale_y;

            let in_drag = state.drag_rects.iter().any(|r| r.contains(x_css, y_css));
            let in_exclude = state.exclude_rects.iter().any(|r| r.contains(x_css, y_css));
            if !in_drag || in_exclude {
                state.last_click = None;
                return event_ptr.as_ptr();
            }

            let matched_last = state.last_click.is_some_and(|prev| {
                let dt = now_secs - prev.timestamp_secs;
                let dist = (screen_loc.x - prev.screen_x).hypot(screen_loc.y - prev.screen_y);
                dt >= 0.0 && dt <= double_click_interval && dist <= DOUBLE_CLICK_SLOP_PT
            });
            let dbl = click_count == 2 || matched_last;
            if dbl {
                state.last_click = None;
            } else {
                // Tentatively record this tap for double-click matching; if the
                // subsequent LeftMouseDragged moves the window, we clear it.
                state.last_click = Some(LastClick {
                    timestamp_secs: now_secs,
                    screen_x: screen_loc.x,
                    screen_y: screen_loc.y,
                });
                guard.active_drag = Some(ActiveDrag {
                    win_num,
                    start_mouse_x: screen_loc.x,
                    start_mouse_y: screen_loc.y,
                    start_origin_x: origin.x,
                    start_origin_y: origin.y,
                    start_time_secs: now_secs,
                    moved: false,
                });
            }
            dbl
        };

        // Standard macOS titlebar behavior: bring window to front on click unless
        // Command is held (Cmd+drag moves an unfocused window in the background).
        if !ns_window.isKeyWindow() && !modifiers.contains(NSEventModifierFlags::Command) {
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
            ns_window.makeKeyAndOrderFront(None);
        }

        if is_double_click {
            perform_titlebar_double_click(&ns_window);
        }

        // Consume the LeftMouseDown so WKWebView does not run a duplicate async
        // drag/maximize via `drag.js` or start a text selection in the header.
        std::ptr::null_mut()
    }

    #[allow(unsafe_code)]
    fn handle_left_mouse_dragged(event_ptr: NonNull<NSEvent>, app: &NSApplication) -> *mut NSEvent {
        // SAFETY: Main-thread `NSEvent` class property read.
        let screen_loc = unsafe { NSEvent::mouseLocation() };

        let drag_target = {
            let Ok(mut guard) = STATE.lock() else {
                return event_ptr.as_ptr();
            };
            let Some(mut drag) = guard.active_drag else {
                return event_ptr.as_ptr();
            };
            let dx = screen_loc.x - drag.start_mouse_x;
            let dy = screen_loc.y - drag.start_mouse_y;
            let moved_now = dx.hypot(dy) > DRAG_MOVED_THRESHOLD_PT;
            if moved_now && !drag.moved {
                drag.moved = true;
                if let Some(state) = guard.windows.get_mut(&drag.win_num) {
                    state.last_click = None;
                }
            }
            guard.active_drag = Some(drag);
            (
                drag.win_num,
                NSPoint::new(drag.start_origin_x + dx, drag.start_origin_y + dy),
            )
        };

        // SAFETY: Main-thread `NSApplication` query.
        let ns_window = unsafe { app.windowWithWindowNumber(drag_target.0) };
        if let Some(ns_window) = ns_window {
            if !ns_window
                .styleMask()
                .contains(NSWindowStyleMask::FullScreen)
            {
                // SAFETY: Main-thread `NSWindow` frame reposition during active drag.
                unsafe { ns_window.setFrameOrigin(drag_target.1) };
            }
        }

        std::ptr::null_mut()
    }

    fn handle_left_mouse_up(event_ptr: NonNull<NSEvent>) -> *mut NSEvent {
        let consumed = {
            let Ok(mut guard) = STATE.lock() else {
                return event_ptr.as_ptr();
            };
            if let Some(drag) = guard.active_drag.take() {
                if let Some(state) = guard.windows.get_mut(&drag.win_num) {
                    state.last_click = if drag.moved {
                        None
                    } else {
                        Some(LastClick {
                            timestamp_secs: drag.start_time_secs,
                            screen_x: drag.start_mouse_x,
                            screen_y: drag.start_mouse_y,
                        })
                    };
                }
                true
            } else {
                false
            }
        };

        if consumed {
            std::ptr::null_mut()
        } else {
            event_ptr.as_ptr()
        }
    }

    #[allow(unsafe_code)]
    fn handle_mouse_event(event_ptr: NonNull<NSEvent>) -> *mut NSEvent {
        let Some(mtm) = MainThreadMarker::new() else {
            return event_ptr.as_ptr();
        };

        // SAFETY: AppKit invokes local event monitors on the main thread with a
        // valid, non-null `NSEvent*`.
        let event = unsafe { event_ptr.as_ref() };
        // SAFETY: Main-thread `NSEvent` property read.
        let event_type = unsafe { event.r#type() };
        let app = NSApplication::sharedApplication(mtm);

        match event_type {
            NSEventType::LeftMouseDown => handle_left_mouse_down(event_ptr, event, &app),
            NSEventType::LeftMouseDragged => handle_left_mouse_dragged(event_ptr, &app),
            NSEventType::LeftMouseUp => handle_left_mouse_up(event_ptr),
            _ => event_ptr.as_ptr(),
        }
    }

    pub fn install() {
        MONITOR_ONCE.call_once(|| {
            let block = RcBlock::new(handle_mouse_event);
            let mask = NSEventMask::LeftMouseDown
                | NSEventMask::LeftMouseDragged
                | NSEventMask::LeftMouseUp;
            #[allow(unsafe_code)]
            let monitor: Option<Retained<AnyObject>> =
                unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
            // Leak the AppKit monitor token intentionally so it lives for the
            // process lifetime without needing a global `Send` wrapper.
            if let Some(token) = monitor {
                std::mem::forget(token);
            }
        });
    }
}

pub fn install() {
    #[cfg(target_os = "macos")]
    macos::install();
}

pub fn remove_window(window: &tauri::Window) {
    #[cfg(target_os = "macos")]
    macos::remove_window(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

#[tauri::command]
pub fn set_titlebar_drag_regions(window: tauri::WebviewWindow, payload: TitlebarRegionsPayload) {
    #[cfg(target_os = "macos")]
    macos::update_regions(&window, payload);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, payload);
}

#[cfg(test)]
mod tests {
    use super::Rect;

    #[test]
    fn rect_contains_checks_inclusive_bounds_and_rejects_empty() {
        let r = Rect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 44.0,
        };
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(110.0, 64.0));
        assert!(r.contains(50.0, 30.0));
        assert!(!r.contains(9.9, 30.0));
        assert!(!r.contains(50.0, 64.1));

        let empty = Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 44.0,
        };
        assert!(!empty.contains(0.0, 10.0));
    }
}
