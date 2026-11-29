//! Desenho da janela.

use eframe::egui::{
    self, Align, Button, Color32, ComboBox, CornerRadius, Layout, RichText, ScrollArea, Ui, vec2,
};
use keep::{
    audio::sessions::AudioApp,
    config::{AudioMode, MAX_VOLUME, Resolution},
    server::{RelayState, RelayUsage},
    session::{Phase, Status},
    shell, tray,
};

use super::{KeepApp, Stream};

const BACKGROUND: Color32 = Color32::from_rgb(30, 31, 34);
/// Mais escura que o fundo, como a barra de servidores do Discord.
pub(super) const SIDEBAR: Color32 = Color32::from_rgb(22, 23, 25);
const SURFACE: Color32 = Color32::from_rgb(43, 45, 49);
pub(super) const ACCENT: Color32 = Color32::from_rgb(88, 101, 242);
pub(super) const RED: Color32 = Color32::from_rgb(218, 55, 60);
pub(super) const GREEN: Color32 = Color32::from_rgb(35, 165, 89);
const YELLOW: Color32 = Color32::from_rgb(240, 178, 50);

pub fn theme(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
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

impl KeepApp {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        if self.restarting {
            ui.disable();
        }
        let margin = egui::Margin::symmetric(16, 12);
        let bar = egui::Frame::new().fill(SURFACE).inner_margin(margin);

        // Antes das outras áreas, para ocupar a altura toda.
        self.sidebar(ui);
        // Sem login, o logotipo da tela de entrada já identifica o app.
        if self.account.is_some() {
            egui::Panel::top("header").frame(bar).show(ui, |ui| self.header(ui));
            egui::Panel::bottom("controls").frame(bar).show(ui, |ui| self.controls(ui));
        }
        let body = egui::Frame::new().fill(BACKGROUND).inner_margin(margin);
        egui::CentralPanel::default().frame(body).show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                self.messages(ui);
                if self.account.is_some() {
                    self.screen_section(ui);
                    self.audio_section(ui);
                } else {
                    self.welcome(ui);
                }
                self.settings(ui);
            });
        });
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let Some(account) = &self.account else {
                return;
            };
            let size = vec2(40.0, 40.0);
            match &self.avatar {
                Some(texture) => {
                    ui.add(egui::Image::new(texture).fit_to_exact_size(size).corner_radius(20));
                }
                None => {
                    let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    ui.painter().circle_filled(area.center(), 20.0, ACCENT);
                }
            }
            ui.label(RichText::new(&account.user.name).size(18.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Uma consulta em andamento pode renovar a sessão; sair espera por ela.
                let idle = matches!(self.stream, Stream::Idle) && !self.usage_busy;
                if ui.add_enabled(idle, Button::new("Sair")).clicked() {
                    self.log_out();
                }
            });
        });
    }

    fn messages(&mut self, ui: &mut Ui) {
        if let Some(release) = self.release.clone().filter(|_| !self.update_deferred) {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Versão {} disponível.", release.version));
                    let idle = matches!(self.stream, Stream::Idle) && self.login.is_none();
                    if ui
                        .add_enabled(
                            !self.update_busy && idle,
                            Button::new("Atualizar e reiniciar"),
                        )
                        .clicked()
                    {
                        self.download_update();
                    }
                    if !self.update_busy && ui.button("Depois").clicked() {
                        self.update_deferred = true;
                    }
                    if !idle {
                        ui.weak("Encerre a transmissão ou o login antes de atualizar.");
                    }
                });
                if self.update_busy {
                    ui.spinner();
                    ui.label(&self.update_status);
                }
            });
        }
        if let Some(error) = self.error.clone() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if ui.small_button("×").clicked() {
                            self.error = None;
                        }
                        ui.with_layout(
                            Layout::left_to_right(Align::Min).with_main_wrap(true),
                            |ui| {
                                ui.colored_label(RED, error);
                            },
                        );
                    });
                });
            });
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            let width = ui.available_width().min(300.0);
            let logo =
                egui::Image::new(&self.logo).fit_to_exact_size(vec2(width, width * 9.0 / 16.0));
            ui.add(logo);
            ui.add_space(12.0);
            ui.label("Escolha o que aparece e o que se ouve.");
            ui.add_space(16.0);
            if self.login.is_some() {
                ui.spinner();
                ui.label("Conclua o login no navegador.");
                if ui.button("Cancelar").clicked() {
                    self.cancel_login();
                }
            } else {
                let ready = !self.config.server_url.is_empty();
                let button = primary("Entrar com Discord", ACCENT).min_size(vec2(240.0, 44.0));
                if ui.add_enabled(ready, button).clicked() {
                    self.log_in();
                }
                ui.weak("O Keep só lê o seu nome e a sua foto.");
                if !ready {
                    ui.colored_label(YELLOW, "Primeiro informe o servidor em Configurações.");
                }
            }
        });
        ui.add_space(24.0);
    }

    fn screen_section(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Tela").size(16.0).strong());
            let previous = self.source;
            let title = self
                .monitors
                .iter()
                .chain(&self.windows)
                .find(|s| Some(s.id) == self.source)
                .map_or("Escolha uma tela", |s| s.title.as_str())
                .to_owned();
            let mut refresh = false;
            ui.horizontal(|ui| {
                // Reserva o botão e as margens da própria caixa.
                let width = (ui.available_width() - 120.0).max(120.0);
                let combo = ComboBox::from_id_salt("source")
                    .width(width)
                    .truncate()
                    .selected_text(title)
                    .show_ui(ui, |ui| {
                        for monitor in &self.monitors {
                            ui.selectable_value(&mut self.source, Some(monitor.id), &monitor.title);
                        }
                        if !self.windows.is_empty() {
                            ui.separator();
                            ui.weak("Janelas");
                        }
                        for window in &self.windows {
                            ui.selectable_value(
                                &mut self.source,
                                Some(window.id),
                                shorten(&window.title, 60),
                            );
                        }
                    });
                // Atualiza a lista ao abrir, para incluir janelas novas.
                refresh = combo.response.clicked() || ui.button("Atualizar").clicked();
            });
            if self.source != previous {
                self.remember_source();
            }
            if refresh {
                self.refresh_sources();
            }
            if matches!(self.stream, Stream::Idle)
                && let Some(name) = self.missing_source()
            {
                let name = shorten(&name, 40);
                ui.weak(format!("Aguardando “{name}”. Enquanto isso, vale a tela acima."));
            }
            if self.source != previous
                && let (Stream::Live(session), Some(source)) = (&self.stream, self.source)
            {
                session.set_source(source);
            }

            let idle = matches!(self.stream, Stream::Idle);
            ui.add_enabled_ui(idle, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Qualidade");
                    for resolution in Resolution::ALL {
                        ui.selectable_value(
                            &mut self.config.resolution,
                            resolution,
                            resolution.label(),
                        );
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Fluidez");
                    ui.selectable_value(&mut self.config.fps, 30, "30 fps");
                    ui.selectable_value(&mut self.config.fps, 60, "60 fps");
                });
            });
            // Fora do bloqueio acima: dá para trocar com a transmissão no ar.
            ui.horizontal(|ui| {
                ui.label("Imagem");
                ui.selectable_value(&mut self.config.stretch, false, "Original");
                ui.selectable_value(&mut self.config.stretch, true, "Esticada (16:9)");
            });
            if self.config.stretch {
                ui.weak("Jogos em 4:3 ou 5:4 preenchem a tela de quem assiste.");
            }
            if let Stream::Live(session) = &self.stream {
                session.set_stretch(self.config.stretch);
            }
        });
    }

    fn audio_section(&mut self, ui: &mut Ui) {
        let per_app = self.per_app;
        let apps = &self.apps;
        let audio = &mut self.config.audio;
        card(ui, |ui| {
            ui.label(RichText::new("Áudio da transmissão").size(16.0).strong());
            ui.add_enabled_ui(per_app, |ui| {
                ui.radio_value(&mut audio.mode, AudioMode::Apps, "Só os apps marcados");
                ui.radio_value(&mut audio.mode, AudioMode::SystemExcept, "Tudo, menos um app");
            });
            ui.radio_value(&mut audio.mode, AudioMode::System, "Todo o som do computador");
            ui.radio_value(&mut audio.mode, AudioMode::Off, "Nenhum som de apps");
            if !per_app {
                ui.colored_label(
                    YELLOW,
                    "Este Windows não separa o som por app. Atualize o Windows para usar essa opção.",
                );
            }

            match audio.mode {
                AudioMode::Apps => {
                    ui.separator();
                    // Apps marcados continuam na lista mesmo fechados.
                    let closed = audio
                        .apps
                        .iter()
                        .filter(|exe| !apps.iter().any(|a| &a.exe == *exe))
                        .map(|exe| (exe.clone(), "fechado"));
                    let rows: Vec<(String, &str)> = apps
                        .iter()
                        .map(|a| (a.exe.clone(), if a.playing { "tocando" } else { "" }))
                        .chain(closed)
                        .collect();
                    if rows.is_empty() {
                        ui.weak("Os programas aparecem aqui quando usam o som.");
                    }
                    for (exe, state) in rows {
                        ui.horizontal(|ui| {
                            let mut marked = audio.apps.contains(&exe);
                            if ui.checkbox(&mut marked, AudioApp::display_name(&exe)).changed() {
                                if marked {
                                    audio.apps.insert(exe.clone());
                                } else {
                                    audio.apps.remove(&exe);
                                }
                            }
                            if !state.is_empty() {
                                let color = if state == "tocando" { GREEN } else { Color32::GRAY };
                                ui.label(RichText::new(state).small().color(color));
                            }
                        });
                    }
                    if audio.apps.is_empty() {
                        ui.colored_label(YELLOW, "Nenhum app marcado: a transmissão fica sem som.");
                    }
                }
                AudioMode::SystemExcept => {
                    ui.separator();
                    let selected = audio
                        .except
                        .as_deref()
                        .map_or_else(|| "Escolha o app".to_owned(), AudioApp::display_name);
                    ui.horizontal(|ui| {
                        ui.label("Deixar de fora");
                        ComboBox::from_id_salt("except").selected_text(selected).show_ui(
                            ui,
                            |ui| {
                                for app in apps {
                                    ui.selectable_value(
                                        &mut audio.except,
                                        Some(app.exe.clone()),
                                        AudioApp::display_name(&app.exe),
                                    );
                                }
                            },
                        );
                    });
                    ui.weak("Útil para tirar o Discord e ninguém ouvir a própria voz.");
                }
                AudioMode::System => {
                    ui.weak("Inclui a chamada do Discord: quem assiste na call se ouve de volta.");
                }
                AudioMode::Off => {}
            }
            ui.separator();
            ui.checkbox(&mut audio.microphone, "Incluir meu microfone");
            let slider = egui::Slider::new(&mut audio.volume, 0..=MAX_VOLUME)
                .step_by(5.0)
                .suffix("%")
                .text("Volume na transmissão");
            ui.add(slider);
            ui.weak("Aumente se quem assiste ouve baixo. O som no seu computador não muda.");
        });
    }

    fn controls(&mut self, ui: &mut Ui) {
        let status = match &self.stream {
            Stream::Live(session) => Some((session.status(), session.link.clone())),
            _ => None,
        };
        let wide = vec2(ui.available_width(), 42.0);
        if let Some((status, link)) = status {
            self.live_status(ui, &status, &link);
            if ui.add_sized(wide, primary("Parar transmissão", RED)).clicked() {
                self.stop_stream();
            }
            return;
        }
        match self.stream {
            Stream::Starting | Stream::Stopping => {
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.label(if matches!(self.stream, Stream::Starting) {
                        "Preparando a transmissão…"
                    } else {
                        "Encerrando…"
                    });
                });
            }
            _ => {
                let ready = self.source.is_some();
                ui.add_enabled_ui(ready, |ui| {
                    if ui.add_sized(wide, primary("Iniciar transmissão", ACCENT)).clicked() {
                        self.start_stream();
                    }
                });
                ui.vertical_centered(|ui| {
                    ui.weak("Entre em um canal de voz: o bot avisa no chat dele.");
                });
            }
        }
    }

    fn live_status(&mut self, ui: &mut Ui, status: &Status, link: &str) {
        ui.horizontal(|ui| {
            let (color, text) = match status.phase {
                Phase::Live => (RED, "● AO VIVO"),
                Phase::Reconnecting => (YELLOW, "● Reconectando…"),
                _ => (YELLOW, "● Conectando…"),
            };
            ui.label(RichText::new(text).color(color).strong());
            let people = match status.viewers.len() {
                0 => "ninguém assistindo".to_owned(),
                1 => "1 pessoa assistindo".to_owned(),
                n => format!("{n} pessoas assistindo"),
            };
            ui.label(people).on_hover_text(status.viewers.join("\n"));
        });

        // Escala com raiz para sons baixos ficarem visíveis.
        let level = status.audio_level.clamp(0.0, 1.0).sqrt();
        let (area, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
        ui.painter().rect_filled(area, CornerRadius::same(3), BACKGROUND);
        let mut filled = area;
        filled.set_width(area.width() * level);
        ui.painter().rect_filled(filled, CornerRadius::same(3), GREEN);

        let video = &status.video;
        ui.label(
            RichText::new(format!(
                "{}×{} · {} fps · {:.1} Mbps · {}",
                video.width,
                video.height,
                video.fps,
                status.bitrate_kbps as f32 / 1000.0,
                video.encoder,
            ))
            .small()
            .weak(),
        );
        if let Some(notice) = video.notice {
            ui.colored_label(YELLOW, notice);
        }
        if !video.hardware && video.width > 0 {
            ui.colored_label(YELLOW, "Sem encoder na placa de vídeo: usando o processador.");
        }
        for problem in [&video.problem, &status.audio_problem].into_iter().flatten() {
            ui.colored_label(YELLOW, problem);
        }
        ui.horizontal(|ui| {
            if ui.button("Copiar link").clicked() {
                ui.ctx().copy_text(link.to_owned());
                self.link_copied = true;
            }
            if self.link_copied {
                ui.weak("Link copiado.");
            }
        });
    }

    fn settings(&mut self, ui: &mut Ui) {
        let idle = matches!(self.stream, Stream::Idle) && self.login.is_none();
        egui::CollapsingHeader::new("Configurações")
            .default_open(self.config.server_url.is_empty())
            .show(ui, |ui| {
                if ui
                    .add_enabled(!self.update_busy, Button::new("Verificar atualizações"))
                    .clicked()
                {
                    self.check_update();
                }
                if !self.update_status.is_empty() {
                    ui.weak(&self.update_status);
                }
                ui.add_enabled_ui(idle, |ui| {
                    ui.label("Servidor Keep");
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 95.0).max(120.0);
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut self.server_input)
                                .desired_width(width)
                                .hint_text("https://keep.exemplo.workers.dev"),
                        );
                        let entered =
                            field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Aplicar").clicked() || entered {
                            self.apply_server();
                        }
                    });
                    let mut mbps = self.config.max_bitrate_kbps as f32 / 1000.0;
                    let slider = egui::Slider::new(&mut mbps, 1.5..=20.0)
                        .step_by(0.5)
                        .suffix(" Mbps")
                        .text("Vídeo, no máximo");
                    if ui.add(slider).changed() {
                        self.config.max_bitrate_kbps = (mbps * 1000.0) as u32;
                    }
                });
                ui.separator();
                ui.checkbox(&mut self.config.discord_status, "Mostrar no status do Discord");
                ui.add_enabled(
                    self.config.discord_status,
                    egui::Checkbox::new(
                        &mut self.config.discord_watch_button,
                        "Botão \"Assistir\" no status",
                    ),
                );
                if self.config.discord_status && self.config.discord_watch_button {
                    ui.weak("Quem abrir o seu perfil consegue entrar na sala.");
                }
                ui.add_enabled(
                    idle,
                    egui::Checkbox::new(&mut self.config.list_me, "Aparecer na lista de lives"),
                );
                ui.weak("Visível a quem usa o Keep no mesmo servidor do Discord.");
                if let Some(problem) = &self.live_list.problem {
                    ui.colored_label(YELLOW, format!("Lista de lives: {problem}"));
                }
                ui.separator();
                self.shortcut_settings(ui);
                if self.account.is_some() {
                    ui.separator();
                    self.usage_settings(ui);
                }
                ui.separator();
                self.storage_settings(ui);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.weak(format!("Versão {}", env!("CARGO_PKG_VERSION")));
                    if ui.small_button("Licenças").clicked() {
                        self.open_licenses();
                    }
                });
            });
    }

    fn shortcut_settings(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(self.tray.is_some(), |ui| {
            let label = format!("{} inicia e para a transmissão", tray::HOTKEY_NAME);
            ui.checkbox(&mut self.config.hotkey, label);
            if self.hotkey == Some((true, false)) {
                ui.colored_label(YELLOW, "Outro programa já usa esse atalho.");
            }
            ui.checkbox(&mut self.config.minimize_to_tray, "Minimizar para a bandeja");
        });
    }

    /// Quanto da franquia da Cloudflare já foi usado.
    fn usage_settings(&mut self, ui: &mut Ui) {
        self.refresh_usage(false);
        ui.horizontal(|ui| {
            ui.label("Cloudflare (retransmissão)");
            if ui.add_enabled(!self.usage_busy, Button::new("Atualizar").small()).clicked() {
                self.refresh_usage(true);
            }
        });
        match &self.usage {
            None => {
                ui.weak("Consultando…");
            }
            Some((_, Err(error))) => {
                ui.colored_label(YELLOW, error);
            }
            Some((_, Ok(usage))) => relay_usage(ui, usage),
        }
    }

    /// Onde o Keep grava os arquivos dele e quanto eles ocupam.
    fn storage_settings(&mut self, ui: &mut Ui) {
        ui.label("Arquivos salvos pelo Keep");
        let dir = match keep::config::data_dir() {
            Ok(dir) => dir,
            Err(error) => {
                ui.colored_label(YELLOW, error.to_string());
                return;
            }
        };
        ui.add(egui::Label::new(RichText::new(dir.display().to_string()).small()).wrap());
        let size = self.storage_size(&dir);
        ui.horizontal(|ui| {
            ui.weak(format!("Ocupando {}", readable_size(size)));
            if ui.small_button("Abrir pasta").clicked()
                && let Err(error) = shell::open_folder(&dir)
            {
                self.error = Some(error.to_string());
            }
        });
    }
}

