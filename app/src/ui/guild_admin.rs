//! As opções de um servidor, para os admins dele: canal de aviso, retransmissão pela
//! Cloudflare e a remoção do Keep.
//!
//! O token da Cloudflare só existe no campo, enquanto é digitado, e em `held`, enquanto o
//! pedido está em andamento ou falta escolher a conta. Ele nunca vai para o registro.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use eframe::egui::{self, ComboBox, TextEdit, Ui, text_edit::TextEditState, vec2};
use keep::{
    account::Account,
    server::{
        Channel, CloudflareRefused, Guild, GuildUsage, KeepState, RelayReport, TurnSource,
        Unauthorized,
    },
};

use super::{
    Event, KeepApp, Screen, Stream, TASK_FAILED,
    assets::{PixelAssets, PixelIcon},
    capitalize,
    settings::{relay_report, relay_usage},
    widgets::{
        GREEN, INK, SURFACE_ELEVATED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, YELLOW, body_text,
        cancel_button, help, pixel_button, pixel_fader, section,
    },
};

const REPORT_DAYS: u32 = 31;
const TOKEN_FIELD: &str = "cloudflare-token";
const WHY_CLOUDFLARE: &str = "Isso deixa as lives funcionarem em qualquer rede, usando a cota \
                              gratuita de 1 TB por mês da conta do seu servidor.";
const TOKEN_HELP: &str = "Conta nova: antes, ative o Realtime no painel da Cloudflare. \
                          Ela pede um cartão de crédito, mas só cobra acima de 1 TB por mês, e o \
                          Keep desliga a retransmissão no limite escolhido (750 GB de início). \
                          Depois, o botão abre a página do token com as permissões necessárias já \
                          marcadas: não precisa mudar nada. Se ela pedir, escolha a conta, avance \
                          até criar o token, copie e cole aqui.";
const CHANNEL_SAVED: &str = "Canal salvo. O bot mandou uma mensagem de teste lá.";
const RELAY_LOST: &str = "Este servidor usa a retransmissão do dono do Keep. Ao remover, ele a \
                          perde para sempre: adicionar o Keep de novo não a devolve.";
const ACCOUNT_REFUSED: &str = "A Cloudflare não aceitou essa conta.";
const CONFIRM_TEXT: &str = "Clique de novo para confirmar";
const TOKEN_LOST: &str = "Vai ser preciso colar um token de novo. Sem isso, só há conexão direta.";
/// Em segundos: um segundo clique antes disso é um clique duplo, não uma confirmação.
pub(super) const CONFIRM_AFTER: f64 = 0.6;

/// O que está sendo pedido ao servidor Keep. O token não faz parte, para nunca ir junto
/// de uma comparação ou de um registro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Channels,
    Usage,
    Announce(String),
    /// Com a conta escolhida, quando a Cloudflare tem mais de uma.
    Connect(Option<String>),
    Disconnect,
    Limit(u32),
    Remove,
}

impl Op {
    fn task(&self) -> &'static str {
        match self {
            Self::Channels => "guild-channels",
            Self::Usage => "guild-usage",
            Self::Remove => "guild-remove",
            Self::Announce(_) | Self::Connect(_) | Self::Disconnect | Self::Limit(_) => {
                "guild-save"
            }
        }
    }

    /// O painel onde o resultado aparece.
    fn part(&self) -> Part {
        match self {
            Self::Channels | Self::Announce(_) => Part::Channel,
            Self::Usage | Self::Connect(_) | Self::Disconnect | Self::Limit(_) => Part::Cloudflare,
            Self::Remove => Part::Remove,
        }
    }

    /// A resposta de uma falha, no formato de cada pedido.
    fn failed(&self, error: anyhow::Error) -> AdminResult {
        match self {
            Self::Channels => AdminResult::Channels(Err(error)),
            Self::Usage => AdminResult::Usage(Err(error)),
            Self::Remove => AdminResult::Removed(Err(error)),
            _ => AdminResult::Saved(Err(error)),
        }
    }
}

