//! A central de transmissão: servidor, tela, qualidade, áudio e o HUD durante a
//! transmissão.

use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CornerRadius, Layout, Rect, RichText, ScrollArea,
    Sense, Shape, Ui,
    collapsing_header::{CollapsingState, paint_default_icon},
    pos2, vec2,
};
use keep::{
    audio::sessions::{AppTree, AudioApp, WEBVIEW_HOST},
    bitrate::{MIN_ROOM_KBPS, UPLOAD_BUDGET_KBPS, viewers_with_video},
    config::{AudioMode, AudioSelection, Config, MAX_BITRATE_KBPS, Resolution},
    session::{Phase, Status},
    video::pipeline::VideoQuality,
};

use super::{
    ExclusionDraft, KeepApp, Mood, Screen, StartWarning, Stream,
    assets::{PixelAssets, PixelIcon},
    review::ReviewRow,
    screen_notice,
    sidebar::PHOTO,
    status_color,
    view::FOOTER_MARGIN,
    widgets::{
        ACCENT, ACCENT_DARK, ACCENT_GLOW, BORDER_STEEL, GREEN, GREEN_DARK, ICON_BUTTON, INK,
        LIVE_LED, LIVE_STRIP, PIXEL_RADIUS, RED, RED_DARK, SECTION_GAP, SURFACE_ELEVATED,
        SURFACE_SUNKEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_font, body_text,
        broadcast_button, cancel_button, focus_ring, heading, help, mono_font, paint_pixel_box,
        paint_sprite, pixel_avatar, pixel_button, pixel_font, pixel_icon_button, pixel_segmented,
        pixel_segmented_some, pixel_text, section, segmented_vu_meter, toggle_chip_size,
        toggle_chip_sized, watching,
    },
    window_label,
};

/// Altura mínima da lista de programas; abaixo disso, é a tela que rola.
const APPS_MIN_HEIGHT: f32 = 120.0;
/// Folga abaixo da lista, para o recorte da rolagem.
const AUDIO_BOTTOM: f32 = 4.0;
/// Quantas pessoas uma sala aceita; quem decide é o servidor.
const MAX_VIEWERS: u32 = 10;
const SOFTWARE_ENCODER: &str = "Sem encoder na placa de vídeo: usando o processador.";
/// As duas chaves do rodapé, em coluna.
const CHAT_CHIP: &str = "Avisar no chat";
const VPS_CHIP: &str = "Modo VPS";

/// Escala inteira da logo: até 2 pixels físicos por pixel da textura, reduzindo só quando
/// a largura disponível não comporta; nunca menos que 1.
pub(super) fn logo_scale(logo_width: f32, available_width: f32, pixels_per_point: f32) -> u32 {
    let wanted = (2.0 * pixels_per_point).floor();
    let fits = (available_width * pixels_per_point / logo_width).floor();
    wanted.min(fits).max(1.0) as u32
}

