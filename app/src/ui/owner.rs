//! A área do dono do Keep, nas Configurações: os servidores cadastrados e o que decidir
//! sobre cada um. As mesmas regras do servidor Keep valem aqui: só um pedido pendente é
//! aprovado ou recusado, e só um bloqueado é desbloqueado.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use eframe::egui::{self, Align, Layout, Ui, vec2};
use keep::{
    account::Account,
    server::{Decision, Guild, KeepState, TurnSource, Unauthorized},
    shell,
};

use super::{
    Event, KeepApp, Screen, Stream, TASK_FAILED,
    assets::{PixelAssets, PixelIcon},
    capitalize,
    guild_admin::CONFIRM_AFTER,
    widgets::{
        INK, SURFACE_ELEVATED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_text,
        fold_row, pixel_button, pixel_icon_button, pixel_text,
    },
};

const MOVED_ON: &str = "Este servidor já tinha mudado de situação.";
const REJECT_WARNING: &str = "O bot sai do servidor. Dá para pedir de novo depois de 7 dias.";
const BLOCK_WARNING: &str =
    "O bot sai do servidor, que não pode pedir o Keep enquanto estiver bloqueado.";
const LEGACY_WARNING: &str = "Este servidor veio com a sua retransmissão. Bloquear tira esse \
                              direito para sempre: desbloquear não devolve.";
const OWN_WARNING: &str = "A conta Cloudflare dele é desconectada.";
const AFTER_UNBLOCK: &str = "Desbloqueado, o servidor pode pedir o Keep de novo depois de 7 dias.";

/// O botão apertado: o servidor e a decisão.
type Pressed = (String, Decision);
/// A altura do aviso de um servidor.
type Warned = (String, f32);

/// O que a área do dono tem em andamento. A lista fica em `KeepApp::owner_guilds`.
#[derive(Default)]
pub(super) struct OwnerArea {
    /// A lista já foi pedida desde que as Configurações foram abertas.
    pub(super) asked: bool,
    pub(super) request: Option<Arc<AtomicBool>>,
    /// Uma decisão por vez, com o servidor dela.
    pub(super) deciding: Option<(Arc<AtomicBool>, String, Decision)>,
    /// A decisão que espera o segundo clique, e desde quando.
    confirm: Option<(String, Decision, f64)>,
    /// A altura do aviso de cada servidor que já o mostrou. O espaço continua reservado
    /// quando a confirmação passa a outro, para os botões dele não saírem do lugar.
    warned: Vec<Warned>,
    list_error: Option<String>,
    /// Por que a última decisão não valeu, e de qual servidor ela era.
    decision_error: Option<(String, String)>,
}

