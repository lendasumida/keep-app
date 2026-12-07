//! Os servidores do Discord: a lista, onde transmitir, adicionar o Keep a um deles e o
//! painel da tela principal.

use std::{
    collections::BTreeSet,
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
    server::{BOT_NOT_IN_GUILD, Guild, GuildList, KeepState, Unauthorized},
};

use super::{
    Event, KeepApp, Stream, TASK_FAILED,
    assets::{PixelAssets, PixelIcon},
    capitalize,
    widgets::{
        INK, SURFACE_ELEVATED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_text,
        cancel_button, pixel_button, pixel_button_truncated, pixel_panel,
    },
};

/// O servidor também guarda a lista por cinco minutos.
const GUILDS_REFRESH: Duration = Duration::from_secs(5 * 60);
/// Com um pedido esperando o dono, a resposta deve aparecer sem a pessoa fazer nada.
const PENDING_REFRESH: Duration = Duration::from_secs(20);
const NO_SERVER: &str = "Você ainda não está em nenhum servidor com Keep.";
const UNKNOWN_SERVER: &str =
    "Ainda não sei em qual servidor transmitir. Abra o Keep e confira a lista de servidores.";
const ADD_KEEP: &str = "Adicionar Keep a um servidor";
const OPTIONS: &str = "Opções do servidor";
const REQUEST_SENT: &str =
    "Pedido enviado. Você recebe uma mensagem no Discord quando o dono do Keep responder.";
const ALREADY_APPROVED: &str = "O Keep já está liberado neste servidor.";
/// De quanto em quanto tempo perguntar se o bot já entrou, e por quanto tempo.
const ADD_RETRY: Duration = Duration::from_secs(5);
const ADD_GIVE_UP: Duration = Duration::from_secs(120);

/// Onde dá para transmitir, sem depender da ordem em que o servidor manda.
fn approved_ids(list: &GuildList) -> BTreeSet<&str> {
    list.guilds
        .iter()
        .filter(|guild| guild.keep == KeepState::Approved)
        .map(|guild| guild.id.as_str())
        .collect()
}

/// O que o painel do servidor tem a contar, e até quando.
pub(super) enum GuildNotice {
    /// A escolha salva deixou de servir e outra entrou no lugar.
    Replaced(String),
    /// Vale enquanto o pedido desse servidor está pendente.
    Sent { guild_id: String },
    /// Vale até a próxima transmissão.
    Approved,
}

impl GuildNotice {
    fn text(&self) -> &str {
        match self {
            Self::Replaced(text) => text,
            Self::Sent { .. } => REQUEST_SENT,
            Self::Approved => ALREADY_APPROVED,
        }
    }
}