impl KeepApp {
    pub(super) fn welcome(&mut self, ui: &mut Ui) {
        let (_, status_label) = self.status();

        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            if pixel_icon_button(ui, &self.assets, PixelIcon::Gear, "Configurações", false)
                .clicked()
            {
                self.go_to(Screen::Settings, ui.input(|i| i.time));
            }
        });

        ui.vertical_centered(|ui| {
            // Logotipo completo em pixel art, em escala inteira de pixels físicos: cada pixel
            // da textura cobre n×n pixels da tela, então a imagem fica nítida em qualquer zoom.
            let ppp = ui.ctx().pixels_per_point();
            let texture_size = self.assets.logo.resolution_vec2();
            let scale = logo_scale(texture_size.x, ui.available_width(), ppp);
            let size = texture_size * scale as f32 / ppp;
            let (slot, _) = ui.allocate_exact_size(size, Sense::hover());
            // Encaixa o canto superior esquerdo na grade de pixels físicos.
            let snap = |value: f32| (value * ppp).round() / ppp;
            let logo_rect = Rect::from_min_size(pos2(snap(slot.min.x), snap(slot.min.y)), size);
            paint_sprite(ui, logo_rect, &self.assets.logo, Color32::WHITE);

            ui.add_space(12.0);

            ui.label(pixel_text(format!("ESTAÇÃO KEEP · {status_label}"), 14.0, ACCENT_GLOW));
            ui.label(body_text(
                "Transmita a sua tela escolhendo quais programas são ouvidos.",
                13.5,
                TEXT_SECONDARY,
            ));
            ui.add_space(14.0);

            if self.relogin_notice {
                ui.colored_label(YELLOW, "Entre de novo para ver seus servidores.");
                ui.add_space(8.0);
            }

            if self.login.is_some() {
                ui.spinner();
                ui.label(body_text("Conclua o login no navegador.", 13.5, TEXT_PRIMARY));
                ui.add_space(6.0);
                if cancel_button(ui, &self.assets, vec2(140.0, 32.0)).clicked() {
                    self.cancel_login();
                }
            } else {
                let ready = !self.config.server_url.is_empty();
                let clicked = ui
                    .add_enabled_ui(ready, |ui| {
                        let max_w = ui.available_width().min(290.0);
                        ui.allocate_ui(vec2(max_w, 50.0), |ui| {
                            broadcast_button(
                                ui,
                                &self.assets,
                                PixelIcon::Discord,
                                "Entrar com Discord",
                                None,
                                ACCENT,
                                ACCENT_DARK,
                                ACCENT_GLOW,
                                false,
                            )
                            .clicked()
                        })
                        .inner
                    })
                    .inner;
                if clicked {
                    self.log_in();
                }
                ui.add_space(6.0);
                ui.label(body_text(
                    "O Keep lê o seu nome, a sua foto e a lista dos seus servidores.",
                    12.5,
                    TEXT_MUTED,
                ));
                if ready && ui.link("Aviso de privacidade").clicked() {
                    self.open_privacy();
                }
                if !ready {
                    ui.colored_label(RED, "Esta cópia do Keep foi gerada sem servidor.");
                }
            }
        });
    }

    pub(super) fn stream_screen(&mut self, ui: &mut Ui) {
        // Na ordem em que se confere antes de entrar no ar: onde (a barra de cima; aqui só
        // o que ela não comporta), o que aparece (com a qualidade, que quase ninguém precisa
        // mexer) e o que se ouve.
        self.guild_panel(ui);
        // Conferir é opcional e ocupa o corpo; o servidor, a lateral e o rodapé ficam.
        if self.review_open {
            self.review_panel(ui);
            return;
        }
        // Vindo de uma linha da revisão, a seção dela aparece no topo.
        let jump = self.review_jump.take();
        if jump == Some(ReviewRow::Screen) {
            ui.scroll_to_cursor(Some(Align::TOP));
        }
        self.source_section(ui);
        if jump == Some(ReviewRow::Sound) {
            ui.scroll_to_cursor(Some(Align::TOP));
        }
        self.audio_section(ui);
    }

    fn vps_password_field(&mut self, ui: &mut Ui) {
        ui.label(body_text("Senha da live (opcional)", 13.0, TEXT_PRIMARY));
        ui.add(
            egui::TextEdit::singleline(&mut self.vps_room_password)
                .password(true)
                .char_limit(128)
                .hint_text("Sem senha, qualquer pessoa com o link pode assistir"),
        );
    }

    fn source_section(&mut self, ui: &mut Ui) {
        let assets = Arc::clone(&self.assets);
        let selected = self.source;
        let is_minimized = self.system.window_minimized;
        let monitor = self.monitors.iter().find(|s| Some(s.id) == selected);
        let window = self.windows.iter().find(|s| Some(s.id) == selected);
        let window_is_minimized = window.is_some_and(|w| is_minimized(w.id));
        let title = monitor
            .map(|s| s.title.clone())
            .or_else(|| window.map(|s| window_label(&s.title, is_minimized(s.id))))
            .unwrap_or_else(|| "Escolha uma tela".to_owned());
        let (icon, badge) = if monitor.is_some() {
            (PixelIcon::Monitor, ("MONITOR", ACCENT_GLOW))
        } else if window_is_minimized {
            (PixelIcon::WindowMin, ("MINIMIZADA", YELLOW))
        } else if window.is_some() {
            (PixelIcon::Window, ("JANELA", GREEN))
        } else {
            (PixelIcon::Monitor, ("SELECIONE", TEXT_MUTED))
        };

        section(ui, &assets, Some(icon), "TELA", Some(badge), |ui| {
            self.shown_source = self.selected_source().cloned();
            let previous = self.source;
            let mut refresh = false;
            let mut chose_monitor = false;
            let row = vec2(ui.available_width(), ICON_BUTTON);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                // Reserva o botão de atualizar; o seletor nunca passa do que sobra.
                let width = (ui.available_width() - 42.0).max(60.0);
                let full_title = title.clone();
                let combo = ui
                    .scope(|ui| {
                        ui.set_max_width(width);
                        ComboBox::from_id_salt("source")
                            .width(width)
                            .height(340.0)
                            .truncate()
                            .selected_text(title)
                            .show_ui(ui, |ui| {
                                ui.label(pixel_text("MONITORES", 11.5, TEXT_MUTED));
                                for monitor in &self.monitors {
                                    chose_monitor |= ui
                                        .selectable_value(
                                            &mut self.source,
                                            Some(monitor.id),
                                            &monitor.title,
                                        )
                                        .clicked();
                                }
                                if !self.windows.is_empty() {
                                    ui.separator();
                                    ui.label(pixel_text("JANELAS", 11.5, TEXT_MUTED));
                                }
                                for window in &self.windows {
                                    ui.selectable_value(
                                        &mut self.source,
                                        Some(window.id),
                                        window_label(&window.title, is_minimized(window.id)),
                                    );
                                }
                            })
                    })
                    .inner;
                let combo = combo.response.on_hover_text(full_title);
                let button = pixel_icon_button(
                    ui,
                    &self.assets,
                    PixelIcon::Refresh,
                    "Atualizar a lista",
                    false,
                );
                refresh = combo.clicked() || button.clicked();
            });
            let changed = self.source != previous;
            if (changed || chose_monitor)
                && let Some(source) = self.source
            {
                if matches!(self.stream, Stream::Idle | Stream::Stopping(_)) {
                    self.remember_source();
                } else if let Some(source) = self.record_pending_source(source)
                    && let Stream::Live(session) = &self.stream
                {
                    session.set_verified_source(source);
                }
            }
            if refresh {
                self.refresh_sources();
            }
            self.quality_section(ui);
            // A troca durante a live só vale depois que a captura a confirma.
            if matches!(self.stream, Stream::Live(_)) && !self.source_choices.is_empty() {
                ui.label(body_text("Confirmando a troca de tela…", 12.0, YELLOW));
            }
            if matches!(self.stream, Stream::Idle)
                && let Some(saved) = self.missing_source()
            {
                ui.colored_label(YELLOW, screen_notice(saved, self.source));
            }
        });
    }

    /// O resumo da qualidade: no ar, o que está sendo enviado; antes, o que foi escolhido.
    pub(super) fn quality_description(&self) -> String {
        let sent = self.live_view().map(|(status, ..)| status).filter(|s| s.video.width > 0);
        let vps = matches!(&self.stream, Stream::Live(session) if session.vps_room.is_some());
        match &self.stream {
            Stream::Live(session) if vps => {
                let active = session.quality().1;
                let format = sent.as_ref().map_or_else(
                    || format!("{} · {} fps", active.resolution.label(), active.fps),
                    |s| format!("{}×{} · {} fps", s.video.width, s.video.height, s.video.fps),
                );
                format!("{format} · até {}", limit_text(active))
            }
            _ => sent.as_ref().map_or_else(|| summary(&self.config, self.vps_mode), live_summary),
        }
    }

    /// Uma linha com o resumo, dentro da fonte de vídeo; clicar mostra as opções.
    pub(super) fn quality_section(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("quality");
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
        let sent = self.live_view().map(|(status, ..)| status).filter(|s| s.video.width > 0);
        let vps = matches!(&self.stream, Stream::Live(session) if session.vps_room.is_some());
        let description = self.quality_description();
        ui.add_space(2.0);
        ui.scope(|ui| {
            let row = ui
                .scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        let (area, icon) = ui.allocate_exact_size(vec2(12.0, 18.0), Sense::hover());
                        let icon = icon.with_new_rect(area.shrink2(vec2(1.0, 4.0)));
                        paint_default_icon(ui, state.openness(ui.ctx()), &icon);
                        ui.add(egui::Label::new(heading("QUALIDADE")).selectable(false));
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(12.0 + ui.spacing().item_spacing.x);
                        let text =
                            RichText::new(&description).font(mono_font(12.0)).color(TEXT_SECONDARY);
                        // O selo vem depois dos números; eles é que cortam.
                        ui.scope(|ui| {
                            ui.set_max_width((ui.available_width() - 40.0).max(0.0));
                            let line = ui.add(egui::Label::new(text).truncate().selectable(false));
                            if let Some(status) = &sent
                                && !status.video.encoder.is_empty()
                            {
                                line.on_hover_text(&status.video.encoder);
                            }
                        });
                        if let Some(status) = &sent {
                            let (tag, color) = if status.video.hardware {
                                ("GPU", GREEN)
                            } else {
                                ("CPU", YELLOW)
                            };
                            let tag = pixel_text(tag, 9.0, color).background_color(INK);
                            ui.add(egui::Label::new(tag).selectable(false));
                        }
                    });
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            row.widget_info(|| {
                let name = format!("Qualidade: {description}");
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
            });
            focus_ring(ui, &row, row.rect, CornerRadius::same(PIXEL_RADIUS));
            if row.clicked() {
                state.toggle(ui);
            }
            state.show_body_unindented(ui, |ui| {
                if let Some(status) = &sent
                    && !vps
                {
                    profile_details(ui, status);
                }
                self.quality_options(ui);
            });
        });
        state.store(ui.ctx());
    }

    fn quality_options(&mut self, ui: &mut Ui) {
        ui.separator();
        let idle = matches!(self.stream, Stream::Idle) && !self.is_live_or_preview();
        let vps = matches!(&self.stream, Stream::Live(session) if session.vps_room.is_some());
        let live = match &self.stream {
            Stream::Live(session) => Some(session.quality()),
            _ => None,
        };
        let applying = live.is_some_and(|(wanted, active)| wanted != active);
        let editable = idle || (live.is_some() && !applying);
        let mut quality = live.map_or_else(
            || VideoQuality {
                resolution: self.config.resolution,
                fps: self.config.fps,
                max_bitrate_kbps: self.config.max_bitrate_kbps,
            },
            |(wanted, _)| self.quality_draft.unwrap_or(wanted),
        );
        // A VPS recebe uma cópia só: lá, o limite do vídeo já é o total.
        let shares = !vps && !(idle && self.vps_mode);
        let room_active = match &self.stream {
            Stream::Live(session) => session.room_limit(),
            _ => self.config.room_limit_kbps,
        };
        let mut room = self.room_draft.filter(|_| live.is_some()).unwrap_or(room_active);
        egui::Grid::new("quality-grid").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            ui.label(body_text("Resolução", 13.0, TEXT_SECONDARY));
            ui.add_enabled_ui(editable, |ui| {
                let res_opts = [
                    (Resolution::P720, "720p"),
                    (Resolution::P1080, "1080p"),
                    (Resolution::P1440, "1440p"),
                    (Resolution::P2160, "4K"),
                ];
                pixel_segmented(ui, "Resolução", &mut quality.resolution, &res_opts);
            });
            ui.end_row();

            ui.label(body_text("Fluidez", 13.0, TEXT_SECONDARY));
            ui.add_enabled_ui(editable, |ui| {
                let fps_opts = [(30u32, "30 fps"), (60u32, "60 fps")];
                let max = quality.resolution.max_fps();
                let mut fps = quality.fps.min(max);
                // Só uma escolha muda a preferência: passar pelo 4K não a perde.
                if pixel_segmented_some(ui, "Fluidez", &mut fps, &fps_opts, |fps| fps <= max) {
                    quality.fps = fps;
                }
                if max < 60 {
                    ui.label(body_text("4K vai só até 30 fps.", 12.0, TEXT_MUTED));
                }
            });
            ui.end_row();

            let label = match (vps, shares) {
                (true, _) => "Limite da VPS",
                (false, true) => "Por pessoa",
                (false, false) => "Limite",
            };
            let limit = ui.label(body_text(label, 13.0, TEXT_SECONDARY));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let max = automatic_kbps(quality) as f32 / 1000.0;
                    let mut mbps = (quality.max_bitrate_kbps as f32 / 1000.0).min(max);
                    let slider = egui::Slider::new(&mut mbps, 1.5..=max)
                        .step_by(0.5)
                        .custom_formatter(|value, _| megabits(value as f32))
                        .custom_parser(parse_megabits);
                    if ui.add(slider).labelled_by(limit.id).changed() {
                        // No máximo, volta a valer o teto automático de cada qualidade.
                        quality.max_bitrate_kbps =
                            if mbps >= max { MAX_BITRATE_KBPS } else { (mbps * 1000.0) as u32 };
                    }
                });
                let tip = if vps {
                    "O máximo de envio para a VPS. O valor muda com a resolução e a fluidez; se \
                     você diminuir, vale só para esta transmissão."
                } else {
                    "O máximo de envio do vídeo para cada pessoa. O valor muda com a resolução e a \
                     fluidez; diminua se o ping do jogo subir durante a transmissão."
                };
                help(ui, tip);
            });
            ui.end_row();

            if shares {
                let total = ui.label(body_text("Sala inteira", 13.0, TEXT_SECONDARY));
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let mut mbps = room as f32 / 1000.0;
                        let range =
                            MIN_ROOM_KBPS as f32 / 1000.0..=UPLOAD_BUDGET_KBPS as f32 / 1000.0;
                        let slider = egui::Slider::new(&mut mbps, range)
                            .step_by(1.0)
                            .custom_formatter(|value, _| megabits(value as f32))
                            .custom_parser(parse_megabits);
                        if ui.add(slider).labelled_by(total.id).changed() {
                            room = (mbps * 1000.0) as u32;
                        }
                    });
                    help(
                        ui,
                        "O máximo de envio do vídeo somando todas as pessoas. O Keep divide esse \
                         total entre quem está assistindo. O som e os reenvios da rede vão um \
                         pouco além dele.",
                    );
                });
                ui.end_row();
            }
        });
        if shares && let Some(text) = few_seats_text(room) {
            ui.label(body_text(text, 12.0, YELLOW));
        }
        if live.is_some() {
            quality.fps = quality.fps.min(quality.resolution.max_fps());
        }
        // O que está no ar fala mais alto que o rascunho; sem live, vale o que foi escolhido.
        let lowered = match &self.stream {
            Stream::Live(session) => session.lowered_resolution(),
            _ => {
                let fps = quality.fps.min(quality.resolution.max_fps());
                let sent = quality.resolution.fitting(fps, quality.max_bitrate_kbps);
                (sent != quality.resolution).then_some((sent, false))
            }
        };
        if let Some((sent, crowded)) = lowered {
            ui.label(body_text(lowered_text(sent, crowded), 12.0, YELLOW));
        }
        if let (Stream::Live(session), Some((_, active))) = (&self.stream, live) {
            let quality_changed = quality != active;
            let room_changed = room != room_active;
            let changed = quality_changed || room_changed;
            let applied = ui
                .horizontal(|ui| {
                    let clicked = ui
                        .add_enabled_ui(changed && !applying, |ui| {
                            pixel_button(
                                ui,
                                &self.assets,
                                None,
                                "Aplicar",
                                ACCENT,
                                ACCENT_DARK,
                                vec2(88.0, 28.0),
                            )
                            .clicked()
                        })
                        .inner;
                    if applying {
                        ui.spinner();
                        ui.label(body_text("Aplicando qualidade…", 12.0, TEXT_MUTED));
                    }
                    clicked
                })
                .inner;
            if applied {
                if quality_changed {
                    session.set_quality(quality);
                }
                if room_changed {
                    session.set_room_limit(room);
                    self.config.room_limit_kbps = room;
                }
                self.quality_draft = None;
                self.room_draft = None;
            } else if !applying {
                self.quality_draft = quality_changed.then_some(quality);
                self.room_draft = room_changed.then_some(room);
            }
        } else if idle {
            self.config.resolution = quality.resolution;
            self.config.fps = quality.fps;
            self.config.max_bitrate_kbps = quality.max_bitrate_kbps;
            self.config.room_limit_kbps = room;
        }
    }

    fn audio_section(&mut self, ui: &mut Ui) {
        // Medido como se a tela não estivesse rolada: senão a lista cresceria ao rolar.
        let clip = ui.clip_rect();
        let visible_bottom = clip.bottom().min(ui.min_rect().top() + clip.height());
        let per_app = self.per_app;
        let apps = &self.apps;
        let tree = &self.app_tree;
        let audio = &mut self.config.audio;
        let draft = &mut self.audio_draft;
        // Com a troca em edição, a lista mostra a escolha pendente; a gravada fica igual.
        let shown_mode = if draft.is_some() { AudioMode::SystemExcept } else { audio.mode };
        let mut chosen_mode = None;
        let (mut apply, mut cancel) = (false, false);
        let mode_icon = match shown_mode {
            AudioMode::Apps => PixelIcon::AudioApps,
            AudioMode::SystemExcept => PixelIcon::AudioExcept,
            AudioMode::System => PixelIcon::AudioSystem,
            AudioMode::Off => PixelIcon::AudioOff,
        };
        let badge = if per_app { ("WASAPI", GREEN) } else { ("SISTEMA", YELLOW) };

        section(ui, &self.assets, Some(mode_icon), "ÁUDIO", Some(badge), |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 30.0).max(60.0);
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    ComboBox::from_id_salt("audio-mode")
                        .width(width)
                        .truncate()
                        .selected_text(mode_label(shown_mode))
                        .show_ui(ui, |ui| {
                            for mode in [
                                AudioMode::Apps,
                                AudioMode::SystemExcept,
                                AudioMode::System,
                                AudioMode::Off,
                            ] {
                                let separate =
                                    matches!(mode, AudioMode::Apps | AudioMode::SystemExcept);
                                ui.add_enabled_ui(per_app || !separate, |ui| {
                                    let item =
                                        ui.selectable_label(shown_mode == mode, mode_label(mode));
                                    if item.clicked() {
                                        chosen_mode = Some(mode);
                                    }
                                });
                            }
                        });
                });
                help(ui, mode_help(shown_mode));
            });
            match chosen_mode {
                // Abrir sempre começa um rascunho; o alvo gravado é só a sugestão.
                Some(AudioMode::SystemExcept) if draft.is_none() => {
                    let target = audio.valid_exception().map(str::to_owned);
                    *draft = Some(ExclusionDraft { target });
                }
                Some(AudioMode::SystemExcept) | None => {}
                Some(mode) => {
                    *draft = None;
                    audio.mode = mode;
                }
            }
            if !per_app {
                ui.colored_label(
                    YELLOW,
                    "Não foi possível separar o som por app neste Windows. Se continuar assim, \
                     atualize o Windows ou escolha “Todo o som do computador”.",
                );
            }

            if audio.programs_muted && audio.mode != AudioMode::Off {
                ui.colored_label(YELLOW, "O som dos programas está desligado na barra lateral.");
            }

            if let Some(draft) = draft {
                let problem = exclusion_problem(audio, apps, per_app, draft.target.as_deref());
                (apply, cancel) = exclusion_editor(ui, &self.assets, apps, audio, draft, problem);
                return;
            }

            match audio.mode {
                AudioMode::Apps => {
                    let bottom_spacing = AUDIO_BOTTOM + SECTION_GAP + ui.spacing().item_spacing.y;
                    let height =
                        (visible_bottom - ui.cursor().top() - bottom_spacing).max(APPS_MIN_HEIGHT);
                    let (area, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    list.shrink_clip_rect(area.expand(2.0));
                    app_mixer_list(&mut list, apps, tree, audio);
                }
                AudioMode::SystemExcept => {
                    let size = vec2(ui.available_width(), 26.0);
                    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                        ui.label(body_text("Deixar de fora", 13.0, TEXT_SECONDARY));
                        // Escolher outro app abre o rascunho; a exceção gravada só muda em
                        // Aplicar.
                        let saved = audio.valid_exception().map(str::to_owned);
                        let mut target = saved.clone();
                        except_picker(ui, "except", apps, &mut target);
                        if target != saved {
                            *draft = Some(ExclusionDraft { target });
                        }
                    });
                }
                AudioMode::System => {
                    ui.label(body_text(
                        "Inclui a chamada do Discord: quem assiste na call se ouve de volta.",
                        12.5,
                        YELLOW,
                    ));
                }
                AudioMode::Off => {}
            }
            if audio.mode == AudioMode::Off && !audio.microphone {
                ui.colored_label(
                    YELLOW,
                    "Sem som de apps e sem microfone: a transmissão fica sem som.",
                );
            }
        });
        if cancel {
            self.cancel_exclusion();
        } else if apply && let Err(problem) = self.apply_exclusion() {
            // O rascunho fica aberto e o mesmo motivo aparece no próximo quadro.
            log::info!("troca de áudio não aplicada: {problem}");
        }
    }

    /// Grava "tudo, menos um app" e o alvo juntos, conferindo de novo o app no clique.
    /// Ganhos, mudo e microfone ficam como estão.
    pub(super) fn apply_exclusion(&mut self) -> Result<(), String> {
        let Some(draft) = &self.audio_draft else {
            return Err(EXCLUSION_TARGET.to_owned());
        };
        let target = draft.target.clone();
        if let Some(problem) =
            exclusion_problem(&self.config.audio, &self.apps, self.per_app, target.as_deref())
        {
            return Err(problem);
        }
        let audio = &mut self.config.audio;
        audio.mode = AudioMode::SystemExcept;
        audio.except = target;
        self.audio_draft = None;
        Ok(())
    }

    /// Descarta só a escolha pendente: o que está gravado e o que mudou nos volumes,
    /// no mudo e no microfone continua.
    pub(super) fn cancel_exclusion(&mut self) {
        self.audio_draft = None;
    }

    pub(super) fn controls(&mut self, ui: &mut Ui) {
        if let Some((status, link, started)) = self.live_view() {
            self.live_status(ui, &status, &link, started);
            let row = vec2(ui.available_width(), 54.0);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                self.account_photo(ui, true);
                let hotkey_text = self.hotkey_text();
                if broadcast_button(
                    ui,
                    &self.assets,
                    PixelIcon::Stop,
                    "Parar transmissão",
                    hotkey_text.as_deref(),
                    RED,
                    RED_DARK,
                    RED,
                    self.attentive,
                )
                .clicked()
                {
                    #[cfg(debug_assertions)]
                    {
                        self.preview_live = false;
                    }
                    self.stop_stream();
                }
            });
            return;
        }
        match self.stream {
            Stream::Starting | Stream::Stopping(_) => {
                self.account_row(ui, false);
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    let msg = if matches!(self.stream, Stream::Starting) && self.closing.is_none() {
                        "Preparando a transmissão…"
                    } else {
                        "Encerrando…"
                    };
                    ui.label(pixel_text(msg, 14.0, ACCENT_GLOW));
                });
            }
            _ => {
                let vps = self.vps_selected();
                self.account_row(ui, vps);
                let warning = self.selected_window_warning();
                let blocked = matches!(warning, Some(StartWarning::Blocked(_)));
                let audio_error = self.audio_start_error();
                let ready = self.source.is_some()
                    && !blocked
                    && self.start_guild().is_some()
                    && audio_error.is_none();
                if let Some(StartWarning::Blocked(text) | StartWarning::NoPictureYet(text)) =
                    warning
                {
                    ui.colored_label(YELLOW, text);
                }
                if let Some(reason) = audio_error {
                    ui.colored_label(YELLOW, reason);
                }
                // Os avisos críticos vêm antes da linha da VPS.
                if vps {
                    self.vps_line(ui);
                }
                if vps && self.vps_mode {
                    let free = self.vps_availability == Some(true);
                    ui.add_enabled_ui(free, |ui| self.vps_password_field(ui));
                }
                let ready = ready && (!self.vps_mode || self.vps_availability == Some(true));
                ui.add_space(2.0);
                let hotkey_text = self.hotkey_text();
                let clicked = ui
                    .add_enabled_ui(ready, |ui| {
                        broadcast_button(
                            ui,
                            &self.assets,
                            PixelIcon::Broadcast,
                            "Iniciar transmissão",
                            hotkey_text.as_deref(),
                            ACCENT,
                            ACCENT_DARK,
                            ACCENT_GLOW,
                            false,
                        )
                        .clicked()
                    })
                    .inner;
                if clicked {
                    // Confere de novo a tela ou janela: a lista pode ter mudado desde o desenho.
                    match self.check_start_source(true) {
                        Ok(()) => self.start_stream(),
                        Err(reason) => self.fail_stream(reason),
                    }
                }
            }
        }
    }

    /// O atalho em uso, para as teclinhas do botão grande.
    fn hotkey_text(&self) -> Option<String> {
        match self.hotkey {
            Some((Some(keys), true)) => Some(keys.to_string()),
            _ => None,
        }
    }

    /// A foto da conta, com o LED do estado; clicar abre a conta nas Configurações.
    fn account_photo(&mut self, ui: &mut Ui, live: bool) {
        let Some(account) = &self.account else {
            return;
        };
        let initial: String =
            account.user.name.chars().take(1).flat_map(char::to_uppercase).collect();
        let (rect, response) = ui.allocate_exact_size(vec2(PHOTO, PHOTO), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Conta")
        });
        let ring = if live { GREEN } else { ACCENT_GLOW };
        pixel_avatar(ui, rect, self.avatar.as_ref(), &initial, ring, ACCENT);
        let led = Rect::from_min_size(rect.max - vec2(9.0, 9.0), vec2(12.0, 12.0));
        ui.painter().rect_filled(led, CornerRadius::ZERO, INK);
        let light = if live { RED } else { TEXT_MUTED };
        ui.painter().rect_filled(led.shrink(2.0), CornerRadius::ZERO, light);
        focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.on_hover_text("Conta").clicked() {
            self.go_to(Screen::Settings, ui.input(|i| i.time));
            self.show_account = true;
        }
    }

    /// Quem está conectado e o estado do Keep à esquerda; à direita, numa coluna, o aviso
    /// no chat e, com `vps` (ocioso, no servidor da VPS), o modo VPS logo abaixo.
    fn account_row(&mut self, ui: &mut Ui, vps: bool) {
        let Some(name) = self.account.as_ref().map(|account| account.user.name.clone()) else {
            return;
        };
        let (mood, state) = self.status();
        let color = status_color(mood);
        // As duas chaves com a largura da maior legenda, para as bordas se alinharem.
        let width = toggle_chip_size(ui, CHAT_CHIP).x.max(toggle_chip_size(ui, VPS_CHIP).x);
        let chip = vec2(width, 24.0);
        ui.horizontal_top(|ui| {
            self.account_photo(ui, false);
            let left = (ui.available_width() - chip.x - ui.spacing().item_spacing.x).max(0.0);
            ui.vertical(|ui| {
                ui.set_width(left);
                ui.spacing_mut().item_spacing.y = 5.0;
                let line = vec2(left, 22.0);
                ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
                    let name = body_text(&name, 16.0, TEXT_PRIMARY);
                    ui.add(egui::Label::new(name).truncate().selectable(false));
                });
                ui.horizontal(|ui| {
                    // Em espera, o lugar do estado leva a Conferir (ou de volta); erros,
                    // atualização, preparação e o fim da live continuam à vista.
                    if matches!(mood, Mood::Idle | Mood::Empty) {
                        let review = if self.review_open { "Voltar" } else { "Conferir" };
                        if review_link(ui, review).clicked() {
                            if self.review_open {
                                self.close_review();
                            } else {
                                self.open_review();
                            }
                        }
                        return;
                    }
                    let (dot, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                    ui.painter().rect_filled(dot, CornerRadius::ZERO, color);
                    let state = pixel_text(state, 10.0, color);
                    ui.add(egui::Label::new(state).truncate().selectable(false));
                });
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                toggle_chip_sized(ui, &mut self.config.announce, CHAT_CHIP, chip);
                if vps {
                    let free = self.vps_availability == Some(true);
                    let status = self.vps_status();
                    // Uma VPS ocupada bloqueia a ativação, mas permite voltar ao P2P.
                    ui.add_enabled_ui(free || self.vps_mode, |ui| {
                        let toggle = toggle_chip_sized(ui, &mut self.vps_mode, VPS_CHIP, chip);
                        // O leitor de tela diz, já no nome, por que a VPS não está disponível;
                        // a legenda à vista continua "Modo VPS".
                        if let Some(status) = status {
                            let name = vps_toggle_name(Some(status));
                            ui.ctx().accesskit_node_builder(toggle.id, |node| {
                                node.set_label(name);
                            });
                            toggle.on_hover_text(status);
                        }
                    });
                }
            });
        });
    }

    /// Por que a VPS não pode ser usada agora; `None` com a vaga livre.
    fn vps_status(&self) -> Option<&'static str> {
        match self.vps_availability {
            Some(true) => None,
            Some(false) => Some("VPS em uso"),
            None if self.vps_check_pending => Some("Consultando a VPS…"),
            None => Some("VPS indisponível"),
        }
    }

    /// Sob as chaves: o estado da vaga ou, com o modo ligado, o limite de envio que a
    /// sessão vai aplicar e se a live terá senha.
    fn vps_line(&self, ui: &mut Ui) {
        let text = match self.vps_status() {
            Some(status) => status.to_owned(),
            None if self.vps_mode => {
                let limit = self.config.sent_limit_kbps();
                let password =
                    if self.vps_room_password.is_empty() { "Sem senha" } else { "Com senha" };
                format!("Até {} · {password}", megabits(limit as f32 / 1000.0))
            }
            None => return,
        };
        let line = vec2(ui.available_width(), 16.0);
        ui.allocate_ui_with_layout(line, Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(body_text(text, 12.5, TEXT_MUTED)).truncate());
        });
    }

    fn live_status(&mut self, ui: &mut Ui, status: &Status, link: &str, started: u64) {
        let (phase_color, phase_text) = match status.phase {
            Phase::Live => (RED, "AO VIVO"),
            Phase::Reconnecting => (YELLOW, "Reconectando…"),
            _ => (YELLOW, "Conectando…"),
        };

        // A faixa encosta nas bordas do rodapé; o fundo é pintado depois de medir.
        let sides = ui.max_rect().x_range().expand(FOOTER_MARGIN.leftf());
        let top = ui.cursor().top() - FOOTER_MARGIN.topf();
        let background = ui.painter().add(Shape::Noop);

        // LED, estado, tempo no ar e quem assiste.
        ui.horizontal(|ui| {
            let (led_rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            // Pisca só nos quadros que já acontecem.
            let pulse = (ui.ctx().input(|i| i.time) * 2.5).sin() > 0.0;
            ui.painter().rect_filled(led_rect, CornerRadius::ZERO, INK);
            let led_inner =
                if pulse && status.phase == Phase::Live { LIVE_LED } else { phase_color };
            ui.painter().rect_filled(led_rect.shrink(2.0), CornerRadius::ZERO, led_inner);

            let phase = pixel_text(phase_text, 14.0, phase_color);
            ui.add(egui::Label::new(phase).selectable(false));
            let elapsed = RichText::new(format_elapsed(started, now_secs()))
                .font(mono_font(14.0))
                .color(TEXT_PRIMARY);
            ui.add(egui::Label::new(elapsed).selectable(false));
            // Só no ar: ao reconectar, a plateia anterior ainda não voltou.
            if status.phase == Phase::Live && !link.starts_with(keep::whip::ORIGIN) {
                // O espaço desta fonte é estreito demais ao lado dos algarismos: vão dois.
                let text = format!("· {}", audience(status.viewers.len(), active_copies(status)))
                    .replace(' ', "  ");
                let text = body_text(text, 13.0, TEXT_SECONDARY);
                let people = ui.add(egui::Label::new(text).truncate().selectable(false));
                if !status.viewers.is_empty() {
                    people.on_hover_text(status.viewers.join("\n"));
                }
            }
        });

        let row = vec2(ui.available_width(), 24.0);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            // O botão mantém nome e posição; o aviso de cópia aparece ao lado.
            let fill = if self.link_copied { GREEN_DARK } else { SURFACE_ELEVATED };
            if pixel_button(
                ui,
                &self.assets,
                Some(PixelIcon::Copy),
                "Copiar link",
                fill,
                INK,
                vec2(106.0, 24.0),
            )
            .clicked()
            {
                ui.ctx().copy_text(link.to_owned());
                self.link_copied = true;
            }
            if self.link_copied {
                ui.label(body_text("Link copiado", 12.0, GREEN));
            }
            let level = status.audio_level.clamp(0.0, 1.0).sqrt();
            let audio = &self.config.audio;
            let active_audio = (audio.microphone && audio.microphone_volume > 0)
                || (!audio.programs_muted && audio.mode != AudioMode::Off && audio.volume > 0);
            segmented_vu_meter(ui, level, active_audio);
        });
        ui.add_space(4.0);

        let strip = Rect::from_x_y_ranges(sides, top..=ui.cursor().top());
        ui.painter().set(background, live_strip(strip));
        ui.add_space(4.0);
        let warnings = live_warnings(status);
        if let Some((worst, others)) = warnings.split_first() {
            ui.colored_label(YELLOW, *worst);
            if let Some(title) = more_warnings(others.len()) {
                egui::CollapsingHeader::new(title).id_salt("live-warnings").show(ui, |ui| {
                    ScrollArea::vertical().max_height(100.0).show(ui, |ui| {
                        for warning in others {
                            ui.colored_label(YELLOW, *warning);
                        }
                    });
                });
            }
        }
    }

    /// A transmissão no ar (ou a prévia dela): estado, link e início.
    fn live_view(&self) -> Option<(Status, String, u64)> {
        #[cfg(debug_assertions)]
        if self.preview_live {
            let started = now_secs().saturating_sub(254);
            return Some((preview_live_status(), "https://keep.gg/s/preview".to_owned(), started));
        }
        match &self.stream {
            Stream::Live(session) => {
                Some((session.status(), session.link.clone(), session.started))
            }
            _ => None,
        }
    }

    fn is_live_or_preview(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.preview_live {
            return true;
        }
        matches!(self.stream, Stream::Live(_))
    }
}