pub(super) enum AdminResult {
    Channels(Result<Vec<Channel>>),
    Saved(Result<Guild>),
    Usage(Result<GuildUsage>),
    /// O consumo por live, que chega depois do uso, no mesmo pedido.
    Report(Result<RelayReport>),
    Removed(Result<()>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Channel,
    Cloudflare,
    Remove,
}

struct Message {
    part: Part,
    ok: bool,
    text: String,
}

/// A tela de um servidor. Some ao sair dela, e com ela tudo o que foi digitado.
#[derive(Default)]
pub(super) struct GuildAdmin {
    guild_id: String,
    pub(super) channels: Option<Result<Vec<Channel>, String>>,
    /// O canal escolhido na lista e ainda não salvo.
    channel: Option<String>,
    /// O campo do token.
    pub(super) token: String,
    /// O token já enviado, guardado só até a resposta ou a escolha da conta.
    pub(super) held: String,
    /// `(id, nome)`, quando falta escolher a conta; vazia se a Cloudflare não as listou.
    accounts: Option<Vec<(String, String)>>,
    pub(super) account_id: String,
    usage: Option<Result<GuildUsage, String>>,
    pub(super) report: Option<Result<RelayReport, String>>,
    /// A marca do pedido de uso já respondido, enquanto o relatório dele não chega.
    pub(super) report_wait: Option<Arc<AtomicBool>>,
    /// O limite mexido no controle e ainda não salvo.
    pub(super) limit_gb: Option<u32>,
    pub(super) running: Option<(Arc<AtomicBool>, Op)>,
    message: Option<Message>,
    /// A ação que espera o segundo clique e quando foi armada. Só uma de cada vez.
    confirm: Option<(Op, f64)>,
}

impl GuildAdmin {
    /// Apaga o uso e o relatório, e larga o relatório que ainda estiver a caminho.
    fn forget_usage(&mut self) {
        if let Some(request) = self.report_wait.take() {
            request.store(true, Ordering::Release);
        }
        self.usage = None;
        self.report = None;
    }
}

/// O que a pessoa pediu neste quadro.
enum Click {
    Run(Op),
    Open(String),
    CancelAccount,
    CheckAgain,
}

impl KeepApp {
    pub(super) fn open_guild_admin(&mut self, guild_id: String) {
        self.close_guild_admin();
        self.leave_for_stream();
        self.guild_admin = Some(GuildAdmin { guild_id, ..GuildAdmin::default() });
        self.go_to(Screen::Guild, self.mailbox.context.input(|i| i.time));
        // A situação mostrada é a de agora, não a de minutos atrás.
        self.reload_guilds();
    }

    /// Sai da tela, descarta o pedido em andamento e apaga o token.
    pub(super) fn close_guild_admin(&mut self) {
        if let Some(mut admin) = self.guild_admin.take() {
            if let Some((request, _)) = admin.running.take() {
                request.store(true, Ordering::Release);
            }
            admin.forget_usage();
            admin.token.clear();
            admin.held.clear();
            self.forget_token_field();
        }
        if self.screen == Screen::Guild {
            self.go_to(Screen::Stream, self.mailbox.context.input(|i| i.time));
        }
    }

    /// A barra lateral e outros botões trocam de tela sem passar por aqui.
    pub(super) fn close_guild_admin_if_away(&mut self) {
        if self.screen != Screen::Guild && self.guild_admin.is_some() {
            self.close_guild_admin();
        }
    }

    /// O campo de texto guarda cópias do que foi digitado, para o "desfazer".
    fn forget_token_field(&self) {
        let id = egui::Id::unique(TOKEN_FIELD);
        self.mailbox.context.data_mut(|data| data.remove::<TextEditState>(id));
    }

    /// O servidor da tela, enquanto a pessoa puder cuidar dele.
    fn admin_guild(&self) -> Option<&Guild> {
        let id = &self.guild_admin.as_ref()?.guild_id;
        let Some((_, Ok(list))) = &self.guilds else {
            return None;
        };
        list.guilds.iter().find(|guild| {
            guild.id == *id
                && guild.is_admin
                && matches!(guild.keep, KeepState::Pending | KeepState::Approved)
        })
    }