/// Em que ponto está o pedido do Keep para um servidor.
pub(super) enum Adding {
    Choosing,
    /// A pessoa foi autorizar o bot no navegador.
    Waiting {
        guild_id: String,
        since: Instant,
        last_try: Option<Instant>,
        /// O pedido em andamento; ligar o descarta.
        request: Option<Arc<AtomicBool>>,
    },
    Failed {
        guild_id: String,
        message: String,
    },
}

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

    /// Consulta de novo, com a janela à vista, enquanto houver pedido sem resposta.
    pub(super) fn step_guilds(&mut self, now: Instant) {
        if self.away {
            return;
        }
        let Some((at, Ok(list))) = &self.guilds else {
            return;
        };
        if !list.guilds.iter().any(|guild| guild.keep == KeepState::Pending) {
            return;
        }
        let due = *at + PENDING_REFRESH;
        if now < due {
            self.mailbox.context.request_repaint_after(due - now);
        } else {
            self.refresh_guilds(true);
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
                if let Some(GuildNotice::Sent { guild_id }) = &self.guild_notice
                    && !list
                        .guilds
                        .iter()
                        .any(|guild| guild.id == *guild_id && guild.keep == KeepState::Pending)
                {
                    self.guild_notice = None;
                }
                // A conexão da lista de lives vale para os servidores de quando abriu.
                if let Some((_, Ok(before))) = &self.guilds
                    && approved_ids(before) != approved_ids(&list)
                {
                    self.live_list.reset();
                }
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
        self.stop_adding();
        self.forget_owner();
        // As opções de um servidor, e o token digitado nelas, são da conta que sai.
        self.close_guild_admin();
    }

    /// Sai do painel de adicionar e descarta o pedido em andamento.
    fn stop_adding(&mut self) {
        if let Some(Adding::Waiting { request: Some(request), .. }) = self.adding.take() {
            request.store(true, Ordering::Release);
        }
    }

    fn start_adding(&mut self) {
        self.guild_notice = None;
        self.adding = Some(Adding::Choosing);
        // Um servidor ou um cargo recém-ganho pode faltar na lista guardada.
        self.reload_guilds();
    }

    /// O painel volta a mostrar onde a transmissão vai acontecer. A espera pelo bot segue.
    pub(super) fn leave_for_stream(&mut self) {
        if !matches!(self.adding, Some(Adding::Waiting { .. })) {
            self.adding = None;
        }
        if matches!(self.guild_notice, Some(GuildNotice::Approved)) {
            self.guild_notice = None;
        }
    }

    /// Abre a autorização do bot no navegador e passa a esperar por ele. Sem endereço de
    /// instalação, o que resta é perguntar ao servidor Keep.
    fn add_guild(&mut self, guild_id: String) {
        let url = match &self.guilds {
            Some((_, Ok(list))) => list
                .guilds
                .iter()
                .find(|guild| guild.id == guild_id)
                .and_then(|guild| guild.install_url.clone()),
            _ => None,
        };
        if let Some(url) = &url
            && let Err(error) = (self.system.open_url)(url)
        {
            let message = capitalize(&format!("{error:#}"));
            self.adding = Some(Adding::Failed { guild_id, message });
            return;
        }
        let since = Instant::now();
        self.adding = Some(Adding::Waiting { guild_id, since, last_try: None, request: None });
        if url.is_none() {
            self.send_guild_request(since);
        }
    }

    /// Pergunta de novo quando for a hora, ou desiste no fim do prazo.
    pub(super) fn step_adding(&mut self, now: Instant) {
        let Some(Adding::Waiting { since, last_try, request: None, .. }) = &self.adding else {
            return;
        };
        if now.saturating_duration_since(*since) >= ADD_GIVE_UP {
            self.adding_failed(BOT_NOT_IN_GUILD.to_owned());
            return;
        }
        let due = last_try.unwrap_or(*since) + ADD_RETRY;
        if now < due {
            self.mailbox.context.request_repaint_after(due - now);
        } else {
            self.send_guild_request(now);
        }
    }

    /// Um pedido por vez.
    fn send_guild_request(&mut self, now: Instant) {
        let Some(Adding::Waiting { guild_id, request: None, .. }) = &self.adding else {
            return;
        };
        let guild_id = guild_id.clone();
        let (Some(mut account), Ok(server)) = (self.account.clone(), self.server()) else {
            return;
        };
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        let sent = Arc::new(AtomicBool::new(false));
        let pending = sent.clone();
        let started = self.mailbox.spawn("request-guild", move |mailbox| {
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if pending.load(Ordering::Acquire) {
                    return Err(Unauthorized.into());
                }
                server.request_guild(&token, &guild_id)
            });
            mailbox.post(Event::GuildRequested(pending, guild_id, result, Box::new(account)));
        });
        if !started {
            self.adding_failed(TASK_FAILED.to_owned());
        } else if let Some(Adding::Waiting { last_try, request, .. }) = &mut self.adding {
            *last_try = Some(now);
            *request = Some(sent);
        }
    }

    pub(super) fn receive_guild_request(
        &mut self,
        sent: Arc<AtomicBool>,
        guild_id: String,
        result: Result<Guild>,
        account: Account,
    ) {
        let Some(Adding::Waiting { guild_id: waiting, request, .. }) = &mut self.adding else {
            return;
        };
        if *waiting != guild_id || !request.as_ref().is_some_and(|at| Arc::ptr_eq(at, &sent)) {
            return;
        }
        *request = None;
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            return;
        }
        current.adopt(account);
        let error = match result {
            Ok(guild) => {
                let notice = if guild.keep == KeepState::Approved {
                    GuildNotice::Approved
                } else {
                    GuildNotice::Sent { guild_id }
                };
                self.adding = None;
                self.notify(notice.text());
                self.guild_notice = Some(notice);
                // Uma consulta começada antes do pedido traria a situação antiga.
                if let Some(older) = self.guilds_request.take() {
                    older.store(true, Ordering::Release);
                }
                self.refresh_guilds(true);
                return;
            }
            Err(error) => error,
        };
        if error.to_string() == BOT_NOT_IN_GUILD {
            return;
        }
        let expired = error.downcast_ref::<Unauthorized>().is_some();
        let message = capitalize(&format!("{error:#}"));
        // No ar a conta fica, como na consulta da lista.
        if !expired || !matches!(self.stream, Stream::Idle) {
            self.adding_failed(message);
        } else if self.log_out() {
            self.fail(message);
        }
    }

    /// Para a espera e deixa a frase com o botão de tentar de novo.
    fn adding_failed(&mut self, message: String) {
        let Some(Adding::Waiting { guild_id, .. }) = &self.adding else {
            return;
        };
        let guild_id = guild_id.clone();
        self.notify(&message);
        self.adding = Some(Adding::Failed { guild_id, message });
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
            self.guild_notice = Some(GuildNotice::Replaced(notice));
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

    /// Em qual servidor transmitir, ou o pedido do Keep para mais um.
    pub(super) fn guild_section(&mut self, ui: &mut Ui) {
        self.refresh_guilds(false);
        self.settle_guild();
        let assets = Arc::clone(&self.assets);
        let title = if self.adding.is_some() { "ADICIONAR KEEP" } else { "SERVIDOR" };
        pixel_panel(ui, &assets, Some(PixelIcon::Discord), title, None, |ui| {
            if self.adding.is_some() {
                self.adding_steps(ui);
                return;
            }
            let (mut add, mut options, mut reload) = (false, false, false);
            match &self.guilds {
                Some((_, Ok(list))) if self.streamable_guilds().is_empty() => {
                    let admin = list.guilds.iter().any(|guild| guild.is_admin);
                    ui.label(body_text(NO_SERVER, 13.0, TEXT_PRIMARY));
                    for guild in list.guilds.iter().filter(|guild| guild.keep == KeepState::Pending)
                    {
                        let waiting = format!("Aguardando aprovação: {}", guild.name);
                        ui.label(body_text(waiting, 12.5, YELLOW));
                    }
                    if admin {
                        add = small_button(ui, &assets, None, ADD_KEEP);
                    } else {
                        let ask = "Peça a um admin do seu servidor para adicionar o Keep.";
                        ui.label(body_text(ask, 12.5, TEXT_SECONDARY));
                    }
                    if self.guilds_request.is_some() {
                        ui.spinner();
                    } else {
                        reload = small_button(ui, &assets, Some(PixelIcon::Refresh), "Atualizar");
                    }
                }
                Some((_, Ok(_))) => {
                    self.guild_picker(ui);
                    if self.current_guild().is_some_and(|guild| guild.is_admin) {
                        options = small_button(ui, &assets, Some(PixelIcon::Gear), OPTIONS);
                    }
                }
                Some((_, Err(error))) => {
                    ui.colored_label(YELLOW, error);
                    if self.guilds_request.is_some() {
                        ui.spinner();
                    } else if small_button(ui, &assets, Some(PixelIcon::Refresh), "Tentar de novo")
                    {
                        self.refresh_guilds(true);
                    }
                }
                None => {
                    ui.label(body_text("Consultando os servidores…", 12.5, TEXT_MUTED));
                }
            }
            if add {
                self.start_adding();
            }
            if reload {
                self.refresh_guilds(true);
            }
            if options && let Some(id) = self.current_guild().map(|guild| guild.id.clone()) {
                self.open_guild_admin(id);
            }
            if let Some(notice) = &self.guild_notice {
                ui.colored_label(YELLOW, notice.text());
            }
        });
    }

    /// O conteúdo do painel enquanto o Keep está sendo adicionado.
    fn adding_steps(&mut self, ui: &mut Ui) {
        let assets = Arc::clone(&self.assets);
        let list = match &self.guilds {
            Some((_, Ok(list))) => list.guilds.as_slice(),
            _ => &[],
        };
        let name = |id: &str| {
            let found = list.iter().find(|guild| guild.id == id);
            found.map_or_else(String::new, |guild| guild.name.clone())
        };
        let (mut add, mut ask, mut options) = (None, false, None);
        match &self.adding {
            Some(Adding::Choosing) => {
                let mut any = false;
                // Só os que desenham algo: um bloco vazio ainda ocupa o espaçamento.
                let listed = list.iter().filter(|guild| {
                    guild.is_admin
                        && match guild.keep {
                            KeepState::Pending => true,
                            KeepState::None | KeepState::Rejected => guild.install_url.is_some(),
                            _ => false,
                        }
                });
                for guild in listed {
                    any = true;
                    // Dois servidores podem ter o mesmo nome.
                    ui.push_id(&guild.id, |ui| match guild.keep {
                        KeepState::Pending => {
                            ui.label(body_text(&guild.name, 13.0, TEXT_PRIMARY));
                            ui.label(body_text("Aguardando aprovação", 12.0, TEXT_MUTED));
                            if small_button(ui, &assets, Some(PixelIcon::Gear), OPTIONS) {
                                options = Some(guild.id.clone());
                            }
                        }
                        _ => {
                            if name_button(ui, &assets, &guild.name) {
                                add = Some(guild.id.clone());
                            }
                        }
                    });
                }
                if !any {
                    let none = "Não há servidor seu para adicionar o Keep.";
                    ui.label(body_text(none, 12.5, TEXT_SECONDARY));
                }
            }
            Some(Adding::Waiting { guild_id, request, .. }) => {
                ui.label(body_text(name(guild_id), 13.0, TEXT_PRIMARY));
                let next = "Autorize o bot no navegador e volte aqui.";
                ui.label(body_text(next, 12.5, TEXT_SECONDARY));
                ui.add_enabled_ui(request.is_none(), |ui| {
                    ask = small_button(ui, &assets, None, "Já autorizei");
                });
                if request.is_some() {
                    ui.spinner();
                }
            }
            Some(Adding::Failed { guild_id, message }) => {
                ui.label(body_text(name(guild_id), 13.0, TEXT_PRIMARY));
                ui.colored_label(YELLOW, message);
                if small_button(ui, &assets, Some(PixelIcon::Refresh), "Tentar de novo") {
                    add = Some(guild_id.clone());
                }
            }
            None => {}
        }
        if cancel_button(ui, &assets, vec2(150.0, 28.0)).clicked() {
            self.stop_adding();
        } else if let Some(id) = add {
            self.add_guild(id);
        } else if ask {
            self.send_guild_request(Instant::now());
        } else if let Some(id) = options {
            self.open_guild_admin(id);
        }
    }

    fn guild_picker(&mut self, ui: &mut Ui) {
        let idle = matches!(self.stream, Stream::Idle);
        let current = self.current_guild().map(|guild| guild.id.clone());
        let name = self
            .current_guild()
            .map_or_else(|| "Servidor indisponível".to_owned(), |guild| guild.name.clone());
        let mut chosen = None;
        let mut add = false;
        let admin =
            matches!(&self.guilds, Some((_, Ok(list))) if list.guilds.iter().any(|g| g.is_admin));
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
                    // Sem limite, um nome comprido alargaria a lista para fora da janela.
                    ui.set_max_width(width);
                    for guild in self.streamable_guilds() {
                        let selected = current.as_ref() == Some(&guild.id);
                        // Dois servidores podem ter o mesmo nome.
                        ui.push_id(&guild.id, |ui| {
                            let item = egui::Button::selectable(selected, &guild.name).truncate();
                            if ui.add(item).on_hover_ui(|ui| full_name(ui, &guild.name)).clicked() {
                                chosen = Some(guild.id.clone());
                            }
                        });
                    }
                    if admin {
                        ui.separator();
                        let item = format!("+ {ADD_KEEP}");
                        add = ui.add(egui::Button::selectable(false, item)).clicked();
                    }
                });
        });
        if let Some(id) = chosen.filter(|_| idle) {
            self.config.guild_id = Some(id);
            self.guild_notice = None;
        }
        if add && idle {
            self.start_adding();
        }
        if !idle {
            ui.label(body_text("Pare a transmissão para trocar de servidor.", 12.0, TEXT_MUTED));
        }
    }
}

/// Os botões do painel do servidor.
fn small_button(ui: &mut Ui, assets: &PixelAssets, icon: Option<PixelIcon>, text: &str) -> bool {
    let size = vec2(150.0, 28.0);
    pixel_button(ui, assets, icon, text, SURFACE_ELEVATED, INK, size).clicked()
}

/// A dica de um item da lista, estreita o bastante para a janela.
fn full_name(ui: &mut Ui, name: &str) {
    ui.set_max_width(280.0);
    ui.label(name);
}

/// O botão de um servidor, cujo nome pode ter até 100 caracteres.
fn name_button(ui: &mut Ui, assets: &PixelAssets, name: &str) -> bool {
    let size = vec2(150.0, 28.0);
    pixel_button_truncated(ui, assets, name, SURFACE_ELEVATED, INK, size).clicked()
}
