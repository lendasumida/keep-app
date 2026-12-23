//! A tela de Configurações no estilo Keep — Pixelcast.

use std::sync::Arc;

use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Ui, vec2};
use keep::{
    config::{MicrophoneSound, MonitorCapture, UI_SCALES},
    hotkey::Hotkey,
    server::{RelayReport, RelayState, RelayUsage},
    shell,
    video::capture::automatic_method,
};

use super::{
    KeepApp, Screen, Stream,
    assets::{PixelAssets, PixelIcon},
    server_bar,
    widgets::{
        ACCENT, ACCENT_DARK, ACCENT_GLOW, COPPER, COPPER_LIGHT, FOCUS, GREEN, ICON_BUTTON, INK,
        KEY_HEIGHT, LIVE_LED, PIXEL_RADIUS, RED, RED_DARK, SECTION_GAP, SURFACE_ELEVATED,
        SURFACE_SUNKEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_text, focus_ring,
        fold_row, help, keys_width, mono_font, paint_keys, paint_step_box, pixel_avatar,
        pixel_button, pixel_font, pixel_icon_button, pixel_segmented, pixel_switch, pixel_text,
        section as pixel_section, segmented_progress_bar, shorten,
    },
};

fn section<R>(
    ui: &mut Ui,
    assets: &PixelAssets,
    icon: Option<PixelIcon>,
    title: &str,
    badge: Option<(&str, egui::Color32)>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let result = pixel_section(ui, assets, icon, title, badge, |ui| {
        ui.spacing_mut().item_spacing.y -= 1.0;
        contents(ui)
    });
    ui.add_space(1.0);
    result
}

impl KeepApp {
    pub(super) fn settings_header(&mut self, ui: &mut Ui) {
        if self.screen_header(ui, "CONFIGURAÇÕES", false, true) {
            self.go_to(Screen::Stream, ui.input(|i| i.time));
        }
    }

