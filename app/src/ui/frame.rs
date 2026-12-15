//! A moldura da janela: a borda com as cores do Pixelcast e os ícones.
//!
//! A barra de título é do próprio Keep (veja `titlebar`). O Windows 11 ainda tira a borda dele
//! e aceita os cantos retos; a borda desenhada dentro da janela (veja [`paint_border`])
//! é igual nas duas versões do Windows.

use std::{cell::Cell, ffi::c_void, rc::Rc};

use eframe::egui::{self, Color32, LayerId, Order, Stroke, StrokeKind};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                ChangeWindowMessageFilterEx, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL,
                IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MSGFLT_ALLOW, RegisterWindowMessageW,
                SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_NCDESTROY,
                WM_SETICON,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::theme::{ACCENT, BORDER_STEEL};

const USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const WINDOW_CORNER_PREFERENCE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(33);
const BORDER_COLOR: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(34);
/// `DWMWCP_DONOTROUND`: cantos retos, como o resto da interface pixelada.
const DO_NOT_ROUND: u32 = 1;
/// `DWMWA_COLOR_NONE`: sem a borda do Windows, que somada à nossa fazia uma linha dupla.
const NO_BORDER: u32 = 0xFFFF_FFFE;

/// O identificador da janela do Windows, para ajustar a moldura depois.
pub(super) fn handle_of(window: &impl HasWindowHandle) -> Option<isize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Sem a sombra que o winit dá à janela sem barra: ela desce o conteúdo 1 px, o que corta a
/// borda de baixo e deixa uma linha a mais em cima. O preço é a janela não projetar sombra.
pub(super) fn drop_shadow_off(window: &winit::window::Window) {
    use winit::platform::windows::WindowExtWindows as _;
    window.set_undecorated_shadow(false);
}

/// A borda acende quando a janela está em uso.
pub(super) fn border_color(focused: bool) -> Color32 {
    if focused { ACCENT } else { BORDER_STEEL }
}

/// Modo escuro, cantos retos e nenhuma borda do Windows. Um Windows que não conhece algum atributo apenas o
/// ignora: a janela continua com a moldura padrão dele.
pub(super) fn apply(handle: isize) {
    let window = HWND(handle as *mut c_void);
    set(window, USE_IMMERSIVE_DARK_MODE, 1_u32);
    set(window, WINDOW_CORNER_PREFERENCE, DO_NOT_ROUND);
    set(window, BORDER_COLOR, NO_BORDER);
}

fn set(window: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) {
    // SAFETY: `value` vive durante a chamada e o tamanho informado é o dele.
    let result = unsafe {
        DwmSetWindowAttribute(window, attribute, (&raw const value).cast(), size_of::<u32>() as u32)
    };
    if let Err(error) = result {
        log::debug!("moldura da janela: atributo {} não aplicado: {error}", attribute.0);
    }
}

/// A camada por cima da janela. O que for pintado antes da borda fica por baixo dela.
pub(super) fn overlay(ui: &egui::Ui) -> egui::Painter {
    ui.ctx()
        .layer_painter(LayerId::new(Order::Foreground, ui.make_persistent_id("keep-window-frame")))
}

/// Borda interna da janela por cima de tudo, igual nas duas versões do Windows.
pub(super) fn paint_border(ui: &egui::Ui, focused: bool) {
    let rect = ui.ctx().content_rect();
    let painter = overlay(ui);
    let color = border_color(focused);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, color), StrokeKind::Inside);
}

/// O Explorer avisa o HWND principal quando for possível aplicar um selo no seu botão.
pub(super) struct TaskbarButton {
    window: HWND,
    signal: Rc<TaskbarSignal>,
}

struct TaskbarSignal {
    message: u32,
    changed: Cell<bool>,
}

impl TaskbarButton {
    pub(super) fn watch(handle: isize) -> Option<Self> {
        let window = HWND(handle as *mut _);
        let message = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };
        if message == 0 {
            return None;
        }
        let signal = Rc::new(TaskbarSignal { message, changed: Cell::new(false) });
        // SAFETY: o callback fica na thread da janela. O Rc mantém os dados vivos
        // até retirarmos o callback em Drop ou WM_NCDESTROY.
        unsafe {
            let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
            if !SetWindowSubclass(window, Some(watch_taskbar), 1, Rc::as_ptr(&signal) as usize)
                .as_bool()
            {
                return None;
            }
        }
        Some(Self { window, signal })
    }

    pub(super) fn recreated(&self) -> bool {
        self.signal.changed.replace(false)
    }
}

impl Drop for TaskbarButton {
    fn drop(&mut self) {
        // A mesma thread que instalou o callback, antes de liberar o ponteiro que ele usa.
        let _ = unsafe { RemoveWindowSubclass(self.window, Some(watch_taskbar), 1) };
    }
}

unsafe extern "system" fn watch_taskbar(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` é o ponteiro do Rc mantido por TaskbarButton enquanto observado.
    let signal = unsafe { &*(data as *const TaskbarSignal) };
    if message == signal.message {
        signal.changed.set(true);
    } else if message == WM_NCDESTROY {
        let _ = unsafe { RemoveWindowSubclass(window, Some(watch_taskbar), id) };
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Dá à janela os ícones do executável (recurso 1) nos tamanhos do sistema: o grande para
/// a barra de tarefas e o Alt+Tab, o pequeno para a barra de título. Sem isso o Windows
/// reduz o ícone único de 256 px que o winit define, e a barra de tarefas fica borrada.
/// Se algum ícone falhar, a janela fica como está (nunca vira o ícone genérico) e devolve `false`.
/// Quem cria a janela precisa manter o `with_icon` do eframe vazio: ele reaplicaria o seu por cima.
pub(super) fn apply_icons(handle: isize) -> bool {
    if handle == 0 {
        return false;
    }
    let window = HWND(handle as *mut c_void);
    // SAFETY: só consulta o módulo do próprio processo e as medidas do sistema.
    let (big, small) = unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            log::debug!("ícones da janela: módulo do executável não encontrado");
            return false;
        };
        (
            load_icon(module.into(), GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON)),
            load_icon(module.into(), GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)),
        )
    };
    let (Some(big), Some(small)) = (big, small) else {
        log::debug!("ícones da janela: o recurso de ícone não carregou; mantendo o atual");
        return false;
    };
    for (kind, icon) in [(ICON_BIG, big), (ICON_SMALL, small)] {
        // SAFETY: `window` é a janela do app e o ícone carregado nunca é destruído de propósito, pois a janela o usa até o fim.
        unsafe {
            SendMessageW(
                window,
                WM_SETICON,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
    true
}

/// O ícone de recurso 1 do executável no tamanho pedido.
///
/// # Safety
/// `module` precisa ser um módulo carregado.
unsafe fn load_icon(module: HINSTANCE, width: i32, height: i32) -> Option<HICON> {
    // SAFETY: o recurso 1 é um número, não um ponteiro, como em `tray.rs`.
    let loaded = unsafe {
        LoadImageW(
            Some(module),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            width,
            height,
            LR_DEFAULTCOLOR,
        )
    };
    match loaded {
        Ok(icon) => Some(HICON(icon.0)),
        Err(error) => {
            log::debug!("ícones da janela: {width}x{height} não carregou: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_border_lights_up_only_while_the_window_is_in_use() {
        assert_eq!(border_color(true), ACCENT);
        assert_eq!(border_color(false), BORDER_STEEL);
    }
}
