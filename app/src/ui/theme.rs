//! Tokens visuais, paleta cromática e hierarquia tipográfica do Keep — Pixelcast.

use std::{path::Path, sync::OnceLock};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, RichText, Stroke,
    epaint::text::{FallbackRequest, FontInsert, FontPriority, InsertFontFamily},
    vec2,
};

// ---------------------------------------------------------------------------
// Paleta oficial Pixelcast (derivada da logo do Keep + estúdio retrô escuro)
// ---------------------------------------------------------------------------

/// Fundo principal do estúdio (`#12131D`).
pub const BACKGROUND: Color32 = Color32::from_rgb(18, 19, 29);
/// Barra lateral e poços profundos (`#0D0E16`).
pub const SIDEBAR: Color32 = Color32::from_rgb(13, 14, 22);
/// Superfície padrão dos módulos (`#1D2030`).
pub const SURFACE: Color32 = Color32::from_rgb(29, 32, 48);
/// Superfície elevada para botões, seletores e linhas interativas (`#25293E`).
pub const SURFACE_ELEVATED: Color32 = Color32::from_rgb(37, 41, 62);
/// Superfície rebaixada para trilhos, poços de mixer e barras (`#161825`).
pub const SURFACE_SUNKEN: Color32 = Color32::from_rgb(22, 24, 37);
/// Faixa superior dos cabeçalhos de seção (`#212438`).
pub const SURFACE_HEADER: Color32 = Color32::from_rgb(33, 36, 56);

/// Azul principal da marca (`#4752C4`).
pub const ACCENT: Color32 = Color32::from_rgb(71, 82, 196);
/// Azul de destaque / brilho (`#7885F5`).
pub const ACCENT_GLOW: Color32 = Color32::from_rgb(120, 133, 245);
/// Sombra chanfrada do azul principal (`#2D358A`).
pub const ACCENT_DARK: Color32 = Color32::from_rgb(45, 53, 138);

/// Cobre do chapéu e detalhes ornamentais (`#BD7A48`).
pub const COPPER: Color32 = Color32::from_rgb(189, 122, 72);
/// Realce claro de cobre (`#E6A873`).
pub const COPPER_LIGHT: Color32 = Color32::from_rgb(230, 168, 115);

/// Preto / contorno pixelado (`#161317`).
pub const INK: Color32 = Color32::from_rgb(22, 19, 23);
/// Sombra projetada em blocos de pixels (`#0A0B12`).
pub const PIXEL_SHADOW: Color32 = Color32::from_rgb(10, 11, 18);
/// Borda interna sutil de aço escuro (`#353B59`).
pub const BORDER_STEEL: Color32 = Color32::from_rgb(53, 59, 89);

/// Branco suave principal (`#F1F2FA`).
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 242, 250);
/// Texto secundário legível (`#B4B8D4`).
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(180, 184, 212);
/// Rótulos técnicos discretos (`#8289AD`).
pub const TEXT_MUTED: Color32 = Color32::from_rgb(130, 137, 173);

/// Verde de transmissão e áudio ativo (`#47D69B`).
pub const GREEN: Color32 = Color32::from_rgb(71, 214, 155);
/// Sombra verde para LEDs e chaves (`#207856`).
pub const GREEN_DARK: Color32 = Color32::from_rgb(32, 120, 86);
/// Vermelho AO VIVO / encerrar (`#E84A5F`).
pub const RED: Color32 = Color32::from_rgb(232, 74, 95);
/// Sombra vermelha (`#8F2334`).
pub const RED_DARK: Color32 = Color32::from_rgb(143, 35, 52);
/// Âmbar de avisos e ganho acima de 100% (`#F2B441`).
pub const YELLOW: Color32 = Color32::from_rgb(242, 180, 65);
/// Contorno pixelado de foco por teclado (`#5BE0FF`).
pub const FOCUS: Color32 = Color32::from_rgb(91, 224, 255);

// ---------------------------------------------------------------------------
// Escalas de espaçamento e bordas
// ---------------------------------------------------------------------------

/// Botão-chave ligado: o fundo e o realce de cima.
pub const CHIP_ON: Color32 = Color32::from_rgb(31, 58, 53);
pub const CHIP_ON_LIGHT: Color32 = Color32::from_rgb(47, 106, 88);
/// A faixa ao vivo do rodapé e o LED dela aceso.
pub const LIVE_STRIP: Color32 = Color32::from_rgb(42, 21, 32);
pub const LIVE_LED: Color32 = Color32::from_rgb(255, 148, 164);
pub const GAP_SM: f32 = 8.0;
pub const PIXEL_RADIUS: u8 = 2;

// ---------------------------------------------------------------------------
// Tipografia: Silkscreen (display/HUD) + Pixelify Sans (interface/leitura)
// ---------------------------------------------------------------------------

const PIXEL_FONT: &[u8] = include_bytes!("../../assets/fonts/Silkscreen-Bold.ttf");
const BODY_FONT: &[u8] = include_bytes!("../../assets/fonts/PixelifySans-Keep.ttf");
/// A Pixelify Sans sai um pouco menor que a IBM Plex no mesmo corpo.
const BODY_SCALE: f32 = 1.05;
/// Os algarismos vêm da Jersey 15: o 2 e o 5 da Pixelify se confundem em corpo pequeno.
const DIGIT_FONT: &[u8] = include_bytes!("../../assets/fonts/Jersey15-Digitos.ttf");
const DIGIT_SCALE: f32 = 1.3;
/// Reserva para os caracteres que a de leitura não tem, e fonte dos números pequenos.
const BODY_FONT_REGULAR: &[u8] = include_bytes!("../../assets/fonts/IBMPlexSans-Regular.ttf");
const BODY_FONT_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/IBMPlexSans-SemiBold.ttf");

