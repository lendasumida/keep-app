//! A moldura da janela: barra de título, botões e borda com as cores do Pixelcast.
//!
//! Os botões de minimizar, maximizar e fechar continuam sendo os do Windows, e por isso
//! o arraste, o duplo clique, o redimensionamento e o menu de encaixe do Windows 11
//! seguem funcionando. O Windows 11 aceita cores para a barra e para a borda; no
//! Windows 10 a barra só fica escura quando o sistema permite, e a identidade vem da
//! borda desenhada dentro da janela (veja [`paint_border`]).

use std::ffi::c_void;

use eframe::egui::{self, Color32, LayerId, Order, Stroke, StrokeKind};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
        Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
            SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
        },
    },
    core::PCWSTR,
};

use super::theme::{ACCENT, BORDER_STEEL, INK, SURFACE_HEADER, TEXT_MUTED, TEXT_PRIMARY};

const USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const WINDOW_CORNER_PREFERENCE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(33);
const BORDER_COLOR: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(34);
const CAPTION_COLOR: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(35);
const TEXT_COLOR: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(36);
/// `DWMWCP_DONOTROUND`: cantos retos, como o resto da interface pixelada.
const DO_NOT_ROUND: u32 = 1;

/// O identificador da janela do Windows, para ajustar a moldura depois.
pub(super) fn handle_of(window: &impl HasWindowHandle) -> Option<isize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Tom da moldura para a janela com ou sem foco: a borda acende quando a janela está em uso.
pub(super) fn colors(focused: bool) -> (Color32, Color32, Color32) {
    if focused {
        (SURFACE_HEADER, TEXT_PRIMARY, ACCENT)
    } else {
        (SURFACE_HEADER, TEXT_MUTED, BORDER_STEEL)
    }
}

/// Pinta a barra de título e a borda. Um Windows que não conhece algum atributo apenas o
/// ignora: a janela continua com a moldura padrão dele.
pub(super) fn apply(handle: isize, focused: bool) {
    let window = HWND(handle as *mut c_void);
    let (caption, text, border) = colors(focused);
    set(window, USE_IMMERSIVE_DARK_MODE, 1_u32);
    set(window, WINDOW_CORNER_PREFERENCE, DO_NOT_ROUND);
    set(window, CAPTION_COLOR, colorref(caption));
    set(window, TEXT_COLOR, colorref(text));
    set(window, BORDER_COLOR, colorref(border));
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

/// `COLORREF`, que guarda o azul no byte mais alto: `0x00BBGGRR`.
pub(super) fn colorref(color: Color32) -> u32 {
    u32::from(color.r()) | u32::from(color.g()) << 8 | u32::from(color.b()) << 16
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
    let (_, _, color) = colors(focused);
    painter.rect_stroke(rect, 0.0, Stroke::new(3.0, INK), StrokeKind::Inside);
    painter.rect_stroke(rect.shrink(1.5), 0.0, Stroke::new(1.5, color), StrokeKind::Inside);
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
    fn colorref_puts_blue_in_the_high_byte() {
        assert_eq!(colorref(Color32::from_rgb(0x11, 0x22, 0x33)), 0x0033_2211);
    }

    #[test]
    fn the_border_lights_up_only_while_the_window_is_in_use() {
        assert_eq!(colors(true).2, ACCENT);
        assert_eq!(colors(false).2, BORDER_STEEL);
        assert_ne!(colors(true).1, colors(false).1);
    }
}