    /// O cabeçalho das telas sem rodapé: voltar, título, o selo de quem está no ar e a dica
    /// do Esc. Em `bar`, nas medidas da barra do servidor. `true` quando a pessoa pede para
    /// voltar.
    pub(super) fn screen_header(
        &mut self,
        ui: &mut Ui,
        title: &str,
        busy: bool,
        bar: bool,
    ) -> bool {
        // Sem o rodapé, o selo é o que lembra que a transmissão continua.
        let live = !matches!(self.stream, Stream::Idle);
        #[cfg(debug_assertions)]
        let live = live || self.preview_live;
        let mut back = false;
        ui.horizontal(|ui| {
            ui.set_min_height(if bar { server_bar::HEIGHT } else { 30.0 });
            let arrow = pixel_icon_button(ui, &self.assets, PixelIcon::Back, "Voltar (Esc)", false);
            back = arrow.clicked();
            if bar {
                // O título começa onde começa o nome do servidor na tela inicial.
                let after = arrow.rect.right() + ui.spacing().item_spacing.x;
                ui.add_space(server_bar::NAME_LEFT - after);
            }
            ui.label(RichText::new(title).font(pixel_font(15.0)).color(TEXT_PRIMARY));
            if live {
                back |= live_pill(ui).clicked();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (esc_rect, esc_resp) =
                    ui.allocate_exact_size(vec2(34.0, 18.0), egui::Sense::hover());
                ui.painter().rect_filled(esc_rect, CornerRadius::ZERO, INK);
                ui.painter().text(
                    esc_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "ESC",
                    pixel_font(9.0),
                    TEXT_MUTED,
                );
                // Só uma dica da tecla: quem clica usa a seta ao lado.
                esc_resp.on_hover_text("A tecla Esc também volta");
                if busy {
                    ui.spinner();
                }
            });
        });
        back
    }
    pub(super) fn settings_screen(&mut self, ui: &mut Ui) {
        self.account_settings(ui);
        self.discord_settings(ui);
        self.hotkey_settings(ui);
        self.window_settings(ui);
        self.capture_settings(ui);
        if self.account.is_some() {
            self.keep_owner_settings(ui);
        }
        self.about_settings(ui);
    }

    /// O que só o dono do Keep vê, em linhas que abrem ao clicar. É a consulta de uso que
    /// diz quem ele é.
    fn keep_owner_settings(&mut self, ui: &mut Ui) {
        self.refresh_usage(false);
        if !matches!(&self.usage, Some((_, Ok(usage))) if usage.owner) {
            return;
        }
        let assets = Arc::clone(&self.assets);
        let margin = egui::Margin { left: 12, ..egui::Margin::ZERO };
        let block = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            let badge = Some(("SÓ VOCÊ VÊ", COPPER_LIGHT));
            section(ui, &assets, Some(PixelIcon::Cloud), "DONO DO KEEP", badge, |ui| {
                if let Some(error) = &self.usage_error {
                    ui.colored_label(YELLOW, error);
                    let size = vec2(150.0, 28.0);
                    if pixel_button(
                        ui,
                        &assets,
                        None,
                        "Tentar de novo",
                        SURFACE_ELEVATED,
                        INK,
                        size,
                    )
                    .clicked()
                    {
                        self.refresh_usage(true);
                    }
                }
                self.usage_settings(ui);
                self.report_settings(ui);
                self.owner_settings(ui);
            });
        });
        let rect = block.response.rect;
        let line =
            egui::Rect::from_min_size(rect.min, vec2(2.0, rect.height() - SECTION_GAP - 1.0));
        ui.painter().rect_filled(line, CornerRadius::ZERO, COPPER);
    }

    /// Quem está conectado e a saída da conta.
    fn account_settings(&mut self, ui: &mut Ui) {
        let Some(name) = self.account.as_ref().map(|account| account.user.name.clone()) else {
            return;
        };
        let assets = Arc::clone(&self.assets);
        let idle = matches!(self.stream, Stream::Idle);
        let ring = if idle { ACCENT } else { GREEN };
        let show = std::mem::take(&mut self.show_account);
        let leave = section(ui, &assets, None, "CONTA", None, |ui| {
            if show {
                ui.scroll_to_cursor(Some(egui::Align::Max));
            }
            ui.horizontal(|ui| {
                let (photo, _) = ui.allocate_exact_size(vec2(42.0, 42.0), egui::Sense::hover());
                let initial: String =
                    name.chars().next().map_or_else(String::new, |c| c.to_uppercase().collect());
                pixel_avatar(ui, photo, self.avatar.as_ref(), &initial, ring, ACCENT);
                // O botão fica à direita; o nome corta no que sobrar.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let clicked = ui
                        .add_enabled_ui(idle, |ui| {
                            pixel_button(
                                ui,
                                &assets,
                                None,
                                "Sair da conta",
                                SURFACE_SUNKEN,
                                INK,
                                vec2(106.0, 28.0),
                            )
                            .clicked()
                        })
                        .inner;
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let name = body_text(&name, 16.0, TEXT_PRIMARY).strong();
                        ui.add(egui::Label::new(name).truncate());
                        ui.label(body_text("Entrou com Discord", 12.5, TEXT_MUTED));
                    });
                    clicked
                })
                .inner
            })
            .inner
        });
        if leave {
            self.log_out();
        }
    }
    /// Os quatro destinos do link juntos: o aviso no chat, a barra lateral do Keep, o
    /// status e o botão do perfil. O acesso pelo link vale mesmo com todos desligados.
    fn discord_settings(&mut self, ui: &mut Ui) {
        let mut review = false;
        section(ui, &self.assets, Some(PixelIcon::Discord), "DISCORD", None, |ui| {
            ui.horizontal(|ui| {
                // A mesma escolha da chave do rodapé.
                pixel_switch(ui, &mut self.config.announce, "Avisar no chat", ACCENT_GLOW);
                help(ui, "Envia o link ao canal do servidor quando a live começa.");
            });
            ui.horizontal(|ui| {
                let idle = matches!(self.stream, Stream::Idle);
                ui.add_enabled_ui(idle, |ui| {
                    pixel_switch(ui, &mut self.config.list_me, "Aparecer na lista de lives", GREEN)
                        .on_disabled_hover_text("Pare a transmissão para mudar.");
                });
                help(
                    ui,
                    "A sua foto aparece na barra lateral de quem usa o Keep no mesmo servidor \
                     do Discord.",
                );
            });
            if let Some(problem) = &self.live_list.problem {
                ui.colored_label(YELLOW, format!("Lista de lives: {problem}"));
            }
            ui.horizontal(|ui| {
                pixel_switch(
                    ui,
                    &mut self.config.discord_status,
                    "Mostrar no meu status",
                    ACCENT_GLOW,
                );
                help(
                    ui,
                    "Enquanto você transmite, o seu perfil mostra que está ao vivo. Precisa do \
                     Discord para desktop aberto neste computador.",
                );
            });
            // Depende do status; desligá-lo não apaga esta escolha.
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.add_enabled_ui(self.config.discord_status, |ui| {
                    pixel_switch(
                        ui,
                        &mut self.config.discord_watch_button,
                        "Botão \"Assistir\" no status",
                        ACCENT_GLOW,
                    );
                });
                help(ui, "Quem abrir o seu perfil consegue entrar na sala.");
            });
            if self.config.discord_status && self.config.discord_watch_button {
                ui.colored_label(YELLOW, "Qualquer pessoa que veja o seu perfil pode assistir.");
            }
            ui.colored_label(
                YELLOW,
                "Quem receber o link pode entrar, mesmo com os avisos desligados.",
            );
            let link = RichText::new("Conferir o que vai ao ar").color(ACCENT_GLOW).underline();
            let link = ui.add(egui::Button::new(link).frame(false));
            focus_ring(ui, &link, link.rect, CornerRadius::same(PIXEL_RADIUS));
            review = link.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
        });
        if review {
            self.go_to(Screen::Stream, ui.input(|i| i.time));
            self.open_review();
        }
    }

    fn hotkey_settings(&mut self, ui: &mut Ui) {
        let assets = Arc::clone(&self.assets);
        section(ui, &assets, Some(PixelIcon::Hotkey), "ATALHO", None, |ui| {
            ui.add_enabled_ui(self.tray.is_some(), |ui| {
                ui.horizontal(|ui| {
                    pixel_switch(
                        ui,
                        &mut self.config.hotkey,
                        "Atalho para iniciar e parar",
                        ACCENT_GLOW,
                    );
                    help(
                        ui,
                        "Inicia e para a transmissão sem sair do jogo. O link é copiado \
                         quando ela começa.",
                    );
                });
                self.hotkey_picker(ui, false);
                ui.horizontal(|ui| {
                    pixel_switch(
                        ui,
                        &mut self.config.microphone_hotkey,
                        "Atalho do microfone",
                        ACCENT_GLOW,
                    );
                    help(ui, "Liga ou desliga o microfone sem tirar o foco do jogo.");
                });
                self.hotkey_picker(ui, true);
            });
        });
    }

    fn window_settings(&mut self, ui: &mut Ui) {
        let assets = Arc::clone(&self.assets);
        section(ui, &assets, Some(PixelIcon::Window), "JANELA E SONS", None, |ui| {
            ui.add_enabled_ui(self.tray_available(), |ui| {
                ui.horizontal(|ui| {
                    pixel_switch(
                        ui,
                        &mut self.config.minimize_to_tray,
                        "Fechar vai para a bandeja",
                        COPPER,
                    );
                    help(
                        ui,
                        "Com esta opção ligada, o X e Alt+F4 recolhem o Keep para perto do \
                         relógio. O botão − minimiza para a barra de tarefas. Para encerrar \
                         pela bandeja, escolha Sair.",
                    );
                });
            });
            // Fora do bloqueio da bandeja: os sons e o tamanho valem em qualquer computador.
            ui.horizontal(|ui| {
                pixel_switch(ui, &mut self.config.sounds, "Sons da transmissão", ACCENT_GLOW);
                help(
                    ui,
                    "Avisa quando a live começa, termina ou falha, mesmo com o Keep escondido. \
                     Também controla os sons de entrada e do microfone. Ao transmitir o áudio \
                     do computador, esses sons podem ir para a live. As notificações do \
                     Windows seguem o som do sistema.",
                );
            });
            // Subordinados à chave geral: recuados e desabilitados quando ela está desligada.
            ui.indent("sons_subordinados", |ui| {
                ui.add_enabled_ui(self.config.sounds, |ui| {
                    pixel_switch(
                        ui,
                        &mut self.config.join_sound,
                        "Som de entrada de espectadores",
                        ACCENT_GLOW,
                    );
                    ui.horizontal(|ui| {
                        ui.label(body_text("Som do microfone", 13.0, TEXT_SECONDARY));
                        help(
                            ui,
                            "Pixel: toques curtos. Voz: a gravação original do Keep. Sem som: só a \
                             lateral mostra a mudança.",
                        );
                    });
                    pixel_segmented(
                        ui,
                        "Som do microfone",
                        &mut self.config.microphone_sound,
                        &[
                            (MicrophoneSound::Pixel, "Pixel"),
                            (MicrophoneSound::Voice, "Voz"),
                            (MicrophoneSound::Off, "Sem som"),
                        ],
                    );
                });
            });
            ui.horizontal(|ui| {
                ui.label(body_text("Tamanho da interface", 13.0, TEXT_SECONDARY));
                help(
                    ui,
                    "Aumenta ou diminui tudo na janela, além da escala do Windows. A janela \
                     se ajusta sozinha para o conteúdo caber.",
                );
            });
            let sizes = UI_SCALES.map(|scale| (scale, format!("{scale}%")));
            let options: Vec<(u32, &str)> =
                sizes.iter().map(|(scale, label)| (*scale, label.as_str())).collect();
            pixel_segmented(ui, "Tamanho da interface", &mut self.config.ui_scale, &options);
        });
    }

    /// Como o monitor é capturado. Janelas têm um método só.
    fn capture_settings(&mut self, ui: &mut Ui) {
        let assets = Arc::clone(&self.assets);
        let idle = matches!(self.stream, Stream::Idle);
        section(ui, &assets, Some(PixelIcon::Monitor), "TELA", None, |ui| {
            ui.horizontal(|ui| {
                ui.label(body_text("Captura do monitor", 13.0, TEXT_SECONDARY));
                help(
                    ui,
                    "No Automático, o Keep escolhe pelo seu Windows. Mude só se compartilhar \
                     o monitor afetar o jogo ou a imagem não aparecer.",
                );
            });
            ui.add_enabled_ui(idle, |ui| {
                pixel_segmented(
                    ui,
                    "Captura do monitor",
                    &mut self.config.monitor_capture,
                    &[
                        (MonitorCapture::Auto, "Automático"),
                        (MonitorCapture::Standard, "Padrão"),
                        (MonitorCapture::Compatibility, "Compatibilidade"),
                    ],
                );
            });
            let automatic = match automatic_method() {
                MonitorCapture::Compatibility => "Compatibilidade (ou Padrão, se ela não abrir)",
                _ => "Padrão",
            };
            ui.label(body_text(
                format!("Neste PC o automático usa: {automatic}"),
                12.0,
                TEXT_MUTED,
            ));
            if !idle {
                ui.label(body_text(
                    "Pare a transmissão para mudar o método de captura.",
                    12.0,
                    TEXT_MUTED,
                ));
            }
        });
    }

    /// Mostra a combinação atual em teclas; um clique espera a nova.
    fn hotkey_picker(&mut self, ui: &mut Ui, microphone: bool) {
        let (keys, default, enabled, registered) = if microphone {
            (
                self.config.microphone_hotkey_keys,
                Hotkey::microphone_default(),
                self.config.microphone_hotkey,
                self.microphone_hotkey,
            )
        } else {
            (self.config.hotkey_keys, Hotkey::default(), self.config.hotkey, self.hotkey)
        };
        let capturing = self.capturing && self.capturing_microphone == microphone;
        ui.add_enabled_ui(enabled, |ui| {
            // Com uma combinação comprida numa janela estreita, o botão desce uma linha.
            let (mut restore, mut below) = (false, false);
            ui.horizontal(|ui| {
                ui.add_space(KEYS_INDENT);
                let response = hotkey_field(ui, &keys.to_string(), capturing, microphone);
                if response.clicked() {
                    self.capturing = !capturing;
                    self.capturing_microphone = microphone;
                    self.capture_problem = None;
                }
                if self.capturing && self.capturing_microphone == microphone {
                    ui.label(body_text("Esc cancela", 12.0, FOCUS));
                } else if keys != default {
                    if ui.available_width() < RESTORE_WIDTH {
                        below = true;
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            restore = restore_button(ui, &self.assets);
                        });
                    }
                }
            });
            if below {
                ui.horizontal(|ui| {
                    ui.add_space(KEYS_INDENT);
                    restore = restore_button(ui, &self.assets);
                });
            }
            if restore {
                self.apply_hotkey(default, microphone);
            }
        });
        if self.capturing && self.capturing_microphone == microphone {
            if let Some(problem) = self.capture_problem {
                ui.colored_label(YELLOW, problem);
            }
        } else if microphone && self.microphone_hotkey_conflicts() {
            ui.colored_label(
                YELLOW,
                "A transmissão usa essa combinação. Escolha outra para o microfone.",
            );
        } else if matches!(registered, Some((Some(_), false))) {
            let text = if microphone {
                "O atalho do microfone já está em uso. Escolha outra combinação."
            } else {
                "Outro programa já usa essa combinação. Escolha outra."
            };
            ui.colored_label(YELLOW, text);
        }
    }

    fn apply_hotkey(&mut self, keys: Hotkey, microphone: bool) {
        if microphone {
            self.config.microphone_hotkey_keys = keys;
        } else {
            self.config.hotkey_keys = keys;
        }
    }

    /// Enquanto espera o novo atalho, as teclas são dele e de mais ninguém.
    pub(super) fn capture_hotkey(&mut self, ui: &mut Ui) {
        let enabled = if self.capturing_microphone {
            self.config.microphone_hotkey
        } else {
            self.config.hotkey
        };
        self.capturing &= self.screen == Screen::Settings && enabled;
        if !self.capturing {
            return;
        }
        let Some((key, modifiers)) = ui.input_mut(|input| take_keys(&mut input.events)) else {
            return;
        };
        if key == "Escape" && modifiers.is_none() {
            self.capturing = false;
            return;
        }
        match Hotkey::new(modifiers.ctrl, modifiers.alt, modifiers.shift, key) {
            Ok(keys) => {
                let microphone = self.capturing_microphone;
                let (other_enabled, other_keys) = if microphone {
                    (self.config.hotkey, self.config.hotkey_keys)
                } else {
                    (self.config.microphone_hotkey, self.config.microphone_hotkey_keys)
                };
                if other_enabled && keys == other_keys {
                    self.capture_problem = Some("Este atalho já está em uso no Keep.");
                    return;
                }
                self.apply_hotkey(keys, microphone);
                self.capturing = false;
            }
            Err(problem) => self.capture_problem = Some(problem),
        }
    }

    /// Quanto da franquia da Cloudflare já foi usado.
    fn usage_settings(&mut self, ui: &mut Ui) {
        let summary = match &self.usage {
            Some((_, Ok(usage))) => usage_summary(usage),
            _ => None,
        };
        let summary = summary.as_deref().map(|text| (text, TEXT_SECONDARY));
        fold_row(ui, "owner-usage", "Cloudflare TURN", summary, |ui| {
            let row = vec2(ui.available_width(), ICON_BUTTON);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                ui.label(body_text("Franquia de retransmissão", 13.0, TEXT_SECONDARY));
                help(
                    ui,
                    "Retransmissão usada só quando a conexão direta com quem assiste não é \
                     possível.",
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pixel_icon_button(
                        ui,
                        &self.assets,
                        PixelIcon::Refresh,
                        "Consultar de novo",
                        false,
                    )
                    .clicked()
                    {
                        self.refresh_usage(true);
                    }
                    if self.usage_request.is_some() {
                        ui.spinner();
                    }
                });
            });
            if let Some((_, Ok(usage))) = &self.usage {
                relay_usage(ui, usage);
            }
        });
    }

    /// Consumo por live e por quem transmitiu.
    fn report_settings(&mut self, ui: &mut Ui) {
        let summary = match &self.report {
            Some(Ok(report)) if report.days == self.report_days => report_summary(report),
            _ => None,
        };
        let summary = summary.as_deref().map(|text| (text, TEXT_SECONDARY));
        let mut changed = false;
        fold_row(ui, "owner-report", "Consumo por live", summary, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(self.usage_request.is_none(), |ui| {
                    changed |= pixel_segmented(
                        ui,
                        "Período do consumo",
                        &mut self.report_days,
                        &[(1, "24 horas"), (7, "7 dias"), (31, "31 dias")],
                    );
                });
                help(
                    ui,
                    "Retransmissão da Cloudflare, em valores aproximados, que levam alguns \
                     minutos para aparecer. Parte do consumo depende das conexões de quem assiste, \
                     e não só de quem transmite. Só a sua conta vê.",
                );
            });
            ui.add_space(4.0);
            match &self.report {
                Some(Err(error)) => {
                    ui.colored_label(YELLOW, error);
                }
                Some(Ok(report)) if report.days == self.report_days => relay_report(ui, report),
                _ => {
                    ui.label(body_text("Consultando o consumo…", 12.5, TEXT_MUTED));
                }
            }
        });
        if changed {
            self.refresh_usage(true);
        }
    }
    /// Versão, atualização e os arquivos que o Keep grava.
    fn about_settings(&mut self, ui: &mut Ui) {
        let ver = concat!("v", env!("CARGO_PKG_VERSION"));
        let assets = Arc::clone(&self.assets);
        section(ui, &assets, Some(PixelIcon::Update), "SOBRE", Some((ver, ACCENT_GLOW)), |ui| {
            ui.horizontal_wrapped(|ui| {
                let check_clicked = ui
                    .add_enabled_ui(!self.update_busy, |ui| {
                        pixel_button(
                            ui,
                            &self.assets,
                            Some(PixelIcon::Update),
                            "Verificar atualizações",
                            ACCENT,
                            ACCENT_DARK,
                            vec2(176.0, 30.0),
                        )
                        .clicked()
                    })
                    .inner;
                if check_clicked {
                    self.check_update();
                }
                if pixel_button(
                    ui,
                    &self.assets,
                    None,
                    "Licenças",
                    SURFACE_ELEVATED,
                    INK,
                    vec2(92.0, 30.0),
                )
                .clicked()
                {
                    self.open_licenses();
                }
            });
            if !self.update_status.is_empty() {
                ui.label(body_text(&self.update_status, 12.5, TEXT_SECONDARY));
            }
            self.storage(ui);
            ui.label(body_text(
                "O consumo de cada live fica ligado a quem transmitiu por até 32 dias.",
                12.0,
                TEXT_MUTED,
            ));
            if ui.link("Aviso de privacidade").clicked() {
                self.open_privacy();
            }
        });
    }
    /// Onde o Keep grava os arquivos dele e quanto eles ocupam.
    fn storage(&mut self, ui: &mut Ui) {
        let dir = match (self.system.data_dir)() {
            Ok(dir) => dir,
            Err(error) => {
                ui.colored_label(YELLOW, error.to_string());
                return;
            }
        };
        let size = self.storage_size(&dir);
        ui.horizontal(|ui| {
            ui.label(body_text(
                format!("Arquivos do Keep: {}", readable_size(size)),
                13.0,
                TEXT_PRIMARY,
            ));
            help(
                ui,
                "Configurações, sessão do Discord e registro. As transmissões não são gravadas.",
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pixel_button(
                    ui,
                    &self.assets,
                    Some(PixelIcon::Folder),
                    "Abrir pasta",
                    SURFACE_ELEVATED,
                    INK,
                    vec2(124.0, 28.0),
                )
                .clicked()
                    && let Err(error) = shell::open_folder(&dir)
                {
                    self.error = Some(error.to_string());
                }
            });
        });
        // Cortado com "…"; o caminho inteiro aparece na dica.
        ui.add(
            egui::Label::new(
                RichText::new(dir.display().to_string()).font(mono_font(11.5)).color(TEXT_MUTED),
            )
            .truncate(),
        );
    }
}