/// "Conferir" ou "Voltar", sublinhado, com a seta ao lado; o mesmo lugar nos dois, para o
/// foco ficar nele.
fn review_link(ui: &mut Ui, text: &str) -> egui::Response {
    let label = RichText::new(text).font(body_font(13.0)).color(ACCENT_GLOW).underline();
    let link = ui.add(egui::Button::new(label).frame(false).min_size(vec2(0.0, 18.0)));
    let (area, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
    let center = area.center();
    let arrow = [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)];
    ui.painter().add(egui::Shape::convex_polygon(
        arrow.map(|offset| center + offset).to_vec(),
        ACCENT_GLOW,
        egui::Stroke::NONE,
    ));
    focus_ring(ui, &link, link.rect, CornerRadius::same(PIXEL_RADIUS));
    link.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// O fundo da faixa ao vivo: vermelho-escuro pontilhado, com um filete em cima.
fn live_strip(rect: Rect) -> Shape {
    let mut mesh = egui::Mesh::default();
    mesh.add_colored_rect(rect, LIVE_STRIP);
    let dot = RED.gamma_multiply(0.18);
    let mut y = rect.top() + 2.0;
    while y < rect.bottom() - 2.0 {
        let mut x = rect.left() + 2.0;
        while x < rect.right() {
            mesh.add_colored_rect(Rect::from_min_size(pos2(x, y), vec2(1.0, 1.0)), dot);
            x += 4.0;
        }
        y += 4.0;
    }
    let line = Rect::from_min_size(rect.min, vec2(rect.width(), 2.0));
    mesh.add_colored_rect(line, RED);
    let base = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.max);
    mesh.add_colored_rect(base, INK);
    Shape::mesh(mesh)
}