    /// Uma operação por vez.
    fn run_admin(&mut self, op: Op) {
        let Some(admin) = &self.guild_admin else {
            return;
        };
        if admin.running.is_some() || self.login.is_some() {
            return;
        }
        let guild_id = admin.guild_id.clone();
        let mut secret = String::new();
        if let Op::Connect(account) = &op {
            // Com a conta por escolher, o token é o que já foi enviado.
            let typed = if account.is_some() { &admin.held } else { &admin.token };
            secret = typed.trim().to_owned();
            if secret.is_empty() {
                return;
            }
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
        let (task, sent) = (op.clone(), secret.clone());
        let started = self.mailbox.spawn(op.task(), move |mailbox| {
            let token = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if pending.load(Ordering::Acquire) {
                    return Err(Unauthorized.into());
                }
                Ok(token)
            });
            let result = match token {
                Err(error) => task.failed(error),
                Ok(token) => match &task {
                    Op::Channels => AdminResult::Channels(server.channels(&token, &guild_id)),
                    Op::Usage => {
                        match server.guild_usage(&token, &guild_id) {
                            Err(error) => AdminResult::Usage(Err(error)),
                            Ok(usage) => {
                                // O limite vai para a tela já: o relatório demora mais.
                                mailbox.post(Event::GuildAdmin(
                                    pending.clone(),
                                    AdminResult::Usage(Ok(usage)),
                                    Box::new(account.clone()),
                                ));
                                if pending.load(Ordering::Acquire) {
                                    return;
                                }
                                AdminResult::Report(account.ensure_current().and_then(|()| {
                                    server.guild_report(&token, &guild_id, REPORT_DAYS)
                                }))
                            }
                        }
                    }
                    Op::Announce(channel) => {
                        AdminResult::Saved(server.set_announce(&token, &guild_id, channel))
                    }
                    Op::Connect(chosen) => AdminResult::Saved(server.connect_cloudflare(
                        &token,
                        &guild_id,
                        &sent,
                        chosen.as_deref(),
                    )),
                    Op::Disconnect => {
                        AdminResult::Saved(server.disconnect_cloudflare(&token, &guild_id))
                    }
                    Op::Limit(gb) => AdminResult::Saved(server.set_limit(&token, &guild_id, *gb)),
                    Op::Remove => AdminResult::Removed(server.remove_guild(&token, &guild_id)),
                },
            };
            mailbox.post(Event::GuildAdmin(pending, result, Box::new(account)));
        });
        let Some(admin) = &mut self.guild_admin else {
            return;
        };
        // Um pedido começado pela pessoa apaga o aviso anterior e a confirmação.
        if !matches!(op, Op::Channels | Op::Usage) {
            admin.message = None;
            admin.confirm = None;
        }
        if !started {
            match op {
                // Guardado como resposta, para não tentar de novo a cada quadro.
                Op::Channels => admin.channels = Some(Err(TASK_FAILED.to_owned())),
                Op::Usage => admin.usage = Some(Err(TASK_FAILED.to_owned())),
                _ => {
                    let part = op.part();
                    admin.message = Some(Message { part, ok: false, text: TASK_FAILED.to_owned() });
                }
            }
            return;
        }
        let connecting = matches!(op, Op::Connect(_));
        admin.running = Some((request, op));
        if connecting {
            admin.held = secret;
            admin.token.clear();
            self.forget_token_field();
        }
    }

