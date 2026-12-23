//! Monitores e janelas que podem ser transmitidos.

use std::collections::HashMap;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{
                DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors,
                GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
            },
        },
        UI::WindowsAndMessaging::{
            EDD_GET_DEVICE_INTERFACE_NAME, EnumWindows, GWL_EXSTYLE, GetShellWindow,
            GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
            IsWindowVisible, WS_EX_TOOLWINDOW,
        },
    },
    core::{BOOL, PCWSTR},
};

use crate::{audio::sessions, config::SavedSource};

const MONITOR_IS_PRIMARY: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceId {
    Monitor(isize),
    Window(isize),
    /// Imagem gerada, usada em diagnósticos.
    TestPattern,
    #[cfg(test)]
    FhdPattern,
}

impl SourceId {
    /// Uma janela minimizada para de entregar imagens.
    pub fn is_minimized(self) -> bool {
        matches!(self, Self::Window(handle) if unsafe { IsIconic(hwnd(handle)).as_bool() })
    }

    /// Uma janela aberta que está invisível ou escondida pelo Windows, como em outra área
    /// de trabalho: não se sabe quando voltará a entregar imagem. Minimizar não conta.
    pub fn is_hidden(self) -> bool {
        let Self::Window(handle) = self else {
            return false;
        };
        !self.is_gone() && unsafe { invisible_or_cloaked(hwnd(handle)) }
    }

    pub fn is_gone(self) -> bool {
        match self {
            Self::Window(handle) => unsafe { !IsWindow(Some(hwnd(handle))).as_bool() },
            Self::Monitor(handle) => {
                let mut info =
                    MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                !unsafe { GetMonitorInfoW(HMONITOR(handle as *mut _), &mut info) }.as_bool()
            }
            Self::TestPattern => false,
            #[cfg(test)]
            Self::FhdPattern => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: SourceId,
    pub title: String,
    /// Executável dono da janela, em minúsculas; vazio nos monitores.
    pub app: String,
    /// Caminho da interface da tela dado pelo Windows. Não é o número do monitor.
    pub monitor_device: Option<String>,
    /// PID e thread dona da janela; `None` nos monitores. Com `id` e `app`, diz que é a mesma
    /// janela mesmo que o título mude; um handle reaproveitado quase sempre muda de dono.
    pub owner: Option<(u32, u32)>,
}

impl Source {
    /// A captura vai usar um handle. Confira sua identidade de novo depois de esperar o login;
    /// o Windows pode ter reaproveitado o handle enquanto isso.
    pub(crate) fn is_current(&self) -> bool {
        let current = match self.id {
            SourceId::Monitor(_) => monitors(),
            SourceId::Window(_) => windows(),
            SourceId::TestPattern => return true,
            #[cfg(test)]
            SourceId::FhdPattern => return true,
        };
        current.iter().any(|source| self.matches_capture(source))
    }

    /// Se `source` é a mesma tela ou janela. O título muda sozinho (aba, FPS) e não conta:
    /// serve só para exibir e para reencontrar a escolha salva.
    pub fn matches_capture(&self, source: &Self) -> bool {
        self.id == source.id
            && match self.id {
                SourceId::Monitor(_) => self.monitor_device == source.monitor_device,
                SourceId::Window(_) => {
                    // Sem dono conhecido não há como provar que é a mesma janela.
                    self.owner.is_some() && self.app == source.app && self.owner == source.owner
                }
                SourceId::TestPattern => true,
                #[cfg(test)]
                SourceId::FhdPattern => true,
            }
    }

    /// Compatibilidade só abre uma saída quando o caminho do dispositivo identifica o
    /// mesmo monitor sem ambiguidades. O handle do Windows pode ser reaproveitado.
    pub(super) fn has_same_monitor_identity(&self, displays: &[Self]) -> bool {
        matches!(self.id, SourceId::Monitor(_))
            && self.monitor_device.as_deref().and_then(|path| find_monitor(path, displays))
                == Some(self.id)
    }
}

/// Como lembrar uma escolha.
pub fn describe(id: SourceId, monitors: &[Source], windows: &[Source]) -> Option<SavedSource> {
    if let Some((index, monitor)) =
        monitors.iter().enumerate().find(|(_, monitor)| monitor.id == id)
    {
        let device = monitor
            .monitor_device
            .as_ref()
            .filter(|device| find_monitor(device, monitors) == Some(id));
        return Some(SavedSource::Monitor { index, device: device.cloned() });
    }
    let window = windows.iter().find(|window| window.id == id)?;
    Some(SavedSource::Window { app: window.app.clone(), title: window.title.clone() })
}

/// A tela ou janela lembrada, se estiver disponível. Uma janela só é reencontrada pelo
/// título lembrado: outra do mesmo programa pode ser algo que a pessoa não quer mostrar.
pub fn find(saved: &SavedSource, monitors: &[Source], windows: &[Source]) -> Option<SourceId> {
    match saved {
        SavedSource::Monitor { device, .. } => find_monitor(device.as_deref()?, monitors),
        SavedSource::Window { app, title } => {
            let mut matching = windows
                .iter()
                .filter(|window| !app.is_empty() && &window.app == app && &window.title == title);
            let found = matching.next()?;
            matching.next().is_none().then_some(found.id)
        }
    }
}

fn find_monitor(device: &str, monitors: &[Source]) -> Option<SourceId> {
    if device.is_empty() {
        return None;
    }
    let mut matching = monitors.iter().filter(|monitor| {
        monitor.monitor_device.as_ref().is_some_and(|path| path.eq_ignore_ascii_case(device))
    });
    let found = matching.next()?;
    matching.next().is_none().then_some(found.id)
}

pub fn hwnd(handle: isize) -> HWND {
    HWND(handle as *mut _)
}

/// Monitores, com o principal primeiro.
pub fn monitors() -> Vec<Source> {
    unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<(HMONITOR, MONITORINFOEXW)>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
                list.push((monitor, info));
            }
        }
        true.into()
    }
    let mut found: Vec<(HMONITOR, MONITORINFOEXW)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(visit), LPARAM(&raw mut found as isize));
    }
    found.sort_by_key(|(_, info)| {
        (info.monitorInfo.dwFlags & MONITOR_IS_PRIMARY == 0, info.monitorInfo.rcMonitor.left)
    });
    found
        .into_iter()
        .enumerate()
        .map(|(index, (monitor, info))| {
            let rect = info.monitorInfo.rcMonitor;
            let primary = info.monitorInfo.dwFlags & MONITOR_IS_PRIMARY != 0;
            Source {
                id: SourceId::Monitor(monitor.0 as isize),
                title: format!(
                    "Monitor {} · {}×{}{}",
                    index + 1,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    if primary { " (principal)" } else { "" }
                ),
                app: String::new(),
                monitor_device: monitor_device(&info.szDevice),
                owner: None,
            }
        })
        .collect()
}

