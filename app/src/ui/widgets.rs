//! Componentes reutilizáveis do Keep — Pixelcast e helpers compartilhados.

use std::{ops::RangeInclusive, time::Duration};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Popup, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, Ui, Vec2, collapsing_header::CollapsingState, pos2, vec2,
};

use super::assets::{PixelAssets, PixelIcon};
pub use super::theme::{
    ACCENT, ACCENT_DARK, ACCENT_GLOW, BACKGROUND, BORDER_STEEL, CHIP_ON, CHIP_ON_LIGHT, COPPER,
    COPPER_LIGHT, FOCUS, GREEN, GREEN_DARK, INK, LIVE_LED, LIVE_STRIP, PIXEL_RADIUS, PIXEL_SHADOW,
    RED, RED_DARK, SIDEBAR, SURFACE, SURFACE_ELEVATED, SURFACE_SUNKEN, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, YELLOW, body_font, body_text, mono_font, pixel_font, pixel_heading, pixel_text,
    strong_font, theme,
};

pub(super) const ICON_BUTTON: f32 = 30.0;

/// Contorno pixelado em volta de `rect` enquanto o controle está selecionado pelo teclado.
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, corner: CornerRadius) {
    if response.has_focus() {
        ui.painter().rect_stroke(rect, corner, Stroke::new(2.0, FOCUS), StrokeKind::Inside);
    }
}

/// Retângulo cheio com os cantos em degrau de 2 px.
fn paint_step_fill(ui: &Ui, rect: Rect, color: Color32) {
    // Três faixas sem sobreposição, para cores translúcidas não escurecerem no meio.
    for part in [
        Rect::from_min_max(rect.min + vec2(2.0, 0.0), pos2(rect.right() - 2.0, rect.top() + 2.0)),
        rect.shrink2(vec2(0.0, 2.0)),
        Rect::from_min_max(pos2(rect.left() + 2.0, rect.bottom() - 2.0), rect.max - vec2(2.0, 0.0)),
    ] {
        ui.painter().rect_filled(part, CornerRadius::ZERO, color);
    }
}

/// Bloco com cantos em degrau de 2 px, contorno de 2 px e realce de 1 px em cima.
pub fn paint_step_box(
    ui: &Ui,
    rect: Rect,
    fill: Color32,
    border: Color32,
    highlight: Option<Color32>,
) {
    let painter = ui.painter();
    let inner = rect.shrink(2.0);
    painter.rect_filled(inner, CornerRadius::ZERO, fill);
    if let Some(highlight) = highlight {
        let line = Rect::from_min_size(inner.min, vec2(inner.width(), 1.0));
        painter.rect_filled(line, CornerRadius::ZERO, highlight);
    }
    for edge in [
        Rect::from_min_max(pos2(inner.left(), rect.top()), pos2(inner.right(), inner.top())),
        Rect::from_min_max(pos2(inner.left(), inner.bottom()), pos2(inner.right(), rect.bottom())),
        Rect::from_min_max(pos2(rect.left(), inner.top()), pos2(inner.left(), inner.bottom())),
        Rect::from_min_max(pos2(inner.right(), inner.top()), pos2(rect.right(), inner.bottom())),
    ] {
        painter.rect_filled(edge, CornerRadius::ZERO, border);
    }
}

/// [`paint_step_box`] com sombra em bloco e rebites nos cantos, para quem os pede.
pub fn paint_pixel_box(
    ui: &Ui,
    rect: Rect,
    fill: Color32,
    border: Color32,
    top_highlight: Option<Color32>,
    shadow: Option<Color32>,
    corner_rivet: Option<Color32>,
) {
    if let Some(color) = shadow {
        paint_step_fill(ui, rect.translate(vec2(2.0, 2.0)), color);
    }
    paint_step_box(ui, rect, fill, border, top_highlight);
    if let Some(rivet) = corner_rivet {
        let s = 2.0;
        let inner = rect.shrink(3.0);
        for pos in [
            pos2(inner.left(), inner.top()),
            pos2(inner.right() - s, inner.top()),
            pos2(inner.left(), inner.bottom() - s),
            pos2(inner.right() - s, inner.bottom() - s),
        ] {
            ui.painter().rect_filled(
                Rect::from_min_size(pos, vec2(s, s)),
                CornerRadius::ZERO,
                rivet,
            );
        }
    }
}

pub fn paint_sprite(ui: &Ui, rect: Rect, texture: &TextureHandle, tint: Color32) {
    egui::Image::new(texture).tint(tint).paint_at(ui, rect);
}
/// Respiro depois de cada seção, somado ao espaçamento normal entre os itens.
pub const SECTION_GAP: f32 = 20.0;

/// Seção sem caixa: ícone, título, selo e uma régua tracejada até a direita; o conteúdo
/// vem logo abaixo.
pub fn section<R>(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: Option<PixelIcon>,
    title: &str,
    badge: Option<(&str, Color32)>,
    content: impl FnOnce(&mut Ui) -> R,
) -> R {
    let available = ui.available_width();
    let result = ui.vertical(|ui| {
        ui.set_width(available);
        let spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 7.0;
        let (rect, header) = ui.allocate_exact_size(vec2(available, 18.0), Sense::hover());
        ui.spacing_mut().item_spacing.y = spacing;
        // O título e o selo são desenhados à mão; sem isto, leitores de tela não os veem.
        header.widget_info(|| {
            let name = match badge {
                Some((badge_text, _)) => format!("{title}, {badge_text}"),
                None => title.to_owned(),
            };
            egui::WidgetInfo::labeled(egui::Role::Heading, true, name)
        });

        let mut x = rect.left();
        if let Some(icon_kind) = icon {
            let icon_rect =
                Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(16.0, 16.0));
            paint_sprite(ui, icon_rect, assets.icon(icon_kind), Color32::WHITE);
            x += 23.0;
        }
        let drawn = ui.painter().text(
            pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            pixel_font(15.0),
            TEXT_SECONDARY,
        );
        x = drawn.right() + 7.0;
        if let Some((badge_text, color)) = badge {
            let galley = ui.painter().layout_no_wrap(badge_text.to_owned(), pixel_font(9.0), color);
            let tag = Rect::from_min_size(
                pos2(x, rect.center().y - 7.0),
                vec2(galley.size().x + 10.0, 14.0),
            );
            ui.painter().rect_filled(tag, CornerRadius::ZERO, INK);
            ui.painter().galley(
                pos2(tag.left() + 5.0, tag.center().y - galley.size().y / 2.0),
                galley,
                color,
            );
            x = tag.right() + 7.0;
        }
        paint_dashed_rule(ui, pos2(x, rect.center().y - 1.0), rect.right());

        content(ui)
    });
    ui.add_space(SECTION_GAP);
    result.inner
}

