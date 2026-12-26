//! A atualização: consultar, preparar o download e reiniciar na versão nova.

use anyhow::anyhow;
use keep::{account::Account, update};

use super::{Event, KeepApp, Stream, TASK_FAILED, capitalize};

pub(super) const CHECK_FAILED: &str = "Não foi possível consultar atualizações.";

/// O texto da consulta que falhou: explica o limite do GitHub, e só ele.
pub(super) fn check_failed_text(error: &anyhow::Error) -> String {
    match error.downcast_ref::<update::RateLimited>() {
        Some(update::RateLimited { wait: Some(wait) }) => {
            let minutes = wait.as_secs().div_ceil(60).max(1);
            format!("O GitHub limitou as consultas. Tente de novo em {minutes} min.")
        }
        Some(update::RateLimited { wait: None }) => {
            "O GitHub limitou as consultas. Tente de novo mais tarde.".into()
        }
        None => CHECK_FAILED.into(),
    }
}

pub(super) const PREPARE_FAILED: &str = "Não foi possível preparar a atualização.";

impl KeepApp {
    pub(super) fn check_update(&mut self) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.update_status = "Consultando atualizações…".into();
        self.update_deferred = false;
        let started = self.mailbox.spawn("update-check", |mailbox| {
            mailbox.post(Event::Update(update::check()));
        });
        if !started {
            self.update_busy = false;
            self.update_status = CHECK_FAILED.into();
        }
    }

    pub(super) fn download_update(&mut self) {
        if self.update_busy || !matches!(self.stream, Stream::Idle) || self.login.is_some() {
            return;
        }
        let Some(release) = self.release.clone() else {
            return;
        };
        self.update_busy = true;
        self.update_status = "Preparando atualização…".into();
        let started = self.mailbox.spawn("update-download", move |mailbox| {
            let mut last = 0;
            let result = update::prepare(&release, |bytes| {
                if bytes - last >= 256 * 1024 {
                    last = bytes;
                    mailbox.post(Event::UpdateProgress(bytes));
                }
            });
            mailbox.post(Event::UpdatePrepared(result));
        });
        if !started {
            self.update_busy = false;
            self.update_status = PREPARE_FAILED.into();
            self.error = Some(TASK_FAILED.into());
        }
    }

    /// Abre a versão nova. As configurações são salvas antes, porque ela vai lê-las; as que não
    /// puderam ser lidas ficam como estão.
    pub(super) fn restart_into(&mut self, prepared: update::Prepared) {
        let started = self.save_config()(&self.config).and_then(|()| {
            self.update_status = "Reiniciando…".into();
            let spawned = self.mailbox.spawn("update-apply", move |mailbox| {
                mailbox.post(Event::UpdateApplied(Account::handoff(|| prepared.apply())));
            });
            spawned.then_some(()).ok_or_else(|| anyhow!("o Windows não deixou iniciar a troca"))
        });
        match started {
            Ok(()) => self.restarting = true,
            Err(error) => self.update_failed(&error),
        }
    }

    pub(super) fn update_failed(&mut self, error: &anyhow::Error) {
        self.update_busy = false;
        self.update_status = "Não foi possível atualizar.".into();
        self.error = Some(capitalize(&format!("{error:#}")));
    }
}
