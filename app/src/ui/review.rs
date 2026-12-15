//! Conferir: o que vai ao ar, em três linhas. A revisão é opcional e não muda nada; cada
//! linha leva ao controle de verdade, e o foco volta para ela no retorno.

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Sense, Ui, pos2, vec2};
use keep::{
    audio::sessions::AudioApp,
    config::{AudioMode, AudioSelection},
};

use super::{
    ExclusionDraft, KeepApp, Screen, StartWarning, Stream,
    assets::{PixelAssets, PixelIcon},
    screen_notice,
    widgets::{
        GREEN, PIXEL_RADIUS, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_text,
        focus_ring, paint_dashed_rule, paint_sprite, pixel_icon_button, pixel_text,
    },
    window_label,
};

/// As linhas da revisão: de onde a pessoa saiu e para onde o foco volta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReviewRow {
    Screen,
    Sound,
    Disclosure,
}

impl ReviewRow {
    /// O título à vista, o nome para o leitor de tela e o ícone.
    fn parts(self) -> (&'static str, &'static str, PixelIcon) {
        match self {
            Self::Screen => ("TELA", "Tela", PixelIcon::Monitor),
            Self::Sound => ("SOM", "Som", PixelIcon::Speaker),
            Self::Disclosure => ("DIVULGAÇÃO", "Divulgação", PixelIcon::Discord),
        }
    }
}

/// Quem tem o link entra, mesmo com todos os avisos desligados.
const LINK_OPEN: &str = "Quem receber o link pode entrar na live.";
const LINK_PASSWORD: &str = "Quem receber o link precisará da senha para entrar na live.";
/// Na VPS já no ar, o Keep não guarda se a sala pediu senha.
const LINK_UNKNOWN: &str =
    "Quem receber o link pode entrar na live. Se a sala tiver senha, precisará dela.";
/// Os valores que mostram a live a alguém, em verde; os demais ficam apagados.
const REACHES: [&str; 4] = ["Aviso com link", "Mostra sua foto", "Só o status", "Botão Assistir"];

/// Os três destinos da conexão direta, cada um com o seu estado: o aviso no chat, a barra
/// lateral do Keep e o perfil do Discord. Desligar o status esconde o botão sem esquecê-lo.
pub(super) fn disclosure_rows(
    announce: bool,
    listed: bool,
    status: bool,
    watch: bool,
) -> [(&'static str, &'static str); 3] {
    let chat = if announce { "Aviso com link" } else { "Sem aviso" };
    let sidebar = if listed { "Mostra sua foto" } else { "Não aparece" };
    let profile = match (status, watch) {
        (false, _) => "Sem status",
        (true, false) => "Só o status",
        (true, true) => "Botão Assistir",
    };
    [("Chat do Discord", chat), ("Barra lateral do Keep", sidebar), ("Perfil do Discord", profile)]
}

/// Na VPS: o mesmo aviso e o mesmo perfil, fora da lista do Keep e, quando se sabe, se a
/// sala pede senha. O conteúdo da senha nunca aparece.
fn vps_rows(
    announce: bool,
    status: bool,
    watch: bool,
    password: Option<bool>,
) -> Vec<(&'static str, &'static str)> {
    let mut rows = disclosure_rows(announce, false, status, watch).to_vec();
    rows[1].1 = "Fora da lista";
    if let Some(password) = password {
        rows.push(("Sala VPS", if password { "Com senha" } else { "Sem senha" }));
    }
    rows
}

/// O que dizer sobre o link: na VPS, com a senha quando ela existe ou pode existir.
fn link_reach(vps: bool, password: Option<bool>) -> &'static str {
    match (vps, password) {
        (true, Some(true)) => LINK_PASSWORD,
        (true, None) => LINK_UNKNOWN,
        _ => LINK_OPEN,
    }
}