impl KeepApp {
    /// Pede a lista uma vez a cada abertura das Configurações; uma falha fica na tela até a
    /// pessoa pedir de novo.
    fn refresh_owner_guilds(&mut self) {
        if self.owner.asked || self.owner.request.is_some() || self.login.is_some() {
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
        self.owner.asked = true;
        if self.mailbox.spawn("owner-guilds", move |mailbox| {
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if pending.load(Ordering::Acquire) {
                    return Err(Unauthorized.into());
                }
                server.owner_guilds(&token)
            });
            mailbox.post(Event::OwnerGuilds(pending, result, Box::new(account)));
        }) {
            self.owner.request = Some(request);
        } else {
            self.owner_list_failed(TASK_FAILED.to_owned());
        }
    }

    /// Consulta de novo, sem deixar uma consulta mais antiga responder no lugar.
    fn reload_owner_guilds(&mut self) {
        if let Some(older) = self.owner.request.take() {
            older.store(true, Ordering::Release);
        }
        self.owner.asked = false;
        self.refresh_owner_guilds();
    }

    /// Uma lista boa continua na tela, com o motivo em cima dela.
    fn owner_list_failed(&mut self, error: String) {
        if matches!(self.owner_guilds, Some(Ok(_))) {
            self.owner.list_error = Some(error);
        } else {
            self.owner_guilds = Some(Err(error));
        }
    }

    pub(super) fn receive_owner_guilds(
        &mut self,
        request: Arc<AtomicBool>,
        result: Result<Vec<Guild>>,
        account: Account,
    ) {
        if !self.owner.request.as_ref().is_some_and(|current| Arc::ptr_eq(current, &request)) {
            return;
        }
        self.owner.request = None;
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            return;
        }
        current.adopt(account);
        match result {
            Ok(guilds) => {
                self.owner.list_error = None;
                // A situação pode ter mudado entre um clique e o outro.
                self.owner.confirm = None;
                self.owner.warned.clear();
                self.owner_guilds = Some(Ok(guilds));
            }
            Err(error) => {
                if let Some(message) = self.owner_error(&error) {
                    self.owner_list_failed(message);
                }
            }
        }
    }

    /// A frase da falha, ou `None` se a sessão expirou e a conta já saiu.
    fn owner_error(&mut self, error: &anyhow::Error) -> Option<String> {
        let message = capitalize(&format!("{error:#}"));
        // No ar a conta fica: sair tiraria da tela o botão de parar.
        if error.downcast_ref::<Unauthorized>().is_some() && matches!(self.stream, Stream::Idle) {
            if self.log_out() {
                self.fail(message);
            }
            return None;
        }
        Some(message)
    }

    fn decide(&mut self, guild_id: String, decision: Decision) {
        if self.owner.deciding.is_some() || self.login.is_some() {
            return;
        }
        let (Some(mut account), Ok(server)) = (self.account.clone(), self.server()) else {
            return;
        };
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        self.owner.confirm = None;
        self.owner.decision_error = None;
        let request = Arc::new(AtomicBool::new(false));
        let pending = request.clone();
        let id = guild_id.clone();
        if self.mailbox.spawn("owner-decide", move |mailbox| {
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if pending.load(Ordering::Acquire) {
                    return Err(Unauthorized.into());
                }
                server.decide(&token, &id, decision)
            });
            mailbox.post(Event::Decided(pending, result, Box::new(account)));
        }) {
            self.owner.deciding = Some((request, guild_id, decision));
        } else {
            self.owner.decision_error = Some((guild_id, TASK_FAILED.to_owned()));
        }
    }

    pub(super) fn receive_decision(
        &mut self,
        request: Arc<AtomicBool>,
        result: Result<Guild>,
        account: Account,
    ) {
        let waited = self.owner.deciding.as_ref();
        if !waited.is_some_and(|(current, ..)| Arc::ptr_eq(current, &request)) {
            return;
        }
        let Some((_, guild_id, decision)) = self.owner.deciding.take() else {
            return;
        };
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            return;
        }
        current.adopt(account);
        match result {
            Ok(guild) => {
                // O servidor Keep devolve sem mudar o que a decisão já não alcança.
                let expected = match decision {
                    Decision::Approve => KeepState::Approved,
                    Decision::Reject | Decision::Unblock => KeepState::Rejected,
                    Decision::Block => KeepState::Blocked,
                };
                if guild.keep != expected {
                    self.owner.decision_error = Some((guild_id, MOVED_ON.to_owned()));
                }
                if let Some(Ok(guilds)) = &mut self.owner_guilds
                    && let Some(slot) = guilds.iter_mut().find(|slot| slot.id == guild.id)
                {
                    *slot = guild;
                }
            }
            Err(error) => {
                let Some(message) = self.owner_error(&error) else {
                    return;
                };
                self.owner.decision_error = Some((guild_id, message));
            }
        }
        // Também depois de uma falha: o pedido pode ter chegado ao servidor Keep.
        self.reload_owner_guilds();
        self.reload_guilds();
    }

    /// Larga o que é de uma conta só.
    pub(super) fn forget_owner(&mut self) {
        let area = std::mem::take(&mut self.owner);
        if let Some(request) = area.request {
            request.store(true, Ordering::Release);
        }
        if let Some((request, ..)) = area.deciding {
            request.store(true, Ordering::Release);
        }
        self.owner_guilds = None;
    }

    /// Fora das Configurações, a próxima abertura consulta de novo, sem confirmação armada
    /// nem a recusa da última decisão.
    pub(super) fn leave_owner_area_if_away(&mut self) {
        if self.screen != Screen::Settings {
            self.owner.asked = false;
            self.owner.confirm = None;
            self.owner.warned.clear();
            self.owner.decision_error = None;
        }
    }

    /// A linha dos servidores, dentro da parte do dono. A lista é pedida com ela fechada,
    /// para o resumo contar os pedidos.
    pub(super) fn owner_settings(&mut self, ui: &mut Ui) {
        // De saída, as Configurações ainda são desenhadas por um instante: nada é pedido.
        if self.screen == Screen::Settings {
            self.refresh_owner_guilds();
        }
        let pending = match &self.owner_guilds {
            Some(Ok(guilds)) => {
                guilds.iter().filter(|guild| guild.keep == KeepState::Pending).count()
            }
            _ => 0,
        };
        let summary = match pending {
            0 => None,
            1 => Some("1 pedido".to_owned()),
            n => Some(format!("{n} pedidos")),
        };
        let summary = summary.as_deref().map(|text| (text, YELLOW));
        let assets = Arc::clone(&self.assets);
        let (mut refresh, mut click, mut warned) = (false, None, None);
        fold_row(ui, "owner-guilds", "Servidores do Keep", summary, |ui| {
            ui.horizontal(|ui| {
                ui.label(body_text("Quem pode usar o seu Keep", 13.0, TEXT_SECONDARY));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let hint = "Consultar os servidores de novo";
                    refresh =
                        pixel_icon_button(ui, &assets, PixelIcon::Refresh, hint, false).clicked();
                    if self.owner.request.is_some() || self.owner.deciding.is_some() {
                        ui.spinner();
                    }
                });
            });
            if let Some(error) = &self.owner.list_error {
                ui.colored_label(YELLOW, error);
            }
            match &self.owner_guilds {
                None => {
                    ui.label(body_text("Consultando os servidores…", 12.5, TEXT_MUTED));
                }
                Some(Err(error)) => {
                    ui.colored_label(YELLOW, error);
                    refresh |= button(ui, &assets, "Tentar de novo");
                }
                Some(Ok(guilds)) => {
                    (click, warned) = groups(ui, &assets, guilds, &self.owner);
                }
            }
        });
        if let Some((id, height)) = warned {
            self.owner.warned.retain(|(other, _)| *other != id);
            self.owner.warned.push((id, height));
        }
        if refresh {
            // Sem lista, volta a "Consultando" em vez de deixar o erro antigo.
            if matches!(self.owner_guilds, Some(Err(_))) {
                self.owner_guilds = None;
            }
            self.owner.list_error = None;
            self.owner.decision_error = None;
            self.reload_owner_guilds();
        }
        let Some((id, decision)) = click else {
            return;
        };
        // Recusar e bloquear tiram o bot do servidor: pedem um segundo clique.
        if matches!(decision, Decision::Reject | Decision::Block) {
            let now = ui.input(|input| input.time);
            match &self.owner.confirm {
                Some((armed, what, asked)) if *armed == id && *what == decision => {
                    if now - asked < CONFIRM_AFTER {
                        return;
                    }
                }
                _ => {
                    self.owner.confirm = Some((id, decision, now));
                    return;
                }
            }
        }
        self.decide(id, decision);
    }
}

