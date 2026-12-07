//! A central de transmissão: cabeçalho com mascote, fonte de vídeo, qualidade,
//! mesa de áudio WASAPI e HUD durante a transmissão.

use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CornerRadius, Layout, Rect, RichText, ScrollArea,
    Sense, Ui,
    collapsing_header::{CollapsingState, paint_default_icon},
    pos2, vec2,
};
use keep::{
    audio::sessions::AudioApp,
    config::{AudioMode, AudioSelection, Config, MAX_VOLUME, MonitorCapture, Resolution},
    session::{Phase, Status},
};

use super::{
    KeepApp, Screen, StartWarning, Stream,
    assets::{PixelAssets, PixelIcon},
    screen_notice,
    widgets::{
        ACCENT, ACCENT_DARK, ACCENT_GLOW, BORDER_STEEL, COPPER, GREEN, GREEN_DARK, INK,
        PIXEL_RADIUS, PIXEL_SHADOW, RED, RED_DARK, SURFACE_ELEVATED, SURFACE_SUNKEN, TEXT_MUTED,
        TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_font, body_text, broadcast_button,
        cancel_button, focus_ring, heading, help, mono_font, paint_pixel_box, paint_sprite,
        pixel_avatar, pixel_button, pixel_fader, pixel_font, pixel_icon_button, pixel_segmented,
        pixel_switch, pixel_text, pixel_toggle, section, segmented_vu_meter, watching,
    },
    window_label,
};

/// Altura mínima da lista de programas; abaixo disso, é a tela que rola.
const APPS_MIN_HEIGHT: f32 = 120.0;
/// Altura das linhas de volume e microfone.
const AUDIO_ROW: f32 = 26.0;
/// O que sobra abaixo delas: a folga do recorte da rolagem.
const AUDIO_BOTTOM: f32 = 4.0;
const SOFTWARE_ENCODER: &str = "Sem encoder na placa de vídeo: usando o processador.";

/// Escala inteira da logo: até 2 pixels físicos por pixel da textura, reduzindo só quando
/// a largura disponível não comporta; nunca menos que 1.
pub(super) fn logo_scale(logo_width: f32, available_width: f32, pixels_per_point: f32) -> u32 {
    let wanted = (2.0 * pixels_per_point).floor();
    let fits = (available_width * pixels_per_point / logo_width).floor();
    wanted.min(fits).max(1.0) as u32
}