/// Régua tracejada de 2 px: traços de 4 px com 4 px de espaço, de `from` até `to_x`.
pub fn paint_dashed_rule(ui: &Ui, from: Pos2, to_x: f32) {
    let mut x = from.x;
    while x < to_x {
        let dash = Rect::from_min_max(pos2(x, from.y), pos2((x + 4.0).min(to_x), from.y + 2.0));
        ui.painter().rect_filled(dash, CornerRadius::ZERO, BORDER_STEEL);
        x += 8.0;
    }
}
/// Linha "▸ título … resumo" que abre ao clicar; começa fechada. Sem animação, para não
/// pedir quadros.
pub fn fold_row(
    ui: &mut Ui,
    id_salt: &str,
    title: &str,
    summary: Option<(&str, Color32)>,
    body: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(id_salt);
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let size = vec2(ui.available_width(), 22.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        state.toggle(ui);
        state.store(ui.ctx());
    }
    let open = state.is_open();
    response.widget_info(|| {
        let name = match summary {
            Some((summary, _)) => format!("{title}: {summary}"),
            None => title.to_owned(),
        };
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
    });
    let color = if response.hovered() { TEXT_PRIMARY } else { TEXT_SECONDARY };
    let center = pos2(rect.left() + 5.0, rect.center().y);
    let arrow = if open {
        [vec2(-4.0, -2.0), vec2(4.0, -2.0), vec2(0.0, 3.0)]
    } else {
        [vec2(-2.0, -4.0), vec2(3.0, 0.0), vec2(-2.0, 4.0)]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        arrow.map(|offset| center + offset).to_vec(),
        color,
        Stroke::NONE,
    ));
    let mut right = rect.right();
    if let Some((summary, summary_color)) = summary {
        let drawn = ui.painter().text(
            pos2(right, rect.center().y),
            Align2::RIGHT_CENTER,
            summary,
            mono_font(14.0),
            summary_color,
        );
        right = drawn.left() - 8.0;
    }
    let left = rect.left() + 15.0;
    let mut job =
        egui::text::LayoutJob::simple_singleline(title.to_owned(), body_font(13.0), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(right - left);
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, color);
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if elided {
        response.on_hover_text(title);
    }
    if open {
        body(ui);
    }
}

pub fn heading(title: &str) -> RichText {
    pixel_heading(title)
}

/// Botão pixelado interativo com profundidade 3D e ícone opcional.
pub fn pixel_button(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: Option<PixelIcon>,
    text: &str,
    fill: Color32,
    shadow_ledge: Color32,
    min_size: Vec2,
) -> Response {
    button(ui, assets, icon, text, fill, shadow_ledge, min_size, f32::INFINITY)
}

/// O botão "Cancelar", vermelho em todas as telas.
pub fn cancel_button(ui: &mut Ui, assets: &PixelAssets, min_size: Vec2) -> Response {
    pixel_button(ui, assets, None, "Cancelar", RED, RED_DARK, min_size)
}

/// Como [`pixel_button`], para textos de fora, como nomes: o que não cabe na largura
/// disponível é cortado, e o texto inteiro aparece na dica.
pub fn pixel_button_truncated(
    ui: &mut Ui,
    assets: &PixelAssets,
    text: &str,
    fill: Color32,
    shadow_ledge: Color32,
    min_size: Vec2,
) -> Response {
    let max_text = ui.available_width() - 22.0;
    button(ui, assets, None, text, fill, shadow_ledge, min_size, max_text)
}

#[allow(clippy::too_many_arguments)]
fn button(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: Option<PixelIcon>,
    text: &str,
    fill: Color32,
    shadow_ledge: Color32,
    min_size: Vec2,
    max_text: f32,
) -> Response {
    let enabled = ui.is_enabled();
    let text_color = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::new(13.0, egui::FontFamily::Proportional),
        text_color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_text);
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let icon_space = if icon.is_some() { 22.0 } else { 0.0 };
    let total_w = icon_space + galley.size().x;
    let alloc_size = vec2(min_size.x.max(total_w + 22.0), min_size.y);

    let (rect, response) = ui.allocate_exact_size(alloc_size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let pressed = enabled && response.is_pointer_button_down_on();
    let hovered = enabled && response.hovered();

    let (bg, border, highlight) = if !enabled {
        (SURFACE_SUNKEN, BORDER_STEEL, BORDER_STEEL)
    } else if pressed {
        (shadow_ledge, ACCENT_GLOW, shadow_ledge)
    } else if hovered {
        (fill.gamma_multiply(1.12), ACCENT_GLOW, TEXT_PRIMARY.gamma_multiply(0.35))
    } else {
        (fill, INK, TEXT_PRIMARY.gamma_multiply(0.24))
    };

    let draw_rect = if pressed { rect.translate(vec2(0.0, 2.0)) } else { rect };
    if enabled && !pressed {
        paint_step_fill(ui, rect.translate(vec2(0.0, 2.0)), PIXEL_SHADOW);
        let ledge = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.bottom() - 3.0),
            pos2(rect.right() - 1.0, rect.bottom()),
        );
        ui.painter().rect_filled(ledge, CornerRadius::ZERO, shadow_ledge);
    }

    paint_pixel_box(ui, draw_rect, bg, border, Some(highlight), None, None);
    focus_ring(ui, &response, draw_rect, CornerRadius::same(PIXEL_RADIUS));

    let start_x = draw_rect.center().x - total_w / 2.0;

    if let Some(kind) = icon {
        let icon_rect =
            Rect::from_center_size(pos2(start_x + 8.0, draw_rect.center().y), vec2(16.0, 16.0));
        let tint = if enabled { Color32::WHITE } else { TEXT_MUTED };
        paint_sprite(ui, icon_rect, assets.icon(kind), tint);
    }
    ui.painter().galley(
        pos2(start_x + icon_space, draw_rect.center().y - galley.size().y / 2.0),
        galley,
        text_color,
    );

    let response = if elided {
        response.on_hover_ui(|ui| {
            // A dica padrão é mais larga que a janela do Keep.
            ui.set_max_width(280.0);
            ui.label(text);
        })
    } else {
        response
    };
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// Botão hero de transmissão com contorno pixelado, profundidade 3D e pixels luminosos
/// percorrendo a borda quando ativo ou sob o cursor.
#[allow(clippy::too_many_arguments)]
pub fn broadcast_button(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: PixelIcon,
    text: &str,
    shortcut: Option<&str>,
    fill: Color32,
    ledge_color: Color32,
    spark_color: Color32,
    animate_spark: bool,
) -> Response {
    let size = vec2(ui.available_width(), BROADCAST_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let label = match shortcut {
        Some(keys) => format!("{text} ({keys})"),
        None => text.to_owned(),
    };
    response
        .widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, enabled, label.clone()));

    let pressed = enabled && response.is_pointer_button_down_on();
    let hovered = enabled && response.hovered();
    let focused = ui.ctx().input(|i| i.focused);
    let active_fx = enabled && (hovered || (animate_spark && focused));

    if active_fx && focused {
        ui.ctx().request_repaint_after(Duration::from_millis(65));
    }

    let (bg, border, top_rim) = if !enabled {
        (SURFACE_SUNKEN, BORDER_STEEL, BORDER_STEEL)
    } else if pressed {
        (ledge_color, spark_color, ledge_color)
    } else if hovered {
        (fill.gamma_multiply(1.14), spark_color, TEXT_PRIMARY.gamma_multiply(0.42))
    } else {
        (fill, INK, spark_color.gamma_multiply(0.75))
    };

    let body = if pressed { rect.translate(vec2(0.0, 2.0)) } else { rect };
    if enabled && !pressed {
        paint_step_fill(ui, rect.translate(vec2(2.0, 3.0)), PIXEL_SHADOW);
        let under = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.bottom() - 4.0),
            pos2(rect.right() - 1.0, rect.bottom()),
        );
        ui.painter().rect_filled(under, CornerRadius::ZERO, ledge_color);
    }

    paint_pixel_box(ui, body, bg, border, Some(top_rim), None, Some(COPPER_LIGHT));

    // Pixels luminosos percorrendo o contorno no hover ou durante a transmissão.
    if active_fx {
        let t = ui.ctx().input(|i| i.time) as f32;
        paint_perimeter_spark(ui, body, t * 0.45, spark_color);
        paint_perimeter_spark(ui, body, t * 0.45 + 0.5, TEXT_PRIMARY);
    }

    focus_ring(ui, &response, body, CornerRadius::same(PIXEL_RADIUS));

    let text_color = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
    // O nome para leitores de tela fica em caixa normal; só o desenho vai em maiúsculas.
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_uppercase(),
        pixel_font(BROADCAST_TITLE),
        text_color,
    );
    job.wrap =
        egui::text::TextWrapping::truncate_at_width(body.width() - 20.0 - BROADCAST_ICON_SPACE);
    let title = ui.painter().layout_job(job);
    let elided = title.elided;

    // Ícone e coluna (título e teclinhas) são centralizados juntos.
    let total_w = broadcast_content_width(ui, text, shortcut).min(body.width() - 20.0);
    let left = (body.center().x - total_w / 2.0).round();
    let icon_rect = Rect::from_center_size(pos2(left + 12.0, body.center().y), vec2(24.0, 24.0));
    paint_sprite(
        ui,
        icon_rect,
        assets.icon(icon),
        if enabled { Color32::WHITE } else { TEXT_MUTED },
    );

    let x = left + BROADCAST_ICON_SPACE;
    let keys_h = if shortcut.is_some() { KEY_HEIGHT + 2.0 } else { 0.0 };
    let top = (body.center().y - (title.size().y + keys_h) / 2.0).round();
    let below = top + title.size().y + 2.0;
    ui.painter().galley(pos2(x, top), title, text_color);
    if let Some(keys) = shortcut {
        let shade = Color32::from_black_alpha(90);
        paint_keys(ui, pos2(x, below), keys, text_color, shade, shade);
    }

    let response = if elided { response.on_hover_text(text) } else { response };
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