/// O selo vermelho de quem está no ar; clicar volta para a transmissão.
fn live_pill(ui: &mut Ui) -> egui::Response {
    let galley = ui.painter().layout_no_wrap("AO VIVO".to_owned(), pixel_font(9.0), TEXT_PRIMARY);
    let size = vec2(galley.size().x + 28.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        let name = "AO VIVO: voltar para a transmissão";
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name)
    });
    let fill = if response.hovered() { RED } else { RED_DARK };
    paint_step_box(ui, rect, fill, INK, Some(RED));
    let led = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 11.0, rect.center().y),
        vec2(6.0, 6.0),
    );
    ui.painter().rect_filled(led, CornerRadius::ZERO, LIVE_LED);
    let at = egui::pos2(rect.left() + 20.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, TEXT_PRIMARY);
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Voltar para a transmissão")
}

/// O recuo das teclas do atalho, sob o texto da chave.
const KEYS_INDENT: f32 = 40.0;
const RESTORE_WIDTH: f32 = 88.0;

fn restore_button(ui: &mut Ui, assets: &PixelAssets) -> bool {
    let size = vec2(RESTORE_WIDTH, 26.0);
    pixel_button(ui, assets, None, "Restaurar", SURFACE_ELEVATED, INK, size).clicked()
}

