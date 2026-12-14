//! Barra lateral em pixel art com navegação do Keep, quem está ao vivo e atalho de
//! configurações: preserva as fotos reais dentro de molduras pixeladas sem filtros.

use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Popup, Rect, RectAlign, Sense, Stroke, Ui, pos2, vec2,
};
use keep::{
    account::Account,
    config::{AudioMode, MAX_VOLUME},
    lives::{Live, Update, Watcher},
    server::Server,
};

use super::{
    Event, KeepApp, Mailbox, PHOTO_LIMIT, Photo, Screen,
    assets::{PixelAssets, PixelIcon},
    widgets::{
        ACCENT, ACCENT_GLOW, BORDER_STEEL, COPPER, GREEN, INK, PIXEL_RADIUS, PIXEL_SHADOW, RED,
        SIDEBAR, SURFACE, SURFACE_ELEVATED, SURFACE_SUNKEN, TEXT_MUTED, TEXT_PRIMARY, YELLOW,
        body_text, focus_ring, mono_font, paint_pixel_box, paint_sprite, pixel_avatar, pixel_fader,
        pixel_font, pixel_toggle, strong_font, watching,
    },
};

const WIDTH: f32 = 68.0;
pub(super) const PHOTO: f32 = 42.0;
/// Janela fora de vista por esse tempo fecha a conexão: ninguém está olhando a lista.
const HIDDEN_LIMIT: Duration = Duration::from_secs(300);

/// A janela já está fora de vista há `HIDDEN_LIMIT`.
fn away(hidden_since: Option<Instant>, now: Instant) -> bool {
    hidden_since.is_some_and(|since| now.duration_since(since) >= HIDDEN_LIMIT)
}

#[derive(Default)]
pub(super) struct LiveList {
    /// A conexão e de quem ela é: servidor e conta.
    watcher: Option<((String, String), Watcher)>,
    pub(super) lives: Vec<Live>,
    pub(super) problem: Option<String>,
    /// A conexão está entregando listas; uma queda desliga. Sem isso, "vazia" ainda não
    /// quer dizer nada.
    connected: bool,
    hidden_since: Option<Instant>,
    focused: Option<egui::Id>,
}

/// O que a barra mostra quando não há fotos.
#[derive(Debug, PartialEq, Eq)]
enum Placeholder<'a> {
    Loading,
    Empty,
    Unavailable(&'a str),
}

impl LiveList {
    fn apply(&mut self, update: Update) {
        match update {
            Update::Lives(lives) => {
                self.lives = lives;
                self.problem = None;
                self.connected = true;
            }
            Update::Offline(problem) => {
                self.lives.clear();
                // A queda de uma conexão que funcionava é rotina, e a nova tentativa vem
                // em segundos: só a falha dela vira aviso.
                let routine = std::mem::take(&mut self.connected);
                self.problem = (!routine).then_some(problem);
            }
        }
    }

    /// Esquece o que veio da conexão anterior.
    pub(super) fn reset(&mut self) {
        self.watcher = None;
        self.lives.clear();
        self.problem = None;
        self.connected = false;
        self.focused = None;
    }

    fn placeholder(&self) -> Option<Placeholder<'_>> {
        if !self.lives.is_empty() {
            return None;
        }
        Some(match &self.problem {
            Some(problem) => Placeholder::Unavailable(problem),
            None if self.connected => Placeholder::Empty,
            None => Placeholder::Loading,
        })
    }

    pub(super) fn is_confirmed_empty(&self) -> bool {
        self.connected && self.lives.is_empty() && self.problem.is_none()
    }
}

impl KeepApp {
    /// Liga a conexão enquanto há login e a janela está à vista.
    pub(super) fn sync_lives(&mut self, hidden: bool) {
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        if hidden {
            self.live_list.hidden_since.get_or_insert_with(Instant::now);
        } else {
            self.live_list.hidden_since = None;
        }
        let unwatched = away(self.live_list.hidden_since, Instant::now());
        let wanted = self
            .account
            .as_ref()
            .filter(|_| !unwatched && self.login.is_none())
            .map(|account| (self.config.server_url.as_str(), account.user.id.as_str()));
        let watched = self.live_list.watcher.as_ref();
        if watched.map(|((server, user), _)| (server.as_str(), user.as_str())) == wanted {
            return;
        }
        let wanted = wanted.map(|(server, user)| (server.to_owned(), user.to_owned()));
        self.live_list.reset();
        let (Some(key), Some(account), Ok(server)) = (wanted, self.account.clone(), self.server())
        else {
            return;
        };
        let watcher = (self.system.watch_lives)(server, account, self.mailbox.clone(), key.clone());
        match watcher {
            Ok(watcher) => self.live_list.watcher = Some((key, watcher)),
            Err(error) => {
                log::warn!("lista de lives indisponível: {error:#}");
                self.live_list.problem =
                    Some("Não foi possível abrir a lista de lives.".to_owned());
            }
        }
    }

