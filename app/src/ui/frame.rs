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
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute},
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

/// Borda interna da janela por cima de tudo, igual nas duas versões do Windows.
pub(super) fn paint_border(ui: &egui::Ui, focused: bool) {
    let ctx = ui.ctx();
    let rect = ctx.content_rect();
    let painter = ctx
        .layer_painter(LayerId::new(Order::Foreground, ui.make_persistent_id("keep-window-frame")));
    let (_, _, color) = colors(focused);
    painter.rect_stroke(rect, 0.0, Stroke::new(3.0, INK), StrokeKind::Inside);
    painter.rect_stroke(rect.shrink(1.5), 0.0, Stroke::new(1.5, color), StrokeKind::Inside);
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