/// O campo do atalho: as teclas como as do botão grande, ou o pedido da nova combinação.
fn hotkey_field(ui: &mut Ui, keys: &str, capturing: bool, microphone: bool) -> egui::Response {
    const WAITING: &str = "Pressione a combinação…";
    let enabled = ui.is_enabled();
    let color = if enabled { TEXT_PRIMARY } else { TEXT_MUTED };
    let waiting = capturing
        .then(|| ui.painter().layout_no_wrap(WAITING.to_owned(), mono_font(12.5), TEXT_PRIMARY));
    let width = waiting.as_ref().map_or_else(|| keys_width(ui, keys), |text| text.size().x);
    let (rect, response) = ui.allocate_exact_size(vec2(width + 18.0, 25.0), egui::Sense::click());
    response.widget_info(|| {
        let name = if capturing {
            WAITING.to_owned()
        } else if microphone {
            format!("Teclas do atalho do microfone: {keys}")
        } else {
            format!("Teclas do atalho: {keys}")
        };
        egui::WidgetInfo::labeled(egui::Role::Button, enabled, name)
    });
    let (fill, border) = if capturing { (ACCENT_DARK, FOCUS) } else { (SURFACE_SUNKEN, INK) };
    paint_step_box(ui, rect, fill, border, None);
    match waiting {
        Some(text) => {
            let at = egui::pos2(rect.left() + 9.0, rect.center().y - text.size().y / 2.0);
            ui.painter().galley(at, text, TEXT_PRIMARY);
        }
        None => {
            let from = egui::pos2(rect.left() + 9.0, rect.center().y - KEY_HEIGHT / 2.0);
            paint_keys(ui, from, keys, color, SURFACE_ELEVATED, INK);
        }
    }
    focus_ring(ui, &response, rect, CornerRadius::same(PIXEL_RADIUS));
    let response = response.on_hover_text("Clique para mudar");
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// O espaço que sobra da franquia, quando ele é conhecido.
fn usage_summary(usage: &RelayUsage) -> Option<String> {
    if matches!(usage.state, RelayState::Off | RelayState::Unknown) {
        return None;
    }
    let left = usage.limit_bytes.saturating_sub(usage.used_bytes?);
    Some(format!("{} disponíveis", gigabytes(left)))
}

/// O período e o total do consumo.
fn report_summary(report: &RelayReport) -> Option<String> {
    if matches!(report.state, RelayState::Off | RelayState::Unknown) {
        return None;
    }
    let period =
        if report.days == 1 { "24 horas".to_owned() } else { format!("{} dias", report.days) };
    Some(format!("{period} · {}", traffic(report.total_bytes)))
}
/// Retira os eventos de teclado e devolve a primeira tecla apertada, com Ctrl, Alt e
/// Shift. Assim o Esc não volta de tela e o Espaço não aciona botões durante a escolha.
fn take_keys(events: &mut Vec<egui::Event>) -> Option<(&'static str, egui::Modifiers)> {
    let mut pressed = None;
    events.retain(|event| match event {
        egui::Event::Key { key, physical_key, pressed: down, repeat, modifiers } => {
            if *down && !*repeat && !is_modifier(*key) && pressed.is_none() {
                pressed = Some((key_name(*key, *physical_key), *modifiers));
            }
            false
        }
        egui::Event::Text(_) => false,
        _ => true,
    });
    pressed
}

/// Ctrl, Alt, Shift e Super sozinhos não são atalho: apertados antes da tecla principal,
/// não podem encerrar a captura.
fn is_modifier(key: egui::Key) -> bool {
    matches!(
        key,
        egui::Key::ShiftLeft
            | egui::Key::ShiftRight
            | egui::Key::ControlLeft
            | egui::Key::ControlRight
            | egui::Key::AltLeft
            | egui::Key::AltRight
            | egui::Key::SuperLeft
            | egui::Key::SuperRight
    )
}

/// Com Shift, as teclas de número viram símbolos; por isso números e teclas F valem
/// pela posição no teclado. As letras seguem o desenho do teclado.
fn key_name(logical: egui::Key, physical: Option<egui::Key>) -> &'static str {
    let by_position = |key: &egui::Key| {
        let name = key.name();
        let digit = name.len() == 1 && name.as_bytes()[0].is_ascii_digit();
        digit || (name.len() > 1 && name.starts_with('F'))
    };
    physical.filter(by_position).unwrap_or(logical).name()
}