/// Em que parte da lista de apps um programa aparece.
#[derive(Debug, PartialEq)]
pub(super) enum AppGroup {
    Playing,
    Marked,
    Others,
}

impl AppGroup {
    fn title(&self) -> &'static str {
        match self {
            Self::Playing => "TOCANDO NO PC",
            Self::Marked => "MARCADOS",
            Self::Others => "OUTROS",
        }
    }
}

pub(super) struct AppRow<'a> {
    pub exe: &'a str,
    pub group: AppGroup,
    /// Marcado, mas sem nenhum processo aberto.
    pub closed: bool,
}

/// Quem está tocando, depois os marcados (abertos ou não) e o resto, cada grupo em ordem
/// alfabética do nome à vista. `open` são os programas abertos, com ou sem som.
pub(super) fn app_rows<'a>(
    apps: &'a [AudioApp],
    open: &BTreeSet<String>,
    marked: &'a BTreeSet<String>,
) -> Vec<AppRow<'a>> {
    let listed = apps.iter().map(|app| {
        let group = if app.playing {
            AppGroup::Playing
        } else if marked.contains(&app.exe) {
            AppGroup::Marked
        } else {
            AppGroup::Others
        };
        AppRow { exe: &app.exe, group, closed: false }
    });
    let silent = marked
        .iter()
        .filter(|exe| !apps.iter().any(|app| &app.exe == *exe))
        .map(|exe| AppRow { exe, group: AppGroup::Marked, closed: !open.contains(exe) });
    let mut rows: Vec<_> = listed.chain(silent).collect();
    rows.sort_by_cached_key(|row| {
        let order = match row.group {
            AppGroup::Playing => 0,
            AppGroup::Marked => 1,
            AppGroup::Others => 2,
        };
        (order, AudioApp::display_name(row.exe).to_lowercase())
    });
    rows
}