    pub(super) fn receive_lives(&mut self, owner: (String, String), update: Update) {
        if self.live_list.watcher.as_ref().is_none_or(|(key, _)| *key != owner) {
            return;
        }
        self.live_list.apply(update);
    }

    /// As Configurações oferecem áudio mesmo antes de entrar na conta.
    pub(super) fn sidebar(&mut self, ui: &mut Ui, show: bool) {
        if !show {
            return;
        }
        let side = ((WIDTH - PHOTO) / 2.0) as i8;
        let margin = egui::Margin::symmetric(side, 10);
        let frame =
            egui::Frame::new().fill(SIDEBAR).stroke(Stroke::new(1.5, INK)).inner_margin(margin);

        egui::Panel::left("lives")
            .frame(frame)
            .resizable(false)
            .show_separator_line(false)
            .exact_size(WIDTH)
            .show(ui, |ui| {
                // Três botões, LED de conexão e os intervalos entre a lista e o rodapé.
                let signed_in = self.account.is_some();
                if signed_in {
                    self.rail_home_button(ui);
                    paint_copper_divider(ui);
                    let footer_reserve =
                        3.0 * PHOTO + 8.0 + 4.0 + 4.0 * ui.spacing().item_spacing.y;
                    let list_h = (ui.available_height() - footer_reserve).max(80.0);
                    ui.allocate_ui(vec2(ui.available_width(), list_h), |ui| {
                        egui::ScrollArea::vertical()
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                self.live_buttons(ui);
                                if let Some(placeholder) = self.live_list.placeholder() {
                                    placeholder_icon(ui, &self.assets, &placeholder);
                                }
                            });
                    });
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    if signed_in {
                        self.rail_status_led(ui);
                        ui.add_space(4.0);
                    }
                    self.rail_settings_button(ui);
                    let audio = &mut self.config.audio;
                    let mut microphone_on = audio.microphone;
                    rail_audio_button(
                        ui,
                        &self.assets,
                        AudioControl::Microphone,
                        &mut microphone_on,
                        &mut audio.microphone_volume,
                        false,
                    );
                    let mut programs_on = !audio.programs_muted;
                    rail_audio_button(
                        ui,
                        &self.assets,
                        AudioControl::Programs,
                        &mut programs_on,
                        &mut audio.volume,
                        audio.mode == AudioMode::Off,
                    );
                    audio.programs_muted = !programs_on;
                    self.set_microphone(microphone_on);
                });
            });
    }

    fn rail_home_button(&mut self, ui: &mut Ui) {
        let active = self.screen == Screen::Stream;
        let (rect, response) = ui.allocate_exact_size(vec2(PHOTO, PHOTO), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, "Central de Transmissão")
        });
        let hovered = response.hovered();
        if active || hovered {
            paint_left_indicator(ui, rect, if active { 26.0 } else { 14.0 }, ACCENT_GLOW);
        }
        let bg = if active {
            ACCENT
        } else if hovered {
            SURFACE_ELEVATED
        } else {
            SURFACE
        };
        let border = if active || hovered { ACCENT_GLOW } else { INK };
        paint_pixel_box(ui, rect, bg, border, Some(BORDER_STEEL), None, None);
        let badge_rect = Rect::from_center_size(rect.center(), vec2(32.0, 32.0));
        paint_sprite(ui, badge_rect, self.assets.icon(PixelIcon::KeepBadge), Color32::WHITE);
        focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));

        let resp = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Keep · Central de Transmissão");
        if resp.clicked() {
            self.go_to(Screen::Stream, ui.input(|i| i.time));
        }
    }

    fn rail_settings_button(&mut self, ui: &mut Ui) {
        let active = self.screen == Screen::Settings;
        let (rect, response) = ui.allocate_exact_size(vec2(PHOTO, PHOTO), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, active, "Configurações")
        });
        let hovered = response.hovered();
        if active || hovered {
            paint_left_indicator(ui, rect, if active { 22.0 } else { 12.0 }, COPPER);
        }
        let fill = if active || hovered { ACCENT } else { SURFACE_ELEVATED };
        let border = if active { COPPER } else { INK };
        let light = if active || hovered { ACCENT_GLOW } else { BORDER_STEEL };
        paint_pixel_box(ui, rect, fill, border, Some(light), Some(PIXEL_SHADOW), None);
        let sprite = Rect::from_center_size(rect.center(), vec2(32.0, 36.0));
        paint_sprite(ui, sprite, self.assets.icon(PixelIcon::KeepDogBack), Color32::WHITE);
        focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));

        let resp =
            response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Configurações");
        if resp.clicked() {
            // Já nelas, o mesmo botão volta para a transmissão.
            let next = if active { Screen::Stream } else { Screen::Settings };
            self.go_to(next, ui.input(|i| i.time));
        }
    }

    fn rail_status_led(&self, ui: &mut Ui) {
        let (color, label) = match (&self.live_list.problem, self.live_list.connected) {
            (Some(problem), _) => (YELLOW, format!("Lista de lives: {problem}")),
            (None, true) => (GREEN, "Conectado à lista de lives".to_owned()),
            (None, false) => (TEXT_MUTED, "Conectando à lista de lives…".to_owned()),
        };
        let (rect, response) = ui.allocate_exact_size(vec2(18.0, 8.0), Sense::hover());
        paint_pixel_box(ui, rect, SURFACE_SUNKEN, INK, None, None, None);
        ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::ZERO, color);
        response.on_hover_text(label);
    }

    fn live_buttons(&mut self, ui: &mut Ui) {
        // Emprestada por um instante, para não copiar a lista a cada desenho.
        let lives = std::mem::take(&mut self.live_list.lives);
        let now = Instant::now();
        let mut focused = None;
        // Os ícones dos servidores primeiro: a barra de cima está sempre à vista.
        let mut wanted = self.server_icons();
        wanted.extend(wanted_photos(&lives));
        // Sem lives é a queda passageira da conexão: as fotos ficam para a volta.
        if !lives.is_empty() {
            self.keep_photos(&wanted);
        }
        for url in &wanted {
            self.fetch_photo(url, now);
        }
        for live in &lives {
            focused = self.live_button(ui, live).or(focused);
        }
        self.live_list.focused = focused;
        self.live_list.lives = lives;
    }

    fn live_button(&mut self, ui: &mut Ui, live: &Live) -> Option<egui::Id> {
        // O identificador vem da sala, não da posição: o foco acompanha a live se a lista
        // mudar de ordem.
        let (_, rect) = ui.allocate_space(vec2(PHOTO, PHOTO));
        let id = ui.make_persistent_id(("live", &live.room_id));
        let response = ui.interact(rect, id, Sense::click());
        let mine = self.account.as_ref().is_some_and(|a| a.user.id == live.host_id);
        let hovered = response.hovered();
        let ring = if hovered {
            ACCENT_GLOW
        } else if mine {
            GREEN
        } else {
            RED
        };
        paint_left_indicator(
            ui,
            rect,
            if hovered { 22.0 } else { 10.0 },
            if mine { GREEN } else { RED },
        );

        let photo = match live.avatar_url.as_ref().and_then(|url| self.photos.get(url)) {
            Some(Photo::Ready(texture)) => Some(texture),
            _ => None,
        };
        pixel_avatar(ui, rect, photo, &initial(&live.name), ring, ACCENT);

        // Indicador numérico compacto de espectadores no canto inferior direito
        if live.viewers > 0 {
            let count = live.viewers.min(99).to_string();
            let badge_w = if live.viewers >= 10 { 18.0 } else { 14.0 };
            let badge_rect = Rect::from_min_size(
                pos2(rect.right() - badge_w + 1.0, rect.bottom() - 13.0),
                vec2(badge_w, 14.0),
            );
            paint_pixel_box(ui, badge_rect, if mine { GREEN } else { RED }, INK, None, None, None);
            ui.painter().text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                count,
                strong_font(11.0),
                INK,
            );
        }

        let server = self.live_server(live);
        response.widget_info(|| {
            let who = live_name(live, mine, server.as_deref());
            let name = format!("{who}, {}", watching(live.viewers as usize));
            egui::WidgetInfo::labeled(egui::Role::Button, true, name)
        });
        focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
        // As setas resolvem o foco no fim do quadro, depois de `gained_focus`.
        let focused = response.has_focus().then_some(response.id);
        if focused.is_some() && (focused != self.live_list.focused || response.gained_focus()) {
            response.scroll_to_me(None);
        }
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(describe(live, mine, server.as_deref()));
        if response.clicked()
            && let Err(error) = (self.system.open_url)(&live.url)
        {
            self.error = Some(error.to_string());
        }
        focused
    }
}