fn monitor_device(display: &[u16; 32]) -> Option<String> {
    let mut path = None;
    let mut index = 0;
    loop {
        let mut device =
            DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let found = unsafe {
            EnumDisplayDevicesW(
                PCWSTR(display.as_ptr()),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if !found.as_bool() {
            return path;
        }
        index += 1;
        if device.StateFlags.0 & DISPLAY_DEVICE_ACTIVE.0 == 0 {
            continue;
        }
        let end = device.DeviceID.iter().position(|&unit| unit == 0)?;
        // Um monitor sem caminho, ou uma saída com vários monitores, não dá um ID único.
        if end == 0 || path.is_some() {
            return None;
        }
        path = Some(String::from_utf16(&device.DeviceID[..end]).ok()?);
    }
}

/// Janelas abertas com título, inclusive as minimizadas, fora as do próprio Keep.
pub fn windows() -> Vec<Source> {
    unsafe extern "system" fn visit(window: HWND, list: LPARAM) -> BOOL {
        unsafe {
            let list = &mut *(list.0 as *mut Vec<(u32, Source)>);
            if let Some((owner, title)) = shareable_title(window) {
                let id = SourceId::Window(window.0 as isize);
                let source = Source {
                    id,
                    title,
                    app: String::new(),
                    monitor_device: None,
                    owner: Some(owner),
                };
                list.push((owner.0, source));
            }
        }
        true.into()
    }
    let mut found: Vec<(u32, Source)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut found as isize));
    }
    // A lista de processos dá os nomes sem abrir nenhum deles.
    let names: HashMap<u32, String> =
        sessions::processes().unwrap_or_default().into_iter().map(|p| (p.pid, p.exe)).collect();
    found
        .into_iter()
        .map(|(pid, window)| Source { app: names.get(&pid).cloned().unwrap_or_default(), ..window })
        .collect()
}

unsafe fn invisible_or_cloaked(window: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(window).as_bool() {
            return true;
        }
        // Janelas "ocultas pelo sistema", como apps da loja suspensos.
        let mut cloaked = 0u32;
        let query = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        query.is_ok() && cloaked != 0
    }
}

