//! A estrutura da janela: qual tela aparece, o que fica fixo e os avisos.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Rect, ScrollArea, Stroke, Ui, vec2,
};

use super::{
    KeepApp, SAVE_FAILED, SETTINGS_UNREAD, Screen, Stream,
    assets::PixelIcon,
    server_bar,
    widgets::{
        ACCENT, BACKGROUND, BORDER_STEEL, GREEN, GREEN_DARK, INK, PIXEL_RADIUS, PIXEL_SHADOW, RED,
        SURFACE, SURFACE_SUNKEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, body_text, paint_sprite,
        pixel_button, pixel_font, pixel_text,
    },
};

/// A faixa ao vivo avança sobre estas margens para encostar nas bordas do rodapé.
pub(super) const FOOTER_MARGIN: egui::Margin = egui::Margin::symmetric(22, 12);
const SCROLLBAR_WIDTH: f32 = 6.0;

impl KeepApp {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let maximized = ui.input(|i| i.viewport().maximized == Some(true));
        // Primeiro, por cima de todas as telas; como a do Windows, atende mesmo fechando.
        super::titlebar::title_bar(ui, maximized);
        if self.restarting || self.closing.is_some() {
            ui.disable();
        }
        // Abaixo da barra de título: onde os blocos da transição são pintados.
        let area = ui.available_rect_before_wrap();
        // Antes de tudo: as teclas apertadas agora são do novo atalho.
        self.capture_hotkey(ui);
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            // Com uma lista aberta ou um campo em edição, o Esc é deles. Depois, fecha a
            // tela, a revisão ou a troca de áudio em edição.
            let busy = egui::Popup::is_any_open(ui.ctx()) || ui.ctx().egui_wants_keyboard_input();
            if !busy {
                if self.screen == Screen::Stream && self.review_open {
                    self.close_review();
                } else if self.screen == Screen::Stream {
                    self.cancel_exclusion();
                } else {
                    self.go_to(Screen::Stream, now);
                }
            }
        }
        let header_frame =
            egui::Frame::new().fill(BACKGROUND).inner_margin(egui::Margin::symmetric(14, 10));
        let footer_frame = egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.5, INK))
            .inner_margin(FOOTER_MARGIN);
        let signed_in = self.account.is_some();
        // O Esc acima só marca a saída; quem apaga o que a tela guardava é isto.
        self.close_guild_admin_if_away();

        // Até a metade da transição, a tela à vista ainda é a anterior, e não aceita
        // cliques nem teclas. Ela não é desabilitada, para não ficar cinza.
        let mut shown = self.screen;
        if let Some(transition) = &self.transition {
            match super::transition::progress(transition, now) {
                Some(progress) if !super::transition::shows_destination(progress) => {
                    shown = transition.from;
                    ui.input_mut(|input| input.events.retain(|event| !from_keyboard(event)));
                }
                Some(_) => {}
                None => self.transition = None,
            }
        }
        // As Configurações mantêm a barra lateral; só a tela do servidor cobre a janela.
        // Nenhuma das duas tem o rodapé.
        match shown {
            Screen::Stream => {
                // A barra do servidor vem primeiro, para ocupar a largura toda.
                if signed_in {
                    let bar = egui::Panel::top("server-bar")
                        .frame(egui::Frame::new().fill(SURFACE))
                        .show_separator_line(false)
                        .show(ui, |ui| self.server_bar(ui));
                    underline(ui, bar.response.rect);
                }
                // Antes das outras áreas, para ocupar a altura que sobra.
                self.sidebar(ui, signed_in);
                if signed_in {
                    egui::Panel::bottom("controls")
                        .frame(footer_frame)
                        .show_separator_line(false)
                        .show(ui, |ui| self.controls(ui));
                }
            }
            Screen::Settings => {
                // Uma barra como a do servidor: de largura toda, antes da barra lateral. A
                // seta, de 30, fica no meio da coluna das fotos.
                let margin = egui::Margin {
                    left: (server_bar::PHOTO_CENTER - 15.0) as i8,
                    right: FOOTER_MARGIN.right,
                    top: 0,
                    bottom: 0,
                };
                let header = egui::Panel::top("settings-header")
                    .frame(egui::Frame::new().fill(SURFACE).inner_margin(margin))
                    .show_separator_line(false)
                    .show(ui, |ui| self.settings_header(ui));
                underline(ui, header.response.rect);
                self.sidebar(ui, true);
            }
            Screen::Guild => {
                let header = egui::Panel::top("guild-header")
                    .frame(header_frame)
                    .show_separator_line(false)
                    .show(ui, |ui| self.guild_header(ui));
                underline(ui, header.response.rect);
            }
        }
        let side = match shown {
            Screen::Stream | Screen::Settings => FOOTER_MARGIN.left,
            Screen::Guild => 32,
        };
        let body = egui::Frame::new().fill(BACKGROUND).inner_margin(egui::Margin::symmetric(0, 12));
        let scrollbar = egui::CentralPanel::default()
            .frame(body)
            .show(ui, |ui| {
                let style = ui.style().clone();
                style_window_scrollbar(ui);
                // A borda do Keep cobre o vão. O último pixel físico fica com o resize,
                // mesmo quando o Windows usa escala fracionária.
                let mut clip = ui.clip_rect();
                let scale = ui.pixels_per_point();
                clip.max.x = ((ui.max_rect().right() * scale).round() - 1.5) / scale;
                ui.shrink_clip_rect(clip);
                let scroll = ScrollArea::vertical()
                    .id_salt(shown)
                    .auto_shrink(false)
                    .content_margin(egui::Margin::symmetric(side, 0))
                    .show(ui, |ui| {
                        // O estilo da barra da janela não vale para controles nem listas internas.
                        ui.set_style(style);
                        ui.spacing_mut().item_spacing.y = 10.0;
                        self.messages(ui);
                        match shown {
                            Screen::Stream if signed_in => self.stream_screen(ui),
                            Screen::Stream => self.welcome(ui),
                            Screen::Settings => self.settings_screen(ui),
                            Screen::Guild => self.guild_screen(ui),
                        }
                    });
                let rect = scroll.inner_rect;
                (scroll.content_size.y > rect.height()).then(|| {
                    Rect::from_x_y_ranges(
                        clip.right() - SCROLLBAR_WIDTH..=clip.right(),
                        rect.y_range(),
                    )
                })
            })
            .inner;
        // A barra lateral e o rodapé podem ter trocado de tela neste quadro.
        self.close_guild_admin_if_away();
        self.leave_owner_area_if_away();
        if let Some(transition) = &self.transition
            && let Some(progress) = super::transition::progress(transition, now)
        {
            let seed = transition.started.to_bits();
            super::transition::paint(&super::frame::overlay(ui), area, progress, seed);
            // Já no quadro da troca, para valer no clique seguinte.
            if !super::transition::shows_destination(progress) {
                block_pointer(ui, area);
            }
            ui.ctx().request_repaint();
        }
        super::titlebar::resize_edges(ui, maximized, scrollbar);
        // Por último, para ficar por cima de tudo: a borda da janela.
        let focused = ui.input(|i| i.viewport().focused != Some(false));
        super::frame::paint_border(ui, focused);
    }

    /// Atualização disponível e erros, no topo de qualquer tela.
    fn messages(&mut self, ui: &mut Ui) {
        let release = self.release.as_ref().filter(|_| !self.update_deferred);
        if let Some(version) = release.map(|release| release.version.clone()) {
            alert_frame(ui, GREEN, |ui| {
                ui.horizontal(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
                    paint_sprite(
                        ui,
                        egui::Rect::from_center_size(icon_rect.center(), vec2(16.0, 16.0)),
                        self.assets.icon(PixelIcon::Update),
                        Color32::WHITE,
                    );
                    ui.label(pixel_text(format!("NOVA VERSÃO {version}"), 14.0, GREEN));
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let idle = matches!(self.stream, Stream::Idle) && self.login.is_none();
                    let update_clicked = ui
                        .add_enabled_ui(!self.update_busy && idle, |ui| {
                            pixel_button(
                                ui,
                                &self.assets,
                                Some(PixelIcon::Update),
                                "Atualizar e reiniciar",
                                GREEN_DARK,
                                INK,
                                vec2(176.0, 30.0),
                            )
                            .clicked()
                        })
                        .inner;
                    if update_clicked {
                        self.download_update();
                    }
                    if !self.update_busy
                        && pixel_button(
                            ui,
                            &self.assets,
                            None,
                            "Depois",
                            SURFACE_SUNKEN,
                            INK,
                            vec2(76.0, 30.0),
                        )
                        .clicked()
                    {
                        self.update_deferred = true;
                    }
                    if !idle {
                        ui.label(body_text(
                            "Encerre a transmissão ou o login antes de atualizar.",
                            12.5,
                            TEXT_MUTED,
                        ));
                    }
                });
                if self.update_busy {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(body_text(&self.update_status, 12.5, TEXT_SECONDARY));
                    });
                }
            });
        }
        if self.unread_warning && dismissible(ui, SETTINGS_UNREAD) {
            self.unread_warning = false;
        }
        if self.save_warning && dismissible(ui, SAVE_FAILED) {
            self.save_warning = false;
        }
        if let Some(error) = &self.error
            && dismissible(ui, error)
        {
            self.error = None;
        }
    }
}