    pub(super) fn receive_guild_admin(
        &mut self,
        request: Arc<AtomicBool>,
        result: AdminResult,
        account: Account,
    ) {
        // O relatório não é mais uma operação em andamento: tem a própria marca.
        let result = match result {
            AdminResult::Report(report) => {
                self.receive_guild_report(&request, report, account);
                return;
            }
            other => other,
        };
        let waited = self.guild_admin.as_ref().and_then(|admin| admin.running.as_ref());
        if !waited.is_some_and(|(current, _)| Arc::ptr_eq(current, &request)) {
            self.discarded_admin_answer(&result, account);
            return;
        }
        let Some(admin) = &mut self.guild_admin else {
            return;
        };
        let Some((request, op)) = admin.running.take() else {
            return;
        };
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            admin.held.clear();
            return;
        }
        current.adopt(account);
        let error = match result {
            AdminResult::Channels(Ok(channels)) => {
                admin.channels = Some(Ok(channels));
                // Listar os canais é como o servidor Keep descobre que o bot voltou.
                if self.admin_guild().is_some_and(|guild| guild.bot_missing) {
                    self.reload_guilds();
                }
                return;
            }
            AdminResult::Usage(Ok(found)) => {
                admin.usage = Some(Ok(found));
                admin.report_wait = Some(request);
                return;
            }
            AdminResult::Saved(Ok(guild)) => {
                self.guild_saved(&op, guild);
                return;
            }
            AdminResult::Removed(Ok(())) => {
                self.guild_removed();
                return;
            }
            AdminResult::Channels(Err(error))
            | AdminResult::Usage(Err(error))
            | AdminResult::Saved(Err(error))
            | AdminResult::Removed(Err(error)) => error,
            // Já tratado no começo.
            AdminResult::Report(_) => return,
        };
        if let Some(refusal) = error.downcast_ref::<CloudflareRefused>()
            && refusal.code == "choose-account"
        {
            let again = matches!(op, Op::Connect(Some(_)));
            admin.message = again.then(|| Message {
                part: Part::Cloudflare,
                ok: false,
                text: ACCOUNT_REFUSED.to_owned(),
            });
            if let Some((first, _)) = refusal.accounts.first()
                && !refusal.accounts.iter().any(|(id, _)| *id == admin.account_id)
            {
                admin.account_id = first.clone();
            }
            admin.accounts = Some(refusal.accounts.clone());
            return;
        }
        if matches!(op, Op::Connect(_)) {
            admin.held.clear();
            admin.accounts = None;
            admin.account_id.clear();
        }
        let Some((expired, message)) = self.admin_failure(&error) else {
            return;
        };
        let Some(admin) = &mut self.guild_admin else {
            return;
        };
        match op {
            Op::Channels => admin.channels = Some(Err(message)),
            Op::Usage => admin.usage = Some(Err(message)),
            _ => admin.message = Some(Message { part: op.part(), ok: false, text: message }),
        }
        // A recusa pode ser sinal de que o servidor mudou: o bot saiu, o Keep foi bloqueado.
        if !expired {
            self.reload_guilds();
        }
    }

    fn receive_guild_report(
        &mut self,
        request: &Arc<AtomicBool>,
        result: Result<RelayReport>,
        account: Account,
    ) {
        let Some(admin) = &mut self.guild_admin else {
            return;
        };
        if !admin.report_wait.as_ref().is_some_and(|current| Arc::ptr_eq(current, request)) {
            return;
        }
        admin.report_wait = None;
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            return;
        }
        current.adopt(account);
        let error = match result {
            Ok(report) => {
                admin.report = Some(Ok(report));
                return;
            }
            Err(error) => error,
        };
        let Some((expired, message)) = self.admin_failure(&error) else {
            return;
        };
        if let Some(admin) = &mut self.guild_admin {
            admin.report = Some(Err(message));
        }
        if !expired {
            self.reload_guilds();
        }
    }

    /// Se a sessão venceu e a mensagem a mostrar; `None` quando a falha já tirou da conta.
    fn admin_failure(&mut self, error: &anyhow::Error) -> Option<(bool, String)> {
        let expired = error.downcast_ref::<Unauthorized>().is_some();
        let message = capitalize(&format!("{error:#}"));
        // No ar a conta fica: sair tiraria da tela o botão de parar.
        if expired && matches!(self.stream, Stream::Idle) {
            if self.log_out() {
                self.fail(message);
            }
            return None;
        }
        Some((expired, message))
    }

    /// A pessoa saiu da tela antes da resposta. Nada dela é mostrado, mas o pedido pode
    /// ter mudado o servidor: a lista é consultada de novo.
    fn discarded_admin_answer(&mut self, result: &AdminResult, account: Account) {
        if !matches!(result, AdminResult::Saved(_) | AdminResult::Removed(_)) {
            return;
        }
        let Some(current) = &mut self.account else {
            return;
        };
        if !current.same_session(&account) {
            return;
        }
        current.adopt(account);
        self.reload_guilds();
    }

    /// Consulta a lista de novo, sem deixar uma consulta mais antiga responder no lugar.
    pub(super) fn reload_guilds(&mut self) {
        self.drop_older_guilds_request();
        self.refresh_guilds(true);
    }

    /// Larga a consulta de servidores começada antes: ela traria a situação antiga.
    fn drop_older_guilds_request(&mut self) {
        if let Some(older) = self.guilds_request.take() {
            older.store(true, Ordering::Release);
        }
    }

    fn guild_saved(&mut self, op: &Op, guild: Guild) {
        self.drop_older_guilds_request();
        if let Some((_, Ok(list))) = &mut self.guilds
            && let Some(slot) = list.guilds.iter_mut().find(|slot| slot.id == guild.id)
        {
            *slot = guild;
        }
        if matches!(op, Op::Connect(_)) {
            self.forget_token_field();
        }
        let Some(admin) = &mut self.guild_admin else {
            return;
        };
        let done = match op {
            Op::Announce(_) => {
                admin.channel = None;
                Some(CHANNEL_SAVED)
            }
            Op::Connect(_) => {
                admin.token.clear();
                admin.held.clear();
                admin.accounts = None;
                admin.account_id.clear();
                Some("Cloudflare conectada.")
            }
            Op::Limit(_) => Some("Limite salvo."),
            _ => Some("Cloudflare desconectada."),
        };
        if op.part() == Part::Cloudflare {
            admin.forget_usage();
            admin.limit_gb = None;
        }
        admin.message =
            done.map(|text| Message { part: op.part(), ok: true, text: text.to_owned() });
    }

    fn guild_removed(&mut self) {
        let Some(id) = self.guild_admin.as_ref().map(|admin| admin.guild_id.clone()) else {
            return;
        };
        if let Some((_, Ok(list))) = &mut self.guilds
            && let Some(guild) = list.guilds.iter_mut().find(|guild| guild.id == id)
        {
            guild.keep = KeepState::None;
            guild.turn = TurnSource::None;
            guild.announce_channel_id = None;
        }
        // Quem removeu não precisa ser avisado de que a escolha sumiu.
        if matches!(self.stream, Stream::Idle) && self.config.guild_id.as_ref() == Some(&id) {
            self.config.guild_id = None;
        }
        self.close_guild_admin();
        self.reload_guilds();
    }

    pub(super) fn guild_header(&mut self, ui: &mut Ui) {
        let busy = self.guild_admin.as_ref().is_some_and(|admin| admin.running.is_some());
        if self.screen_header(ui, "OPÇÕES DO SERVIDOR", busy, false) {
            self.close_guild_admin();
        }
    }
    pub(super) fn guild_screen(&mut self, ui: &mut Ui) {
        self.refresh_guilds(false);
        let Some(guild) = self.admin_guild().cloned() else {
            self.close_guild_admin();
            return;
        };
        let approved = guild.keep == KeepState::Approved;
        // Sem lugar para escolher a conta, o token guardado para isso não tem mais uso.
        if (!approved || guild.turn == TurnSource::Own)
            && let Some(admin) = &mut self.guild_admin
            && admin.accounts.is_some()
            && admin.running.is_none()
        {
            admin.held.clear();
            admin.accounts = None;
        }
        if guild.turn != TurnSource::Own
            && let Some(admin) = &mut self.guild_admin
        {
            admin.forget_usage();
            admin.limit_gb = None;
        }
        self.fetch_admin(&guild);
        let token_url = match &self.guilds {
            Some((_, Ok(list))) => list.cloudflare_token_url.clone(),
            _ => String::new(),
        };
        let assets = Arc::clone(&self.assets);
        let Some(admin) = &mut self.guild_admin else {
            return;
        };
        let mut click = None;
        status_panel(ui, &assets, &guild, &mut click);
        if approved {
            channel_panel(ui, &assets, admin, &guild, &mut click);
            cloudflare_panel(ui, &assets, admin, &guild, &token_url, &mut click);
        }
        remove_panel(ui, &assets, admin, &guild, &mut click);
        match click {
            Some(Click::Run(op)) => self.run_admin(op),
            Some(Click::Open(url)) => {
                if let Err(error) = (self.system.open_url)(&url) {
                    self.error = Some(capitalize(&format!("{error:#}")));
                }
            }
            Some(Click::CancelAccount) => {
                admin.held.clear();
                admin.accounts = None;
                admin.account_id.clear();
                admin.message = None;
            }
            Some(Click::CheckAgain) => {
                // Com um pedido em andamento, a resposta dele já vale.
                if admin.running.is_none() {
                    admin.channels = None;
                    admin.message = None;
                }
                self.reload_guilds();
            }
            None => {}
        }
    }

    /// O que a tela precisa ler, um pedido de cada vez e uma vez só: uma falha fica
    /// guardada até a pessoa pedir de novo.
    fn fetch_admin(&mut self, guild: &Guild) {
        let Some(admin) = &self.guild_admin else {
            return;
        };
        if guild.keep != KeepState::Approved || admin.running.is_some() {
            return;
        }
        if admin.channels.is_none() {
            self.run_admin(Op::Channels);
        } else if admin.usage.is_none() && guild.turn == TurnSource::Own {
            self.run_admin(Op::Usage);
        }
    }
}