/// Os servidores por situação; devolve o botão apertado e a altura do aviso à mostra.
fn groups(
    ui: &mut Ui,
    assets: &PixelAssets,
    guilds: &[Guild],
    area: &OwnerArea,
) -> (Option<Pressed>, Option<Warned>) {
    // A recusa de um servidor que saiu da lista não pode sumir junto.
    if let Some((id, error)) = &area.decision_error
        && !guilds.iter().any(|guild| guild.id == *id)
    {
        ui.colored_label(YELLOW, error);
    }
    let (mut click, mut warned) = (None, None);
    for (state, title) in [
        (KeepState::Pending, "Pendentes"),
        (KeepState::Approved, "Liberados"),
        (KeepState::Rejected, "Recusados"),
        (KeepState::Blocked, "Bloqueados"),
    ] {
        let mut found = guilds.iter().filter(|guild| guild.keep == state).peekable();
        // Os pedidos aparecem sempre: é por eles que o dono abre este painel.
        if found.peek().is_none() && state != KeepState::Pending {
            continue;
        }
        ui.separator();
        ui.label(pixel_text(title, 13.0, TEXT_SECONDARY));
        if found.peek().is_none() {
            ui.label(body_text("Nenhum pedido pendente.", 12.5, TEXT_MUTED));
        }
        if state == KeepState::Blocked {
            ui.label(body_text(AFTER_UNBLOCK, 12.0, TEXT_MUTED));
        }
        for guild in found {
            // Dois servidores podem ter o mesmo nome, e todos têm os mesmos botões.
            ui.push_id(&guild.id, |ui| {
                let (decision, height) = server(ui, assets, guild, area);
                if let Some(decision) = decision {
                    click = Some((guild.id.clone(), decision));
                }
                if let Some(height) = height {
                    warned = Some((guild.id.clone(), height));
                }
            });
        }
    }
    (click, warned)
}