/// As fotos que a lista pede, sem repetir e só as primeiras `PHOTO_LIMIT`: as outras lives
/// mostram a inicial.
pub(super) fn wanted_photos(lives: &[Live]) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    for url in lives.iter().filter_map(|live| live.avatar_url.as_ref()) {
        if wanted.len() == PHOTO_LIMIT {
            break;
        }
        if !wanted.contains(url) {
            wanted.push(url.clone());
        }
    }
    wanted
}

/// Abre a conexão da lista de lives; as novidades chegam pela caixa da janela, marcadas
/// com `owner`: as de uma conexão já trocada são ignoradas por essa chave.
pub(super) fn watch_lives(
    server: Server,
    account: Account,
    mailbox: Mailbox,
    owner: (String, String),
) -> Result<Watcher> {
    let renewals = mailbox.clone();
    Watcher::start(
        server,
        account,
        move |update| {
            mailbox.post(Event::Lives(owner.clone(), update));
        },
        move |account| {
            renewals.post(Event::Renewed(Box::new(account)));
        },
    )
}

#[derive(Clone, Copy)]
enum AudioControl {
    Programs,
    Microphone,
}

fn rail_audio_button(
    ui: &mut Ui,
    assets: &PixelAssets,
    control: AudioControl,
    enabled: &mut bool,
    volume: &mut u32,
    programs_off_in_panel: bool,
) {
    let sending = *enabled && !programs_off_in_panel;
    let transmitting = sending && *volume > 0;
    let (title, switch_name, slider_name, icon) = match control {
        AudioControl::Programs => (
            "Som dos programas",
            "Enviar som dos programas",
            "Volume dos programas",
            PixelIcon::Speaker,
        ),
        AudioControl::Microphone => (
            "Microfone",
            "Incluir meu microfone",
            "Volume do microfone",
            if transmitting { PixelIcon::MicOn } else { PixelIcon::MicOff },
        ),
    };
    let (rect, response) = ui.allocate_exact_size(vec2(PHOTO, PHOTO), Sense::click());
    let popup = Popup::default_response_id(&response);
    let open = Popup::is_id_open(ui.ctx(), popup);
    let state = match (sending, *volume) {
        (false, _) => "desligado",
        (true, 0) => "sem som",
        (true, _) => "ligado",
    };
    let percent = format!("{volume}%");
    let description = format!("{title}: {state}, {percent}");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &description)
    });
    let active = open || response.hovered();
    let border = if active { ACCENT_GLOW } else { INK };
    let fill = if active { SURFACE_ELEVATED } else { SURFACE };
    paint_pixel_box(ui, rect, fill, border, Some(BORDER_STEEL), None, None);
    let color = if transmitting { TEXT_PRIMARY } else { TEXT_MUTED };
    ui.painter().text(
        pos2(rect.center().x, rect.top() + 10.0),
        Align2::CENTER_CENTER,
        percent,
        mono_font(11.0),
        color,
    );
    // Centraliza o desenho opaco, pois os três sprites têm margens transparentes diferentes.
    let icon_offset = match icon {
        PixelIcon::MicOff => vec2(-0.625, 0.0),
        PixelIcon::Speaker => vec2(0.0, 0.625),
        _ => egui::Vec2::ZERO,
    };
    let icon_rect = Rect::from_center_size(
        pos2(rect.center().x, rect.top() + 27.0) + icon_offset,
        egui::Vec2::splat(20.0),
    );
    let tint = if transmitting { Color32::WHITE } else { Color32::from_gray(155) };
    paint_sprite(ui, icon_rect, assets.icon(icon), tint);
    if !transmitting && matches!(control, AudioControl::Programs) {
        let slash = icon_rect.shrink(3.0);
        let points = [slash.left_bottom(), slash.right_top()];
        ui.painter().line_segment(points, Stroke::new(3.0, fill));
        ui.painter().line_segment(points, Stroke::new(1.5, TEXT_MUTED));
    }
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    let response =
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(description);
    if response.double_clicked() {
        if !programs_off_in_panel {
            *enabled = !*enabled;
        }
        Popup::close_id(ui.ctx(), popup);
        return;
    }
    let popup_frame = egui::Frame::new()
        .fill(SURFACE_ELEVATED)
        .stroke(Stroke::new(1.0, BORDER_STEEL))
        .corner_radius(CornerRadius::same(PIXEL_RADIUS))
        .inner_margin(8);
    let shown = Popup::from_toggle_button_response(&response)
        .align(RectAlign::RIGHT_END)
        .gap(6.0)
        .width(112.0)
        .frame(popup_frame)
        .accessible_name(title)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(112.0);
            ui.horizontal(|ui| {
                let mut sending = *enabled && !programs_off_in_panel;
                ui.add_enabled_ui(!programs_off_in_panel, |ui| {
                    pixel_toggle(ui, &mut sending, switch_name, GREEN);
                });
                if !programs_off_in_panel {
                    *enabled = sending;
                }
                let (text, color) = match (sending, *volume) {
                    (false, _) => ("Desligado", TEXT_MUTED),
                    (true, 0) => ("Sem som", TEXT_MUTED),
                    (true, _) => ("Ligado", GREEN),
                };
                ui.label(body_text(text, 13.0, color));
            });
            ui.horizontal(|ui| {
                let width = ui.available_width() - 34.0 - ui.spacing().item_spacing.x;
                ui.allocate_ui_with_layout(
                    vec2(width, 26.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        pixel_fader(ui, volume, 0..=MAX_VOLUME, Some(100), slider_name)
                            .on_hover_text("Ajusta só o que quem assiste ouve.");
                    },
                );
                let volume_color = if *volume > 100 { YELLOW } else { TEXT_PRIMARY };
                ui.label(
                    egui::RichText::new(format!("{volume}%"))
                        .font(mono_font(13.0))
                        .color(volume_color),
                );
            });
            if programs_off_in_panel {
                ui.label(body_text(
                    "O painel Áudio está configurado para não enviar som de apps.",
                    12.0,
                    TEXT_MUTED,
                ));
            }
        });
    if shown.is_some_and(|popup| popup.response.should_close())
        && ui.input(|input| input.key_pressed(egui::Key::Escape))
    {
        response.request_focus();
    }
    let open = Popup::is_id_open(ui.ctx(), popup);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(open));
}