/// Se a janela é do tipo que aparece na lista, sem olhar de quem ela é.
unsafe fn listable(window: HWND) -> bool {
    unsafe {
        !(invisible_or_cloaked(window) || window == GetShellWindow())
            && GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
    }
}

unsafe fn shareable_title(window: HWND) -> Option<((u32, u32), String)> {
    unsafe {
        if !listable(window) {
            return None;
        }
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }
        let mut title = [0u16; 256];
        let len = GetWindowTextW(window, &mut title).max(0) as usize;
        let title = String::from_utf16_lossy(&title[..len]);
        (!title.trim().is_empty()).then_some(((pid, thread), title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(handle: isize, app: &str, title: &str) -> Source {
        Source {
            id: SourceId::Window(handle),
            title: title.into(),
            app: app.into(),
            monitor_device: None,
            owner: Some((1, 1)),
        }
    }

    #[test]
    fn remembers_a_window_without_guessing_between_several() {
        let saved = SavedSource::Window { app: "cs2.exe".into(), title: "Counter-Strike 2".into() };
        let browser = SavedSource::Window { app: "firefox.exe".into(), title: "Video".into() };
        let windows = [
            window(1, "firefox.exe", "Banco"),
            window(2, "firefox.exe", "Video"),
            window(3, "cs2.exe", "Counter-Strike 2 - outro titulo"),
        ];
        assert_eq!(find(&saved, &[], &windows), None, "outro título, mesmo sendo a única");
        assert_eq!(find(&browser, &[], &windows), Some(SourceId::Window(2)));
        let changed = [window(1, "firefox.exe", "Banco"), window(4, "firefox.exe", "Email")];
        assert_eq!(find(&browser, &[], &changed), None);
        assert_eq!(find(&saved, &[], &changed), None);
        assert_eq!(
            describe(SourceId::Window(2), &[], &windows),
            Some(browser),
            "descreve o que foi escolhido"
        );
    }

    #[test]
    fn windows_with_the_same_title_and_executable_do_not_restore_automatically() {
        let saved = SavedSource::Window { app: "browser.exe".into(), title: "Reunião".into() };
        let windows = [window(1, "browser.exe", "Reunião"), window(2, "browser.exe", "Reunião")];
        assert_eq!(find(&saved, &[], &windows), None);
    }

    #[test]
    fn capture_revalidation_distinguishes_reused_handles_but_ignores_monitor_number() {
        let old = Source { owner: Some((10, 11)), ..window(2, "browser.exe", "Reunião") };
        assert!(old.matches_capture(&Source { title: "Banco".into(), ..old.clone() }));
        assert!(!old.matches_capture(&Source { owner: Some((20, 11)), ..old.clone() })); // outro processo
        assert!(!old.matches_capture(&Source { owner: Some((10, 12)), ..old.clone() })); // outra thread
        assert!(!old.matches_capture(&Source { app: "editor.exe".into(), ..old.clone() }));
        assert!(!old.matches_capture(&Source { id: SourceId::Window(3), ..old.clone() })); // reaberta
        // Sem dono conhecido, a janela não prova que é a mesma, nem com ela mesma.
        let unowned = Source { owner: None, ..old.clone() };
        assert!(!unowned.matches_capture(&unowned.clone()));
        assert!(!old.matches_capture(&unowned));
        let monitor = Source {
            id: SourceId::Monitor(1),
            title: "Monitor 1".into(),
            app: String::new(),
            monitor_device: Some("painel-a".into()),
            owner: None,
        };
        let moved = Source { title: "Monitor 2".into(), ..monitor.clone() };
        let replacement = Source { monitor_device: Some("painel-b".into()), ..monitor.clone() };
        assert!(monitor.matches_capture(&moved));
        assert!(!monitor.matches_capture(&replacement));
    }

    #[test]
    fn tells_apart_a_minimized_a_hidden_and_a_closed_window() {
        use windows::{
            Win32::{
                Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
                UI::WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
                    ShowWindow, WS_EX_TOOLWINDOW, WS_POPUP,
                },
            },
            core::w,
        };

        // Uma janela de verdade, fora da área visível, fora da barra de tarefas e sem foco.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("keep-teste"),
                WS_POPUP,
                -32000,
                -32000,
                100,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let id = SourceId::Window(window.0 as isize);
        let show = |how| {
            let _ = unsafe { ShowWindow(window, how) };
        };
        assert!(id.is_hidden(), "criada sem aparecer");
        show(SW_SHOWNOACTIVATE);
        assert!(!id.is_hidden() && !id.is_minimized(), "à vista");
        show(SW_SHOWMINNOACTIVE);
        // Minimizada não é escondida: a imagem volta sozinha quando ela é restaurada.
        assert!(id.is_minimized() && !id.is_hidden(), "minimizada");
        show(SW_SHOWNOACTIVATE);
        show(SW_HIDE);
        assert!(id.is_hidden(), "invisível");
        show(SW_SHOWNOACTIVATE);
        // Escondida pelo gerenciador de janelas, como em outra área de trabalho. Alguns
        // ambientes sem tela não permitem pedir isso.
        let cloak = BOOL::from(true);
        let cloaked =
            unsafe { DwmSetWindowAttribute(window, DWMWA_CLOAK, (&raw const cloak).cast(), 4) };
        match cloaked {
            Ok(()) => assert!(id.is_hidden(), "escondida pelo Windows"),
            Err(error) => crate::video::skipped(
                "tells_apart_a_minimized_a_hidden_and_a_closed_window (DWMWA_CLOAK)",
                error.code(),
            ),
        }
        unsafe { DestroyWindow(window) }.unwrap();
        // Fechada é outra situação, tratada à parte.
        assert!(id.is_gone() && !id.is_hidden());
        assert!(!SourceId::Monitor(1).is_hidden() && !SourceId::TestPattern.is_hidden());
    }

    #[test]
    fn a_minimized_window_is_listed_and_a_hidden_one_is_not() {
        use windows::{
            Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWMINNOACTIVE, ShowWindow,
                WINDOW_EX_STYLE, WS_POPUP,
            },
            core::w,
        };

        // Uma janela comum, fora da área visível; minimizada sem tirar o foco de ninguém.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("keep-teste"),
                WS_POPUP,
                -32000,
                -32000,
                100,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let show = |how| {
            let _ = unsafe { ShowWindow(window, how) };
        };
        show(SW_SHOWMINNOACTIVE);
        let minimized = unsafe { listable(window) };
        show(SW_HIDE);
        let hidden = unsafe { listable(window) };
        unsafe { DestroyWindow(window) }.unwrap();
        assert!(minimized, "um jogo minimizado precisa poder ser escolhido");
        assert!(!hidden);
    }

    #[test]
    fn a_saved_monitor_follows_its_device_when_order_or_handle_changes() {
        let monitor = |id, path: &str| Source {
            id: SourceId::Monitor(id),
            title: String::new(),
            app: String::new(),
            monitor_device: Some(path.to_owned()),
            owner: None,
        };
        let before = [monitor(1, "painel-a"), monitor(2, "painel-b")];
        let mut unidentified = before[1].clone();
        unidentified.monitor_device = None;
        assert!(!unidentified.has_same_monitor_identity(&[unidentified.clone()]));
        assert!(before[1].has_same_monitor_identity(&before));
        let saved = describe(SourceId::Monitor(2), &before, &[]).unwrap();
        let after = [monitor(3, "PAINEL-B"), monitor(2, "painel-a")];
        assert!(!before[1].has_same_monitor_identity(&after));
        assert!(!before[1].has_same_monitor_identity(&[]));
        assert_eq!(find(&saved, &after, &[]), Some(SourceId::Monitor(3)));
        assert_eq!(find(&saved, &after[1..], &[]), None);
        let ambiguous = [monitor(3, "painel-b"), monitor(4, "PAINEL-B")];
        assert!(!after[0].has_same_monitor_identity(&ambiguous));
        assert_eq!(find(&saved, &ambiguous, &[]), None);
    }

    #[test]
    fn a_legacy_monitor_index_cannot_authorize_the_display_that_now_has_it() {
        // Um arquivo antigo só indica qual posição foi escolhida, não qual tela estava nela.
        let saved = toml::from_str::<SavedSource>("kind = \"monitor\"\nindex = 0").unwrap();
        let remaining = [Source {
            id: SourceId::Monitor(9),
            title: "Monitor 1".into(),
            app: String::new(),
            monitor_device: Some("painel-novo".to_owned()),
            owner: None,
        }];
        assert_eq!(find(&saved, &remaining, &[]), None);
    }

    #[test]
    fn finds_the_same_identifiable_displays_in_two_windows_enumerations() {
        let before = monitors();
        let after = monitors();
        let mut identifiable = 0;
        for monitor in &before {
            if let Some(saved @ SavedSource::Monitor { device: Some(_), .. }) =
                describe(monitor.id, &before, &[])
            {
                identifiable += 1;
                assert_eq!(find(&saved, &after, &[]), Some(monitor.id));
            }
        }
        if identifiable == 0 {
            eprintln!("Windows não informou um identificador único para nenhum monitor.");
        }
    }
}