/// O que os apps marcados transmitem junto sem estar marcado: a captura de um app leva os
/// programas que ele abriu. Devolve quem leva, já como começo da frase, e o que vai.
fn carried_along(audio: &AudioSelection, tree: &AppTree) -> Option<(String, Vec<String>)> {
    if audio.mode != AudioMode::Apps || audio.programs_muted {
        return None;
    }
    let marked = &audio.apps;
    // O processo auxiliar de um app marcado (Steam e Steamwebhelper) é parte dele, não outro
    // programa, mesmo que quem abriu os dois também esteja marcado.
    let mut known: BTreeSet<&String> = marked.iter().collect();
    for exe in marked {
        let name = AudioApp::display_name(exe).to_lowercase();
        let opened = tree.carries.get(exe).into_iter().flatten();
        // Só o nome igual no começo não basta: Obs pode abrir o Obsidian.
        known.extend(opened.filter(|other| {
            let other = AudioApp::display_name(other).to_lowercase();
            other.starts_with(&name) && other.ends_with("helper")
        }));
    }
    let mut openers = Vec::new();
    let mut carried = BTreeSet::new();
    for exe in marked {
        let opened = tree.carries.get(exe).into_iter().flatten();
        let mut others = opened.filter(|other| !known.contains(other)).peekable();
        if others.peek().is_some() {
            openers.push(AudioApp::display_name(exe));
            carried.extend(others.map(|exe| AudioApp::display_name(exe)));
        }
    }
    let who = match openers.as_slice() {
        [] => return None,
        [one] => format!("{one} também transmite"),
        [one, other] => format!("{one} e {other} também transmitem"),
        // Os nomes de quem abriu não podem tomar o lugar do que está indo junto.
        many => format!("{} apps marcados também transmitem", many.len()),
    };
    Some((who, Vec::from_iter(carried)))
}

/// O aviso do que vai junto, se houver, em no máximo duas linhas. Quando os nomes não cabem,
/// diz quantos faltam; o texto inteiro aparece ao passar o mouse e vale para leitores de tela.
pub(super) fn carried_warning(
    ui: &mut Ui,
    audio: &AudioSelection,
    tree: &AppTree,
    font: egui::FontId,
) {
    let Some((who, names)) = carried_along(audio, tree) else { return };
    let width = ui.available_width();
    let job = |text: String| {
        let mut job = egui::text::LayoutJob::simple(text, font.clone(), YELLOW, width);
        job.wrap.max_rows = 2;
        job
    };
    let full = format!("{who}: {}", names.join(", "));
    let mut shown = job(full.clone());
    if names.len() > 1 && ui.painter().layout_job(shown.clone()).elided {
        shown = (1..names.len())
            .rev()
            .map(|count| {
                let missing = names.len() - count;
                job(format!("{who}: {} e mais {missing}", names[..count].join(", ")))
            })
            .find(|shorter| !ui.painter().layout_job(shorter.clone()).elided)
            .unwrap_or_else(|| job(format!("{who}: {} programas", names.len())));
    }
    let shortened = shown.text != full;
    let label = ui.add(egui::Label::new(shown).selectable(false));
    label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), &full));
    if shortened {
        label.on_hover_text(full);
    }
}

/// A lista de programas, ocupando toda a altura que a seção lhe dá.
fn app_mixer_list(ui: &mut Ui, apps: &[AudioApp], tree: &AppTree, audio: &mut AudioSelection) {
    // O aviso reserva o pé da área; a lista fica com o resto.
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        if audio.apps.is_empty() {
            ui.colored_label(YELLOW, "Nenhum app marcado para transmitir som.");
        } else {
            let font = egui::TextStyle::Body.resolve(ui.style());
            carried_warning(ui, audio, tree, font);
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| app_box(ui, apps, tree, audio));
    });
}

fn app_box(ui: &mut Ui, apps: &[AudioApp], tree: &AppTree, audio: &mut AudioSelection) {
    let size = ui.available_size();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    paint_pixel_box(ui, rect, SURFACE_SUNKEN, INK, None, None, None);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(2.0, 4.0))));
    ui.shrink_clip_rect(rect.shrink(2.0));
    let mut toggled = None;
    let focus_id = ui.make_persistent_id("app-focus");
    let previous: Option<(egui::Id, f32)> = ui.data(|data| data.get_temp(focus_id)).flatten();
    let mut focused = None;
    ScrollArea::vertical().id_salt("apps").auto_shrink(false).show(&mut ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let rows = app_rows(apps, &tree.open, &audio.apps);
        if rows.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(8.0);
                ui.label(body_text(
                    "Os programas aparecem aqui quando usam o som.",
                    12.5,
                    TEXT_MUTED,
                ));
            });
        }
        let mut group = None;
        for row in &rows {
            if group != Some(&row.group) {
                group = Some(&row.group);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(pixel_text(row.group.title(), 9.0, TEXT_MUTED));
                });
            }
            if app_line(ui, row, audio.apps.contains(row.exe), previous, &mut focused) {
                toggled = Some(row.exe.to_owned());
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(focus_id, focused));
    if let Some(exe) = toggled
        && !audio.apps.remove(&exe)
    {
        audio.apps.insert(exe);
    }
}

/// Uma linha clicável por inteiro: caixa de marcar, nome e, à direita, o estado.
///
/// `previous` é a linha que tinha o foco no quadro anterior e onde ela estava.
fn app_line(
    ui: &mut Ui,
    row: &AppRow<'_>,
    marked: bool,
    previous: Option<(egui::Id, f32)>,
    focused: &mut Option<(egui::Id, f32)>,
) -> bool {
    let name = AudioApp::display_name(row.exe);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 24.0));
    // O id vem do programa, não do lugar: o foco o acompanha quando a lista se reordena.
    let id = ui.make_persistent_id(("app", row.exe));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), marked, &name)
    });
    // Rola só quando o foco chega ou a linha muda de lugar, para a roda do mouse valer.
    if response.has_focus() {
        let at = (id, rect.top() - ui.min_rect().top());
        if previous != Some(at) || response.gained_focus() {
            response.scroll_to_me(None);
        }
        *focused = Some(at);
    }
    let painter = ui.painter();
    if marked {
        let fill = Color32::from_rgba_unmultiplied(ACCENT.r(), ACCENT.g(), ACCENT.b(), 56);
        painter.rect_filled(rect, CornerRadius::ZERO, fill);
        let edge = Rect::from_min_size(rect.min, vec2(2.0, rect.height()));
        painter.rect_filled(edge, CornerRadius::ZERO, ACCENT_GLOW);
    } else if response.hovered() {
        painter.rect_filled(rect, CornerRadius::ZERO, SURFACE_ELEVATED);
    }

    let check = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(14.0, 14.0));
    let frame = if marked { ACCENT_GLOW } else { BORDER_STEEL };
    painter.rect_filled(check, CornerRadius::ZERO, frame);
    let inside = if marked { ACCENT } else { SURFACE_SUNKEN };
    painter.rect_filled(check.shrink(2.0), CornerRadius::ZERO, inside);
    if marked {
        painter.rect_filled(check.shrink(4.0), CornerRadius::ZERO, TEXT_PRIMARY);
    }

    let mut right = rect.right() - 8.0;
    if row.closed {
        let tag = painter.text(
            pos2(right, rect.center().y),
            Align2::RIGHT_CENTER,
            "FECHADO",
            pixel_font(9.0),
            TEXT_MUTED,
        );
        right = tag.left() - 8.0;
        // Desenhado à mão; sem isto, leitores de tela não o veem.
        ui.interact(tag, response.id.with("closed"), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, "FECHADO"));
    } else if row.group == AppGroup::Playing {
        let bars = Rect::from_center_size(pos2(right - 6.0, rect.center().y), vec2(12.0, 12.0));
        paint_mini_eq(ui, bars);
        right = bars.left() - 8.0;
    }

    let left = check.right() + 9.0;
    let mut job =
        egui::text::LayoutJob::simple_singleline(name.clone(), body_font(13.0), TEXT_PRIMARY);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, TEXT_PRIMARY);
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let clicked = response.clicked();
    if elided {
        response.on_hover_text(name);
    }
    clicked
}