/// O som em duas linhas: o que entra dos programas (pelo executável) e o microfone. Uma
/// troca ainda não aplicada aparece como pendente.
fn sound_summary(audio: &AudioSelection, draft: Option<&ExclusionDraft>) -> (String, String) {
    let programs = match (draft, audio.mode) {
        (Some(draft), _) => match draft.target.as_deref() {
            Some(target) => {
                format!("Troca pendente: tudo, menos {}", AudioApp::display_name(target))
            }
            None => "Troca pendente: falta escolher o app".to_owned(),
        },
        (None, AudioMode::Apps) if audio.apps.is_empty() => "Nenhum app".to_owned(),
        (None, AudioMode::Apps) => {
            let names: Vec<_> = audio.apps.iter().map(|exe| AudioApp::display_name(exe)).collect();
            names.join(", ")
        }
        (None, AudioMode::SystemExcept) => audio.valid_exception().map_or_else(
            || "Falta escolher o app de fora".to_owned(),
            |exe| format!("Tudo, menos {}", AudioApp::display_name(exe)),
        ),
        (None, AudioMode::System) => "Todo o som do PC".to_owned(),
        (None, AudioMode::Off) => "Nenhum som de apps".to_owned(),
    };
    let mut details = Vec::new();
    if audio.mode != AudioMode::Off {
        if audio.programs_muted {
            details.push("Apps no mudo".to_owned());
        } else if audio.volume == 0 {
            details.push("Apps em 0%".to_owned());
        }
    }
    details.push(match (audio.microphone, audio.microphone_volume) {
        (false, _) => "Mic desligado".to_owned(),
        (true, 0) => "Mic em 0%".to_owned(),
        (true, _) => "Mic ligado".to_owned(),
    });
    (programs, details.join(" · "))
}

/// Nada dos programas nem do microfone chega a quem assiste.
fn silent(audio: &AudioSelection) -> bool {
    let programs = match audio.mode {
        AudioMode::Off => false,
        AudioMode::Apps => !audio.apps.is_empty(),
        AudioMode::SystemExcept | AudioMode::System => true,
    } && !audio.programs_muted
        && audio.volume > 0;
    let microphone = audio.microphone && audio.microphone_volume > 0;
    !programs && !microphone
}

impl KeepApp {
    /// Abre a revisão com a tela e a janela relidas.
    pub(super) fn open_review(&mut self) {
        self.refresh_sources();
        self.review_open = true;
    }

    /// Fecha a revisão e confere de novo a fonte: o que a tela mostra a seguir é o atual.
    pub(super) fn close_review(&mut self) {
        self.review_open = false;
        self.refresh_sources();
    }

    /// Sai da revisão para o controle de uma linha, lembrando de onde saiu.
    fn leave_review_for(&mut self, row: ReviewRow, now: f64) {
        self.review_focus = Some(row);
        match row {
            ReviewRow::Disclosure => self.go_to(Screen::Settings, now),
            ReviewRow::Screen | ReviewRow::Sound => {
                self.review_jump = Some(row);
                self.close_review();
            }
        }
    }

    /// No corpo da tela de transmissão: tela, som e divulgação, só para conferir.
    pub(super) fn review_panel(&mut self, ui: &mut Ui) {
        let assets = std::sync::Arc::clone(&self.assets);
        let now = ui.input(|i| i.time);
        let focus = self.review_focus.take();
        let mut back = false;
        ui.horizontal(|ui| {
            back = pixel_icon_button(ui, &assets, PixelIcon::Back, "Voltar (Esc)", false).clicked();
            ui.label(pixel_text("O QUE VAI AO AR?", 15.0, TEXT_PRIMARY));
        });

        // Tela: a fonte que está à vista é a que o botão aceita.
        self.shown_source = self.selected_source().cloned();
        let (screen, screen_notes) = self.screen_summary();
        let quality = self.quality_description();
        let mut opened = None;
        let clicked = review_row(ui, &assets, ReviewRow::Screen, focus, |ui| {
            line(ui, &screen, 14.0, TEXT_PRIMARY);
            line(ui, &quality, 12.5, TEXT_MUTED);
            for (note, color) in &screen_notes {
                ui.add(egui::Label::new(body_text(note, 12.5, *color)).wrap().selectable(false));
            }
        });
        if clicked {
            opened = Some(ReviewRow::Screen);
        }
        rule(ui);

        let audio = &self.config.audio;
        let (programs, details) = sound_summary(audio, self.audio_draft.as_ref());
        let quiet = silent(audio) && self.audio_draft.is_none();
        let clicked = review_row(ui, &assets, ReviewRow::Sound, focus, |ui| {
            line(ui, &programs, 14.0, TEXT_PRIMARY);
            line(ui, &details, 12.5, TEXT_MUTED);
            if quiet {
                line(ui, "A transmissão fica sem som.", 12.5, YELLOW);
            }
        });
        if clicked {
            opened = Some(ReviewRow::Sound);
        }
        rule(ui);

        let (vps, password) = self.review_route();
        let config = &self.config;
        let rows = if vps {
            vps_rows(config.announce, config.discord_status, config.discord_watch_button, password)
        } else {
            let (announce, listed) = (config.announce, config.list_me);
            disclosure_rows(announce, listed, config.discord_status, config.discord_watch_button)
                .to_vec()
        };
        let clicked = review_row(ui, &assets, ReviewRow::Disclosure, focus, |ui| {
            for (label, value) in &rows {
                destination(ui, label, value);
            }
        });
        if clicked {
            opened = Some(ReviewRow::Disclosure);
        }
        rule(ui);
        let reach = body_text(link_reach(vps, password), 12.5, YELLOW);
        ui.add(egui::Label::new(reach).wrap().selectable(false));

        if let Some(row) = opened {
            self.leave_review_for(row, now);
        } else if back {
            self.close_review();
        }
    }