const BROADCAST_HEIGHT: f32 = 54.0;
const BROADCAST_TITLE: f32 = 15.0;
/// O ícone de 24 px e o espaço até o texto.
const BROADCAST_ICON_SPACE: f32 = 34.0;
pub const KEY_HEIGHT: f32 = 13.0;
const KEY_FONT: f32 = 8.0;
const KEY_PADDING: f32 = 4.0;
const KEY_GAP: f32 = 3.0;

/// As teclas de um atalho como `Ctrl+Shift+F9`, uma a uma.
pub fn shortcut_keys(text: &str) -> Vec<&str> {
    text.split('+').collect()
}

fn text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), pixel_font(size), TEXT_PRIMARY).size().x
}

/// A largura do bloco do botão grande: o ícone e o que for maior, o título ou as teclas.
pub fn broadcast_content_width(ui: &Ui, text: &str, shortcut: Option<&str>) -> f32 {
    let title = text_width(ui, &text.to_uppercase(), BROADCAST_TITLE);
    let keys = shortcut.map_or(0.0, |shortcut| keys_width(ui, shortcut));
    BROADCAST_ICON_SPACE + title.max(keys)
}

/// A largura das teclinhas de um atalho.
pub fn keys_width(ui: &Ui, shortcut: &str) -> f32 {
    let keys = shortcut_keys(shortcut);
    let caps: f32 = keys
        .iter()
        .map(|key| text_width(ui, &key.to_uppercase(), KEY_FONT) + 2.0 * KEY_PADDING)
        .sum();
    let joins = keys.len().saturating_sub(1) as f32;
    caps + joins * (text_width(ui, "+", KEY_FONT) + 2.0 * KEY_GAP)
}

/// Teclinhas com "+" entre elas, a partir do canto superior esquerdo.
pub fn paint_keys(
    ui: &Ui,
    from: Pos2,
    shortcut: &str,
    color: Color32,
    cap_fill: Color32,
    ledge_fill: Color32,
) {
    let painter = ui.painter();
    let mut x = from.x;
    for (index, key) in shortcut_keys(shortcut).into_iter().enumerate() {
        if index > 0 {
            let plus = painter.text(
                pos2(x + KEY_GAP, from.y + KEY_HEIGHT / 2.0),
                Align2::LEFT_CENTER,
                "+",
                pixel_font(KEY_FONT),
                color.gamma_multiply(0.55),
            );
            x = plus.right() + KEY_GAP;
        }
        let galley = painter.layout_no_wrap(key.to_uppercase(), pixel_font(KEY_FONT), color);
        let cap = Rect::from_min_size(
            pos2(x, from.y),
            vec2(galley.size().x + 2.0 * KEY_PADDING, KEY_HEIGHT),
        );
        painter.rect_filled(cap, CornerRadius::ZERO, cap_fill);
        let ledge = Rect::from_min_max(pos2(cap.left(), cap.bottom() - 2.0), cap.max);
        painter.rect_filled(ledge, CornerRadius::ZERO, ledge_fill);
        let at = pos2(cap.left() + KEY_PADDING, cap.center().y - galley.size().y / 2.0 - 0.5);
        painter.galley(at, galley, color);
        x = cap.right();
    }
}
/// O tamanho natural de um botão-chave: a legenda mais o espaço do indicador.
pub fn toggle_chip_size(ui: &Ui, label: &str) -> egui::Vec2 {
    let galley = ui.painter().layout_no_wrap(label.to_uppercase(), pixel_font(9.0), TEXT_PRIMARY);
    vec2(galley.size().x + 32.0, 22.0)
}