fn paint_left_indicator(ui: &Ui, item_rect: Rect, height: f32, color: Color32) {
    let pill = Rect::from_center_size(
        pos2(item_rect.left() - 8.0, item_rect.center().y),
        vec2(4.0, height),
    );
    ui.painter().rect_filled(pill, CornerRadius::ZERO, color);
}

fn paint_copper_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment(
        [pos2(rect.left() + 4.0, y), pos2(rect.right() - 4.0, y)],
        Stroke::new(1.5, BORDER_STEEL),
    );
    ui.painter().rect_filled(
        Rect::from_center_size(pos2(rect.center().x, y), vec2(4.0, 4.0)),
        CornerRadius::ZERO,
        COPPER,
    );
}

/// Ocupa o lugar das fotos: antena pixelada apagada ou alerta sem a lista. Sem clique.
fn placeholder_icon(ui: &mut Ui, assets: &PixelAssets, placeholder: &Placeholder) {
    let (rect, response) = ui.allocate_exact_size(vec2(PHOTO, PHOTO), Sense::hover());
    paint_pixel_box(ui, rect, SURFACE_SUNKEN, INK, Some(BORDER_STEEL), None, None);
    let (icon, text) = match placeholder {
        Placeholder::Unavailable(problem) => {
            (PixelIcon::RadioWarn, format!("Lista de lives indisponível\n{problem}"))
        }
        Placeholder::Empty => (PixelIcon::RadioOff, "Ninguém ao vivo agora".to_owned()),
        Placeholder::Loading => (PixelIcon::RadioOff, "Carregando a lista de lives…".to_owned()),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    let icon_rect = Rect::from_center_size(rect.center(), vec2(24.0, 24.0));
    paint_sprite(ui, icon_rect, assets.icon(icon), Color32::WHITE);
    if matches!(placeholder, Placeholder::Loading) {
        ui.painter().text(
            pos2(rect.center().x, rect.bottom() - 7.0),
            Align2::CENTER_CENTER,
            "...",
            pixel_font(10.0),
            TEXT_PRIMARY,
        );
    }
    response.on_hover_text(text);
}

fn initial(name: &str) -> String {
    name.chars().next().map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// `server` só vem para quem está em mais de um.
fn live_name(live: &Live, mine: bool, server: Option<&str>) -> String {
    let mut name = live.name.clone();
    if mine {
        name.push_str(" (você)");
    }
    if let Some(server) = server {
        name = format!("{name} · {server}");
    }
    name
}

fn describe(live: &Live, mine: bool, server: Option<&str>) -> String {
    let people = watching(live.viewers as usize);
    format!("{}\n{people}\nClique para assistir", live_name(live, mine, server))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_to_the_next_live_with_an_arrow_scrolls_it_into_view() {
        use crate::ui::widgets::tests::{frame, has_ring};

        let mut app = crate::ui::test_support::app_without_tasks();
        app.live_list.lives = vec![sample_live("ana", "Ana"), sample_live("bia", "Bia")];
        let context = egui::Context::default();
        context
            .all_styles_mut(|style| style.scroll_animation = egui::style::ScrollAnimation::none());
        let offset = std::cell::Cell::new(0.0);
        let mut draw = |ui: &mut Ui| {
            let list = egui::ScrollArea::vertical()
                .min_scrolled_height(0.0)
                .max_height(44.0)
                .show(ui, |ui| app.live_buttons(ui));
            offset.set(list.state.clamped_offset().y);
        };
        frame(&context, &[], &mut draw);
        frame(&context, &[egui::Key::Tab], &mut draw);
        assert!(has_ring(&frame(&context, &[], &mut draw)));
        assert_eq!(offset.get(), 0.0);
        let first = context.memory(|memory| memory.focused());
        frame(&context, &[egui::Key::ArrowDown], &mut draw);
        assert_ne!(context.memory(|memory| memory.focused()), first);
        frame(&context, &[], &mut draw);
        assert!(has_ring(&frame(&context, &[], draw)));
        assert!(offset.get() >= 40.0, "a segunda foto ficou fora da vista: {}", offset.get());
    }

    #[test]
    fn keyboard_focus_follows_the_live_when_the_list_is_reordered() {
        use crate::ui::widgets::tests::frame;

        thread_local! {
            static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let mut app = crate::ui::test_support::app_without_tasks();
        app.system.open_url = |url| {
            OPENED.with_borrow_mut(|opened| opened.push(url.to_owned()));
            Ok(())
        };
        app.live_list.lives = vec![sample_live("ana", "Ana"), sample_live("bia", "Bia")];
        let context = egui::Context::default();
        let mut draw = |ui: &mut Ui| app.live_buttons(ui);
        frame(&context, &[], &mut draw);
        frame(&context, &[egui::Key::Tab], &mut draw);
        let first = frame(&context, &[], draw);
        let focused = |output: egui::FullOutput| {
            let update = output.platform_output.accesskit_update.unwrap();
            update
                .nodes
                .iter()
                .find(|(id, _)| *id == update.focus)
                .and_then(|(_, node)| node.label())
                .map(str::to_owned)
        };
        assert_eq!(focused(first).as_deref(), Some("Ana, ninguém assistindo"));
        app.live_list.lives.reverse();
        let reordered = frame(&context, &[egui::Key::Enter], |ui| app.live_buttons(ui));
        assert_eq!(focused(reordered).as_deref(), Some("Ana, ninguém assistindo"));
        assert_eq!(OPENED.take(), ["https://keep.invalid/s/ana"]);
        app.live_list.lives.pop();
        frame(&context, &[egui::Key::Enter], |ui| app.live_buttons(ui));
        assert!(OPENED.take().is_empty());
    }

    fn sample_live(room: &str, name: &str) -> Live {
        Live {
            room_id: room.into(),
            host_id: room.into(),
            name: name.into(),
            avatar_url: None,
            url: format!("https://keep.invalid/s/{room}"),
            viewers: 0,
            guild_id: None,
        }
    }

    #[test]
    fn a_live_says_its_server_only_to_who_has_more_than_one() {
        use crate::ui::test_support::{approved, set_guilds};
        use crate::ui::widgets::tests::{frame, labels};

        let mut app = crate::ui::test_support::app_without_tasks();
        let live = Live { guild_id: Some("2".into()), ..sample_live("ana", "Ana") };
        app.live_list.lives = vec![live.clone()];
        let context = egui::Context::default();
        set_guilds(&mut app, vec![approved("2", "Servidor B")]);
        assert_eq!(app.live_server(&live), None);
        let names = labels(&frame(&context, &[], |ui| app.live_buttons(ui)));
        assert!(names.contains(&"Ana, ninguém assistindo".to_owned()), "{names:?}");

        set_guilds(&mut app, vec![approved("1", "Servidor A"), approved("2", "Servidor B")]);
        let server = app.live_server(&live);
        assert_eq!(
            describe(&live, false, server.as_deref()),
            "Ana · Servidor B\nninguém assistindo\nClique para assistir"
        );
        let names = labels(&frame(&context, &[], |ui| app.live_buttons(ui)));
        assert!(names.contains(&"Ana · Servidor B, ninguém assistindo".to_owned()), "{names:?}");
    }

    #[test]
    fn the_empty_lives_icon_has_an_accessible_name() {
        use crate::ui::widgets::tests::{frame, labels};
        let context = egui::Context::default();
        let assets = crate::ui::assets::PixelAssets::load(&context);
        let output = frame(&context, &[], |ui| placeholder_icon(ui, &assets, &Placeholder::Empty));
        assert!(labels(&output).iter().any(|name| name == "Ninguém ao vivo agora"));
    }

    #[test]
    fn a_live_photo_can_be_found_with_the_keyboard() {
        use crate::ui::widgets::tests::{frame, has_ring, labels};

        let mut app = crate::ui::test_support::app_without_tasks();
        let live = Live {
            room_id: "sala".into(),
            host_id: "1".into(),
            name: "Ana".into(),
            avatar_url: None,
            url: "https://keep.example/s/sala".into(),
            viewers: 2,
            guild_id: None,
        };
        let context = egui::Context::default();
        app.live_list.lives = vec![live];
        frame(&context, &[], |ui| app.live_buttons(ui));
        frame(&context, &[egui::Key::Tab], |ui| app.live_buttons(ui));
        let focused = frame(&context, &[], |ui| app.live_buttons(ui));
        assert!(has_ring(&focused));
        let names = labels(&focused);
        assert!(names.contains(&"Ana, 2 pessoas assistindo".to_owned()), "{names:?}");
    }

    #[test]
    fn the_list_stays_connected_for_five_minutes_out_of_sight() {
        let since = Instant::now();
        assert!(!away(None, since));
        assert!(!away(Some(since), since + Duration::from_secs(299)));
        assert!(away(Some(since), since + Duration::from_secs(300)));
    }

    #[test]
    fn the_bar_says_nobody_is_live_only_once_a_list_arrived() {
        let mut list = LiveList::default();
        assert_eq!(list.placeholder(), Some(Placeholder::Loading));
        list.apply(Update::Lives(Vec::new()));
        assert_eq!(list.placeholder(), Some(Placeholder::Empty));
        list.apply(Update::Offline("A conexão caiu.".into()));
        assert_eq!(list.placeholder(), Some(Placeholder::Loading));
        list.apply(Update::Offline("Sem rede.".into()));
        assert_eq!(list.placeholder(), Some(Placeholder::Unavailable("Sem rede.")));
        let live = Live {
            room_id: "sala".into(),
            host_id: "1".into(),
            name: "Ana".into(),
            avatar_url: None,
            url: "https://keep.example/s/sala".into(),
            viewers: 0,
            guild_id: None,
        };
        list.apply(Update::Lives(vec![live]));
        assert_eq!(list.placeholder(), None, "com fotos não há aviso");
    }
}