/// Pequeno indicador pixelado de atividade sonora; só se mexe nos quadros que já acontecem.
fn paint_mini_eq(ui: &Ui, rect: Rect) {
    let t = ui.ctx().input(|i| i.time) as f32;
    for idx in 0..3 {
        let wave = ((t * 5.0 + idx as f32 * 1.7).sin() * 0.5 + 0.5) * 7.0 + 3.0;
        let x = rect.left() + idx as f32 * 4.0;
        let bar = Rect::from_min_size(pos2(x, rect.bottom() - wave), vec2(2.5, wave));
        ui.painter().rect_filled(bar, CornerRadius::ZERO, GREEN);
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn format_elapsed(started: u64, now: u64) -> String {
    let elapsed = now.saturating_sub(started);
    let hours = elapsed / 3600;
    let mins = (elapsed % 3600) / 60;
    let secs = elapsed % 60;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

#[cfg(debug_assertions)]
fn preview_live_status() -> Status {
    use keep::session::ProfileStatus;
    let mut status = Status {
        profiles: Some([
            ProfileStatus {
                copies: 2,
                measured_kbps: Some(7900),
                target_kbps: 8000,
                ..Default::default()
            },
            ProfileStatus {
                copies: 1,
                measured_kbps: Some(1850),
                target_kbps: 2000,
                turn: 1,
                unknown: 0,
            },
        ]),
        phase: Phase::Live,
        viewers: vec!["Ana".into(), "Bruno".into(), "Caio".into()],
        connected: 3,
        bitrate_kbps: 7_900,
        audio_level: 0.48,
        ..Status::default()
    };
    status.video.width = 1920;
    status.video.height = 1080;
    status.video.fps = 60;
    status.video.hardware = true;
    status.video.encoder = "NVIDIA H.264 Encoder MFT".into();
    status
}

/// Sem alvo, Aplicar fica desativado e a seção diz o que falta.
const EXCLUSION_TARGET: &str = "Escolha qual app fica de fora para aplicar.";

/// A lista dos apps que podem ficar de fora. Guarda o executável, nunca a posição.
fn except_picker(ui: &mut Ui, id: &str, apps: &[AudioApp], target: &mut Option<String>) {
    let selected =
        target.as_deref().map_or_else(|| "Escolha o app".to_owned(), AudioApp::display_name);
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width());
        ComboBox::from_id_salt(id)
            .truncate()
            .selected_text(&selected)
            .show_ui(ui, |ui| {
                for app in apps {
                    ui.selectable_value(
                        target,
                        Some(app.exe.clone()),
                        AudioApp::display_name(&app.exe),
                    );
                }
            })
            .response
            .on_hover_text(selected);
    });
}

/// A troca pendente: o que vale agora, o app escolhido, o efeito de aplicar e os
/// botões. Devolve se Aplicar e se Cancelar foram clicados.
fn exclusion_editor(
    ui: &mut Ui,
    assets: &PixelAssets,
    apps: &[AudioApp],
    audio: &AudioSelection,
    draft: &mut ExclusionDraft,
    problem: Option<String>,
) -> (bool, bool) {
    ui.add(egui::Label::new(body_text(in_use(audio), 13.0, GREEN)).truncate());
    ui.label(body_text("Qual app fica de fora?", 13.0, TEXT_SECONDARY));
    ui.scope(|ui| {
        // A escolha ainda não aplicada aparece destacada, como na prévia aprovada.
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            state.bg_stroke.color = YELLOW;
        }
        ui.set_width(ui.available_width());
        except_picker(ui, "except-draft", apps, &mut draft.target);
    });
    let text = match (&problem, draft.target.as_deref()) {
        (Some(problem), _) => problem.clone(),
        (None, Some(target)) => exclusion_effect(audio, target),
        (None, None) => EXCLUSION_TARGET.to_owned(),
    };
    ui.label(body_text(&text, 12.5, YELLOW));
    ui.add_space(2.0);
    let size = vec2(88.0, 28.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let apply = ui
            .add_enabled_ui(problem.is_none(), |ui| {
                pixel_button(ui, assets, None, "Aplicar", ACCENT, ACCENT_DARK, size).clicked()
            })
            .inner;
        let cancel = cancel_button(ui, assets, size).clicked();
        (apply, cancel)
    })
    .inner
}

/// Por que a escolha pendente ainda não pode ser aplicada: sem separação por app, sem
/// alvo, o nome comum do WebView2, o mesmo app já gravado ou um app que saiu da lista.
fn exclusion_problem(
    audio: &AudioSelection,
    apps: &[AudioApp],
    per_app: bool,
    target: Option<&str>,
) -> Option<String> {
    if !per_app {
        return Some("Este Windows não separa o som por app. Escolha outro modo.".to_owned());
    }
    let Some(target) = target.filter(|target| !target.trim().is_empty()) else {
        return Some(EXCLUSION_TARGET.to_owned());
    };
    let name = AudioApp::display_name(target);
    if target.eq_ignore_ascii_case(WEBVIEW_HOST) {
        return Some(format!(
            "{name} não pode ficar de fora: vários apps usam esse mesmo processo. Escolha outro app."
        ));
    }
    let saved = audio.valid_exception().filter(|_| audio.mode == AudioMode::SystemExcept);
    if saved.is_some_and(|saved| saved.eq_ignore_ascii_case(target)) {
        return Some(format!("{name} já fica de fora. Escolha outro app ou cancele."));
    }
    if !apps.iter().any(|app| app.exe.eq_ignore_ascii_case(target)) {
        return Some(format!("{name} não está mais na lista. Escolha outro app."));
    }
    None
}

/// O que muda ao aplicar. Trocando o app de fora, o anterior volta à transmissão.
fn exclusion_effect(audio: &AudioSelection, target: &str) -> String {
    let name = AudioApp::display_name(target);
    match audio.valid_exception() {
        Some(saved) if audio.mode == AudioMode::SystemExcept => format!(
            "Ao aplicar, {} volta à transmissão e {name} fica de fora.",
            AudioApp::display_name(saved)
        ),
        _ => format!("Ao aplicar, entra o som do PC, exceto {name}."),
    }
}

/// O áudio que vale agora, gravado e publicado.
fn in_use(audio: &AudioSelection) -> String {
    format!("Em uso · {}", selection_text(audio))
}

/// O que a seleção gravada põe na live, em minúsculas: a única descrição, usada pela seção
/// de áudio e pela revisão.
pub(super) fn selection_text(audio: &AudioSelection) -> String {
    match audio.mode {
        AudioMode::Apps if audio.apps.is_empty() => "nenhum app".to_owned(),
        AudioMode::Apps => {
            let names: Vec<_> = audio.apps.iter().map(|exe| AudioApp::display_name(exe)).collect();
            names.join(", ")
        }
        AudioMode::SystemExcept => audio.valid_exception().map_or_else(
            || "falta escolher o app de fora".to_owned(),
            |exe| format!("tudo, menos {}", AudioApp::display_name(exe)),
        ),
        AudioMode::System => "todo o som do computador".to_owned(),
        AudioMode::Off => "nenhum som de apps".to_owned(),
    }
}

fn mode_label(mode: AudioMode) -> &'static str {
    match mode {
        AudioMode::Apps => "Só os apps marcados",
        AudioMode::SystemExcept => "Tudo, menos um app",
        AudioMode::System => "Todo o som do computador",
        AudioMode::Off => "Nenhum som de apps",
    }
}

fn mode_help(mode: AudioMode) -> &'static str {
    match mode {
        AudioMode::Apps => "Quem assiste ouve os programas que você marcar e os que eles abrirem.",
        AudioMode::SystemExcept => "Útil para tirar o Discord e ninguém ouvir a própria voz.",
        AudioMode::System => "Quem assiste ouve tudo o que toca no computador.",
        AudioMode::Off => "Nenhum programa é ouvido; só o microfone, se estiver marcado.",
    }
}

/// Quantos assistem e, se alguém ainda não recebe o vídeo, quantos.
fn audience(viewers: usize, connected: u32) -> String {
    match viewers.saturating_sub(connected as usize) {
        0 if viewers == 0 => watching(viewers),
        0 => format!("{viewers} assistindo"),
        waiting => format!("{viewers} na sala · {waiting} ainda sem vídeo"),
    }
}

fn active_copies(status: &Status) -> u32 {
    status.profiles.map_or(0, |[main, light]| main.copies + light.copies)
}