pub(super) fn relay_usage(ui: &mut Ui, usage: &RelayUsage) {
    match (usage.state, usage.used_bytes) {
        (RelayState::Off, _) => {
            ui.label(body_text(
                "Este servidor não usa a retransmissão da Cloudflare.",
                12.5,
                TEXT_MUTED,
            ));
        }
        (RelayState::Unknown, _) | (_, None) => {
            ui.colored_label(
                YELLOW,
                "O uso não pôde ser conferido. Por segurança, a retransmissão fica desligada \
                 até lá.",
            );
        }
        (state, Some(used)) => {
            let left = usage.limit_bytes.saturating_sub(used);
            ui.label(pixel_text(format!("{} DISPONÍVEIS", gigabytes(left)), 14.0, TEXT_PRIMARY));
            let share = used as f64 / usage.limit_bytes.max(1) as f64;
            let color = if share < 0.8 { ACCENT } else { RED };
            segmented_progress_bar(ui, share as f32, color);
            ui.label(body_text(
                format!(
                    "{} usados de {} nos últimos {} dias",
                    gigabytes(used),
                    gigabytes(usage.limit_bytes),
                    usage.window_days
                ),
                12.5,
                TEXT_SECONDARY,
            ));
            if state == RelayState::Blocked {
                ui.colored_label(
                    YELLOW,
                    "Limite atingido: quem estiver em rede fechada pode não conseguir assistir.",
                );
            }
        }
    }
}

