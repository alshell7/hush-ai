//! Showing and hiding Hush's windows, and their web views with them.
//!
//! Hiding a window does not tell the web view on Windows: the page stays "visible" and keeps
//! drawing its animations for nobody, which cost most of a processor core. These helpers hide
//! both, so a hidden page rests, and let the system take back memory it does not need.
use tauri::{Webview, WebviewWindow};

fn set_drawing(window: &WebviewWindow, on: bool) {
    let webview: &Webview = window.as_ref();
    let _ = if on { webview.show() } else { webview.hide() };
    #[cfg(target_os = "windows")]
    let _ = window.with_webview(move |webview| {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows_core::Interface;
        // SAFETY: plain COM calls on the live web view, on its own thread. Older runtimes do
        // not have the interface; then nothing happens.
        unsafe {
            if let Ok(core) = webview
                .controller()
                .CoreWebView2()
                .and_then(|core| core.cast::<ICoreWebView2_19>())
            {
                let _ = core.SetMemoryUsageTargetLevel(if on {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                });
            }
        }
    });
}

pub fn show(window: &WebviewWindow) {
    set_drawing(window, true);
    let _ = window.show();
}

pub fn hide(window: &WebviewWindow) {
    let _ = window.hide();
    set_drawing(window, false);
}

/// A window that starts hidden: let its page load, but not draw.
pub fn rest(window: &WebviewWindow) {
    if !window.is_visible().unwrap_or(false) {
        set_drawing(window, false);
    }
}