fn status_panel(ui: &mut Ui, assets: &PixelAssets, guild: &Guild, click: &mut Option<Click>) {
    section(ui, assets, Some(PixelIcon::Discord), "STATUS", None, |ui| {
        ui.add(egui::Label::new(body_text(&guild.name, 14.0, TEXT_PRIMARY)).truncate());
        let (text, color) = match guild.keep {
            _ if guild.bot_missing => ("O bot saiu", YELLOW),
            KeepState::Approved => ("Liberado", GREEN),
            _ => ("Aguardando aprovação", YELLOW),
        };
        ui.label(body_text(text, 13.0, color));
        if guild.bot_missing {
            if let Some(url) = &guild.install_url
                && button(ui, assets, "Adicionar o bot de novo")
            {
                *click = Some(Click::Open(url.clone()));
            }
            // Quem descobre que o bot voltou é a lista de canais, só de servidor liberado.
            if guild.keep == KeepState::Approved && button(ui, assets, "Conferir de novo") {
                *click = Some(Click::CheckAgain);
            }
        }
    });
}

fn channel_panel(
    ui: &mut Ui,
    assets: &PixelAssets,
    admin: &mut GuildAdmin,
    guild: &Guild,
    click: &mut Option<Click>,
) {
    section(ui, assets, Some(PixelIcon::Broadcast), "CANAL DE AVISO", None, |ui| {
        match &admin.channels {
            None => {
                ui.label(body_text("Consultando os canais…", 12.5, TEXT_MUTED));
            }
            Some(Err(error)) => {
                ui.colored_label(YELLOW, error);
                if button(ui, assets, "Tentar de novo") {
                    *click = Some(Click::CheckAgain);
                }
            }
            Some(Ok(channels)) => {
                let wanted = admin.channel.as_ref().or(guild.announce_channel_id.as_ref());
                let chosen = channels.iter().find(|channel| Some(&channel.id) == wanted);
                let text = chosen.map_or_else(
                    || "Escolha um canal".to_owned(),
                    |channel| format!("#{}", channel.name),
                );
                let chosen = chosen.map(|channel| channel.id.clone());
                let options = channels
                    .iter()
                    .map(|channel| (channel.id.as_str(), format!("#{}", channel.name)));
                let picked = ui
                    .add_enabled_ui(admin.running.is_none(), |ui| {
                        combo(ui, "announce-channel", &text, chosen.as_deref(), options)
                    })
                    .inner;
                if let Some(id) = picked {
                    admin.channel = Some(id);
                }
                let ready = chosen.filter(|_| admin.running.is_none());
                ui.add_enabled_ui(ready.is_some(), |ui| {
                    if button(ui, assets, "Salvar")
                        && let Some(id) = ready
                    {
                        *click = Some(Click::Run(Op::Announce(id)));
                    }
                });
            }
        }
        message(ui, admin, Part::Channel);
    });
}