pub(super) fn relay_report(ui: &mut Ui, report: &RelayReport) {
    match report.state {
        RelayState::Off => {
            ui.label(body_text(
                "Este servidor não usa a retransmissão da Cloudflare.",
                12.5,
                TEXT_MUTED,
            ));
            return;
        }
        RelayState::Unknown => {
            ui.colored_label(YELLOW, "A Cloudflare não informou o consumo. Tente de novo.");
            return;
        }
        _ => {}
    }
    ui.label(pixel_text(format!("TOTAL: {}", traffic(report.total_bytes)), 13.5, TEXT_PRIMARY));
    if report.hosts.is_empty() {
        ui.label(body_text("Nenhuma live registrada neste período.", 12.5, TEXT_MUTED));
    }
    for (index, host) in report.hosts.iter().enumerate() {
        let title = format!("{} · {}", shorten(&host.name, 22), traffic(host.bytes));
        egui::CollapsingHeader::new(title).id_salt(("host-usage", index)).show(ui, |ui| {
            ui.label(body_text(
                format!("Conexão de quem transmite: {}", traffic(host.host_bytes)),
                12.5,
                TEXT_SECONDARY,
            ));
            ui.label(body_text(
                format!("Conexões de quem assiste: {}", traffic(host.viewer_bytes)),
                12.5,
                TEXT_SECONDARY,
            ));
            for live in &host.lives {
                ui.separator();
                let total = live.host_bytes + live.viewer_bytes;
                let when = shell::local_time(live.started_at).unwrap_or_else(|| "?".to_owned());
                let length = live_length(live.started_at, live.ended_at);
                ui.label(body_text(
                    format!("{when} · {length} · {}", traffic(total)),
                    12.5,
                    TEXT_PRIMARY,
                ));
                if total > 0 {
                    ui.label(body_text(
                        format!(
                            "transmite {} · assiste {}",
                            traffic(live.host_bytes),
                            traffic(live.viewer_bytes)
                        ),
                        12.0,
                        TEXT_MUTED,
                    ));
                }
            }
        });
    }
    if report.unattributed_bytes > 0 {
        ui.label(body_text(
            format!("Sem live identificada: {}", traffic(report.unattributed_bytes)),
            12.0,
            TEXT_MUTED,
        ));
    }
}