fn relay_usage(ui: &mut Ui, usage: &RelayUsage) {
    match (usage.state, usage.used_bytes) {
        (RelayState::Off, _) => {
            ui.weak("Este servidor não usa a retransmissão da Cloudflare.");
            return;
        }
        (RelayState::Unknown, _) | (_, None) => {
            ui.colored_label(
                YELLOW,
                "O uso não pôde ser conferido. Por segurança, a retransmissão fica desligada até lá.",
            );
            return;
        }
        (state, Some(used)) => {
            let left = usage.limit_bytes.saturating_sub(used);
            ui.label(RichText::new(format!("{} disponíveis", gigabytes(left))).strong());
            let share = used as f64 / usage.limit_bytes.max(1) as f64;
            let color = if share < 0.8 { ACCENT } else { RED };
            ui.add(egui::ProgressBar::new(share.min(1.0) as f32).fill(color).desired_height(8.0));
            ui.weak(format!(
                "{} usados de {} nos últimos {} dias",
                gigabytes(used),
                gigabytes(usage.limit_bytes),
                usage.window_days
            ));
            if state == RelayState::Blocked {
                ui.colored_label(
                    YELLOW,
                    "Limite atingido: quem estiver em rede fechada pode não conseguir assistir.",
                );
            }
        }
    }
    ui.weak("Só é usada quando a conexão direta com quem assiste não é possível.");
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

fn card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(SURFACE).corner_radius(8).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
}

fn primary(text: &str, color: Color32) -> Button<'_> {
    Button::new(RichText::new(text).size(15.0).strong().color(Color32::WHITE))
        .fill(color)
        .corner_radius(8)
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        text.chars().take(limit - 1).chain(['…']).collect()
    }
}
