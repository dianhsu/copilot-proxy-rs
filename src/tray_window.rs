//! Windows close-to-tray support; normal taskbar minimization is untouched.
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE, SW_SHOW, ShowWindow,
    },
};

fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// Return false if the window cannot be hidden, allowing the normal close path.
pub fn hide(window: &Window) -> bool {
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    // SAFETY: handle borrowed from the live GPUI window on its UI thread.
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        IsWindowVisible(hwnd) == 0
    }
}

pub fn restore(window: &Window) {
    if let Some(hwnd) = hwnd(window) {
        // Only restore a minimized window; don't unmaximize an already visible one.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            } else if IsWindowVisible(hwnd) == 0 {
                ShowWindow(hwnd, SW_SHOW);
            }
        }
    }
}