impl KeepApp {
    pub(super) fn header(&mut self, ui: &mut Ui) {
        let (mascot_state, status_label) = self.mascot_state();
        let frame = self.mascot_frame(ui);
        let status_color = match mascot_state {
            super::assets::MascotState::Live | super::assets::MascotState::Update => GREEN,
            super::assets::MascotState::Warn => YELLOW,
            super::assets::MascotState::Prep => ACCENT_GLOW,
            super::assets::MascotState::Ended => COPPER,
            super::assets::MascotState::Idle | super::assets::MascotState::Empty => TEXT_SECONDARY,
        };
        let avatar_ring = if self.is_live_or_preview() { GREEN } else { ACCENT };

        ui.horizontal(|ui| {
            // Coluna esquerda: identidade do usuário, estado e botão de saída.
            let booth_reserve = 140.0;
            let info_w = (ui.available_width() - booth_reserve).max(160.0);
            ui.allocate_ui_with_layout(vec2(info_w, 96.0), Layout::top_down(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let (av_rect, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                    let initial: String = self
                        .account
                        .as_ref()
                        .and_then(|a| a.user.name.chars().next())
                        .map_or_else(|| "K".to_owned(), |c| c.to_uppercase().collect());
                    pixel_avatar(ui, av_rect, self.avatar.as_ref(), &initial, avatar_ring, ACCENT);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if let Some(account) = &self.account {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&account.user.name)
                                        .font(body_font(16.0))
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                )
                                .truncate(),
                            );
                        }
                        ui.horizontal(|ui| {
                            let (led, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().rect_filled(led, CornerRadius::ZERO, status_color);
                            ui.label(pixel_text(status_label, 12.0, status_color));
                        });
                    });
                });

                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    let idle = matches!(self.stream, Stream::Idle);
                    let clicked = ui
                        .add_enabled_ui(idle, |ui| {
                            pixel_button(
                                ui,
                                &self.assets,
                                None,
                                "Sair da conta",
                                SURFACE_SUNKEN,
                                INK,
                                vec2(106.0, 28.0),
                            )
                            .clicked()
                        })
                        .inner;
                    if clicked {
                        self.log_out();
                        return;
                    }
                    if let Some((Some(keys), true)) = self.hotkey {
                        ui.label(
                            RichText::new(keys.to_string()).font(mono_font(11.5)).color(TEXT_MUTED),
                        );
                    }
                });
            });

            // Coluna direita: cabine animada do mascote em escala inteira exata 2× (128×96).
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (booth_rect, response) =
                    ui.allocate_exact_size(vec2(132.0, 100.0), Sense::hover());
                paint_pixel_box(
                    ui,
                    booth_rect,
                    SURFACE_SUNKEN,
                    INK,
                    Some(BORDER_STEEL),
                    Some(PIXEL_SHADOW),
                    Some(COPPER),
                );
                let sprite_rect = Rect::from_center_size(booth_rect.center(), vec2(128.0, 96.0));
                paint_sprite(
                    ui,
                    sprite_rect,
                    self.assets.mascot(mascot_state, frame),
                    Color32::WHITE,
                );
                response.on_hover_text(mascot_tooltip(mascot_state));
            });
        });
    }

    pub(super) fn welcome(&mut self, ui: &mut Ui) {
        let (mascot_state, status_label) = self.mascot_state();
        let frame = self.mascot_frame(ui);

        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            if pixel_icon_button(ui, &self.assets, PixelIcon::Gear, "Configurações", false)
                .clicked()
            {
                self.screen = Screen::Settings;
            }
        });

        ui.vertical_centered(|ui| {
            // Logotipo completo em pixel art, em escala inteira de pixels físicos: cada pixel
            // da textura cobre n×n pixels da tela, então a imagem fica nítida em qualquer zoom.
            let ppp = ui.ctx().pixels_per_point();
            let texture_size = self.assets.logo.size_vec2();
            let scale = logo_scale(texture_size.x, ui.available_width(), ppp);
            let size = texture_size * scale as f32 / ppp;
            let (slot, _) = ui.allocate_exact_size(size, Sense::hover());
            // Encaixa o canto superior esquerdo na grade de pixels físicos.
            let snap = |value: f32| (value * ppp).round() / ppp;
            let logo_rect = Rect::from_min_size(pos2(snap(slot.min.x), snap(slot.min.y)), size);
            paint_sprite(ui, logo_rect, &self.assets.logo, Color32::WHITE);

            ui.add_space(12.0);

            // Cabine de apresentação do mascote Keepinho em 2× (128×96).
            let (booth, _) = ui.allocate_exact_size(vec2(132.0, 100.0), Sense::hover());
            paint_pixel_box(
                ui,
                booth,
                SURFACE_SUNKEN,
                INK,
                Some(BORDER_STEEL),
                Some(PIXEL_SHADOW),
                Some(COPPER),
            );
            paint_sprite(
                ui,
                Rect::from_center_size(booth.center(), vec2(128.0, 96.0)),
                self.assets.mascot(mascot_state, frame),
                Color32::WHITE,
            );

            ui.add_space(8.0);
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
        // Na ordem em que se confere antes de entrar no ar: onde, o que aparece (com a
        // qualidade, que quase ninguém precisa mexer) e o que se ouve.
        self.guild_section(ui);
        self.source_section(ui);
        self.audio_section(ui);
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
            ui.horizontal(|ui| {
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
                if matches!(self.stream, Stream::Idle | Stream::Stopping) {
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
            if self.monitors.iter().any(|monitor| Some(monitor.id) == self.source) {
                let idle = matches!(self.stream, Stream::Idle);
                ui.label(body_text("Captura do monitor", 13.0, TEXT_SECONDARY));
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(idle, |ui| {
                        let methods = [
                            (MonitorCapture::Standard, "Padrão"),
                            (MonitorCapture::Compatibility, "Compatibilidade"),
                        ];
                        pixel_segmented(
                            ui,
                            "Captura do monitor",
                            &mut self.config.monitor_capture,
                            &methods,
                        );
                    });
                    help(
                        ui,
                        "Experimente Compatibilidade se compartilhar o monitor afetar o jogo. \
                         Esse modo não usa a borda de captura do Windows. A escolha só vale \
                         para monitores e pode ser alterada com a transmissão parada.",
                    );
                });
                if !idle {
                    ui.label(body_text(
                        "Pare a transmissão para mudar o método de captura.",
                        12.0,
                        TEXT_MUTED,
                    ));
                }
            }
            // O resumo da qualidade já diz se a imagem está esticada.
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

    /// Uma linha com o resumo, dentro da fonte de vídeo; clicar mostra as opções.
    pub(super) fn quality_section(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("quality");
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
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
                        let sum = RichText::new(summary(&self.config))
                            .font(mono_font(12.0))
                            .color(TEXT_SECONDARY);
                        ui.add(egui::Label::new(sum).truncate().selectable(false));
                    });
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            row.widget_info(|| {
                let name = format!("Qualidade: {}", summary(&self.config));
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
            });
            focus_ring(ui, &row, row.rect, CornerRadius::same(PIXEL_RADIUS));
            if row.clicked() {
                state.toggle(ui);
            }
            state.show_body_unindented(ui, |ui| self.quality_options(ui));
        });
        state.store(ui.ctx());
    }

    fn quality_options(&mut self, ui: &mut Ui) {
        ui.separator();
        let idle = matches!(self.stream, Stream::Idle) && !self.is_live_or_preview();
        egui::Grid::new("quality-grid").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            ui.label(body_text("Resolução", 13.0, TEXT_SECONDARY));
            ui.add_enabled_ui(idle, |ui| {
                let res_opts = [
                    (Resolution::P720, "720p"),
                    (Resolution::P1080, "1080p"),
                    (Resolution::Source, "Original"),
                ];
                pixel_segmented(ui, "Resolução", &mut self.config.resolution, &res_opts);
            });
            ui.end_row();

            ui.label(body_text("Fluidez", 13.0, TEXT_SECONDARY));
            ui.add_enabled_ui(idle, |ui| {
                let fps_opts = [(30u32, "30 fps"), (60u32, "60 fps")];
                pixel_segmented(ui, "Fluidez", &mut self.config.fps, &fps_opts);
            });
            ui.end_row();

            // Fora do bloqueio: dá para trocar com a transmissão no ar.
            ui.label(body_text("Imagem", 13.0, TEXT_SECONDARY));
            ui.horizontal(|ui| {
                let img_opts = [(false, "Original"), (true, "Esticada (16:9)")];
                pixel_segmented(ui, "Imagem", &mut self.config.stretch, &img_opts);
                help(
                    ui,
                    "Esticada: jogos em 4:3 ou 5:4 preenchem a tela de quem assiste. \
                     Dá para trocar durante a transmissão.",
                );
            });
            ui.end_row();

            let limit = ui.label(body_text("Limite", 13.0, TEXT_SECONDARY));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(idle, |ui| {
                    let mut mbps = self.config.max_bitrate_kbps as f32 / 1000.0;
                    let slider = egui::Slider::new(&mut mbps, 1.5..=20.0)
                        .step_by(0.5)
                        .custom_formatter(|value, _| megabits(value as f32))
                        .custom_parser(parse_megabits);
                    if ui.add(slider).labelled_by(limit.id).changed() {
                        self.config.max_bitrate_kbps = (mbps * 1000.0) as u32;
                    }
                });
                help(
                    ui,
                    "O máximo de envio do vídeo para cada pessoa. Diminua se o ping do jogo \
                     subir durante a transmissão. Com alguém assistindo pela retransmissão da \
                     Cloudflare, o vídeo fica em no máximo 8 Mbps para todos.",
                );
            });
            ui.end_row();
        });
        if !idle {
            ui.add_space(4.0);
            ui.label(body_text(
                "Pare a transmissão para mudar resolução, fluidez e limite.",
                12.0,
                TEXT_MUTED,
            ));
        }
    }

    fn audio_section(&mut self, ui: &mut Ui) {
        // Medido como se a tela não estivesse rolada: senão a lista cresceria ao rolar.
        let clip = ui.clip_rect();
        let visible_bottom = clip.bottom().min(ui.min_rect().top() + clip.height());
        let per_app = self.per_app;
        let apps = &self.apps;
        let audio = &mut self.config.audio;
        let mode_icon = match audio.mode {
            AudioMode::Apps => PixelIcon::AudioApps,
            AudioMode::SystemExcept => PixelIcon::AudioExcept,
            AudioMode::System => PixelIcon::AudioSystem,
            AudioMode::Off => PixelIcon::AudioOff,
        };
        let badge = if per_app { ("WASAPI", GREEN) } else { ("SISTEMA", YELLOW) };

        // O som fica um pouco mais afastado do que se vê.
        ui.add_space(8.0);

        section(ui, &self.assets, Some(mode_icon), "ÁUDIO", Some(badge), |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 30.0).max(60.0);
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    ComboBox::from_id_salt("audio-mode")
                        .width(width)
                        .truncate()
                        .selected_text(mode_label(audio.mode))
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
                                    ui.selectable_value(&mut audio.mode, mode, mode_label(mode));
                                });
                            }
                        });
                });
                help(ui, mode_help(audio.mode));
            });
            if !per_app {
                ui.colored_label(
                    YELLOW,
                    "Não foi possível separar o som por app neste Windows. Se continuar assim, \
                     atualize o Windows ou escolha “Todo o som do computador”.",
                );
            }

            // Os modos dividem a mesma área elástica: o que vem depois dela não muda de
            // lugar ao trocar o modo.
            let spacing = ui.spacing().item_spacing.y;
            let below = 2.0 * (AUDIO_ROW + spacing) + AUDIO_BOTTOM;
            let height = (visible_bottom - ui.cursor().top() - below).max(APPS_MIN_HEIGHT);
            let (area, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let mut content = ui.new_child(egui::UiBuilder::new().max_rect(area));
            content.shrink_clip_rect(area.expand(2.0));
            let ui_area = &mut content;
            match audio.mode {
                AudioMode::Apps => app_mixer_list(ui_area, apps, audio),
                AudioMode::SystemExcept => {
                    ui_area.horizontal(|ui| {
                        ui.label(body_text("Deixar de fora", 13.0, TEXT_SECONDARY));
                        let selected = audio
                            .except
                            .as_deref()
                            .map_or_else(|| "Escolha o app".to_owned(), AudioApp::display_name);
                        ui.scope(|ui| {
                            ui.set_max_width(ui.available_width().max(60.0));
                            ComboBox::from_id_salt("except")
                                .truncate()
                                .selected_text(&selected)
                                .show_ui(ui, |ui| {
                                    for app in apps {
                                        ui.selectable_value(
                                            &mut audio.except,
                                            Some(app.exe.clone()),
                                            AudioApp::display_name(&app.exe),
                                        );
                                    }
                                })
                                .response
                                .on_hover_text(selected);
                        });
                    });
                }
                AudioMode::System => {
                    ui_area.label(body_text(
                        "Inclui a chamada do Discord: quem assiste na call se ouve de volta.",
                        12.5,
                        YELLOW,
                    ));
                }
                AudioMode::Off => {}
            }
            if audio.mode == AudioMode::Off && !audio.microphone {
                ui_area.colored_label(
                    YELLOW,
                    "Sem som de apps e sem microfone: a transmissão fica sem som.",
                );
            }

            // Vale para tudo o que sai na transmissão, programas e microfone juntos.
            audio_row(ui, &self.assets, PixelIcon::Speaker, "Transmissão", |ui| {
                let width = (ui.available_width() - 44.0 - ui.spacing().item_spacing.x).max(40.0);
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    pixel_fader(
                        ui,
                        &mut audio.volume,
                        0..=MAX_VOLUME,
                        Some(100),
                        "Volume da transmissão",
                    )
                    .on_hover_text(
                        "Ajusta tudo o que quem assiste ouve, inclusive o microfone se ele \
                         estiver ligado. O som no seu computador não muda.",
                    );
                });
                let vol_color = if audio.volume > 100 { YELLOW } else { TEXT_PRIMARY };
                ui.label(
                    RichText::new(format!("{}%", audio.volume))
                        .font(mono_font(13.0))
                        .strong()
                        .color(vol_color),
                );
            });
            let mic_icon = if audio.microphone { PixelIcon::MicOn } else { PixelIcon::MicOff };
            audio_row(ui, &self.assets, mic_icon, "Microfone", |ui| {
                pixel_toggle(ui, &mut audio.microphone, "Incluir meu microfone", GREEN);
                let (state, color) =
                    if audio.microphone { ("ligado", GREEN) } else { ("desligado", TEXT_MUTED) };
                ui.label(body_text(state, 12.5, color));
            });
        });
    }

    pub(super) fn controls(&mut self, ui: &mut Ui) {
        let status = match &self.stream {
            Stream::Live(session) => {
                Some((session.status(), session.link.clone(), session.started))
            }
            _ => None,
        };
        #[cfg(debug_assertions)]
        let preview_status = self.preview_live.then(|| {
            (
                preview_live_status(),
                "https://keep.gg/s/preview".to_owned(),
                now_secs().saturating_sub(254),
            )
        });
        #[cfg(not(debug_assertions))]
        let preview_status: Option<(Status, String, u64)> = None;

        if let Some((status, link, started)) = status.or(preview_status) {
            self.live_status(ui, &status, &link, started);
            ui.add_space(6.0);
            if broadcast_button(
                ui,
                &self.assets,
                PixelIcon::Stop,
                "Parar transmissão",
                None,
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
            return;
        }
        match self.stream {
            Stream::Starting | Stream::Stopping => {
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
                let warning = self.selected_window_warning();
                let blocked = matches!(warning, Some(StartWarning::Blocked(_)));
                let ready = self.source.is_some() && !blocked && self.start_guild().is_some();
                if let Some(StartWarning::Blocked(text) | StartWarning::NoPictureYet(text)) =
                    warning
                {
                    ui.colored_label(YELLOW, text);
                }
                ui.horizontal(|ui| {
                    let (d_rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    paint_sprite(ui, d_rect, self.assets.icon(PixelIcon::Discord), Color32::WHITE);
                    pixel_switch(
                        ui,
                        &mut self.config.announce,
                        "Avisar no chat do Discord",
                        ACCENT_GLOW,
                    );
                });
                ui.add_space(4.0);
                let hotkey_text = match self.hotkey {
                    Some((Some(keys), true)) => Some(keys.to_string()),
                    _ => None,
                };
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

    fn live_status(&mut self, ui: &mut Ui, status: &Status, link: &str, started: u64) {
        let (phase_color, phase_text) = match status.phase {
            Phase::Live => (RED, "AO VIVO"),
            Phase::Reconnecting => (YELLOW, "Reconectando…"),
            _ => (YELLOW, "Conectando…"),
        };

        // HUD superior: LED pulsante, estado em texto, tempo no ar e espectadores.
        ui.horizontal(|ui| {
            let (led_rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            let pulse = (ui.ctx().input(|i| i.time) * 2.5).sin() > 0.0;
            ui.painter().rect_filled(led_rect, CornerRadius::ZERO, INK);
            let led_inner = if pulse && status.phase == Phase::Live {
                Color32::from_rgb(255, 148, 164)
            } else {
                phase_color
            };
            ui.painter().rect_filled(led_rect.shrink(1.5), CornerRadius::ZERO, led_inner);

            ui.label(pixel_text(phase_text, 14.0, phase_color));
            ui.label(
                RichText::new(format_elapsed(started, now_secs()))
                    .font(mono_font(12.5))
                    .color(TEXT_PRIMARY),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Só no ar: ao reconectar, a plateia anterior ainda não voltou.
                if status.phase == Phase::Live {
                    let people = ui.label(body_text(
                        audience(status.viewers.len(), status.connected),
                        12.5,
                        TEXT_SECONDARY,
                    ));
                    if !status.viewers.is_empty() {
                        people.on_hover_text(status.viewers.join("\n"));
                    }
                }
            });
        });

        // Medidor de áudio segmentado em LEDs pixelados
        let level = status.audio_level.clamp(0.0, 1.0).sqrt();
        let active_audio = self.config.audio.volume > 0
            && (self.config.audio.microphone || self.config.audio.mode != AudioMode::Off);
        segmented_vu_meter(ui, level, active_audio);

        // Linha técnica (resolução · fps · bitrate · GPU/CPU · copiar link)
        ui.horizontal(|ui| {
            let details = ui.label(
                RichText::new(quality_line(status)).font(mono_font(12.0)).color(TEXT_SECONDARY),
            );
            if !status.video.encoder.is_empty() {
                details.on_hover_text(&status.video.encoder);
            }
            if status.video.width > 0 {
                let hw_tag = if status.video.hardware { "GPU" } else { "CPU" };
                let hw_color = if status.video.hardware { GREEN } else { YELLOW };
                ui.label(pixel_text(hw_tag, 11.5, hw_color));
            }
        });
        // Em outra linha: na janela mais estreita, os dados e o botão não cabem juntos.
        ui.horizontal(|ui| {
            // O botão mantém nome e posição; o aviso de cópia aparece ao lado.
            let fill = if self.link_copied { GREEN_DARK } else { SURFACE_ELEVATED };
            if pixel_button(
                ui,
                &self.assets,
                Some(PixelIcon::Copy),
                "Copiar link",
                fill,
                INK,
                vec2(106.0, 26.0),
            )
            .clicked()
            {
                ui.ctx().copy_text(link.to_owned());
                self.link_copied = true;
            }
            if self.link_copied {
                ui.label(body_text("Link copiado", 12.0, GREEN));
            }
        });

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

    fn is_live_or_preview(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.preview_live {
            return true;
        }
        matches!(self.stream, Stream::Live(_))
    }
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
            Self::Playing => "TOCANDO AGORA",
            Self::Marked => "MARCADOS",
            Self::Others => "OUTROS",
        }
    }
}

pub(super) struct AppRow<'a> {
    pub exe: &'a str,
    pub group: AppGroup,
    /// Marcado, mas fora da lista do Windows.
    pub closed: bool,
}

/// Quem está tocando, depois os marcados (abertos ou não) e o resto, cada grupo em ordem
/// alfabética do nome à vista.
pub(super) fn app_rows<'a>(apps: &'a [AudioApp], marked: &'a BTreeSet<String>) -> Vec<AppRow<'a>> {
    let open = apps.iter().map(|app| {
        let group = if app.playing {
            AppGroup::Playing
        } else if marked.contains(&app.exe) {
            AppGroup::Marked
        } else {
            AppGroup::Others
        };
        AppRow { exe: &app.exe, group, closed: false }
    });
    let closed = marked
        .iter()
        .filter(|exe| !apps.iter().any(|app| &app.exe == *exe))
        .map(|exe| AppRow { exe, group: AppGroup::Marked, closed: true });
    let mut rows: Vec<_> = open.chain(closed).collect();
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

/// A lista de programas, ocupando toda a altura que a seção lhe dá.
fn app_mixer_list(ui: &mut Ui, apps: &[AudioApp], audio: &mut AudioSelection) {
    // O aviso reserva o pé da área; a lista fica com o resto.
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        if audio.apps.is_empty() {
            ui.colored_label(YELLOW, "Nenhum app marcado: a transmissão fica sem som.");
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| app_box(ui, apps, audio));
    });
}

fn app_box(ui: &mut Ui, apps: &[AudioApp], audio: &mut AudioSelection) {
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
        let rows = app_rows(apps, &audio.apps);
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

/// Linha fixa da seção de áudio: ícone, nome numa coluna e o controle.
fn audio_row(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: PixelIcon,
    label: &str,
    control: impl FnOnce(&mut Ui),
) {
    let size = vec2(ui.available_width(), AUDIO_ROW);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        paint_sprite(ui, rect, assets.icon(icon), Color32::WHITE);
        ui.allocate_ui_with_layout(
            vec2(86.0, AUDIO_ROW),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(86.0);
                ui.label(body_text(label, 13.0, TEXT_SECONDARY));
            },
        );
        control(ui);
    });
}

