//! Cores, tema e as peças que as telas têm em comum.

use std::{path::Path, sync::OnceLock};

use eframe::egui::{
    self, Button, Color32, CornerRadius, Popup, Pos2, RichText, Sense, Shape, Stroke, StrokeKind,
    Ui, Vec2,
    epaint::text::{FallbackRequest, FontInsert, FontPriority, InsertFontFamily},
    vec2,
};

pub const BACKGROUND: Color32 = Color32::from_rgb(30, 31, 34);
/// Mais escura que o fundo, como a barra de servidores do Discord.
pub const SIDEBAR: Color32 = Color32::from_rgb(22, 23, 25);
pub const SURFACE: Color32 = Color32::from_rgb(43, 45, 49);
pub const ACCENT: Color32 = Color32::from_rgb(88, 101, 242);
pub const RED: Color32 = Color32::from_rgb(218, 55, 60);
pub const GREEN: Color32 = Color32::from_rgb(35, 165, 89);
pub const YELLOW: Color32 = Color32::from_rgb(240, 178, 50);

const ICON_BUTTON: f32 = 28.0;
/// Contorno de quem está selecionado pelo teclado, nos controles desenhados pelo app.
pub const FOCUS: Color32 = Color32::from_rgb(0, 168, 252);

/// O contorno em volta de `rect`, enquanto o controle está selecionado.
pub fn focus_ring(ui: &Ui, response: &egui::Response, rect: egui::Rect, corner: CornerRadius) {
    if response.has_focus() {
        // Por dentro, para a borda de uma área com rolagem não o cortar.
        ui.painter().rect_stroke(rect, corner, Stroke::new(2.0, FOCUS), StrokeKind::Inside);
    }
}

pub fn theme(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    context.add_font_provider(std::sync::Arc::new(fallback_font));
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.visuals.panel_fill = BACKGROUND;
        style.visuals.window_fill = SURFACE;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke.color = Color32::WHITE;
        style.visuals.hyperlink_color = Color32::from_rgb(0, 168, 252);
    });
}

/// O que a busca de fontes do sistema não encontra, por não pertencer a uma escrita:
/// símbolos comuns em títulos, como “➤”, e a pontuação japonesa e chinesa, como “【”. Cada
/// fonte é lida uma vez, no primeiro caractere que precisa dela.
fn fallback_font(request: &FallbackRequest<'_>) -> Option<FontInsert> {
    static SYMBOLS: OnceLock<Option<&'static [u8]>> = OnceLock::new();
    static CJK: OnceLock<Option<&'static [u8]>> = OnceLock::new();
    let first = request.cluster.chars().next()?;
    let (name, cache, files): (_, _, &[&str]) = match first {
        // Inclui a barra de som longo “ー” e as formas de largura inteira.
        '\u{3000}'..='\u{303F}' | '\u{30FB}'..='\u{30FC}' | '\u{FF00}'..='\u{FFEF}' => {
            // Sem a MS Gothic: os desenhos prontos dela ignoram a cor do texto.
            ("Keep CJK", &CJK, &["YuGothM.ttc", "msyh.ttc"])
        }
        _ if first.is_alphabetic() => return None,
        _ => ("Segoe UI Symbol", &SYMBOLS, &["seguisym.ttf"]),
    };
    let data = (*cache.get_or_init(|| {
        let fonts = Path::new(&std::env::var_os("SystemRoot")?).join("Fonts");
        let bytes = files.iter().find_map(|file| std::fs::read(fonts.join(file)).ok())?;
        Some(bytes.leak())
    }))?;
    Some(FontInsert::new(
        name,
        egui::FontData::from_static(data),
        vec![InsertFontFamily { family: request.family.clone(), priority: FontPriority::Lowest }],
    ))
}
/// Bloco de fundo claro que ocupa a largura toda.
pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// Um bloco com título.
pub fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    card(ui, |ui| {
        ui.label(heading(title));
        content(ui);
    });
}

pub fn heading(title: &str) -> RichText {
    RichText::new(title).size(16.0).strong()
}

/// Botão principal, colorido.
pub fn primary(text: &str, color: Color32) -> Button<'_> {
    Button::new(RichText::new(text).size(15.0).strong().color(Color32::WHITE))
        .fill(color)
        .corner_radius(8)
}

/// Um "?" que abre a explicação da opção ao lado, com um clique.
/// A explicação aparece na hora e fecha com outro clique no "?", um clique fora ou Esc.
pub fn help(ui: &mut Ui, text: &str) {
    let (area, response) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
    response.widget_info(|| {
        let name = format!("Ajuda: {text}");
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
    });
    focus_ring(ui, &response, area, CornerRadius::same(9));
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
    let color = if open || response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    ui.painter().circle_stroke(area.center(), 8.0, Stroke::new(1.2, color));
    ui.painter().text(
        area.center(),
        egui::Align2::CENTER_CENTER,
        "?",
        egui::FontId::proportional(12.0),
        color,
    );
    Popup::from_toggle_button_response(&response).width(260.0).show(|ui| {
        ui.add(egui::Label::new(text).wrap());
    });
}

