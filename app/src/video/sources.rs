//! Monitores e janelas que podem ser transmitidos.

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetShellWindow, GetWindowLongW, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
        },
    },
    core::BOOL,
};

const MONITOR_IS_PRIMARY: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceId {
    Monitor(isize),
    Window(isize),
    /// Imagem gerada, usada em diagnósticos.
    TestPattern,
}

impl SourceId {
    pub fn is_gone(self) -> bool {
        match self {
            Self::Window(handle) => unsafe { !IsWindow(Some(hwnd(handle))).as_bool() },
            Self::Monitor(handle) => !monitors().iter().any(|m| m.id == Self::Monitor(handle)),
            Self::TestPattern => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Source {
    pub id: SourceId,
    pub title: String,
}

pub fn hwnd(handle: isize) -> HWND {
    HWND(handle as *mut _)
}

/// Monitores, com o principal primeiro.
pub fn monitors() -> Vec<Source> {
    unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<(bool, i32, HMONITOR, RECT)>);
            let mut info =
                MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let primary = info.dwFlags & MONITOR_IS_PRIMARY != 0;
                list.push((primary, info.rcMonitor.left, monitor, info.rcMonitor));
            }
        }
        true.into()
    }
    let mut found: Vec<(bool, i32, HMONITOR, RECT)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(visit), LPARAM(&raw mut found as isize));
    }
    found.sort_by_key(|(primary, left, ..)| (!*primary, *left));
    found
        .into_iter()
        .enumerate()
        .map(|(index, (primary, _, monitor, rect))| Source {
            id: SourceId::Monitor(monitor.0 as isize),
            title: format!(
                "Monitor {} · {}×{}{}",
                index + 1,
                rect.right - rect.left,
                rect.bottom - rect.top,
                if primary { " (principal)" } else { "" }
            ),
        })
        .collect()
}

/// Janelas visíveis com título, fora as do próprio Keep.
pub fn windows() -> Vec<Source> {
    unsafe extern "system" fn visit(window: HWND, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<Source>);
            if let Some(title) = shareable_title(window) {
                list.push(Source { id: SourceId::Window(window.0 as isize), title });
            }
        }
        true.into()
    }
    let mut found: Vec<Source> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut found as isize));
    }
    found
}

unsafe fn shareable_title(window: HWND) -> Option<String> {
    unsafe {
        if !IsWindowVisible(window).as_bool()
            || IsIconic(window).as_bool()
            || window == GetShellWindow()
        {
            return None;
        }
        if GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
        // Janelas "ocultas pelo sistema", como apps da loja suspensos.
        let mut cloaked = 0u32;
        let query = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        if query.is_ok() && cloaked != 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }
        let mut title = [0u16; 256];
        let len = GetWindowTextW(window, &mut title).max(0) as usize;
        let title = String::from_utf16_lossy(&title[..len]);
        (!title.trim().is_empty()).then_some(title)
    }
}