/// Botão-chave pequeno num tamanho dado, para alinhar chaves em coluna. O indicador é um
/// LED verde cheio quando ligado e só contorno quando desligado; indisponível, leva um traço.
pub fn toggle_chip_sized(ui: &mut Ui, on: &mut bool, label: &str, size: egui::Vec2) -> Response {
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(label.to_uppercase(), pixel_font(9.0), TEXT_PRIMARY);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *on, label));
    let (fill, highlight, color) = if *on {
        (CHIP_ON, CHIP_ON_LIGHT, TEXT_PRIMARY)
    } else {
        (SURFACE_ELEVATED, BORDER_STEEL, TEXT_SECONDARY)
    };
    let border = if response.hovered() && enabled { ACCENT_GLOW } else { INK };
    paint_pixel_box(ui, rect, fill, border, Some(highlight), Some(PIXEL_SHADOW), None);
    let at = pos2(rect.left() + 9.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley_with_override_text_color(at, galley, color);
    let led = Rect::from_center_size(pos2(rect.right() - 11.0, rect.center().y), vec2(8.0, 8.0));
    ui.painter().rect_filled(led, CornerRadius::ZERO, INK);
    if *on {
        ui.painter().rect_filled(led.shrink(1.0), CornerRadius::ZERO, GREEN);
    } else {
        // Contorno vazio: a diferença não depende da cor.
        ui.painter().rect_filled(led.shrink(1.0), CornerRadius::ZERO, BORDER_STEEL);
        ui.painter().rect_filled(led.shrink(2.0), CornerRadius::ZERO, fill);
        if !enabled {
            let dash = Rect::from_center_size(led.center(), vec2(4.0, 2.0));
            ui.painter().rect_filled(dash, CornerRadius::ZERO, BORDER_STEEL);
        }
    }
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

fn paint_perimeter_spark(ui: &Ui, rect: Rect, phase: f32, color: Color32) {
    let p = phase.rem_euclid(1.0);
    let w = rect.width();
    let h = rect.height();
    let perimeter = 2.0 * (w + h);
    let d = p * perimeter;
    let pos = if d < w {
        pos2(rect.left() + d, rect.top())
    } else if d < w + h {
        pos2(rect.right() - 3.0, rect.top() + (d - w))
    } else if d < 2.0 * w + h {
        pos2(rect.right() - (d - w - h) - 3.0, rect.bottom() - 3.0)
    } else {
        pos2(rect.left(), rect.bottom() - (d - 2.0 * w - h) - 3.0)
    };
    ui.painter().rect_filled(Rect::from_min_size(pos, vec2(4.0, 4.0)), CornerRadius::ZERO, color);
}

/// Interruptor físico em pixel art para opções booleanas, com suporte completo a teclado.
pub fn pixel_switch(
    ui: &mut Ui,
    checked: &mut bool,
    label: &str,
    active_color: Color32,
) -> Response {
    ui.horizontal(|ui| {
        let response = pixel_toggle(ui, checked, label, active_color);
        let enabled = ui.is_enabled();
        let text_color = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
        let text_response =
            // Clicável, mas sem foco próprio: o interruptor é um só ponto do Tab.
            ui.add(egui::Label::new(body_text(label, 13.5, text_color)).sense(Sense::CLICK));
        if text_response.clicked() && enabled {
            *checked = !*checked;
        }
        response | text_response
    })
    .inner
}

/// Só o interruptor, sem texto ao lado; `label` é o nome dele para leitores de tela.
pub fn pixel_toggle(
    ui: &mut Ui,
    checked: &mut bool,
    label: &str,
    active_color: Color32,
) -> Response {
    let (switch_rect, response) = ui.allocate_exact_size(vec2(34.0, 18.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *checked, label)
    });
    if response.clicked() {
        *checked = !*checked;
    }
    let enabled = ui.is_enabled();
    let housing_fill = if !enabled {
        SURFACE_SUNKEN
    } else if *checked {
        active_color.gamma_multiply(0.32)
    } else {
        SURFACE_SUNKEN
    };
    let border = if response.hovered() && enabled { ACCENT_GLOW } else { INK };
    paint_pixel_box(ui, switch_rect, housing_fill, border, None, None, None);

    let knob_x = if *checked { switch_rect.right() - 15.0 } else { switch_rect.left() + 3.0 };
    let knob_rect = Rect::from_min_size(pos2(knob_x, switch_rect.top() + 3.0), vec2(12.0, 12.0));
    let knob_color = if !enabled {
        BORDER_STEEL
    } else if *checked {
        active_color
    } else {
        TEXT_MUTED
    };
    paint_pixel_box(
        ui,
        knob_rect,
        knob_color,
        INK,
        Some(TEXT_PRIMARY.gamma_multiply(0.45)),
        None,
        None,
    );
    focus_ring(ui, &response, switch_rect, CornerRadius::same(PIXEL_RADIUS));
    response
}

/// Banco de teclas segmentado em pixel art (ex.: `720p | 1080p | 1440p`).
///
/// `label` é o nome do grupo para leitores de tela. O Tab para uma vez por grupo, na opção
/// escolhida, e as setas trocam a escolha enquanto o grupo tem o foco.
pub fn pixel_segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    label: &str,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    pixel_segmented_some(ui, label, current, options, |_| true)
}

/// [`pixel_segmented`] em que só dá para escolher as opções aceitas por `available`.
pub fn pixel_segmented_some<T: PartialEq + Copy>(
    ui: &mut Ui,
    label: &str,
    current: &mut T,
    options: &[(T, &str)],
    available: impl Fn(T) -> bool,
) -> bool {
    let mut changed = false;
    let group = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let enabled = ui.is_enabled();
        // O lugar de todas vem antes: as setas valem já para o desenho deste quadro.
        let slots: Vec<(egui::Id, Rect)> = options
            .iter()
            .map(|(_, label)| {
                let text_galley =
                    ui.painter().layout_no_wrap((*label).to_owned(), body_font(12.5), TEXT_PRIMARY);
                let width = (text_galley.size().x + 16.0).max(52.0);
                ui.allocate_space(vec2(width, 26.0))
            })
            .collect();
        let mut focused = slots.iter().position(|&(id, _)| ui.memory(|m| m.has_focus(id)));
        if enabled
            && let Some(from) = focused
            && let Some(steps) = take_arrows(ui)
        {
            let to = (from as isize + steps).rem_euclid(options.len() as isize) as usize;
            let to = if available(options[to].0) { to } else { from };
            ui.memory_mut(|memory| {
                // Sem isto, o egui também levaria o foco para o controle ao lado da seta.
                memory.move_focus(egui::FocusDirection::None);
                memory.request_focus(slots[to].0);
            });
            focused = Some(to);
            if *current != options[to].0 {
                *current = options[to].0;
                changed = true;
            }
        }
        let tab_stop = focused
            .or_else(|| options.iter().position(|(value, _)| *value == *current))
            .unwrap_or(0);
        for (index, ((value, label), (id, rect))) in options.iter().zip(slots).enumerate() {
            let selected = *current == *value;
            let enabled = enabled && available(*value);
            let sense = if index == tab_stop { Sense::click() } else { Sense::CLICK };
            let response = ui.interact(rect, id, sense);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, *label)
            });
            if response.clicked() && enabled && !selected {
                *current = *value;
                changed = true;
            }
            let selected = *current == *value;
            let (fill, border, highlight, text_col) = if !enabled {
                let f = if selected { ACCENT_DARK.gamma_multiply(0.55) } else { SURFACE_SUNKEN };
                (f, BORDER_STEEL, None, TEXT_MUTED)
            } else if selected {
                (ACCENT, ACCENT_GLOW, Some(ACCENT_GLOW), TEXT_PRIMARY)
            } else if response.hovered() {
                (SURFACE_ELEVATED, ACCENT_GLOW, Some(BORDER_STEEL), TEXT_PRIMARY)
            } else {
                (SURFACE_SUNKEN, INK, None, TEXT_SECONDARY)
            };
            paint_pixel_box(ui, rect, fill, border, highlight, None, None);
            focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));

            // A mesma fonte nas duas situações: a seleção aparece no fundo, na borda e no
            // marcador, e o texto não muda de largura nem de desenho ao ser escolhido.
            if selected {
                let pip = Rect::from_min_size(rect.left_top() + vec2(3.0, 3.0), vec2(3.0, 3.0));
                let pip_color = if enabled { COPPER_LIGHT } else { TEXT_MUTED };
                ui.painter().rect_filled(pip, CornerRadius::ZERO, pip_color);
            }
            let galley =
                ui.painter().layout_no_wrap((*label).to_owned(), body_font(12.5), text_col);
            ui.painter().galley(
                pos2(
                    rect.center().x - galley.size().x / 2.0,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                text_col,
            );
            if enabled {
                response.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
    });
    ui.ctx().accesskit_node_builder(group.response.id, |node| {
        node.set_role(egui::accesskit::Role::RadioGroup);
        node.set_label(label);
    });
    changed
}

