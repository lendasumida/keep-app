//! A conta: entrar com o Discord, cancelar, sair e buscar a foto.

use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Result, anyhow};
use eframe::egui;
use keep::account::{self, Restored};

use super::{Event, KeepApp, Screen, TASK_FAILED, capitalize, sidebar};

const AVATAR_LIMIT: u64 = 2 * 1024 * 1024;
/// Um só para todas as fotos: as seguintes aproveitam a conexão já aberta.
static AVATAR_AGENT: LazyLock<ureq::Agent> = LazyLock::new(keep::server::http_agent);

/// Conclui um login: só a tentativa em andamento grava a sessão. Roda na thread da
/// janela, a mesma do botão Cancelar, então um cancelamento não passa despercebido.
/// `None` quando a resposta é de uma tentativa cancelada.
pub(super) fn finish_login<A>(
    current: &mut Option<Arc<AtomicBool>>,
    attempt: &Arc<AtomicBool>,
    result: Result<A>,
    save: impl FnOnce(&mut A) -> Result<()>,
) -> Option<Result<A>> {
    current.as_ref().filter(|waiting| Arc::ptr_eq(waiting, attempt))?;
    *current = None;
    Some(result.and_then(|mut account| save(&mut account).map(|()| account)))
}

/// Foto do Discord, reduzida. Só aceita o endereço de imagens do próprio Discord.
pub(super) fn download_avatar(url: &str) -> Result<egui::ColorImage> {
    if !url.starts_with("https://cdn.discordapp.com/") {
        return Err(anyhow!("endereço de foto inesperado"));
    }
    let mut response = AVATAR_AGENT.get(url).call()?;
    if !response.status().is_success() {
        return Err(anyhow!("o Discord respondeu {}", response.status()));
    }
    let bytes = response.body_mut().with_config().limit(AVATAR_LIMIT).read_to_vec()?;
    let image = image::load_from_memory(&bytes)?.thumbnail(128, 128).to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, &image))
}

impl KeepApp {
    pub(super) fn restore_account(&mut self) {
        // A prévia usa uma conta fictícia, e restaurar pode apagar a sessão de verdade.
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        self.cancel_usage();
        self.forget_guilds();
        self.cancel_exclusion();
        self.forget_vps_check();
        self.avatar = None;
        self.usage = None;
        self.report = None;
        let restored = match self.server() {
            Ok(server) => (self.system.restore_account)(&server),
            Err(_) => Restored::None,
        };
        self.account = match restored {
            Restored::Signed(account) => {
                self.relogin_notice = false;
                Some(account)
            }
            Restored::Outdated => {
                self.relogin_notice = true;
                None
            }
            // O aviso continua até a pessoa entrar: o arquivo antigo já não existe.
            Restored::None => None,
        };
        self.fetch_avatar();
        // Listar as janelas só faz sentido para quem já pode transmitir.
        if self.account.is_some() {
            self.refresh_sources();
        }
    }

    pub(super) fn fetch_avatar(&self) {
        let Some(url) = self.account.as_ref().and_then(|a| a.user.avatar_url.clone()) else {
            return;
        };
        self.mailbox.spawn("avatar", move |mailbox| match download_avatar(&url) {
            Ok(image) => {
                mailbox.post(Event::Avatar(image));
            }
            Err(error) => log::warn!("foto não carregada: {error:#}"),
        });
    }

    pub(super) fn log_in(&mut self) {
        let server = match self.server() {
            Ok(server) => server,
            Err(error) => {
                self.error = Some(capitalize(&error.to_string()));
                return;
            }
        };
        self.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.login = Some(cancel.clone());
        let started = self.mailbox.spawn("login", move |mailbox| {
            let result = account::login(&server, &cancel);
            mailbox.post(Event::Login(cancel, result));
        });
        if !started {
            self.login = None;
            self.error = Some(TASK_FAILED.into());
        }
    }

    pub(super) fn cancel_login(&mut self) {
        if let Some(cancel) = self.login.take() {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(super) fn log_out(&mut self) -> bool {
        // Fecha a conexão da lista antes de apagar a sessão.
        self.live_list = sidebar::LiveList::default();
        self.cancel_usage();
        self.forget_guilds();
        self.cancel_exclusion();
        // A revisão da conta que saiu não volta sozinha no próximo login.
        self.review_focus = None;
        self.review_open = false;
        self.review_jump = None;
        self.forget_vps_check();
        let forgotten = (self.system.forget_account)();
        self.usage = None;
        self.report = None;
        self.account = None;
        self.avatar = None;
        self.go_to(Screen::Stream, self.mailbox.context.input(|i| i.time));
        if let Err(error) = forgotten {
            log::warn!("a saída da conta não foi gravada: {error:#}");
            self.fail(
                "Não foi possível remover a sessão salva. Ela pode voltar ao reabrir o Keep."
                    .into(),
            );
            return false;
        }
        true
    }
}
