//! A barra de título do Keep e as bordas que redimensionam: a janela não tem a do Windows.
//!
//! O arraste e o redimensionamento são pedidos ao Windows, e por isso o encaixe nas
//! bordas da tela e o Win + setas continuam valendo.

use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, Pos2, Rect, ResizeDirection, Sense, Ui,
    ViewportCommand, pos2, vec2,
};

use super::widgets::{
    INK, RED, SIDEBAR, SURFACE_ELEVATED, TEXT_PRIMARY, TEXT_SECONDARY, pixel_font,
};

pub(super) const TITLE_BAR: f32 = 32.0;
/// A que distância da borda o mouse redimensiona a janela.
pub(super) const RESIZE_GRIP: f32 = 5.0;
const BUTTON: egui::Vec2 = vec2(40.0, 30.0);

#[derive(Clone, Copy)]
enum Glyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// A barra no alto de todas as telas.
pub(super) fn title_bar(ui: &mut Ui, maximized: bool) {
    egui::Panel::top("title-bar")
        .exact_size(TITLE_BAR)
        .frame(egui::Frame::new().fill(SIDEBAR))
        .show_separator_line(false)
        .show(ui, |ui| {
            let bar = ui.max_rect();
            // Antes dos botões, que ficam por cima e levam os próprios cliques.
            let drag = ui.interact(bar, ui.make_persistent_id("drag"), Sense::click_and_drag());
            let on_edge = on_resize_edge(&drag, maximized);
            if drag.double_clicked() && !on_edge {
                ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            } else if drag.drag_started_by(egui::PointerButton::Primary) && !on_edge {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            ui.painter().text(
                bar.center(),
                Align2::CENTER_CENTER,
                "KEEP",
                pixel_font(11.0),
                TEXT_SECONDARY,
            );
            // Pintado à mão, o nome ainda precisa chegar a um leitor de tela.
            let name = Rect::from_center_size(bar.center(), vec2(48.0, 14.0));
            ui.interact(name, ui.make_persistent_id("name"), Sense::empty())
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, "KEEP"));

            let middle = if maximized {
                (Glyph::Restore, "Restaurar", ViewportCommand::Maximized(false))
            } else {
                (Glyph::Maximize, "Maximizar", ViewportCommand::Maximized(true))
            };
            let buttons = [
                (Glyph::Minimize, "Minimizar", ViewportCommand::Minimized(true)),
                middle,
                // O pedido passa por `hold_close`, como o X do Windows.
                (Glyph::Close, "Fechar", ViewportCommand::Close),
            ];
            let mut left = bar.right() - BUTTON.x * buttons.len() as f32;
            for (glyph, label, command) in buttons {
                let rect = Rect::from_min_size(pos2(left, bar.top()), BUTTON);
                left += BUTTON.x;
                if button(ui, rect, glyph, label, maximized) {
                    ui.ctx().send_viewport_cmd(command);
                }
            }
            let line = Rect::from_min_max(bar.left_bottom() - vec2(0.0, 2.0), bar.max);
            ui.painter().rect_filled(line, CornerRadius::ZERO, INK);
        });
}

/// O clique foi na borda que redimensiona, onde o aperto já tem dono.
fn on_resize_edge(response: &egui::Response, maximized: bool) -> bool {
    let window = response.ctx.content_rect();
    !maximized
        && response
            .interact_pointer_pos()
            .is_some_and(|pointer| resize_direction(pointer, window, RESIZE_GRIP).is_some())
}