/// Tira da entrada as setas apertadas e diz quantas posições elas andam, se houve alguma.
fn take_arrows(ui: &Ui) -> Option<isize> {
    ui.input_mut(|input| {
        let mut steps = None;
        for (key, step) in [
            (egui::Key::ArrowRight, 1),
            (egui::Key::ArrowDown, 1),
            (egui::Key::ArrowLeft, -1),
            (egui::Key::ArrowUp, -1),
        ] {
            while input.consume_key(egui::Modifiers::NONE, key) {
                *steps.get_or_insert(0) += step;
            }
        }
        steps
    })
}

/// Fader estilo mesa de mixagem retrô com trilha rebaixada, marca de 100% e botão chanfrado.
pub fn pixel_fader(
    ui: &mut Ui,
    value: &mut u32,
    range: RangeInclusive<u32>,
    unity_mark: Option<u32>,
    label: &str,
) -> Response {
    let min = *range.start() as f32;
    let max = *range.end() as f32;
    let available = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(available, 26.0), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), f64::from(*value), label));

    if (response.dragged() || response.clicked())
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let track_left = rect.left() + 8.0;
        let track_right = rect.right() - 8.0;
        let t = ((pointer.x - track_left) / (track_right - track_left).max(1.0)).clamp(0.0, 1.0);
        let raw = min + t * (max - min);
        let snapped = ((raw / 5.0).round() * 5.0).clamp(min, max) as u32;
        *value = snapped;
    }
    if response.has_focus() {
        // As setas são do fader enquanto ele tem o foco: sem isso, elas mudariam o foco.
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let (start, end) = (*range.start() as i32, *range.end() as i32);
        let mut next = *value as i32;
        ui.input_mut(|i| {
            for (key, step) in [
                (egui::Key::ArrowRight, 5),
                (egui::Key::ArrowUp, 5),
                (egui::Key::ArrowLeft, -5),
                (egui::Key::ArrowDown, -5),
                (egui::Key::PageUp, 25),
                (egui::Key::PageDown, -25),
            ] {
                while i.consume_key(egui::Modifiers::NONE, key) {
                    next = (next + step).clamp(start, end);
                }
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Home) {
                next = start;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::End) {
                next = end;
            }
        });
        *value = next as u32;
    }
    // Leitores de tela ajustam o volume pelas ações de aumentar e diminuir, como no `Slider`.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.add_action(egui::accesskit::Action::Increment);
        node.add_action(egui::accesskit::Action::Decrement);
    });
    let (more, less) = ui.input(|i| {
        (
            i.num_accesskit_action_requests(response.id, egui::accesskit::Action::Increment),
            i.num_accesskit_action_requests(response.id, egui::accesskit::Action::Decrement),
        )
    });
    if more != 0 || less != 0 {
        let next = *value as i32 + 5 * (more as i32 - less as i32);
        *value = next.clamp(*range.start() as i32, *range.end() as i32) as u32;
    }

    let track_rect = Rect::from_min_max(
        pos2(rect.left() + 6.0, rect.center().y - 4.0),
        pos2(rect.right() - 6.0, rect.center().y + 4.0),
    );
    paint_pixel_box(ui, track_rect, SURFACE_SUNKEN, INK, None, None, None);

    let frac = ((*value as f32 - min) / (max - min).max(1.0)).clamp(0.0, 1.0);
    let fill_color = if unity_mark.is_some_and(|u| *value > u) { YELLOW } else { ACCENT };
    let fill_w = (track_rect.width() - 4.0) * frac;
    if fill_w > 1.0 {
        let fill_rect = Rect::from_min_size(
            track_rect.min + vec2(2.0, 2.0),
            vec2(fill_w, track_rect.height() - 4.0),
        );
        ui.painter().rect_filled(fill_rect, CornerRadius::ZERO, fill_color);
    }

    if let Some(mark) = unity_mark {
        let u_frac = ((mark as f32 - min) / (max - min).max(1.0)).clamp(0.0, 1.0);
        let mx = track_rect.left() + 1.0 + (track_rect.width() - 2.0) * u_frac;
        ui.painter().line_segment(
            [pos2(mx, rect.top() + 2.0), pos2(mx, rect.bottom() - 2.0)],
            Stroke::new(1.5, COPPER),
        );
    }

    let cap_x = (track_rect.left() + (track_rect.width() - 14.0) * frac).round();
    let cap_rect = Rect::from_min_size(pos2(cap_x, rect.center().y - 9.0), vec2(14.0, 18.0));
    let cap_border = if response.hovered() || response.dragged() { ACCENT_GLOW } else { INK };
    paint_pixel_box(
        ui,
        cap_rect,
        TEXT_PRIMARY,
        cap_border,
        Some(Color32::WHITE),
        Some(PIXEL_SHADOW),
        None,
    );
    // Ranhura central de cobre no fader
    ui.painter().line_segment(
        [
            pos2(cap_rect.center().x, cap_rect.top() + 4.0),
            pos2(cap_rect.center().x, cap_rect.bottom() - 4.0),
        ],
        Stroke::new(2.0, COPPER),
    );
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    response.on_hover_cursor(egui::CursorIcon::Grab)
}

/// Medidor de áudio segmentado em LEDs pixelados (24 blocos).
pub fn segmented_vu_meter(ui: &mut Ui, level: f32, active: bool) {
    const SEGMENTS: usize = 24;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
    paint_pixel_box(ui, rect, SURFACE_SUNKEN, INK, None, None, None);

    let inner = rect.shrink(2.0);
    let gap = 2.0;
    let seg_w = ((inner.width() - gap * (SEGMENTS - 1) as f32) / SEGMENTS as f32).max(2.0);
    let lit = if active { (level.clamp(0.0, 1.0) * SEGMENTS as f32).round() as usize } else { 0 };

    for i in 0..SEGMENTS {
        let x = inner.left() + i as f32 * (seg_w + gap);
        let seg_rect = Rect::from_min_size(pos2(x, inner.top()), vec2(seg_w, inner.height()));
        let color = if i < lit {
            if i >= SEGMENTS - 3 {
                RED
            } else if i >= SEGMENTS - 7 {
                YELLOW
            } else {
                GREEN
            }
        } else {
            SURFACE
        };
        ui.painter().rect_filled(seg_rect, CornerRadius::ZERO, color);
    }
}

