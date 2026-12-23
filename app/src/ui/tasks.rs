//! As tarefas em segundo plano: o que elas respondem e como a janela as cria.

use std::sync::{Arc, atomic::AtomicBool, mpsc};

use anyhow::Result;
use eframe::egui;
use keep::{
    account::Account,
    audio::sessions,
    lives,
    server::{Guild, GuildList, RelayReport, RelayUsage},
    session::Session,
    tray,
    update::{self, Release},
};

use super::guild_admin::AdminResult;

pub(super) enum Event {
    PerAppSupport(bool),
    Apps(Vec<sessions::AudioApp>, sessions::AppTree),
    /// O resultado e a tentativa a que ele pertence.
    Login(Arc<AtomicBool>, Result<Account>),
    Avatar(egui::ColorImage),
    Started(Result<Box<Session>>, Box<Account>),
    /// A vaga da VPS e a consulta a que ela responde.
    VpsAvailability(u64, Option<bool>),
    VpsAnnounced(String, Result<()>, Box<Account>),
    Stopped,
    Update(Result<Option<Release>>),
    UpdateProgress(u64),
    UpdatePrepared(Result<update::Prepared>),
    /// Hora da consulta feita sozinha depois de abrir.
    AutoCheck,
    UpdateApplied(Result<()>),
    Tray(tray::Command),
    /// Alguém abriu o Keep de novo.
    Show,
    /// O uso da Cloudflare, que diz também se a pessoa é o dono do bot.
    Usage(Arc<AtomicBool>, Result<RelayUsage>, Box<Account>),
    /// Só para o dono do bot: o consumo por live, que chega depois do uso, no mesmo pedido.
    Report(Arc<AtomicBool>, Result<RelayReport>, Box<Account>),
    /// Os servidores da conta.
    Guilds(Arc<AtomicBool>, Result<GuildList>, Box<Account>),
    /// A resposta ao pedido do Keep para um servidor, com o id dele.
    GuildRequested(Arc<AtomicBool>, String, Result<Guild>, Box<Account>),
    /// A resposta a um pedido das opções de um servidor.
    GuildAdmin(Arc<AtomicBool>, AdminResult, Box<Account>),
    /// Só para o dono do Keep: os servidores cadastrados.
    OwnerGuilds(Arc<AtomicBool>, Result<Vec<Guild>>, Box<Account>),
    /// A resposta a uma decisão do dono sobre um servidor.
    Decided(Arc<AtomicBool>, Result<Guild>, Box<Account>),
    /// Novidade da lista de lives, com o servidor e a conta da conexão.
    Lives((String, String), lives::Update),
    Renewed(Box<Account>),
    /// Foto de alguém da lista; `None` se não carregou.
    Photo(String, Option<egui::ColorImage>),
}

pub(super) type Task = Box<dyn FnOnce() + Send>;

pub(super) fn start_thread(name: &str, task: Task) -> std::io::Result<()> {
    std::thread::Builder::new().name(name.to_owned()).spawn(task).map(drop)
}

/// Envia eventos para a janela e pede que ela se redesenhe.
#[derive(Clone)]
pub(super) struct Mailbox {
    pub(super) sender: mpsc::Sender<Event>,
    pub(super) context: egui::Context,
    /// Cria a thread de uma tarefa; os testes trocam por uma que falha.
    pub(super) start: fn(&str, Task) -> std::io::Result<()>,
}

impl Mailbox {
    pub(super) fn post(&self, event: Event) -> bool {
        let delivered = self.sender.send(event).is_ok();
        self.context.request_repaint();
        delivered
    }

    /// `false` quando o Windows não conseguiu criar a tarefa.
    pub(super) fn spawn(&self, name: &str, work: impl FnOnce(Mailbox) + Send + 'static) -> bool {
        let mailbox = self.clone();
        let spawned = (self.start)(name, Box::new(move || work(mailbox)));
        if let Err(error) = &spawned {
            log::error!("não foi possível criar a tarefa {name}: {error}");
        }
        spawned.is_ok()
    }
}