fn button(ui: &mut Ui, rect: Rect, glyph: Glyph, label: &str, maximized: bool) -> bool {
    let response = ui.interact(rect, ui.make_persistent_id(label), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let lit = response.hovered() || response.has_focus();
    if lit {
        let fill = if matches!(glyph, Glyph::Close) { RED } else { SURFACE_ELEVATED };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    paint_glyph(ui, rect.center(), glyph, if lit { TEXT_PRIMARY } else { TEXT_SECONDARY });
    response.clicked() && !on_resize_edge(&response, maximized)
}

/// Os desenhos de 10 px, em blocos de 2.
fn paint_glyph(ui: &Ui, center: Pos2, glyph: Glyph, color: egui::Color32) {
    let origin = (center - vec2(5.0, 5.0)).round();
    let block = |x: f32, y: f32, width: f32, height: f32| {
        let rect = Rect::from_min_size(origin + vec2(x, y), vec2(width, height));
        ui.painter().rect_filled(rect, CornerRadius::ZERO, color);
    };
    let square = |x: f32, y: f32, side: f32| {
        block(x, y, side, 2.0);
        block(x, y + side - 2.0, side, 2.0);
        block(x, y, 2.0, side);
        block(x + side - 2.0, y, 2.0, side);
    };
    match glyph {
        Glyph::Minimize => block(0.0, 4.0, 10.0, 2.0),
        Glyph::Maximize => square(0.0, 0.0, 10.0),
        Glyph::Restore => {
            // A janela de trás aparece só pelo canto.
            block(2.0, 0.0, 8.0, 2.0);
            block(8.0, 0.0, 2.0, 8.0);
            square(0.0, 3.0, 7.0);
        }
        Glyph::Close => {
            for step in 0..5 {
                let at = step as f32 * 2.0;
                block(at, at, 2.0, 2.0);
                block(8.0 - at, at, 2.0, 2.0);
            }
        }
    }
}

/// Em que borda ou canto o ponteiro está, se estiver a `grip` de algum.
pub(super) fn resize_direction(pointer: Pos2, window: Rect, grip: f32) -> Option<ResizeDirection> {
    if !window.contains(pointer) {
        return None;
    }
    let west = pointer.x <= window.left() + grip;
    let east = pointer.x >= window.right() - grip;
    let north = pointer.y <= window.top() + grip;
    let south = pointer.y >= window.bottom() - grip;
    Some(match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        (_, _, _, true) => ResizeDirection::East,
        _ => return None,
    })
}

/// Cursor e pedido de redimensionar nas bordas. Depois de desenhar a tela, para o cursor
/// da borda valer sobre o dos controles.
pub(super) fn resize_edges(ui: &Ui, maximized: bool, scrollbar: Option<Rect>) {
    if maximized {
        return;
    }
    let window = ui.ctx().content_rect();
    if let Some(bar) = scrollbar {
        // A área de arraste impede que o egui entregue à barra um clique bem ao lado dela.
        let edge = Rect::from_x_y_ranges(bar.right()..=window.right(), bar.y_range());
        ui.interact(edge, ui.make_persistent_id("resize-next-to-scrollbar"), Sense::drag());
    }
    let (pointer, pressed) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed()));
    let Some(direction) = pointer
        .filter(|&pointer| scrollbar.is_none_or(|bar| !bar.contains(pointer)))
        .and_then(|pointer| resize_direction(pointer, window, RESIZE_GRIP))
    else {
        return;
    };
    ui.ctx().set_cursor_icon(match direction {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
    });
    if pressed {
        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Rect, ResizeDirection, pos2, vec2};

    use super::*;

    #[test]
    fn the_edges_and_corners_resize_and_the_middle_does_not() {
        let w = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 700.0));
        let at = |x, y| resize_direction(pos2(x, y), w, RESIZE_GRIP);
        assert_eq!(at(1.0, 350.0), Some(ResizeDirection::West));
        assert_eq!(at(499.0, 350.0), Some(ResizeDirection::East));
        assert_eq!(at(250.0, 1.0), Some(ResizeDirection::North));
        assert_eq!(at(250.0, 699.0), Some(ResizeDirection::South));
        assert_eq!(at(1.0, 1.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(499.0, 1.0), Some(ResizeDirection::NorthEast));
        assert_eq!(at(1.0, 699.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(499.0, 699.0), Some(ResizeDirection::SouthEast));
        assert_eq!(at(250.0, 350.0), None);
        assert_eq!(at(250.0, 20.0), None);
    }
}