/// Uma área transparente por cima de tudo em `area`: o mouse não alcança o que está embaixo.
fn block_pointer(ui: &Ui, area: egui::Rect) {
    egui::Area::new(egui::Id::unique("keep-transition-blocker"))
        .order(egui::Order::Foreground)
        .fixed_pos(area.min)
        .fade_in(false)
        .show(ui.ctx(), |ui| ui.allocate_rect(area, egui::Sense::click_and_drag()));
}

fn from_keyboard(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Ime(_)
    )
}

/// O filete que separa o cabeçalho do conteúdo.
fn underline(ui: &Ui, header: egui::Rect) {
    let line = egui::Rect::from_min_max(header.left_bottom() - vec2(0.0, 2.0), header.max);
    ui.painter().rect_filled(line, CornerRadius::ZERO, INK);
}

fn alert_frame(ui: &mut Ui, accent: Color32, content: impl FnOnce(&mut Ui)) {
    let available = ui.available_width();
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.5, accent))
        .corner_radius(CornerRadius::same(PIXEL_RADIUS))
        .shadow(egui::Shadow { offset: [2, 2], blur: 0, spread: 0, color: PIXEL_SHADOW })
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(available - 24.0);
            content(ui);
        });
}

/// Um aviso em destaque; `true` quando a pessoa o fecha.
fn dismissible(ui: &mut Ui, text: &str) -> bool {
    let mut close = false;
    alert_frame(ui, RED, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let btn = egui::Button::new(
                    egui::RichText::new("×").font(pixel_font(14.0)).color(TEXT_PRIMARY),
                )
                .fill(SURFACE_SUNKEN)
                .stroke(Stroke::new(1.0, BORDER_STEEL))
                .corner_radius(CornerRadius::same(PIXEL_RADIUS));
                let button = ui.add(btn);
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, "Fechar aviso")
                });
                close = button.on_hover_text("Fechar aviso").clicked();
                ui.with_layout(Layout::left_to_right(Align::Min).with_main_wrap(true), |ui| {
                    ui.label(body_text(text, 13.5, RED));
                });
            });
        });
    });
    close
}