    /// Se a live vai (ou foi) pela VPS e, quando se sabe, se a sala pede senha.
    fn review_route(&self) -> (bool, Option<bool>) {
        match &self.stream {
            // A senha usada já foi apagada da tela: no ar, ela não é conhecida.
            Stream::Live(session) => (session.vps_room.is_some(), None),
            _ if self.vps_mode && self.vps_selected() => {
                (true, Some(!self.vps_room_password.is_empty()))
            }
            _ => (false, None),
        }
    }

    /// A fonte à vista e os avisos dela: a troca ainda por confirmar, a janela lembrada que
    /// sumiu (e o monitor inteiro no lugar) e a janela minimizada ou escondida.
    fn screen_summary(&self) -> (String, Vec<(String, Color32)>) {
        let is_minimized = self.system.window_minimized;
        let title = match self.selected_source() {
            Some(source) if self.monitors.iter().any(|monitor| monitor.id == source.id) => {
                source.title.clone()
            }
            Some(window) => window_label(&window.title, is_minimized(window.id)),
            None => "Escolha uma tela".to_owned(),
        };
        let mut notes = Vec::new();
        if matches!(self.stream, Stream::Live(_)) && !self.source_choices.is_empty() {
            notes.push(("Confirmando a troca de tela…".to_owned(), YELLOW));
        }
        if matches!(self.stream, Stream::Idle)
            && let Some(saved) = self.missing_source()
        {
            notes.push((screen_notice(saved, self.source), YELLOW));
        }
        if let Some(StartWarning::Blocked(text) | StartWarning::NoPictureYet(text)) =
            self.selected_window_warning()
        {
            notes.push((text, YELLOW));
        }
        (title, notes)
    }
}

/// Uma linha que abre o controle de verdade: ícone e título, o que vai ao ar e, à direita,
/// a seta. `focus` devolve o foco à linha de onde a pessoa saiu.
fn review_row(
    ui: &mut Ui,
    assets: &PixelAssets,
    kind: ReviewRow,
    focus: Option<ReviewRow>,
    content: impl FnOnce(&mut Ui),
) -> bool {
    let (title, name, icon) = kind.parts();
    let row = ui
        .scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                let (area, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_sprite(ui, area, assets.icon(icon), Color32::WHITE);
                ui.add(egui::Label::new(pixel_text(title, 11.5, TEXT_SECONDARY)).selectable(false));
            });
            ui.horizontal(|ui| {
                ui.add_space(23.0);
                ui.vertical(|ui| {
                    // A seta fica com a borda direita.
                    ui.set_max_width((ui.available_width() - 22.0).max(0.0));
                    ui.spacing_mut().item_spacing.y = 3.0;
                    content(ui);
                });
            });
        })
        .response
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    if focus == Some(kind) {
        row.request_focus();
    }
    let color = if row.hovered() { TEXT_PRIMARY } else { TEXT_SECONDARY };
    let center = pos2(row.rect.right() - 6.0, row.rect.center().y);
    let arrow = [vec2(-2.0, -5.0), vec2(3.0, 0.0), vec2(-2.0, 5.0)];
    ui.painter().add(egui::Shape::convex_polygon(
        arrow.map(|offset| center + offset).to_vec(),
        color,
        egui::Stroke::NONE,
    ));
    focus_ring(ui, &row, row.rect, CornerRadius::same(PIXEL_RADIUS));
    row.clicked()
}

/// Um texto de uma linha que corta no fim.
fn line(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    ui.add(egui::Label::new(body_text(text, size, color)).truncate().selectable(false));
}

/// Um destino e o seu estado, alinhado à direita.
fn destination(ui: &mut Ui, label: &str, value: &str) {
    let color = if REACHES.contains(&value) { GREEN } else { TEXT_MUTED };
    let size = vec2(ui.available_width(), 18.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.add(egui::Label::new(body_text(value, 13.0, color)).selectable(false));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let label = body_text(label, 13.0, TEXT_SECONDARY);
            ui.add(egui::Label::new(label).truncate().selectable(false));
        });
    });
}

/// O tracejado entre as linhas.
fn rule(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let (area, _) = ui.allocate_exact_size(vec2(rect.width(), 2.0), Sense::hover());
    paint_dashed_rule(ui, area.left_top(), area.right());
}