/// Os avisos da transmissão, do mais importante ao menos.
fn live_warnings(status: &Status) -> Vec<&str> {
    let video = &status.video;
    let software = (!video.hardware && video.width > 0).then_some(SOFTWARE_ENCODER);
    [
        video.problem.as_deref(),
        (status.profiles.is_some() && status.connected > active_copies(status))
            .then_some("Vídeo indisponível para parte da sala."),
        video.notice,
        status.audio_problem.as_deref(),
        video.switch_problem,
        video.rate_problem,
        software,
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// O título do que abre os demais avisos, se houver.
fn more_warnings(extra: usize) -> Option<String> {
    match extra {
        0 => None,
        1 => Some("Mais 1 aviso".to_owned()),
        n => Some(format!("Mais {n} avisos")),
    }
}

/// Tamanho, fluidez e taxa medida do perfil principal.
fn live_summary(status: &Status) -> String {
    let video = &status.video;
    let rate = status.profiles.and_then(|p| p[0].measured_kbps);
    format!(
        "{}×{} · {} fps · {}",
        video.width,
        video.height,
        video.fps,
        display_rate(rate.map(u64::from))
    )
}

fn display_rate(kbps: Option<u64>) -> String {
    kbps.map_or_else(|| "—".into(), |rate| megabits(rate as f32 / 1000.))
}

fn profile_summary(status: &Status) -> String {
    let Some([main, light]) = status.profiles else {
        return "Aguardando métricas de vídeo…".into();
    };
    let line = |name: &str, p: keep::session::ProfileStatus, parallel: u32| {
        let count = p.copies.saturating_add(parallel);
        let copies = if count == 1 { "cópia" } else { "cópias" };
        let extra = if parallel > 0 { format!(" ({parallel} em paralelo)") } else { String::new() };
        let measured = display_rate(p.measured_kbps.map(u64::from));
        let target = display_rate((p.target_kbps != 0).then_some(u64::from(p.target_kbps)));
        format!("{name}: {count} {copies}{extra}\n{measured} · alvo {target}")
    };
    format!(
        "Taxa medida no codificador\n{}\n{}\nTURN: {} · rota desconhecida: {}\nVídeo estimado: {}\nSem áudio ou overhead de rede.",
        line("Principal", main, 0),
        line("Leve", light, status.parallel_light_copies),
        main.turn + light.turn,
        main.unknown + light.unknown,
        display_rate(status.estimated_video_kbps())
    )
}

fn profile_details(ui: &mut Ui, status: &Status) {
    ui.add(egui::Label::new(body_text(profile_summary(status), 12., TEXT_SECONDARY)).wrap());
}

/// "7,5 Mbps", sem casas quando o valor é inteiro.
fn megabits(value: f32) -> String {
    format!("{value} Mbps").replace('.', ",")
}

/// Aceita o que a pessoa digitar no campo: "7,5", "7.5" ou "7,5 Mbps".
fn parse_megabits(text: &str) -> Option<f64> {
    let number = text.split_whitespace().next()?;
    number.replace(',', ".").parse().ok()
}

/// O nome da chave da VPS no leitor de tela: com o motivo quando ela não está disponível.
fn vps_toggle_name(status: Option<&str>) -> String {
    status.map_or_else(|| VPS_CHIP.to_owned(), |status| format!("{VPS_CHIP}: {status}"))
}

/// O teto automático da qualidade.
fn automatic_kbps(quality: VideoQuality) -> u32 {
    quality.resolution.ceiling_kbps(quality.fps.min(quality.resolution.max_fps()))
}

/// O teto que vale para a qualidade, com o limite da pessoa.
fn limit_text(quality: VideoQuality) -> String {
    megabits(quality.max_bitrate_kbps.min(automatic_kbps(quality)) as f32 / 1000.0)
}

/// Por que a resolução enviada é menor que a escolhida.
fn lowered_text(sent: Resolution, crowded: bool) -> String {
    let sent = sent.label();
    if crowded {
        format!("Enviando em até {sent} para todos caberem na mesma qualidade.")
    } else {
        format!("Com este limite, o envio fica em até {sent}, para não perder nitidez.")
    }
}

/// O aviso de que o total escolhido não dá imagem para uma sala cheia.
fn few_seats_text(room_kbps: u32) -> Option<String> {
    let seats = viewers_with_video(room_kbps);
    (seats < MAX_VIEWERS).then(|| {
        format!(
            "Com {} para a sala, até {seats} pessoas recebem imagem. As outras ficam sem vídeo.",
            megabits(room_kbps as f32 / 1000.0)
        )
    })
}

/// O que a linha "Qualidade" mostra fechada.
fn summary(config: &Config, vps: bool) -> String {
    let room = if vps { u32::MAX } else { config.room_limit_kbps };
    format!(
        "{} · {} fps · até {}",
        config.resolution.label(),
        config.sent_fps(),
        megabits(config.sent_limit_kbps().min(room) as f32 / 1000.0)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_slider_has_a_name_in_the_accessibility_tree() {
        use crate::ui::widgets::tests::frame;
        use eframe::egui::accesskit::Role;

        let mut app = crate::ui::test_support::app_without_tasks();
        let context = egui::Context::default();
        let output = frame(&context, &[], |ui| app.quality_options(ui));
        let update = output.platform_output.accesskit_update.unwrap();
        {
            let name = "Por pessoa";
            let id = update
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::Label
                        && node.label().or_else(|| node.value()) == Some(name)
                })
                .map(|(id, _)| id)
                .expect("o rótulo precisa estar na árvore");
            assert!(
                update.nodes.iter().any(|(_, node)| {
                    node.role() == Role::Slider && node.labelled_by().contains(id)
                }),
                "slider sem o rótulo {name}"
            );
        }
    }

    #[test]
    fn a_very_long_window_name_keeps_the_refresh_button_visible() {
        use crate::ui::widgets::tests::frame;
        use keep::video::sources::{Source, SourceId};

        let mut app = crate::ui::test_support::app_without_tasks();
        let long = "ano『ハッピーラッキーチャッピー - Spotify BLUE? It's Okay Very Long Name \
                    That Goes On And On And On Forever』";
        let window = Source {
            id: SourceId::Window(1),
            title: long.to_owned(),
            app: "spotify.exe".into(),
            monitor_device: None,
            owner: Some((1, 1)),
        };
        app.source = Some(window.id);
        app.windows = vec![window];

        let context = egui::Context::default();
        let (mut left, mut right) = (0.0, 0.0);
        let output = frame(&context, &[], |ui| {
            ui.scope(|ui| {
                ui.set_max_width(360.0);
                left = ui.max_rect().left();
                right = ui.max_rect().right();
                app.source_section(ui);
            });
        });
        let update = output.platform_output.accesskit_update.unwrap();
        let bounds = update
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Atualizar a lista"))
            .and_then(|(_, node)| node.bounds())
            .expect("o botão de atualizar precisa estar na árvore");
        assert!(
            bounds.x1 as f32 <= right + 1.0 && bounds.x0 as f32 >= left,
            "o botão saiu do painel: {bounds:?} (painel {left}..{right})"
        );
    }

    #[test]
    fn the_audio_pickers_stay_inside_the_panel_with_a_long_app_name() {
        use crate::ui::widgets::tests::frame;
        use eframe::egui::accesskit::Role;

        let mut app = crate::ui::test_support::app_without_tasks();
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.except =
            Some("um-aplicativo-com-um-nome-extremamente-longo-mesmo.exe".into());

        let context = egui::Context::default();
        let (mut left, mut right) = (0.0, 0.0);
        let output = frame(&context, &[], |ui| {
            ui.scope(|ui| {
                ui.set_max_width(360.0);
                left = ui.max_rect().left();
                right = ui.max_rect().right();
                app.audio_section(ui);
            });
        });
        let update = output.platform_output.accesskit_update.unwrap();
        let mut combos = 0;
        for (_, node) in update.nodes.iter().filter(|(_, node)| node.role() == Role::ComboBox) {
            combos += 1;
            let bounds = node.bounds().expect("o seletor precisa ter posição");
            assert!(
                bounds.x1 as f32 <= right + 1.0 && bounds.x0 as f32 >= left,
                "seletor fora do painel: {bounds:?} (painel {left}..{right})"
            );
        }
        assert_eq!(combos, 2, "esperava o seletor de modo e o de app");
    }

    #[test]
    fn modes_without_an_app_list_only_reserve_the_height_of_their_controls() {
        use crate::ui::widgets::tests::frame;

        let context = egui::Context::default();
        let mut app = crate::ui::test_support::app_without_tasks();
        for mode in [AudioMode::SystemExcept, AudioMode::System, AudioMode::Off] {
            app.config.audio.mode = mode;
            frame(&context, &[], |ui| {
                let top = ui.cursor().top();
                app.audio_section(ui);
                let height = ui.cursor().top() - top;
                assert!(height < 150.0, "{mode:?}: reservou uma lista de {height} pontos");
            });
        }
    }

    #[test]
    fn playing_apps_come_first_then_marked_then_the_rest_each_alphabetical() {
        let app = |exe: &str, playing| AudioApp { exe: exe.to_owned(), playing };
        let apps = [
            app("zoom.exe", false),
            app("spotify.exe", true),
            app("discord.exe", false),
            app("jogo.exe", true),
        ];
        let marked =
            ["jogo.exe", "emulador.exe", "zoom.exe", "chrome.exe"].map(str::to_owned).into();
        let open = ["jogo.exe", "zoom.exe", "chrome.exe"].map(str::to_owned).into();
        let rows = app_rows(&apps, &open, &marked);
        let rows: Vec<_> = rows.iter().map(|r| (r.exe, &r.group, r.closed)).collect();
        assert_eq!(
            rows,
            [
                ("jogo.exe", &AppGroup::Playing, false),
                ("spotify.exe", &AppGroup::Playing, false),
                // Aberto, mas ainda sem som: não está fechado.
                ("chrome.exe", &AppGroup::Marked, false),
                ("emulador.exe", &AppGroup::Marked, true),
                ("zoom.exe", &AppGroup::Marked, false),
                ("discord.exe", &AppGroup::Others, false),
            ]
        );
    }

    #[test]
    fn reconnecting_does_not_show_the_previous_audience() {
        use crate::ui::widgets::tests::{frame, labels};
        let mut app = crate::ui::test_support::app_without_tasks();
        let status = Status {
            phase: Phase::Reconnecting,
            viewers: vec!["Ana".into()],
            connected: 1,
            ..Default::default()
        };
        let context = egui::Context::default();
        let output = frame(&context, &[], |ui| {
            app.live_status(ui, &status, "https://keep.invalid", now_secs())
        });
        let names = labels(&output);
        assert!(names.iter().any(|name| name == "Reconectando…"));
        assert!(!names.iter().any(|name| name.contains("assistindo") || name.contains("na sala")));
    }

    #[test]
    fn reads_the_limit_typed_in_either_notation() {
        for text in ["7,5", "7.5", " 7,5 Mbps"] {
            assert_eq!(parse_megabits(text), Some(7.5), "{text}");
        }
        assert_eq!(parse_megabits("muito"), None);
        assert_eq!(parse_megabits(""), None);
    }

    #[test]
    fn live_quality_offers_an_apply_button() {
        use crate::ui::widgets::tests::{frame, labels};
        use keep::{session::Session, video::sources::SourceId};

        let mut app = crate::ui::test_support::app_without_tasks();
        app.stream = Stream::Live(Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
        let output = frame(&egui::Context::default(), &[], |ui| app.quality_options(ui));
        let names = labels(&output);
        assert!(names.iter().any(|name| name == "Aplicar"), "{names:?}");
        assert!(
            !names.iter().any(|name| name == "Imagem" || name.contains("Esticada")),
            "{names:?}"
        );
        assert!(!names.iter().any(|name| name.contains("Pare a transmissão")));
    }

    #[test]
    fn the_quality_row_opens_with_the_keyboard() {
        use crate::ui::widgets::tests::{frame, has_ring, labels};

        let mut app = crate::ui::test_support::app_without_tasks();
        let context = egui::Context::default();
        frame(&context, &[], |ui| app.quality_section(ui));
        frame(&context, &[egui::Key::Tab], |ui| app.quality_section(ui));
        let focused = frame(&context, &[], |ui| app.quality_section(ui));
        assert!(has_ring(&focused));
        let names = labels(&focused);
        let name = "Qualidade: 1080p · 60 fps · até 11 Mbps".to_owned();
        assert!(names.contains(&name), "{names:?}");
        assert!(!names.contains(&"Resolução".to_owned()), "já estava aberta");

        frame(&context, &[egui::Key::Enter], |ui| app.quality_section(ui));
        let mut opened = Vec::new();
        for _ in 0..10 {
            opened = labels(&frame(&context, &[], |ui| app.quality_section(ui)));
        }
        assert!(opened.contains(&"Resolução".to_owned()), "{opened:?}");
    }

    #[test]
    fn says_who_is_still_without_video() {
        assert_eq!(audience(0, 0), "ninguém assistindo");
        assert_eq!(audience(2, 2), "2 assistindo");
        assert_eq!(audience(2, 1), "2 na sala · 1 ainda sem vídeo");
        assert_eq!(audience(3, 0), "3 na sala · 3 ainda sem vídeo");
        assert_eq!(audience(1, 2), "1 assistindo");
    }

    #[test]
    fn puts_the_worst_warning_first() {
        let mut status = Status::default();
        assert!(live_warnings(&status).is_empty());
        status.video.hardware = false;
        assert!(live_warnings(&status).is_empty());

        status.video.width = 1280;
        status.video.problem = Some("fechada".to_owned());
        status.video.switch_problem = Some("troca");
        status.video.notice = Some("minimizada");
        status.video.rate_problem = Some("limite");
        status.audio_problem = Some("som".to_owned());
        assert_eq!(
            live_warnings(&status),
            ["fechada", "minimizada", "som", "troca", "limite", SOFTWARE_ENCODER]
        );
        status.video.hardware = true;
        assert_eq!(live_warnings(&status).last(), Some(&"limite"));
    }

    #[test]
    fn counts_the_hidden_warnings() {
        assert_eq!(more_warnings(0), None);
        assert_eq!(more_warnings(1).as_deref(), Some("Mais 1 aviso"));
        assert_eq!(more_warnings(3).as_deref(), Some("Mais 3 avisos"));
    }

    #[test]
    fn leaves_the_encoder_name_out() {
        let mut status = Status { bitrate_kbps: 7_900, ..Status::default() };
        status.video.width = 1920;
        status.video.height = 1080;
        status.video.fps = 60;
        status.video.encoder = "NVIDIA H.264 Encoder MFT".to_owned();
        assert_eq!(live_summary(&status), "1920×1080 · 60 fps · —");
    }

    #[test]
    fn profile_summary_connected_without_copy() {
        let status =
            Status { connected: 1, profiles: Some(Default::default()), ..Default::default() };
        assert!(live_warnings(&status).contains(&"Vídeo indisponível para parte da sala."));
    }

    #[test]
    fn profile_summary_shows_parallel_traffic_without_counting_another_person() {
        let mut status = Status {
            connected: 3,
            parallel_light_copies: 1,
            profiles: Some(Default::default()),
            ..Default::default()
        };
        let p = status.profiles.as_mut().unwrap();
        p[0].copies = 2;
        p[0].measured_kbps = Some(12000);
        p[1].measured_kbps = Some(2000);
        let text = profile_summary(&status);
        assert!(text.contains("Leve: 1 cópia (1 em paralelo)"), "{text}");
        assert!(text.contains("Vídeo estimado: 26 Mbps"));
        assert_eq!(active_copies(&status), 2);
        assert!(live_warnings(&status).contains(&"Vídeo indisponível para parte da sala."));
        status.connected = 2;
        assert!(!live_warnings(&status).contains(&"Vídeo indisponível para parte da sala."));
        status.parallel_light_copies = 0;
        assert!(!profile_summary(&status).contains("em paralelo"));
    }

    #[test]
    fn profile_summary_distinguishes_upload() {
        let mut status = Status::default();
        assert!(profile_summary(&status).contains("Aguardando"));
        let profiles = status.profiles.insert(Default::default());
        profiles[0].copies = 3;
        profiles[0].target_kbps = 12000;
        profiles[0].measured_kbps = Some(10000);
        profiles[0].unknown = 1;
        profiles[1].copies = 1;
        profiles[1].turn = 1;
        assert!(profile_summary(&status).contains("Vídeo estimado: —"));
        status.profiles.as_mut().unwrap()[1].measured_kbps = Some(2000);
        let summary = profile_summary(&status);
        assert!(summary.contains("Vídeo estimado: 32 Mbps"));
        assert!(summary.contains("10 Mbps · alvo 12 Mbps"));
        assert!(summary.contains("TURN: 1 · rota desconhecida: 1"));
        assert!(live_summary(&status).ends_with("10 Mbps"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn profile_summary_narrow_high_scale() {
        for scale in [1., 2.] {
            let mut app = crate::ui::test_support::app_without_tasks();
            app.preview_live = true;
            let ctx = app.mailbox.context.clone();
            crate::ui::theme::theme(&ctx);
            ctx.all_styles_mut(|s| s.animation_time = 0.);
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300., 600.))),
                ..Default::default()
            };
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point =
                Some(scale);
            let mut out = ctx.run_ui(input, |ui| {
                let id = ui.make_persistent_id("quality");
                CollapsingState::load_with_default_open(ui.ctx(), id, true).store(ui.ctx());
                app.quality_section(ui);
            });
            out.textures_delta.clear();
            assert_eq!(out.pixels_per_point, scale);
            let mut labels = Vec::new();
            for shape in &out.shapes {
                if let Shape::Text(t) = &shape.shape {
                    labels.push(t.galley.text());
                    for row in &t.galley.rows {
                        let rect = row.rect().translate(t.pos.to_vec2());
                        assert!(shape.clip_rect.expand(1.).contains_rect(rect), "{rect:?}");
                    }
                }
            }
            assert!(labels.contains(&"GPU"), "{labels:?}");
            assert!(labels.iter().any(|s| s.contains("Vídeo estimado: 17,65 Mbps")), "{labels:?}");
        }
    }

    #[test]
    fn summarizes_the_quality() {
        assert_eq!(summary(&Config::default(), false), "1080p · 60 fps · até 11 Mbps");
        let mut config: Config = toml::from_str(
            "stretch = true\nresolution = 'source'\nfps = 30\nvideo_limit_kbps = 7500",
        )
        .unwrap();
        assert_eq!(summary(&config, false), "1440p · 30 fps · até 7,5 Mbps");
        config.max_bitrate_kbps = MAX_BITRATE_KBPS;
        assert_eq!(summary(&config, false), "1440p · 30 fps · até 11 Mbps");
        config.fps = 60;
        assert_eq!(summary(&config, false), "1440p · 60 fps · até 18 Mbps");
        config.resolution = Resolution::P2160;
        assert_eq!(summary(&config, false), "4K · 30 fps · até 22 Mbps");
        // Ninguém recebe mais que o total da sala; a VPS não usa esse total.
        config.room_limit_kbps = 15_000;
        assert_eq!(summary(&config, false), "4K · 30 fps · até 15 Mbps");
        assert_eq!(summary(&config, true), "4K · 30 fps · até 22 Mbps");
    }

    #[test]
    fn a_small_room_total_says_how_many_people_get_video() {
        assert_eq!(few_seats_text(UPLOAD_BUDGET_KBPS), None);
        assert_eq!(few_seats_text(15_000), None);
        assert_eq!(
            few_seats_text(MIN_ROOM_KBPS).unwrap(),
            "Com 5 Mbps para a sala, até 3 pessoas recebem imagem. As outras ficam sem vídeo."
        );
    }
}