fn cloudflare_panel(
    ui: &mut Ui,
    assets: &PixelAssets,
    admin: &mut GuildAdmin,
    guild: &Guild,
    token_url: &str,
    click: &mut Option<Click>,
) {
    section(ui, assets, Some(PixelIcon::Cloud), "CLOUDFLARE", None, |ui| {
        match guild.turn {
            TurnSource::Own => connected(ui, assets, admin, click),
            TurnSource::Legacy => {
                ui.label(body_text("Usa a retransmissão do dono do Keep.", 13.0, TEXT_PRIMARY));
                ui.separator();
                connect_form(ui, assets, admin, token_url, click);
            }
            TurnSource::None => connect_form(ui, assets, admin, token_url, click),
        }
        message(ui, admin, Part::Cloudflare);
    });
}

/// O token e, quando a Cloudflare tem mais de uma conta, a escolha dela.
fn connect_form(
    ui: &mut Ui,
    assets: &PixelAssets,
    admin: &mut GuildAdmin,
    token_url: &str,
    click: &mut Option<Click>,
) {
    let free = admin.running.is_none();
    let Some(accounts) = &admin.accounts else {
        ui.label(body_text(WHY_CLOUDFLARE, 12.5, TEXT_SECONDARY));
        ui.horizontal(|ui| {
            if button(ui, assets, "Conectar Cloudflare") {
                *click = Some(Click::Open(token_url.to_owned()));
            }
            help(ui, TOKEN_HELP);
        });
        let next = "Crie o token no navegador, copie, cole aqui e clique em Conectar.";
        ui.label(body_text(next, 12.0, TEXT_MUTED));
        ui.add_enabled(
            free,
            TextEdit::singleline(&mut admin.token)
                .id(egui::Id::unique(TOKEN_FIELD))
                .password(true)
                .hint_text("Cole o token aqui")
                .desired_width(f32::INFINITY),
        );
        ui.add_enabled_ui(free && !admin.token.trim().is_empty(), |ui| {
            if button(ui, assets, "Conectar") {
                *click = Some(Click::Run(Op::Connect(None)));
            }
        });
        return;
    };
    if accounts.is_empty() {
        let why = "A Cloudflare não informou a conta deste token.";
        ui.label(body_text(why, 12.5, TEXT_SECONDARY));
        ui.label(body_text("ID da conta Cloudflare", 13.0, TEXT_PRIMARY));
        ui.add_enabled(
            free,
            TextEdit::singleline(&mut admin.account_id)
                .id_salt("cloudflare-account")
                .desired_width(f32::INFINITY),
        );
        let hint = "É o Account ID, na página inicial da conta no painel da Cloudflare.";
        ui.label(body_text(hint, 12.0, TEXT_MUTED));
    } else {
        let choose = "Escolha a conta Cloudflare do servidor.";
        ui.label(body_text(choose, 12.5, TEXT_SECONDARY));
        let name = accounts.iter().find(|(id, _)| *id == admin.account_id);
        let name = name.map_or_else(String::new, |(_, name)| name.clone());
        let options = accounts.iter().map(|(id, name)| (id.as_str(), name.clone()));
        let picked = ui
            .add_enabled_ui(free, |ui| {
                combo(ui, "cloudflare-accounts", &name, Some(&admin.account_id), options)
            })
            .inner;
        if let Some(id) = picked {
            admin.account_id = id;
        }
    }
    let id = admin.account_id.trim();
    let valid = id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    ui.horizontal(|ui| {
        ui.add_enabled_ui(free && valid, |ui| {
            if button(ui, assets, "Conectar") {
                *click = Some(Click::Run(Op::Connect(Some(id.to_owned()))));
            }
        });
        ui.add_enabled_ui(free, |ui| {
            if cancel_button(ui, assets, vec2(150.0, 28.0)).clicked() {
                *click = Some(Click::CancelAccount);
            }
        });
    });
}

