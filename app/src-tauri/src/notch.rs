//! The notch: Hush's quick controls at the top of the screen, like the iPhone's Dynamic Island.
//!
//! One transparent, always-on-top window covers the top centre of the main screen. Only the
//! pill the page draws takes the mouse: the page reports the pill's rectangle, and a light
//! poll of the cursor (while the window shows) lets clicks pass through everywhere else and
//! tells the page when the cursor comes near, so it can expand. On a Mac with a camera notch
//! the pill sits around it, above the menu bar.
//!
//! The poll reads the cursor straight from the system. Tauri's own calls ask the main thread
//! and wait: 80 of those a second kept it awake all day, and froze the notch whenever the main
//! thread was busy.
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

pub const LABEL: &str = "notch";
/// The window, in logical pixels: room for the expanded notch and its shadow.
const WIDTH: f64 = 720.0;
const HEIGHT: f64 = 440.0;

/// The screen's top edge, for the page to shape the pill.
#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Geometry {
    /// A camera notch in the screen (MacBooks), and its size in logical pixels.
    pub has_notch: bool,
    pub notch_width: f64,
    pub notch_height: f64,
    /// The macOS menu bar's height; 0 elsewhere.
    pub menu_bar: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Region {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Where the window is, in the units [`cursor`] uses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    x: f64,
    y: f64,
    scale: f64,
}

impl Region {
    /// Whether a cursor is over the pill, or almost: it wakes up just before the cursor
    /// reaches it.
    fn holds(&self, frame: Frame, (x, y): (f64, f64)) -> bool {
        const MARGIN: f64 = 6.0;
        let x = (x - frame.x) / frame.scale;
        let y = (y - frame.y) / frame.scale;
        self.width > 0.0
            && x >= self.x - MARGIN
            && x <= self.x + self.width + MARGIN
            && y >= self.y - MARGIN
            && y <= self.y + self.height + MARGIN
    }
}

/// A screen: position, size and scale.
type Screen = (i32, i32, u32, u32, f64);

pub struct Notch {
    shown: AtomicBool,
    frame: Mutex<Frame>,
    /// The screen the window was placed on.
    screen: Mutex<Option<Screen>>,
    /// The pill, in logical pixels inside the window.
    region: Mutex<Region>,
    hovered: AtomicBool,
    ignoring: AtomicBool,
    geometry: Mutex<Geometry>,
}

impl Notch {
    fn new() -> Self {
        Self {
            shown: AtomicBool::new(false),
            frame: Mutex::new(Frame::default()),
            screen: Mutex::new(None),
            region: Mutex::new(Region::default()),
            hovered: AtomicBool::new(false),
            ignoring: AtomicBool::new(false),
            geometry: Mutex::new(Geometry::default()),
        }
    }
}

/// Create the notch window (hidden) and the cursor poll. Call once at start-up.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    app.manage(Notch::new());
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html#notch".into()))
        .title("Hush AI")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        // macOS: the first click on a window of another app only activates it, unless the
        // window asks for it. In a call the notch is always "another app".
        .accept_first_mouse(true)
        .visible_on_all_workspaces(true)
        .build()?;
    crate::windows::rest(&window);
    let handle = app.clone();
    thread::Builder::new()
        .name("hush-notch".into())
        .spawn(move || poll(handle))?;
    Ok(())
}

/// Top centre of the main screen. Does nothing while the window is there already.
fn place(window: &WebviewWindow) {
    let Some(monitor) = window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten())
    else {
        return;
    };
    let notch = window.state::<Notch>();
    let scale = monitor.scale_factor();
    let screen = (
        monitor.position().x,
        monitor.position().y,
        monitor.size().width,
        monitor.size().height,
        scale,
    );
    let actual = frame(window);
    let settled = actual.is_some_and(|f| f == *notch.frame.lock().unwrap());
    if notch.screen.lock().unwrap().replace(screen) == Some(screen) && settled {
        return;
    }
    let position = monitor.position().to_logical::<f64>(scale);
    let size = monitor.size().to_logical::<f64>(scale);
    let _ = window.set_size(LogicalSize::new(WIDTH, HEIGHT));
    let _ = window.set_position(LogicalPosition::new(
        position.x + (size.width - WIDTH) / 2.0,
        position.y,
    ));
    #[cfg(target_os = "macos")]
    mac::prepare(window);
    if let Some(frame) = frame(window) {
        *notch.frame.lock().unwrap() = frame;
    }
}

/// The window's place now, in [`cursor`]'s units: points on macOS, pixels elsewhere.
fn frame(window: &WebviewWindow) -> Option<Frame> {
    let origin = window.outer_position().ok()?;
    let scale = window.scale_factor().ok()?;
    let unit = if cfg!(target_os = "macos") {
        scale
    } else {
        1.0
    };
    Some(Frame {
        x: f64::from(origin.x) / unit,
        y: f64::from(origin.y) / unit,
        scale: scale / unit,
    })
}

/// The mouse cursor, from any thread.
#[cfg(target_os = "windows")]
fn cursor(_: &AppHandle) -> Option<(f64, f64)> {
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut point = POINT::default();
    // SAFETY: writes a point into our local.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((f64::from(point.x), f64::from(point.y)))
}

#[cfg(target_os = "macos")]
fn cursor(_: &AppHandle) -> Option<(f64, f64)> {
    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const std::ffi::c_void) -> *const std::ffi::c_void;
        fn CGEventGetLocation(event: *const std::ffi::c_void) -> Point;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(object: *const std::ffi::c_void);
    }
    // SAFETY: an empty event carries the cursor's place; it is released here.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let point = CGEventGetLocation(event);
        CFRelease(event);
        Some((point.x, point.y))
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn cursor(app: &AppHandle) -> Option<(f64, f64)> {
    app.cursor_position().ok().map(|p| (p.x, p.y))
}

