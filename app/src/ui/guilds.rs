//! Os servidores do Discord: a lista, onde transmitir e o painel da tela principal.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui::{self, ComboBox, Ui, vec2};
use keep::{
    account::Account,
    lives::Live,
    server::{Guild, GuildList, KeepState, Unauthorized},
};

use super::{
    Event, KeepApp, Stream, TASK_FAILED,
    assets::PixelIcon,
    capitalize,
    widgets::{
        INK, SURFACE_ELEVATED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_text,
        pixel_button, pixel_panel,
    },
};

/// O servidor também guarda a lista por cinco minutos.
const GUILDS_REFRESH: Duration = Duration::from_secs(5 * 60);
const NO_SERVER: &str = "Você ainda não está em nenhum servidor com Keep.";
const UNKNOWN_SERVER: &str =
    "Ainda não sei em qual servidor transmitir. Abra o Keep e confira a lista de servidores.";

impl KeepApp {
    /// Consulta os servidores da conta, se a lista estiver velha ou se for pedido.
    pub(super) fn refresh_guilds(&mut self, force: bool) {
        let fresh = self.guilds.as_ref().is_some_and(|(at, _)| at.elapsed() < GUILDS_REFRESH);
        if self.guilds_request.is_some() || (fresh && !force) || self.login.is_some() {
            return;
        }
        let (Some(mut account), Ok(server)) = (self.account.clone(), self.server()) else {
            return;
        };
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        let request = Arc::new(AtomicBool::new(false));
        let pending = request.clone();
        if self.mailbox.spawn("guilds", move |mailbox| {
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if pending.load(Ordering::Acquire) {
                    return Err(Unauthorized.into());
                }
                server.guilds(&token)
            });
            mailbox.post(Event::Guilds(pending, result, Box::new(account)));
        }) {
            self.guilds_request = Some(request);
        } else {
            self.guilds_failed(TASK_FAILED.to_owned());
        }
    }

    /// Uma lista boa continua valendo até o próximo intervalo; sem ela, o erro aparece.
    fn guilds_failed(&mut self, error: String) {
        if let Some((at, Ok(_))) = &mut self.guilds {
            log::warn!("lista de servidores não atualizada: {error}");
            *at = Instant::now();
        } else {
            self.guilds = Some((Instant::now(), Err(error)));
        }
    }

    pub(super) fn receive_guilds(
        &mut self,
        request: Arc<AtomicBool>,
        result: Result<GuildList>,
        account: Account,
    ) {
        if !self.guilds_request.as_ref().is_some_and(|current| Arc::ptr_eq(current, &request)) {
            return;
        }
        self.guilds_request = None;
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            return;
        }
        current.adopt(account);
        let error = match result {
            Ok(list) => {
                self.guilds = Some((Instant::now(), Ok(list)));
                return;
            }
            Err(error) => error,
        };
        let expired = error.downcast_ref::<Unauthorized>().is_some();
        let message = capitalize(&format!("{error:#}"));
        if !expired {
            self.guilds_failed(message);
        } else if !matches!(self.stream, Stream::Idle) {
            // No ar a conta fica: sair tiraria da tela o botão de parar.
            self.guilds = Some((Instant::now(), Err(message)));
        } else if self.log_out() {
            self.fail(message);
        }
    }

    /// Larga a lista e a consulta em andamento, que são de uma conta só.
    pub(super) fn forget_guilds(&mut self) {
        if let Some(request) = self.guilds_request.take() {
            request.store(true, Ordering::Release);
        }
        self.guilds = None;
        self.guild_notice = None;
    }

    /// Os servidores onde dá para transmitir.
    pub(super) fn streamable_guilds(&self) -> Vec<&Guild> {
        let Some((_, Ok(list))) = &self.guilds else {
            return Vec::new();
        };
        list.guilds.iter().filter(|guild| guild.keep == KeepState::Approved).collect()
    }

    /// O servidor escolhido ou, com a transmissão parada, o primeiro da lista no lugar de
    /// uma escolha que não está nela.
    pub(super) fn current_guild(&self) -> Option<&Guild> {
        let guilds = self.streamable_guilds();
        let saved = self.config.guild_id.as_deref();
        let chosen = guilds.iter().find(|guild| Some(guild.id.as_str()) == saved).copied();
        chosen.or_else(|| guilds.first().copied().filter(|_| matches!(self.stream, Stream::Idle)))
    }

    /// Grava a escolha que a lista impõe e avisa se ela trocou a da pessoa. No ar nada
    /// muda, e uma lista que falhou ou veio sem servidores não apaga a escolha.
    pub(super) fn settle_guild(&mut self) {
        if !matches!(self.stream, Stream::Idle) {
            return;
        }
        let Some(guild) = self.current_guild() else {
            return;
        };
        if self.config.guild_id.as_ref() == Some(&guild.id) {
            return;
        }
        let (id, name) = (guild.id.clone(), guild.name.clone());
        if self.config.guild_id.replace(id).is_some() {
            let notice = format!("O servidor escolhido não está mais disponível; usando {name}.");
            self.notify(&notice);
            self.guild_notice = Some(notice);
        }
    }

    /// Onde a próxima transmissão acontece. Sem a lista, vale a escolha salva: o servidor
    /// Keep confere se ela ainda serve.
    pub(super) fn start_guild(&self) -> Option<String> {
        match &self.guilds {
            Some((_, Ok(_))) => self.current_guild().map(|guild| guild.id.clone()),
            _ => self.config.guild_id.clone().filter(|id| !id.is_empty()),
        }
    }

    /// Como [`Self::start_guild`], dizendo por que não há onde transmitir.
    pub(super) fn guild_to_stream(&mut self) -> Result<String, &'static str> {
        self.settle_guild();
        if let Some(id) = self.start_guild() {
            return Ok(id);
        }
        if matches!(self.guilds, Some((_, Ok(_)))) {
            // Na bandeja ninguém desenha o painel, que é quem renova a lista.
            self.refresh_guilds(false);
            return Err(NO_SERVER);
        }
        self.refresh_guilds(true);
        Err(UNKNOWN_SERVER)
    }

    /// O nome do servidor de uma live, para quem tem mais de um.
    pub(super) fn live_server(&self, live: &Live) -> Option<String> {
        let guilds = self.streamable_guilds();
        if guilds.len() < 2 {
            return None;
        }
        let id = live.guild_id.as_deref()?;
        guilds.iter().find(|guild| guild.id == id).map(|guild| guild.name.clone())
    }

    /// Em qual servidor transmitir.
    pub(super) fn guild_section(&mut self, ui: &mut Ui) {
        self.refresh_guilds(false);
        self.settle_guild();
        let assets = Arc::clone(&self.assets);
        pixel_panel(ui, &assets, Some(PixelIcon::Discord), "SERVIDOR", None, |ui| {
            match &self.guilds {
                Some((_, Ok(list))) if self.streamable_guilds().is_empty() => {
                    let admin = list.guilds.iter().any(|guild| guild.is_admin);
                    ui.label(body_text(NO_SERVER, 13.0, TEXT_PRIMARY));
                    let next = if admin {
                        "Você é admin de um servidor e pode adicionar o Keep a ele."
                    } else {
                        "Peça a um admin do seu servidor para adicionar o Keep."
                    };
                    ui.label(body_text(next, 12.5, TEXT_SECONDARY));
                }
                Some((_, Ok(_))) => self.guild_picker(ui),
                Some((_, Err(error))) => {
                    ui.colored_label(YELLOW, error);
                    if self.guilds_request.is_some() {
                        ui.spinner();
                    } else if pixel_button(
                        ui,
                        &self.assets,
                        Some(PixelIcon::Refresh),
                        "Tentar de novo",
                        SURFACE_ELEVATED,
                        INK,
                        vec2(150.0, 28.0),
                    )
                    .clicked()
                    {
                        self.refresh_guilds(true);
                    }
                }
                None => {
                    ui.label(body_text("Consultando os servidores…", 12.5, TEXT_MUTED));
                }
            }
        });
    }

    fn guild_picker(&mut self, ui: &mut Ui) {
        let idle = matches!(self.stream, Stream::Idle);
        let current = self.current_guild().map(|guild| guild.id.clone());
        let name = self
            .current_guild()
            .map_or_else(|| "Servidor indisponível".to_owned(), |guild| guild.name.clone());
        let mut chosen = None;
        ui.add_enabled_ui(idle, |ui| {
            let width = ui.available_width();
            ui.set_max_width(width);
            ComboBox::from_id_salt("guild")
                .width(width)
                .height(340.0)
                .truncate()
                .selected_text(name)
                .show_ui(ui, |ui| {
                    // A lista aberta é outra área, que não se desabilita com o seletor.
                    if !idle {
                        ui.close();
                        return;
                    }
                    for guild in self.streamable_guilds() {
                        let selected = current.as_ref() == Some(&guild.id);
                        // Dois servidores podem ter o mesmo nome.
                        ui.push_id(&guild.id, |ui| {
                            if ui.add(egui::Button::selectable(selected, &guild.name)).clicked() {
                                chosen = Some(guild.id.clone());
                            }
                        });
                    }
                });
        });
        if let Some(id) = chosen.filter(|_| idle) {
            self.config.guild_id = Some(id);
            self.guild_notice = None;
        }
        if !idle {
            ui.label(body_text("Pare a transmissão para trocar de servidor.", 12.0, TEXT_MUTED));
        }
        if let Some(notice) = &self.guild_notice {
            ui.colored_label(YELLOW, notice);
        }
    }
}