/// Com a conta do servidor ligada: consumo, limite e a saída dela.
fn connected(ui: &mut Ui, assets: &PixelAssets, admin: &mut GuildAdmin, click: &mut Option<Click>) {
    let free = admin.running.is_none();
    let mut retry = false;
    match &admin.usage {
        None => {
            ui.label(body_text("Consultando o consumo…", 12.5, TEXT_MUTED));
        }
        Some(Err(error)) => {
            ui.colored_label(YELLOW, error);
            retry = button(ui, assets, "Tentar de novo");
        }
        Some(Ok(found)) => {
            relay_usage(ui, &found.usage);
            if found.shared_with > 1 {
                let shared = format!(
                    "Esta conta é usada por {} servidores; o limite vale para todos.",
                    found.shared_with
                );
                ui.label(body_text(shared, 12.5, TEXT_SECONDARY));
            }
            ui.separator();
            let saved = u32::try_from(found.usage.limit_bytes / 1_000_000_000).unwrap_or(1000);
            let mut limit = admin.limit_gb.unwrap_or(saved);
            let label = format!("Limite: {limit} GB em {} dias", found.usage.window_days);
            ui.label(body_text(label, 13.0, TEXT_PRIMARY));
            let before = limit;
            ui.add_enabled_ui(free, |ui| {
                pixel_fader(ui, &mut limit, 1..=1000, None, "Limite de retransmissão em GB");
            });
            if limit != before {
                admin.limit_gb = Some(limit);
            }
            ui.add_enabled_ui(free && limit != saved, |ui| {
                if button(ui, assets, "Salvar limite") {
                    *click = Some(Click::Run(Op::Limit(limit)));
                }
            });
            ui.separator();
            ui.label(body_text("Consumo por live", 13.0, TEXT_SECONDARY));
            match &admin.report {
                None => {
                    ui.label(body_text("Consultando o consumo…", 12.5, TEXT_MUTED));
                }
                Some(Err(error)) => {
                    ui.colored_label(YELLOW, error);
                    retry = button(ui, assets, "Tentar de novo");
                }
                Some(Ok(report)) => relay_report(ui, report),
            }
        }
    }
    if retry {
        admin.forget_usage();
    }
    ui.separator();
    let armed = matches!(admin.confirm, Some((Op::Disconnect, _)));
    ui.add_enabled_ui(free, |ui| {
        let text = if armed { CONFIRM_TEXT } else { "Desconectar" };
        if button(ui, assets, text) && confirm_twice(ui, admin, Op::Disconnect) {
            *click = Some(Click::Run(Op::Disconnect));
        }
    });
    // Embaixo do botão, para ele não sair do lugar entre os dois cliques.
    if armed {
        ui.colored_label(YELLOW, TOKEN_LOST);
    }
}