/// Barra de progresso segmentada em pixel art (ex.: franquia Cloudflare).
pub fn segmented_progress_bar(ui: &mut Ui, share: f32, fill_color: Color32) {
    const SEGMENTS: usize = 20;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 12.0), Sense::hover());
    paint_pixel_box(ui, rect, SURFACE_SUNKEN, INK, None, None, None);
    let inner = rect.shrink(2.0);
    let gap = 2.0;
    let seg_w = ((inner.width() - gap * (SEGMENTS - 1) as f32) / SEGMENTS as f32).max(2.0);
    let lit = (share.clamp(0.0, 1.0) * SEGMENTS as f32).round() as usize;
    for i in 0..SEGMENTS {
        let x = inner.left() + i as f32 * (seg_w + gap);
        let seg = Rect::from_min_size(pos2(x, inner.top()), vec2(seg_w, inner.height()));
        let col = if i < lit { fill_color } else { SURFACE };
        ui.painter().rect_filled(seg, CornerRadius::ZERO, col);
    }
}

/// Foto real do usuário dentro de uma moldura pixelada sem filtros destrutivos.
pub fn pixel_avatar(
    ui: &mut Ui,
    rect: Rect,
    photo: Option<&TextureHandle>,
    initial_text: &str,
    ring_color: Color32,
    badge_fill: Color32,
) {
    // Moldura pixelada externa (sombra + borda INK + anel colorido)
    ui.painter().rect_filled(
        rect.translate(vec2(1.0, 1.0)),
        CornerRadius::same(PIXEL_RADIUS),
        PIXEL_SHADOW,
    );
    ui.painter().rect_filled(rect, CornerRadius::same(PIXEL_RADIUS), INK);
    let ring_rect = rect.shrink(1.0);
    ui.painter().rect_filled(ring_rect, CornerRadius::same(PIXEL_RADIUS), ring_color);
    let photo_rect = rect.shrink(3.0);

    match photo {
        Some(texture) => {
            egui::Image::new(texture).corner_radius(CornerRadius::same(1)).paint_at(ui, photo_rect);
        }
        None => {
            ui.painter().rect_filled(photo_rect, CornerRadius::ZERO, badge_fill);
            ui.painter().text(
                photo_rect.center(),
                Align2::CENTER_CENTER,
                initial_text,
                pixel_font(16.0),
                TEXT_PRIMARY,
            );
        }
    }
}

/// Um "?" em moldura pixelada que abre a explicação da opção ao lado com um clique.
pub fn help(ui: &mut Ui, text: &str) {
    let (area, response) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
    response.widget_info(|| {
        let name = format!("Ajuda: {text}");
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
    });
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
    let active = open || response.hovered();
    let bg = if active { SURFACE_ELEVATED } else { SURFACE_SUNKEN };
    let border = if active { ACCENT_GLOW } else { BORDER_STEEL };
    let fg = if active { TEXT_PRIMARY } else { TEXT_SECONDARY };
    paint_pixel_box(ui, area, bg, border, None, None, None);
    focus_ring(ui, &response, area, CornerRadius::same(PIXEL_RADIUS));
    ui.painter().text(area.center(), Align2::CENTER_CENTER, "?", pixel_font(12.0), fg);
    Popup::from_toggle_button_response(&response).width(260.0).show(|ui| {
        ui.add(egui::Label::new(body_text(text, 13.0, TEXT_PRIMARY)).wrap());
    });
}

/// Botão quadrado em moldura pixelada com sprite `16×16` em cache.
pub fn pixel_icon_button(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: PixelIcon,
    label: &str,
    selected: bool,
) -> Response {
    let (area, response) = ui.allocate_exact_size(Vec2::splat(ICON_BUTTON), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let fill = if selected {
        ACCENT
    } else if hovered {
        SURFACE_ELEVATED
    } else {
        SURFACE_SUNKEN
    };
    let border = if selected || hovered { ACCENT_GLOW } else { INK };
    paint_pixel_box(ui, area, fill, border, Some(BORDER_STEEL), None, None);
    focus_ring(ui, &response, area, CornerRadius::same(PIXEL_RADIUS));

    let icon_rect = Rect::from_center_size(area.center(), vec2(16.0, 16.0));
    paint_sprite(
        ui,
        icon_rect,
        assets.icon(icon),
        if enabled { Color32::WHITE } else { TEXT_MUTED },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
}

/// Corta textos longos, como títulos de janelas.
pub fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        text.chars().take(limit.saturating_sub(1)).chain(['…']).collect()
    }
}

/// "1 pessoa assistindo", com o plural certo.
pub fn watching(count: usize) -> String {
    match count {
        0 => "ninguém assistindo".to_owned(),
        1 => "1 pessoa assistindo".to_owned(),
        n => format!("{n} pessoas assistindo"),
    }
}

#[cfg(test)]
pub(in crate::ui) mod tests {
    use super::super::theme::fallback_font;
    use super::*;
    use eframe::egui::Shape;