const PIXEL_FAMILY: &str = "pixel";
const STRONG_FAMILY: &str = "strong";

/// A Silkscreen é larga e alta para o corpo de letra: este fator a deixa do tamanho que o resto da interface pede.
const PIXEL_SCALE: f32 = 1.0;

pub fn pixel_font(size: f32) -> FontId {
    FontId::new((size * PIXEL_SCALE).round(), FontFamily::Name(PIXEL_FAMILY.into()))
}

pub fn body_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Para números pequenos: o "4" da Silkscreen Bold fecha e vira um borrão.
pub fn strong_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG_FAMILY.into()))
}

pub fn mono_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn pixel_text(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(pixel_font(size)).color(color)
}

pub fn pixel_heading(title: &str) -> RichText {
    pixel_text(title, 13.0, TEXT_PRIMARY)
}

pub fn body_text(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(body_font(size)).color(color)
}

pub fn theme(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    install_fonts(context);
    context.add_font_provider(std::sync::Arc::new(fallback_font));
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(GAP_SM, GAP_SM);
        style.spacing.button_padding = vec2(10.0, 6.0);
        style.spacing.combo_height = 320.0;
        style.visuals.dark_mode = true;
        style.visuals.panel_fill = BACKGROUND;
        style.visuals.window_fill = SURFACE;
        style.visuals.extreme_bg_color = SURFACE_SUNKEN;
        style.visuals.faint_bg_color = SURFACE_HEADER;
        style.visuals.code_bg_color = SURFACE_SUNKEN;
        style.visuals.override_text_color = Some(TEXT_PRIMARY);
        style.visuals.hyperlink_color = FOCUS;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);

        style.visuals.window_corner_radius = CornerRadius::ZERO;
        style.visuals.menu_corner_radius = CornerRadius::ZERO;
        style.visuals.window_stroke = Stroke::new(1.5, BORDER_STEEL);

        let widgets = &mut style.visuals.widgets;
        widgets.noninteractive.bg_fill = SURFACE;
        widgets.noninteractive.weak_bg_fill = SURFACE_SUNKEN;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_STEEL);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_SECONDARY);
        widgets.noninteractive.corner_radius = CornerRadius::ZERO;

        widgets.inactive.bg_fill = SURFACE_ELEVATED;
        widgets.inactive.weak_bg_fill = SURFACE_ELEVATED;
        widgets.inactive.bg_stroke = Stroke::new(2.0, INK);
        widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        widgets.inactive.corner_radius = CornerRadius::ZERO;

        widgets.hovered.bg_fill = Color32::from_rgb(48, 54, 82);
        widgets.hovered.weak_bg_fill = Color32::from_rgb(48, 54, 82);
        widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_GLOW);
        widgets.hovered.fg_stroke = Stroke::new(1.2, TEXT_PRIMARY);
        widgets.hovered.corner_radius = CornerRadius::ZERO;

        widgets.active.bg_fill = ACCENT;
        widgets.active.weak_bg_fill = ACCENT_DARK;
        widgets.active.bg_stroke = Stroke::new(1.5, ACCENT_GLOW);
        widgets.active.fg_stroke = Stroke::new(1.5, TEXT_PRIMARY);
        widgets.active.corner_radius = CornerRadius::ZERO;

        widgets.open.bg_fill = SURFACE_ELEVATED;
        widgets.open.weak_bg_fill = SURFACE_ELEVATED;
        widgets.open.bg_stroke = Stroke::new(1.5, ACCENT_GLOW);
        widgets.open.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        widgets.open.corner_radius = CornerRadius::ZERO;
    });
}

pub(super) fn install_fonts(context: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("silkscreen".to_owned(), FontData::from_static(PIXEL_FONT).into());
    fonts
        .font_data
        .insert("ibm_plex_regular".to_owned(), FontData::from_static(BODY_FONT_REGULAR).into());
    fonts
        .font_data
        .insert("ibm_plex_semibold".to_owned(), FontData::from_static(BODY_FONT_SEMIBOLD).into());

    let mut body = FontData::from_static(BODY_FONT);
    body.tweak.scale = BODY_SCALE;
    fonts.font_data.insert("pixelify".to_owned(), body.into());
    let mut digits = FontData::from_static(DIGIT_FONT);
    digits.tweak.scale = DIGIT_SCALE;
    fonts.font_data.insert("jersey_digits".to_owned(), digits.into());

    if let Some(proportional) = fonts.families.get_mut(&FontFamily::Proportional) {
        proportional.insert(0, "ibm_plex_semibold".to_owned());
        proportional.insert(0, "ibm_plex_regular".to_owned());
        proportional.insert(0, "jersey_digits".to_owned());
        proportional.insert(0, "pixelify".to_owned());
    }

    fonts.families.insert(
        FontFamily::Name(PIXEL_FAMILY.into()),
        vec!["silkscreen".to_owned(), "ibm_plex_semibold".to_owned()],
    );
    fonts
        .families
        .insert(FontFamily::Name(STRONG_FAMILY.into()), vec!["ibm_plex_semibold".to_owned()]);
    context.set_fonts(fonts);
}

/// O que a busca de fontes do sistema não encontra, por não pertencer a uma escrita:
/// símbolos comuns em títulos, como “➤”, e a pontuação japonesa e chinesa, como “【”. Cada
/// fonte é lida uma vez, no primeiro caractere que precisa dela.
pub(super) fn fallback_font(request: &FallbackRequest<'_>) -> Option<FontInsert> {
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
        FontData::from_static(data),
        vec![InsertFontFamily { family: request.family.clone(), priority: FontPriority::Lowest }],
    ))
}