fn mascot_tooltip(state: super::assets::MascotState) -> &'static str {
    use super::assets::MascotState;
    match state {
        MascotState::Idle => "Keepinho · Estação pronta para transmitir",
        MascotState::Prep => "Keepinho · Preparando equipamentos de sinal",
        MascotState::Live => "Keepinho · Ao vivo na central de transmissão",
        MascotState::Empty => "Keepinho · Ninguém ao vivo nos seus servidores",
        MascotState::Warn => "Keepinho · Atenção necessária no sinal ou janela",
        MascotState::Update => "Keepinho · Nova versão do Keep disponível",
        MascotState::Ended => "Keepinho · Transmissão encerrada com sucesso",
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
    let mut status = Status {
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
        AudioMode::Apps => "Quem assiste ouve apenas os programas que você marcar.",
        AudioMode::SystemExcept => "Útil para tirar o Discord e ninguém ouvir a própria voz.",
        AudioMode::System => "Quem assiste ouve tudo o que toca no computador.",
        AudioMode::Off => "Nenhum programa é ouvido; só o microfone, se estiver marcado.",
    }
}

/// Quantos assistem e, se alguém ainda não recebe o vídeo, quantos.
fn audience(viewers: usize, connected: u32) -> String {
    match viewers.saturating_sub(connected as usize) {
        0 => watching(viewers),
        waiting => format!("{viewers} na sala · {waiting} ainda sem vídeo"),
    }
}

