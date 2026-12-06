//! A tela de Configurações no estilo Keep — Pixelcast.

use std::sync::Arc;

use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Stroke, Ui, vec2};
use keep::{
    config::UI_SCALES,
    hotkey::Hotkey,
    server::{RelayReport, RelayState, RelayUsage},
    shell,
};

use super::{
    KeepApp, Screen, Stream,
    assets::PixelIcon,
    widgets::{
        ACCENT, ACCENT_DARK, ACCENT_GLOW, BORDER_STEEL, COPPER, FOCUS, GREEN, INK, PIXEL_RADIUS,
        PIXEL_SHADOW, RED, SURFACE, SURFACE_ELEVATED, SURFACE_SUNKEN, TEXT_MUTED, TEXT_PRIMARY,
        TEXT_SECONDARY, YELLOW, body_text, help, mono_font, paint_pixel_box, pixel_button,
        pixel_icon_button, pixel_panel, pixel_segmented, pixel_switch, pixel_text,
        segmented_progress_bar, shorten,
    },
};

pub(super) const SERVER_INPUT_ID: &str = "keep-server-input";

impl KeepApp {
    pub(super) fn settings_header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(38.0);
            if pixel_icon_button(ui, &self.assets, PixelIcon::Back, "Voltar (Esc)", false).clicked()
            {
                self.screen = Screen::Stream;
            }
            ui.label(pixel_text("CONFIGURAÇÕES", 17.0, TEXT_PRIMARY));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (esc_rect, esc_resp) =
                    ui.allocate_exact_size(vec2(48.0, 24.0), egui::Sense::hover());
                paint_pixel_box(ui, esc_rect, SURFACE_SUNKEN, BORDER_STEEL, None, None, None);
                ui.painter().text(
                    esc_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "ESC",
                    pixel_font_small(),
                    TEXT_SECONDARY,
                );
                // Só uma dica da tecla: quem clica usa a seta ao lado.
                esc_resp.on_hover_text("A tecla Esc também volta");
            });
        });
    }

    pub(super) fn settings_screen(&mut self, ui: &mut Ui) {
        self.discord_settings(ui);
        self.window_settings(ui);
        if self.account.is_some() {
            self.usage_settings(ui);
            self.report_settings(ui);
        }
        self.about_settings(ui);
        self.advanced_settings(ui);
    }

    fn discord_settings(&mut self, ui: &mut Ui) {
        pixel_panel(ui, &self.assets, Some(PixelIcon::Discord), "DISCORD", None, |ui| {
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
            ui.horizontal(|ui| {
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
        });
    }

    fn window_settings(&mut self, ui: &mut Ui) {
        let assets = Arc::clone(&self.assets);
        pixel_panel(ui, &assets, Some(PixelIcon::Hotkey), "ATALHO E JANELA", None, |ui| {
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
                self.hotkey_picker(ui);
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    pixel_switch(
                        ui,
                        &mut self.config.minimize_to_tray,
                        "Minimizar para a bandeja",
                        COPPER,
                    );
                    help(
                        ui,
                        "Ao minimizar, o Keep sai da barra de tarefas e fica no ícone perto \
                         do relógio.",
                    );
                });
            });
            // Fora do bloqueio da bandeja: o tamanho vale em qualquer computador.
            ui.separator();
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

    /// Mostra a combinação atual; um clique espera a nova.
    fn hotkey_picker(&mut self, ui: &mut Ui) {
        let keys = self.config.hotkey_keys;
        ui.add_enabled_ui(self.config.hotkey, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 28.0;
                ui.label(body_text("Teclas", 13.0, TEXT_SECONDARY));
                let text = if self.capturing {
                    "Pressione a combinação…".to_owned()
                } else {
                    keys.to_string()
                };
                let (fill, border) = if self.capturing {
                    (ACCENT_DARK, FOCUS)
                } else {
                    (SURFACE_SUNKEN, BORDER_STEEL)
                };
                let key_btn = egui::Button::new(
                    RichText::new(text).font(mono_font(12.5)).color(TEXT_PRIMARY),
                )
                .fill(fill)
                .stroke(Stroke::new(1.5, border))
                .corner_radius(CornerRadius::same(PIXEL_RADIUS));
                let response = ui.add(key_btn).on_hover_text("Clique para mudar");
                if response.clicked() {
                    self.capturing = !self.capturing;
                    self.capture_problem = None;
                }
                if self.capturing {
                    ui.label(body_text("Esc cancela", 12.0, FOCUS));
                } else if keys != Hotkey::default()
                    && pixel_button(
                        ui,
                        &self.assets,
                        None,
                        "Restaurar",
                        SURFACE_ELEVATED,
                        INK,
                        vec2(88.0, 26.0),
                    )
                    .clicked()
                {
                    self.config.hotkey_keys = Hotkey::default();
                }
            });
        });
        if self.capturing {
            if let Some(problem) = self.capture_problem {
                ui.colored_label(YELLOW, problem);
            }
        } else if matches!(self.hotkey, Some((Some(_), false))) {
            ui.colored_label(YELLOW, "Outro programa já usa essa combinação. Escolha outra.");
        }
    }

    /// Enquanto espera o novo atalho, as teclas são dele e de mais ninguém.
    pub(super) fn capture_hotkey(&mut self, ui: &mut Ui) {
        self.capturing &= self.screen == Screen::Settings && self.config.hotkey;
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
                self.config.hotkey_keys = keys;
                self.capturing = false;
            }
            Err(problem) => self.capture_problem = Some(problem),
        }
    }

    /// Quanto da franquia da Cloudflare já foi usado.
    fn usage_settings(&mut self, ui: &mut Ui) {
        self.refresh_usage(false);
        let assets = Arc::clone(&self.assets);
        pixel_panel(ui, &assets, Some(PixelIcon::Cloud), "CLOUDFLARE TURN", None, |ui| {
            ui.horizontal(|ui| {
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
            match &self.usage {
                None => {
                    ui.label(body_text("Consultando…", 12.5, TEXT_MUTED));
                }
                Some((_, Err(error))) => {
                    ui.colored_label(YELLOW, error);
                }
                Some((_, Ok(usage))) => relay_usage(ui, usage),
            }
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

    /// Consumo por live e por quem transmitiu. Só aparece para o dono do bot.
    fn report_settings(&mut self, ui: &mut Ui) {
        if !matches!(&self.usage, Some((_, Ok(usage))) if usage.owner) {
            return;
        }
        let mut changed = false;
        pixel_panel(ui, &self.assets, Some(PixelIcon::Broadcast), "CONSUMO POR LIVE", None, |ui| {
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
        pixel_panel(
            ui,
            &assets,
            Some(PixelIcon::Update),
            "SOBRE",
            Some((ver, ACCENT_GLOW)),
            |ui| {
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
                ui.separator();
                self.storage(ui);
            },
        );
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
        });
        ui.add(
            egui::Label::new(
                RichText::new(dir.display().to_string()).font(mono_font(11.5)).color(TEXT_MUTED),
            )
            .wrap(),
        );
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
    }

    /// O que quase ninguém precisa mexer. Abre sozinho quando falta o servidor.
    fn advanced_settings(&mut self, ui: &mut Ui) {
        let missing = self.config.server_url.is_empty();
        let available = ui.available_width();
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.5, INK))
            .corner_radius(CornerRadius::same(PIXEL_RADIUS))
            .shadow(egui::Shadow { offset: [2, 2], blur: 0, spread: 0, color: PIXEL_SHADOW })
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(available - 24.0);
                egui::CollapsingHeader::new(pixel_text("AVANÇADO", 14.0, TEXT_PRIMARY))
                    .default_open(missing)
                    .show_unindented(ui, |ui| {
                        let idle = matches!(self.stream, Stream::Idle) && self.login.is_none();
                        ui.horizontal(|ui| {
                            ui.label(body_text("Servidor Keep", 13.0, TEXT_SECONDARY));
                            help(
                                ui,
                                "Endereço do servidor que cria as salas. Trocar exige entrar com o \
                                 Discord de novo.",
                            );
                        });
                        ui.add_enabled_ui(idle, |ui| {
                            ui.horizontal(|ui| {
                                let width = (ui.available_width() - 96.0).max(120.0);
                                let field = ui.add(
                                    egui::TextEdit::singleline(&mut self.server_input)
                                        .id(egui::Id::unique(SERVER_INPUT_ID))
                                        .desired_width(width)
                                        .hint_text("https://keep.exemplo.workers.dev"),
                                );
                                let entered = field.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let clicked = pixel_button(
                                    ui,
                                    &self.assets,
                                    None,
                                    "Aplicar",
                                    ACCENT,
                                    ACCENT_DARK,
                                    vec2(84.0, 28.0),
                                )
                                .clicked();
                                if clicked || entered {
                                    self.apply_server();
                                }
                            });
                        });
                        if !idle {
                            ui.label(body_text(
                                "Pare a transmissão ou o login para mudar.",
                                12.0,
                                TEXT_MUTED,
                            ));
                        }
                    });
            });
    }
}

fn pixel_font_small() -> egui::FontId {
    super::theme::pixel_font(11.5)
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

fn relay_usage(ui: &mut Ui, usage: &RelayUsage) {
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

fn relay_report(ui: &mut Ui, report: &RelayReport) {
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