fn remove_panel(
    ui: &mut Ui,
    assets: &PixelAssets,
    admin: &mut GuildAdmin,
    guild: &Guild,
    click: &mut Option<Click>,
) {
    section(ui, assets, None, "REMOVER", None, |ui| {
        let gone = "A configuração é apagada e o bot sai do servidor.";
        ui.label(body_text(gone, 12.5, TEXT_SECONDARY));
        let armed = matches!(admin.confirm, Some((Op::Remove, _)));
        let text = if armed { CONFIRM_TEXT } else { "Remover o Keep deste servidor" };
        ui.add_enabled_ui(admin.running.is_none(), |ui| {
            if button(ui, assets, text) && confirm_twice(ui, admin, Op::Remove) {
                *click = Some(Click::Run(Op::Remove));
            }
        });
        // Embaixo do botão, para ele não sair do lugar entre os dois cliques.
        if armed && guild.turn == TurnSource::Legacy {
            ui.colored_label(YELLOW, RELAY_LOST);
        }
        message(ui, admin, Part::Remove);
    });
}

/// Um clique em `op`, que pede confirmação: o primeiro arma (e desarma qualquer outra
/// ação armada), o seguinte confirma. Devolve se este clique é a confirmação.
fn confirm_twice(ui: &Ui, admin: &mut GuildAdmin, op: Op) -> bool {
    match &admin.confirm {
        Some((armed, asked)) if *armed == op => confirmed(ui, *asked),
        _ => {
            admin.confirm = Some((op, ui.input(|input| input.time)));
            false
        }
    }
}

/// Se um acionamento neste quadro confirma o que foi armado em `asked`: passou
/// `CONFIRM_AFTER` e não é a repetição de uma tecla que segue apertada. O egui entrega cada
/// repetição de Enter ou Espaço como um clique no botão com foco, e marca `repeat` quando a
/// tecla não foi solta desde o aperto anterior. Sem isso, o mesmo gesto que armou confirmaria
/// sozinho.
pub(super) fn confirmed(ui: &Ui, asked: f64) -> bool {
    ui.input(|input| {
        let repeating = input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter | egui::Key::Space,
                    pressed: true,
                    repeat: true,
                    ..
                }
            )
        });
        !repeating && input.time - asked >= CONFIRM_AFTER
    })
}

fn message(ui: &mut Ui, admin: &GuildAdmin, part: Part) {
    if let Some(message) = admin.message.as_ref().filter(|message| message.part == part) {
        ui.colored_label(if message.ok { GREEN } else { YELLOW }, &message.text);
    }
}

pub(super) fn button(ui: &mut Ui, assets: &PixelAssets, text: &str) -> bool {
    pixel_button(ui, assets, None, text, SURFACE_ELEVATED, INK, vec2(150.0, 28.0)).clicked()
}

/// Uma lista suspensa de `(id, nome)` com nomes de fora, cortados na largura da janela.
fn combo<'a>(
    ui: &mut Ui,
    salt: &str,
    selected_text: &str,
    selected: Option<&str>,
    options: impl Iterator<Item = (&'a str, String)>,
) -> Option<String> {
    let mut chosen = None;
    let width = ui.available_width();
    let enabled = ui.is_enabled();
    ui.scope(|ui| {
        ui.set_max_width(width);
        ComboBox::from_id_salt(salt)
            .width(width)
            .height(340.0)
            .truncate()
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                // A lista aberta é outra área, que não se desabilita com o seletor.
                if !enabled {
                    ui.close();
                    return;
                }
                // Sem limite, um nome comprido alargaria a lista para fora da janela.
                ui.set_max_width(width);
                for (id, name) in options {
                    // Dois nomes podem ser iguais.
                    ui.push_id(id, |ui| {
                        let item = egui::Button::selectable(selected == Some(id), name).truncate();
                        if ui.add(item).clicked() {
                            chosen = Some(id.to_owned());
                        }
                    });
                }
            });
    });
    chosen
}