/// Menos que isto, o botão de confirmar cairia para a linha de baixo, fugindo do clique:
/// os botões ficam um embaixo do outro.
const SIDE_BY_SIDE: f32 = 400.0;

fn server(
    ui: &mut Ui,
    assets: &PixelAssets,
    guild: &Guild,
    area: &OwnerArea,
) -> (Option<Decision>, Option<f32>) {
    // Um servidor configurado antes do cadastro pode ainda não ter nome.
    let name =
        if guild.name.is_empty() { format!("Servidor {}", guild.id) } else { guild.name.clone() };
    ui.add(egui::Label::new(body_text(name, 13.5, TEXT_PRIMARY)).truncate());
    if guild.keep == KeepState::Pending {
        ui.label(body_text(request_line(guild), 12.0, TEXT_MUTED));
    }
    if guild.bot_missing && matches!(guild.keep, KeepState::Pending | KeepState::Approved) {
        ui.label(body_text("O bot saiu", 12.0, YELLOW));
    }
    let decisions: &[(Decision, &str)] = match guild.keep {
        KeepState::Pending => &[(Decision::Approve, "Aprovar"), (Decision::Reject, "Recusar")],
        KeepState::Approved | KeepState::Rejected => &[(Decision::Block, "Bloquear")],
        KeepState::Blocked => &[(Decision::Unblock, "Desbloquear")],
        KeepState::None => &[],
    };
    let armed = area.confirm.as_ref().filter(|(id, ..)| *id == guild.id).map(|(_, what, _)| *what);
    let mut clicked = None;
    ui.add_enabled_ui(area.deciding.is_none(), |ui| {
        let stacked = ui.available_width() < SIDE_BY_SIDE;
        let mut buttons = |ui: &mut Ui| {
            for (decision, label) in decisions {
                let confirming = armed == Some(*decision);
                let text = if confirming { "Clique de novo para confirmar" } else { label };
                if button(ui, assets, text) {
                    clicked = Some(*decision);
                }
            }
        };
        if stacked {
            ui.vertical(&mut buttons);
        } else {
            ui.horizontal_wrapped(&mut buttons);
        }
    });
    // Abaixo dos botões, para eles não saírem do lugar entre um clique e o outro.
    let mut height = None;
    if let Some(decision) = armed {
        let shown = ui.scope(|ui| warning(ui, guild, decision));
        height = Some(shown.response.rect.height());
    } else if let Some((_, reserved)) = area.warned.iter().find(|(id, _)| *id == guild.id) {
        ui.allocate_space(vec2(0.0, *reserved));
    }
    if let Some((id, error)) = &area.decision_error
        && *id == guild.id
    {
        ui.colored_label(YELLOW, error);
    }
    (clicked, height)
}

/// O que se perde ao confirmar.
fn warning(ui: &mut Ui, guild: &Guild, decision: Decision) {
    if decision == Decision::Reject {
        ui.colored_label(YELLOW, REJECT_WARNING);
        return;
    }
    ui.colored_label(YELLOW, BLOCK_WARNING);
    if guild.legacy {
        ui.colored_label(YELLOW, LEGACY_WARNING);
    }
    if guild.turn == TurnSource::Own {
        ui.colored_label(YELLOW, OWN_WARNING);
    }
}

/// Quem pediu (só o id é conhecido) e quando.
fn request_line(guild: &Guild) -> String {
    let who = guild.requested_by.as_deref().unwrap_or("alguém");
    match guild.requested_at.and_then(shell::local_time) {
        Some(when) => format!("Pedido por {who} em {when}"),
        None => format!("Pedido por {who}"),
    }
}

fn button(ui: &mut Ui, assets: &PixelAssets, text: &str) -> bool {
    pixel_button(ui, assets, None, text, SURFACE_ELEVATED, INK, vec2(110.0, 28.0)).clicked()
}