/// Ícones desenhados pelo app, para não depender dos caracteres da fonte.
#[derive(Clone, Copy)]
pub enum Icon {
    Gear,
    Back,
    Refresh,
}

/// Botão quadrado com um ícone; `label` aparece ao passar o mouse.
pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> egui::Response {
    let (area, response) = ui.allocate_exact_size(Vec2::splat(ICON_BUTTON), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let widget = ui.style().interact(&response);
    ui.painter().rect_filled(area, CornerRadius::same(6), widget.weak_bg_fill);
    paint(ui, icon, area.center(), Stroke::new(1.6, widget.fg_stroke.color));
    response.on_hover_text(label)
}

fn paint(ui: &Ui, icon: Icon, center: Pos2, stroke: Stroke) {
    let painter = ui.painter();
    let at = |angle: f32, radius: f32| center + Vec2::angled(angle) * radius;
    match icon {
        Icon::Gear => {
            painter.circle_stroke(center, 5.0, stroke);
            painter.circle_stroke(center, 1.8, stroke);
            for tooth in 0..8 {
                let angle = tooth as f32 * std::f32::consts::TAU / 8.0;
                let thick = Stroke::new(stroke.width * 1.5, stroke.color);
                painter.line_segment([at(angle, 5.5), at(angle, 8.0)], thick);
            }
        }
        Icon::Back => {
            let tip = center - vec2(7.0, 0.0);
            painter.line_segment([tip, center + vec2(7.0, 0.0)], stroke);
            painter
                .add(Shape::line(vec![tip + vec2(5.0, -5.0), tip, tip + vec2(5.0, 5.0)], stroke));
        }
        Icon::Refresh => {
            // Quase uma volta no sentido horário, com a seta no fim.
            const SWEEP: f32 = 4.8;
            let arc = (0..=24).map(|step| at(step as f32 / 24.0 * SWEEP, 6.5)).collect();
            painter.add(Shape::line(arc, stroke));
            let ahead = Vec2::angled(SWEEP + std::f32::consts::FRAC_PI_2);
            let side = Vec2::angled(SWEEP);
            let tip = at(SWEEP, 6.5) + ahead * 2.5;
            let back = tip - ahead * 4.0;
            painter.add(Shape::line(vec![back + side * 3.5, tip, back - side * 3.5], stroke));
        }
    }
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
    use super::*;

    /// Um quadro sem janela, com os nomes para leitores de tela, apertando `keys`.
    pub(in crate::ui) fn frame(
        context: &egui::Context,
        keys: &[egui::Key],
        draw: impl FnMut(&mut Ui),
    ) -> egui::FullOutput {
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
        let context = egui::Context::default();
        let draw = |ui: &mut Ui| help(ui, "Explica.");
        assert!(!has_ring(&frame(&context, &[], draw)));
        frame(&context, &[egui::Key::Tab], draw);
        let focused = frame(&context, &[], draw);
        assert!(has_ring(&focused));
        let names = labels(&focused);
        assert!(names.contains(&"Ajuda: Explica.".to_owned()), "{names:?}");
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
        context.add_font_provider(std::sync::Arc::new(fallback_font));
        assert!(has(&context, '➤'));
        // Pedir outro símbolo da mesma fonte continua funcionando.
        assert!(has(&context, '❖'));
    }

    #[test]
    fn japanese_punctuation_shows_even_when_it_comes_first() {
        // Um título que começa por “【” pede a fonte antes de qualquer letra japonesa, e a
        // resposta vale até o Keep fechar.
        for first in ['【', '「', '。', '《', 'ー', '！'] {
            let context = egui::Context::default();
            context.add_font_provider(std::sync::Arc::new(fallback_font));
            let (mut found, mut painted) = (false, Vec::new());
            let mut output = context.run_ui(Default::default(), |ui| {
                let font = egui::FontId::proportional(14.0);
                found = ui.fonts_mut(|fonts| fonts.has_glyph(&font, first));
                // O texto japonês que vem depois sai da mesma fonte.
                let text = format!("{first}配信ゲーム");
                let galley =
                    ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, Color32::YELLOW));
                painted = galley.rows[0].row.glyphs.iter().map(|glyph| glyph.is_color).collect();
            });
            output.textures_delta.clear();
            assert!(found, "{first}");
            // Um desenho pronto da fonte ignora a cor do texto (avisos ficariam brancos).
            assert!(painted.iter().all(|&own_color| !own_color), "{first}: {painted:?}");
        }
    }

    #[test]
    fn counts_people() {
        assert_eq!(watching(0), "ninguém assistindo");
        assert_eq!(watching(1), "1 pessoa assistindo");
        assert_eq!(watching(3), "3 pessoas assistindo");
    }
}