    /// Um quadro sem janela, com os nomes para leitores de tela, apertando `keys`.
    pub(in crate::ui) fn frame(
        context: &egui::Context,
        keys: &[egui::Key],
        draw: impl FnMut(&mut Ui),
    ) -> egui::FullOutput {
        let installed = egui::Id::unique("keep_test_fonts_installed");
        if !context.data(|d| d.get_temp::<bool>(installed).unwrap_or(false)) {
            super::super::theme::install_fonts(context);
            context.data_mut(|d| d.insert_temp(installed, true));
        }
        context.enable_accesskit();
        let events = keys
            .iter()
            .map(|&key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            })
            .collect();
        let input = egui::RawInput { events, ..Default::default() };
        let mut output = context.run_ui(input, draw);
        output.textures_delta.clear();
        output
    }

    pub(in crate::ui) fn has_ring(output: &egui::FullOutput) -> bool {
        fn ring(shape: &Shape) -> bool {
            match shape {
                Shape::Rect(rect) => rect.stroke.color == FOCUS,
                Shape::Circle(circle) => circle.stroke.color == FOCUS,
                Shape::Vec(shapes) => shapes.iter().any(ring),
                _ => false,
            }
        }
        output.shapes.iter().any(|clipped| ring(&clipped.shape))
    }

    pub(in crate::ui) fn labels(output: &egui::FullOutput) -> Vec<String> {
        let update = output.platform_output.accesskit_update.as_ref();
        update.map_or_else(Vec::new, |update| {
            update
                .nodes
                .iter()
                .filter_map(|(_, node)| node.label().or_else(|| node.value()))
                .map(str::to_owned)
                .collect()
        })
    }

    #[test]
    fn the_help_mark_can_be_found_with_the_keyboard() {
        fn collect<'a>(shape: &'a Shape, out: &mut Vec<&'a Shape>) {
            match shape {
                Shape::Vec(shapes) => {
                    for s in shapes {
                        collect(s, out);
                    }
                }
                other => out.push(other),
            }
        }

        let context = egui::Context::default();
        let has_pixel_glyph = std::cell::Cell::new(false);
        let draw = |ui: &mut Ui| {
            has_pixel_glyph.set(ui.fonts_mut(|f| f.has_glyph(&pixel_font(12.0), '?')));
            help(ui, "Explica.");
        };
        assert!(!has_ring(&frame(&context, &[], draw)));
        assert!(has_pixel_glyph.get(), "fonte pixel não registrada no contexto de teste");
        frame(&context, &[egui::Key::Tab], draw);
        let focused = frame(&context, &[], draw);
        assert!(has_ring(&focused));

        let mut flat = Vec::new();
        for clipped in &focused.shapes {
            collect(&clipped.shape, &mut flat);
        }
        let box_idx = flat
            .iter()
            .position(|s| matches!(s, Shape::Rect(r) if r.fill == SURFACE_SUNKEN))
            .expect("caixa do botão de ajuda");
        let ring_idx = flat
            .iter()
            .position(|s| matches!(s, Shape::Rect(r) if r.stroke.color == FOCUS))
            .expect("anel de foco");
        assert!(ring_idx > box_idx, "anel de foco ({ring_idx}) coberto pela caixa ({box_idx})");

        let names = labels(&focused);
        assert!(names.contains(&"Ajuda: Explica.".to_owned()), "{names:?}");
    }

    #[test]
    fn the_fader_follows_the_arrows_in_steps_of_five_and_keeps_the_focus() {
        let context = egui::Context::default();
        let mut volume = 100_u32;
        let mut draw = |ui: &mut Ui| {
            pixel_fader(ui, &mut volume, 0..=300, Some(100), "Volume");
        };
        frame(&context, &[], &mut draw);
        frame(&context, &[egui::Key::Tab], &mut draw);
        frame(&context, &[], &mut draw);
        let focused = context.memory(|memory| memory.focused());
        assert!(focused.is_some(), "o fader precisa ser alcançado pelo teclado");
        frame(&context, &[egui::Key::ArrowRight], &mut draw);
        frame(&context, &[egui::Key::ArrowUp], &mut draw);
        frame(&context, &[egui::Key::ArrowLeft], &mut draw);
        frame(&context, &[], &mut draw);
        assert_eq!(context.memory(|memory| memory.focused()), focused);
        assert_eq!(volume, 105);
    }

    /// Cada texto desenhado e a fonte dele, na ordem em que aparece.
    fn text_fonts(output: &egui::FullOutput) -> Vec<(String, egui::FontFamily)> {
        fn collect(shape: &Shape, out: &mut Vec<(String, egui::FontFamily)>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
                Shape::Text(text) => {
                    let section = &text.galley.job.sections[0];
                    out.push((
                        text.galley.text().to_owned(),
                        section.format.font_id.family.clone(),
                    ));
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        output.shapes.iter().for_each(|clipped| collect(&clipped.shape, &mut found));
        found
    }

    #[test]
    fn choosing_an_option_does_not_change_its_font() {
        let context = egui::Context::default();
        let options = [(1_u8, "Padrão"), (2, "Compatibilidade")];
        let mut drawn = Vec::new();
        for current in [1_u8, 2] {
            let mut value = current;
            let output = frame(&context, &[], |ui| {
                pixel_segmented(ui, "Grupo", &mut value, &options);
            });
            // O primeiro quadro só mede; confere o seguinte, já assentado.
            let output = if drawn.is_empty() {
                frame(&context, &[], |ui| {
                    pixel_segmented(ui, "Grupo", &mut value, &options);
                })
            } else {
                output
            };
            drawn.push(text_fonts(&output));
        }
        assert_eq!(drawn[0].len(), 2, "{:?}", drawn[0]);
        assert_eq!(drawn[0], drawn[1], "a escolha mudou a fonte de uma opção");
    }

    #[test]
    fn clicking_the_option_already_chosen_is_not_a_change() {
        let context = egui::Context::default();
        let options = [(1_u8, "Um"), (2, "Dois")];
        let mut value = 1_u8;
        let mut changed = false;
        let mut draw = |ui: &mut Ui| changed |= pixel_segmented(ui, "Grupo", &mut value, &options);
        frame(&context, &[], &mut draw);
        // Enter no controle que já tem o foco equivale ao clique.
        frame(&context, &[egui::Key::Tab], &mut draw);
        assert!(context.memory(|memory| memory.focused()).is_some(), "nada recebeu o foco");
        frame(&context, &[egui::Key::Enter], &mut draw);
        frame(&context, &[], &mut draw);
        assert!(!changed);
    }

    /// O nome do grupo e o da opção que têm o foco, como um leitor de tela os encontra.
    fn focused_option(output: &egui::FullOutput) -> Option<(String, String)> {
        use egui::accesskit::Role;
        let update = output.platform_output.accesskit_update.as_ref()?;
        let (_, node) = update.nodes.iter().find(|(id, _)| *id == update.focus)?;
        let (_, group) = update.nodes.iter().find(|(_, group)| {
            group.role() == Role::RadioGroup && group.children().contains(&update.focus)
        })?;
        Some((group.label()?.to_owned(), node.label()?.to_owned()))
    }

    fn option(group: &str, label: &str) -> Option<(String, String)> {
        Some((group.to_owned(), label.to_owned()))
    }

    const LETTERS: [(u8, &str); 3] = [(1, "A"), (2, "B"), (3, "C")];

    #[test]
    fn tab_stops_once_in_each_group_on_the_chosen_option() {
        use egui::Key::Tab;

        let context = egui::Context::default();
        let (mut first, mut second) = (2_u8, 3_u8);
        let mut draw = |ui: &mut Ui| {
            pixel_segmented(ui, "Primeiro", &mut first, &LETTERS);
            pixel_segmented(ui, "Segundo", &mut second, &LETTERS);
        };
        frame(&context, &[], &mut draw);
        let mut visited = Vec::new();
        for _ in 0..3 {
            frame(&context, &[Tab], &mut draw);
            visited.push(focused_option(&frame(&context, &[], &mut draw)));
        }
        let (one, two) = (option("Primeiro", "B"), option("Segundo", "C"));
        assert_eq!(visited, [one.clone(), two, one]);
    }

    #[test]
    fn a_value_outside_the_options_still_lets_tab_reach_the_group() {
        let context = egui::Context::default();
        let mut value = 9_u8;
        let mut draw = |ui: &mut Ui| {
            pixel_segmented(ui, "Grupo", &mut value, &LETTERS);
        };
        frame(&context, &[], &mut draw);
        frame(&context, &[egui::Key::Tab], &mut draw);
        assert_eq!(focused_option(&frame(&context, &[], &mut draw)), option("Grupo", "A"));
    }

    #[test]
    fn arrows_move_the_choice_and_the_focus_inside_the_group() {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Tab};

        let context = egui::Context::default();
        let (mut value, mut other) = (1_u8, 1_u8);
        let changed = std::cell::Cell::new(false);
        let chosen = std::cell::Cell::new(0_u8);
        // Há outro grupo logo abaixo: a navegação por setas do egui iria para ele.
        let mut draw = |ui: &mut Ui| {
            changed.set(pixel_segmented(ui, "Grupo", &mut value, &LETTERS));
            chosen.set(value);
            pixel_segmented(ui, "Outro", &mut other, &LETTERS);
        };
        frame(&context, &[], &mut draw);
        frame(&context, &[Tab], &mut draw);
        // Sem quadro vazio entre as teclas, como numa tecla repetida.
        for (key, expected, label) in [
            (ArrowRight, 2, "B"),
            (ArrowDown, 3, "C"),
            (ArrowRight, 1, "A"),
            (ArrowLeft, 3, "C"),
            (ArrowUp, 2, "B"),
        ] {
            let output = frame(&context, &[key], &mut draw);
            assert!(changed.get(), "{key:?}");
            assert_eq!(chosen.get(), expected, "{key:?}");
            assert_eq!(focused_option(&output), option("Grupo", label), "{key:?}");
            assert!(has_ring(&output), "{key:?}");
        }
        let output = frame(&context, &[], &mut draw);
        assert_eq!(focused_option(&output), option("Grupo", "B"));
        assert!(!changed.get());
        assert_eq!(other, 1);
    }

    #[test]
    fn arrows_are_left_alone_while_the_group_has_no_focus() {
        let context = egui::Context::default();
        let mut value = 2_u8;
        let left_over = std::cell::Cell::new(false);
        let mut draw = |ui: &mut Ui| {
            pixel_segmented(ui, "Grupo", &mut value, &LETTERS);
            left_over.set(ui.input(|i| i.key_pressed(egui::Key::ArrowRight)));
        };
        frame(&context, &[], &mut draw);
        frame(&context, &[egui::Key::ArrowRight], &mut draw);
        assert!(left_over.get(), "a seta foi tomada de quem não pediu");
        assert_eq!(value, 2);
    }

    #[test]
    fn a_disabled_group_is_out_of_reach_of_the_keyboard() {
        use egui::Key::{ArrowRight, Tab};

        let context = egui::Context::default();
        let (mut off, mut on) = (1_u8, 1_u8);
        let mut draw = |ui: &mut Ui| {
            ui.add_enabled_ui(false, |ui| pixel_segmented(ui, "Parado", &mut off, &LETTERS));
            pixel_segmented(ui, "Livre", &mut on, &LETTERS);
        };
        frame(&context, &[], &mut draw);
        frame(&context, &[Tab], &mut draw);
        assert_eq!(focused_option(&frame(&context, &[], &mut draw)), option("Livre", "A"));
        frame(&context, &[ArrowRight], &mut draw);
        assert_eq!((off, on), (1, 2));
    }

    #[test]
    fn a_screen_reader_can_choose_an_option_that_tab_skips() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let context = egui::Context::default();
        let mut value = 1_u8;
        let mut draw = |ui: &mut Ui| {
            pixel_segmented(ui, "Grupo", &mut value, &LETTERS);
        };
        let output = frame(&context, &[], &mut draw);
        let update = output.platform_output.accesskit_update.expect("árvore");
        let (target, _) =
            update.nodes.iter().find(|(_, node)| node.label() == Some("C")).expect("a opção C");
        let click = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: *target,
            data: None,
        });
        let input = egui::RawInput { events: vec![click], ..Default::default() };
        let mut output = context.run_ui(input, &mut draw);
        output.textures_delta.clear();
        assert_eq!(value, 3);
    }

    #[test]
    fn a_screen_reader_can_raise_and_lower_the_fader() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let context = egui::Context::default();
        let mut volume = 100_u32;
        let id = std::cell::Cell::new(None);
        let mut draw = |ui: &mut Ui| {
            id.set(Some(pixel_fader(ui, &mut volume, 0..=300, Some(100), "Volume").id));
        };
        frame(&context, &[], &mut draw);
        let target = id.get().expect("o fader foi desenhado").accesskit_id();
        for (action, times) in [(Action::Increment, 2), (Action::Decrement, 1)] {
            let events = (0..times)
                .map(|_| {
                    egui::Event::AccessKitActionRequest(ActionRequest {
                        action,
                        target_tree: TreeId::ROOT,
                        target_node: target,
                        data: None,
                    })
                })
                .collect();
            let input = egui::RawInput { events, ..Default::default() };
            let mut output = context.run_ui(input, &mut draw);
            output.textures_delta.clear();
        }
        assert_eq!(volume, 105);
    }

    #[test]
    fn long_titles_are_cut_with_an_ellipsis() {
        assert_eq!(shorten("curto", 10), "curto");
        assert_eq!(shorten("ação demais", 5), "ação…");
        assert_eq!(shorten("ação", 4), "ação");
    }

    #[test]
    fn symbols_in_titles_come_from_a_windows_font() {
        let context = egui::Context::default();
        let font = egui::FontId::proportional(14.0);
        let has = |context: &egui::Context, c: char| {
            let mut found = false;
            let mut output = context.run_ui(Default::default(), |ui| {
                found = ui.fonts_mut(|fonts| fonts.has_glyph(&font, c));
            });
            output.textures_delta.clear();
            found
        };
        assert!(!has(&context, '➤'), "a fonte do app já tem o símbolo");
        theme(&context);
        assert!(has(&context, '➤'));
        assert!(has(&context, '❖'));
    }

    #[test]
    fn japanese_punctuation_shows_even_when_it_comes_first() {
        for first in ['【', '「', '。', '《', 'ー', '！'] {
            let context = egui::Context::default();
            context.add_font_provider(std::sync::Arc::new(fallback_font));
            let (mut found, mut painted) = (false, Vec::new());
            let mut output = context.run_ui(Default::default(), |ui| {
                let font = egui::FontId::proportional(14.0);
                found = ui.fonts_mut(|fonts| fonts.has_glyph(&font, first));
                let text = format!("{first}配信ゲーム");
                let galley =
                    ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, Color32::YELLOW));
                painted = galley.rows[0].row.glyphs.iter().map(|glyph| glyph.is_color).collect();
            });
            output.textures_delta.clear();
            assert!(found, "{first}");
            assert!(painted.iter().all(|&own_color| !own_color), "{first}: {painted:?}");
        }
    }

    #[test]
    fn counts_people() {
        assert_eq!(watching(0), "ninguém assistindo");
        assert_eq!(watching(1), "1 pessoa assistindo");
        assert_eq!(watching(3), "3 pessoas assistindo");
    }

    #[test]
    fn broadcast_button_only_schedules_fast_repaints_while_focused() {
        let context = egui::Context::default();
        super::super::theme::install_fonts(&context);
        let assets = PixelAssets::load(&context);

        let step = |focused| {
            let input = egui::RawInput { focused, ..Default::default() };
            let mut output = context.run_ui(input, |ui| {
                broadcast_button(
                    ui,
                    &assets,
                    PixelIcon::Stop,
                    "Parar transmissão",
                    None,
                    RED,
                    RED_DARK,
                    RED,
                    true,
                );
            });
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };

        // Os primeiros quadros do egui (incluindo set_fonts) agendam repaints de inicialização.
        for _ in 0..3 {
            let _ = step(false);
        }
        let unfocused = step(false);
        assert!(
            unfocused > Duration::from_millis(500),
            "sem foco deveria preservar o throttle em background, recebeu {unfocused:?}"
        );

        let focused = step(true);
        assert!(
            focused <= Duration::from_millis(65),
            "com foco deveria animar a 65 ms, recebeu {focused:?}"
        );
    }
}