/// Show or hide the notch and the widget for the settings, and keep windows out of screen
/// captures if asked.
pub fn apply(app: &AppHandle) {
    let settings = app.state::<crate::AppState>().settings();
    let notch = settings.overlay == crate::settings::Overlay::Notch && settings.onboarded;
    if let Some(window) = app.get_webview_window(LABEL) {
        if notch {
            if !window.is_visible().unwrap_or(false) {
                place(&window);
                let _ = window.set_ignore_cursor_events(true);
                app.state::<Notch>().ignoring.store(true, Ordering::Release);
                crate::windows::show(&window);
            }
        } else {
            crate::windows::hide(&window);
        }
        app.state::<Notch>().shown.store(notch, Ordering::Release);
    }
    for label in ["main", "widget", LABEL] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_content_protected(settings.hide_from_capture);
        }
    }
}

/// Tray click in notch mode: open (or close) the notch as if hovered.
pub fn toggle_pin(app: &AppHandle) {
    let _ = app.emit_to(LABEL, "notch-pin", ());
}

/// Follow the cursor while the notch shows: pass clicks through outside the pill, and tell the
/// page when the cursor is near it.
fn poll(app: AppHandle) {
    let notch = app.state::<Notch>();
    let mut looked = Instant::now();
    loop {
        let Some(window) = app.get_webview_window(LABEL) else {
            thread::sleep(Duration::from_millis(500));
            continue;
        };
        if !notch.shown.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(300));
            continue;
        }
        // Screens come, go and change scale; follow them.
        if looked.elapsed() >= Duration::from_secs(3) {
            looked = Instant::now();
            place(&window);
        }
        let inside = cursor(&app).is_some_and(|at| {
            let frame = *notch.frame.lock().unwrap();
            frame.scale > 0.0 && notch.region.lock().unwrap().holds(frame, at)
        });
        if notch.hovered.swap(inside, Ordering::AcqRel) != inside {
            let _ = window.emit_to(LABEL, "notch-hover", inside);
        }
        if notch.ignoring.swap(!inside, Ordering::AcqRel) == inside {
            let _ = window.set_ignore_cursor_events(!inside);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The pill's rectangle inside the notch window, in logical pixels.
#[tauri::command]
pub fn notch_region(app: AppHandle, x: f64, y: f64, width: f64, height: f64) {
    *app.state::<Notch>().region.lock().unwrap() = Region {
        x,
        y,
        width,
        height,
    };
}

#[tauri::command]
pub fn notch_geometry(app: AppHandle) -> Geometry {
    // The page has just loaded: tell it again if the cursor is on the pill.
    app.state::<Notch>().hovered.store(false, Ordering::Release);
    app.state::<Notch>().geometry.lock().unwrap().clone()
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Geometry, Notch, LABEL};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSScreen, NSWindow, NSWindowCollectionBehavior};
    use tauri::{Emitter, Manager, WebviewWindow};

    /// Above the menu bar, on every Space and over full-screen apps; measures the screen's
    /// notch. Runs on the main thread later, never blocking the caller (which may be it).
    pub fn prepare(window: &WebviewWindow) {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let mut geometry = Geometry::default();
            if let Ok(pointer) = target.ns_window() {
                // SAFETY: Tauri hands out its live NSWindow; we are on the main thread.
                let ns: &NSWindow = unsafe { &*(pointer as *const NSWindow) };
                // NSMainMenuWindowLevel + 1: above the menu bar.
                ns.setLevel(25);
                ns.setCollectionBehavior(
                    NSWindowCollectionBehavior::CanJoinAllSpaces
                        | NSWindowCollectionBehavior::Stationary
                        | NSWindowCollectionBehavior::FullScreenAuxiliary
                        | NSWindowCollectionBehavior::IgnoresCycle,
                );
                ns.setHasShadow(false);
            }
            if let Some(mtm) = MainThreadMarker::new() {
                if let Some(screen) = NSScreen::mainScreen(mtm) {
                    let frame = screen.frame();
                    let visible = screen.visibleFrame();
                    geometry.menu_bar = (frame.origin.y + frame.size.height)
                        - (visible.origin.y + visible.size.height);
                    let insets = screen.safeAreaInsets();
                    if insets.top > 0.0 {
                        let left = screen.auxiliaryTopLeftArea();
                        let right = screen.auxiliaryTopRightArea();
                        geometry.has_notch = true;
                        geometry.notch_height = insets.top;
                        geometry.notch_width =
                            frame.size.width - left.size.width - right.size.width;
                    }
                }
            }
            let app = target.app_handle();
            *app.state::<Notch>().geometry.lock().unwrap() = geometry.clone();
            let _ = app.emit_to(LABEL, "notch-geometry", geometry);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_is_found_on_any_screen_and_scale() {
        let pill = Region {
            x: 294.0,
            y: 0.0,
            width: 132.0,
            height: 9.0,
        };
        // A second screen to the left, at 150%: the window starts at x = -1500.
        let frame = Frame {
            x: -1500.0,
            y: 40.0,
            scale: 1.5,
        };
        assert!(pill.holds(frame, (-1500.0 + 360.0 * 1.5, 45.0)));
        assert!(pill.holds(frame, (-1500.0 + 290.0 * 1.5, 40.0)), "margin");
        assert!(!pill.holds(frame, (-1500.0 + 280.0 * 1.5, 45.0)));
        assert!(!pill.holds(frame, (-1500.0 + 360.0 * 1.5, 40.0 + 30.0 * 1.5)));
        // Before the page has drawn anything, nothing takes the mouse.
        assert!(!Region::default().holds(frame, (-1500.0, 40.0)));
    }
}