fn style_window_scrollbar(ui: &mut Ui) {
    let scroll = &mut ui.spacing_mut().scroll;
    scroll.floating = true;
    scroll.floating_allocated_width = 0.0;
    scroll.bar_width = SCROLLBAR_WIDTH;
    scroll.floating_width = SCROLLBAR_WIDTH;
    scroll.bar_outer_margin = 0.0;
    scroll.foreground_color = false;
    scroll.dormant_background_opacity = 1.0;
    scroll.active_background_opacity = 1.0;
    scroll.interact_background_opacity = 1.0;
    scroll.dormant_handle_opacity = 1.0;
    scroll.active_handle_opacity = 1.0;
    scroll.interact_handle_opacity = 1.0;

    let visuals = ui.visuals_mut();
    visuals.extreme_bg_color = SURFACE_SUNKEN;
    for state in
        [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active]
    {
        state.bg_fill = ACCENT;
        state.corner_radius = CornerRadius::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{app_without_tasks, draw_sized, sign_in};
    use super::*;

    #[test]
    fn the_audio_selector_does_not_make_an_empty_stream_page_scroll() {
        let mut app = app_without_tasks();
        sign_in(&mut app);
        app.config.audio.mode = keep::config::AudioMode::SystemExcept;
        let size = vec2(440.0, 900.0);
        let mut output = draw_sized(&mut app, Vec::new(), size);
        for _ in 0..10 {
            output = draw_sized(&mut app, Vec::new(), size);
        }
        assert!(!output.shapes.into_iter().any(|shape| {
            matches!(shape.shape, egui::Shape::Rect(rect)
                if rect.fill == super::super::theme::ACCENT
                    && rect.rect.right() == size.x - 1.5 && rect.rect.width() == 6.0)
        }));
    }

    #[test]
    fn the_main_scrollbar_is_blue_at_the_edge_and_can_be_dragged() {
        let mut app = app_without_tasks();
        app.screen = Screen::Settings;
        let size = vec2(480.0, 390.0);
        let thumb = |output: egui::FullOutput| {
            output.shapes.into_iter().find_map(|shape| match shape.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == super::super::theme::ACCENT
                        && rect.rect.right() == size.x - 1.5
                        && rect.rect.width() == 6.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
        };
        let start = (0..12)
            .filter_map(|_| thumb(draw_sized(&mut app, Vec::new(), size)))
            .next()
            .expect("a barra encosta na borda");
        let at = start.center();
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw_sized(&mut app, vec![egui::Event::PointerMoved(at)], size);
        let pressed = draw_sized(&mut app, vec![pointer(at, true)], size);
        assert!(!pressed.viewport_output.values().any(|viewport| {
            viewport.commands.iter().any(|cmd| matches!(cmd, egui::ViewportCommand::BeginResize(_)))
        }));
        let destination = at + vec2(0.0, 90.0);
        let dragged = draw_sized(&mut app, vec![egui::Event::PointerMoved(destination)], size);
        let after_drag = thumb(dragged).unwrap();
        assert!(after_drag.top() > start.top());

        let edge = egui::pos2(size.x - 1.0, start.top() + 2.0);
        draw_sized(&mut app, vec![pointer(destination, false)], size);
        draw_sized(&mut app, vec![egui::Event::PointerMoved(edge)], size);
        let resized = draw_sized(&mut app, vec![pointer(edge, true)], size);
        assert!(resized.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .contains(&egui::ViewportCommand::BeginResize(egui::ResizeDirection::East))
        }));
        // A posição sai de contas em ponto flutuante: igual a menos de um centésimo de ponto.
        let top = thumb(resized).unwrap().top();
        assert!((top - after_drag.top()).abs() < 0.01, "{top} {after_drag:?}");
    }
}