/// Como [`gigabytes`], sem mostrar como zero um consumo pequeno.
fn traffic(bytes: u64) -> String {
    match bytes {
        0 => "0 GB".to_owned(),
        1..10_000_000 => "< 0,01 GB".to_owned(),
        _ => gigabytes(bytes),
    }
}

fn live_length(started_at: u64, ended_at: Option<u64>) -> String {
    let Some(ended_at) = ended_at else {
        return "no ar".to_owned();
    };
    let minutes = ended_at.saturating_sub(started_at) / 60_000;
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{} h {:02} min", minutes / 60, minutes % 60)
    }
}

/// Em gigabytes de um bilhão de bytes, como a Cloudflare conta.
fn gigabytes(bytes: u64) -> String {
    let value = bytes as f64 / 1e9;
    let places = if value == 0.0 || value >= 100.0 {
        0
    } else if value >= 1.0 {
        1
    } else {
        2
    };
    format!("{value:.places$} GB").replace('.', ",")
}

fn readable_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit]).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: egui::Key, physical: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(physical),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn every_accepted_key_of_the_window_makes_a_shortcut() {
        use egui::Key::*;
        for pressed in [
            A, Z, F, Num0, Num9, F1, F11, F24, Insert, Delete, Home, End, PageUp, PageDown,
            ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Space,
        ] {
            let name = key_name(pressed, Some(pressed));
            assert!(Hotkey::new(true, false, true, name).is_ok(), "{name}");
        }
    }

    #[test]
    fn capturing_takes_the_keyboard_and_keeps_the_rest() {
        let shift = egui::Modifiers { shift: true, ctrl: true, ..Default::default() };
        let mut events = vec![
            egui::Event::PointerGone,
            key(egui::Key::Exclamationmark, egui::Key::Num1, shift),
            egui::Event::Text("!".into()),
            key(egui::Key::Escape, egui::Key::Escape, egui::Modifiers::default()),
        ];
        assert_eq!(take_keys(&mut events), Some(("1", shift)));
        assert_eq!(events, [egui::Event::PointerGone]);
        assert_eq!(take_keys(&mut events), None);
        assert_eq!(key_name(egui::Key::A, Some(egui::Key::Q)), "A");

        // Modificadores sozinhos são consumidos, mas não valem como atalho: a tecla
        // principal ainda vai chegar.
        let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
        let mut only_modifier = vec![
            key(egui::Key::ControlLeft, egui::Key::ControlLeft, ctrl),
            egui::Event::PointerGone,
        ];
        assert_eq!(take_keys(&mut only_modifier), None);
        assert_eq!(only_modifier, [egui::Event::PointerGone]);
        let mut modifier_then_key = vec![
            key(egui::Key::ControlLeft, egui::Key::ControlLeft, ctrl),
            key(egui::Key::F8, egui::Key::F8, ctrl),
        ];
        assert_eq!(take_keys(&mut modifier_then_key), Some(("F8", ctrl)));
    }

    #[test]
    fn formats_sizes() {
        assert_eq!(readable_size(900), "900 bytes");
        assert_eq!(readable_size(1536), "1,5 KB");
        assert_eq!(gigabytes(626_600_000_000), "627 GB");
        assert_eq!(gigabytes(12_340_000_000), "12,3 GB");
        assert_eq!(gigabytes(0), "0 GB");
        assert_eq!(traffic(0), "0 GB");
        assert_eq!(traffic(2_500_000), "< 0,01 GB");
        assert_eq!(traffic(2_490_000_000), "2,5 GB");
        assert_eq!(live_length(0, None), "no ar");
        assert_eq!(live_length(0, Some(59 * 60_000)), "59 min");
        assert_eq!(live_length(1_000, Some(1_000 + 62 * 60_000)), "1 h 02 min");
    }
}