/// Os avisos da transmissão, do mais importante ao menos.
fn live_warnings(status: &Status) -> Vec<&str> {
    let video = &status.video;
    let software = (!video.hardware && video.width > 0).then_some(SOFTWARE_ENCODER);
    [
        video.problem.as_deref(),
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

/// Tamanho, fluidez e limite do vídeo.
fn quality_line(status: &Status) -> String {
    let video = &status.video;
    let sent = format!("{:.1}", status.bitrate_kbps as f32 / 1000.0).replace('.', ",");
    format!("{}×{} · {} fps · {sent} Mbps", video.width, video.height, video.fps)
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

/// O que a linha "Qualidade" mostra fechada.
fn summary(config: &Config) -> String {
    let mut text = format!(
        "{} · {} fps · até {}",
        config.resolution.label(),
        config.fps,
        megabits(config.max_bitrate_kbps as f32 / 1000.0)
    );
    if config.stretch {
        text.push_str(" · esticada");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_and_volume_sliders_have_names_in_the_accessibility_tree() {
        use crate::ui::widgets::tests::frame;
        use eframe::egui::accesskit::Role;

        let mut app = crate::ui::test_support::app_without_tasks();
        let context = egui::Context::default();
        let output = frame(&context, &[], |ui| {
            app.quality_options(ui);
            app.audio_section(ui);
        });
        let update = output.platform_output.accesskit_update.unwrap();
        // O volume se chama pelo próprio controle: o texto à vista é só “Transmissão”.
        assert!(update.nodes.iter().any(|(_, node)| {
            node.role() == Role::Slider && node.label() == Some("Volume da transmissão")
        }));
        {
            let name = "Limite";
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
    fn playing_apps_come_first_then_marked_then_the_rest_each_alphabetical() {
        let app = |exe: &str, playing| AudioApp { exe: exe.to_owned(), playing };
        let apps = [
            app("zoom.exe", false),
            app("spotify.exe", true),
            app("discord.exe", false),
            app("jogo.exe", true),
        ];
        let marked = BTreeSet::from(["jogo.exe".into(), "emulador.exe".into(), "zoom.exe".into()]);
        let rows = app_rows(&apps, &marked);
        let rows: Vec<_> = rows.iter().map(|r| (r.exe, &r.group, r.closed)).collect();
        assert_eq!(
            rows,
            [
                ("jogo.exe", &AppGroup::Playing, false),
                ("spotify.exe", &AppGroup::Playing, false),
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
    fn the_quality_row_opens_with_the_keyboard() {
        use crate::ui::widgets::tests::{frame, has_ring, labels};

        let mut app = crate::ui::test_support::app_without_tasks();
        let context = egui::Context::default();
        frame(&context, &[], |ui| app.quality_section(ui));
        frame(&context, &[egui::Key::Tab], |ui| app.quality_section(ui));
        let focused = frame(&context, &[], |ui| app.quality_section(ui));
        assert!(has_ring(&focused));
        let names = labels(&focused);
        let name = "Qualidade: 1080p · 60 fps · até 8 Mbps".to_owned();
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
        assert_eq!(audience(2, 2), "2 pessoas assistindo");
        assert_eq!(audience(2, 1), "2 na sala · 1 ainda sem vídeo");
        assert_eq!(audience(3, 0), "3 na sala · 3 ainda sem vídeo");
        assert_eq!(audience(1, 2), "1 pessoa assistindo");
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
        assert_eq!(quality_line(&status), "1920×1080 · 60 fps · 7,9 Mbps");
    }

    #[test]
    fn summarizes_the_quality() {
        let mut config = Config { max_bitrate_kbps: 8_000, fps: 60, ..Config::default() };
        assert_eq!(summary(&config), "1080p · 60 fps · até 8 Mbps");
        config.resolution = Resolution::Source;
        config.fps = 30;
        config.max_bitrate_kbps = 7_500;
        config.stretch = true;
        assert_eq!(summary(&config), "Original · 30 fps · até 7,5 Mbps · esticada");
    }
}
