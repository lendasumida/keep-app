//! A escolha do que transmitir: a fonte lembrada, a que está selecionada e os avisos.

use keep::{
    config::SavedSource,
    video::{
        pipeline::SWITCH_FAILED,
        sources::{self, Source, SourceId},
    },
};

use super::{KeepApp, Stream, widgets};

/// O que dizer antes de iniciar sobre a janela escolhida.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StartWarning {
    /// Não dá para iniciar.
    Blocked(String),
    /// Dá para iniciar, mas ainda não há o que mostrar.
    NoPictureYet(String),
}

pub(super) fn start_warning(title: &str, minimized: bool, hidden: bool) -> Option<StartWarning> {
    let title = widgets::shorten(title, 40);
    if hidden {
        Some(StartWarning::Blocked(format!(
            "“{title}” está escondida (como em outra área de trabalho). Traga-a de volta para \
             transmitir."
        )))
    } else {
        minimized.then(|| {
            StartWarning::NoPictureYet(format!(
                "“{title}” está minimizada: quem assiste vê uma tela preta até você restaurar a \
                 janela."
            ))
        })
    }
}

/// O nome de uma janela na lista.
pub(super) fn window_label(title: &str, minimized: bool) -> String {
    let title = widgets::shorten(title, 60);
    if minimized { format!("{title} (minimizada)") } else { title }
}

/// A lista nova de janelas, mais as que já estavam nela e `keep` manda manter.
pub(super) fn merge_windows(
    mut found: Vec<Source>,
    before: &[Source],
    keep: impl Fn(SourceId) -> bool,
) -> Vec<Source> {
    let missing: Vec<Source> = before
        .iter()
        .filter(|old| !found.iter().any(|new| new.id == old.id) && keep(old.id))
        .cloned()
        .collect();
    found.extend(missing);
    found
}

/// A fonte selecionada fora da transmissão, depois de atualizar as listas. A escolha
/// lembrada volta assim que aparecer. Enquanto uma janela não volta, o primeiro monitor
/// fica no lugar dela, nunca outra janela; um monitor que sumiu não é substituído.
pub(super) fn idle_source(
    saved: Option<&SavedSource>,
    selected: Option<SourceId>,
    pinned: Option<SourceId>,
    monitors: &[Source],
    windows: &[Source],
) -> Option<SourceId> {
    let Some(saved) = saved else {
        let known = selected.filter(|&id| monitors.iter().chain(windows).any(|s| s.id == id));
        return known.or_else(|| monitors.first().map(|s| s.id));
    };
    chosen_source(saved, pinned, monitors, windows).or_else(|| {
        let window = matches!(saved, SavedSource::Window { .. });
        monitors.first().filter(|_| window).map(|monitor| monitor.id)
    })
}

/// A escolha lembrada, se ela está disponível. A janela escolhida continua valendo
/// enquanto existir, mesmo que mude de título ou que outra passe a ter o título lembrado.
/// Monitores são lembrados pelo dispositivo. Sem identificador, a escolha manual só vale
/// nesta abertura do Keep, enquanto o monitor segue na lista.
fn chosen_source(
    saved: &SavedSource,
    pinned: Option<SourceId>,
    monitors: &[Source],
    windows: &[Source],
) -> Option<SourceId> {
    let kept = match saved {
        SavedSource::Window { app, .. } => {
            pinned.filter(|&id| windows.iter().any(|w| w.id == id && &w.app == app))
        }
        SavedSource::Monitor { device: None, .. } => {
            pinned.filter(|&id| monitors.iter().any(|monitor| monitor.id == id))
        }
        SavedSource::Monitor { device: Some(_), .. } => None,
    };
    kept.or_else(|| sources::find(saved, monitors, windows))
}

/// O aviso na tela enquanto a escolha lembrada não está disponível.
pub(super) fn screen_notice(saved: &SavedSource, selected: Option<SourceId>) -> String {
    match (saved, selected) {
        (SavedSource::Window { .. }, Some(_)) => format!(
            "“{}” não está disponível: o Monitor 1 inteiro está selecionado.",
            saved_name(saved)
        ),
        _ => missing_text(saved),
    }
}

/// O nome da escolha lembrada, curto o bastante para o aviso do Windows.
fn saved_name(saved: &SavedSource) -> String {
    match saved {
        SavedSource::Monitor { index, .. } => format!("Monitor {}", index + 1),
        SavedSource::Window { title, .. } => widgets::shorten(title, 40),
    }
}

/// O que dizer quando a escolha lembrada não está disponível e o atalho não pode valer.
pub(super) fn missing_text(saved: &SavedSource) -> String {
    let action = match saved {
        SavedSource::Monitor { device: None, .. } => {
            return format!(
                "Escolha a tela de novo: o Keep não conseguiu identificar o {} lembrado.",
                saved_name(saved)
            );
        }
        SavedSource::Monitor { .. } => "Conecte-o ou escolha outra tela",
        SavedSource::Window { .. } => "Abra a janela ou inicie a transmissão pelo Keep",
    };
    format!("“{}” não está disponível. {action}.", saved_name(saved))
}

impl KeepApp {
    /// A tela selecionada é a que a pessoa escolheu (ou ela nunca escolheu).
    fn source_matches_choice(&self) -> bool {
        let Some(saved) = &self.config.source else {
            return true;
        };
        self.source.is_some_and(|id| {
            chosen_source(saved, self.pinned, &self.monitors, &self.windows) == Some(id)
        })
    }

    /// As listas precisam ser relidas: a escolha lembrada não é a selecionada, ou a
    /// selecionada foi fechada.
    pub(super) fn needs_refresh(&self) -> bool {
        !self.source_matches_choice() || self.source.is_some_and(self.system.source_gone)
    }

    pub(super) fn selected_source(&self) -> Option<&Source> {
        self.monitors.iter().chain(&self.windows).find(|source| Some(source.id) == self.source)
    }

    /// Revalida a captura antes de começar. O botão pode usar o Monitor 1 quando o
    /// aviso já o mostra; o atalho não pode usar esse monitor provisório.
    pub(super) fn check_start_source(&mut self, from_window: bool) -> Result<(), String> {
        let shown =
            if from_window { self.shown_source.clone() } else { self.selected_source().cloned() };
        self.refresh_sources();
        let missing = self.missing_source();
        if !from_window && let Some(saved) = missing {
            return Err(missing_text(saved));
        }
        // O título muda sozinho (FPS, aba): só uma janela ou tela diferente é "a fonte mudou".
        let same = match (self.selected_source(), shown.as_ref()) {
            (Some(now), Some(shown)) => now.matches_capture(shown),
            (None, None) => true,
            _ => false,
        };
        if (from_window || self.config.source.is_none()) && !same {
            return Err(missing.map_or_else(
                || "A fonte mudou. Confira a tela ou janela escolhida antes de iniciar.".to_owned(),
                missing_text,
            ));
        }
        if let Some(StartWarning::Blocked(reason)) = self.selected_window_warning() {
            return Err(reason);
        }
        Ok(())
    }

    /// A escolha lembrada, se ela não está disponível agora.
    pub(super) fn missing_source(&self) -> Option<&SavedSource> {
        let saved = self.config.source.as_ref()?;
        let found = chosen_source(saved, self.pinned, &self.monitors, &self.windows);
        found.is_none().then_some(saved)
    }

    /// O aviso sobre a janela selecionada, se ela não estiver à vista.
    pub(super) fn selected_window_warning(&self) -> Option<StartWarning> {
        let window = self.windows.iter().find(|window| Some(window.id) == self.source)?;
        let minimized = (self.system.window_minimized)(window.id);
        let hidden = (self.system.window_hidden)(window.id);
        start_warning(&window.title, minimized, hidden)
    }

    /// Guarda uma escolha feita na lista.
    pub(super) fn remember_source(&mut self) {
        if let Some(id) = self.source {
            self.remember_source_id(id);
        }
    }

    fn remember_source_id(&mut self, id: SourceId) {
        if let Some(saved) = sources::describe(id, &self.monitors, &self.windows) {
            self.config.source = Some(saved);
            self.pinned = Some(id);
        }
    }

    pub(super) fn record_pending_source(&mut self, id: SourceId) -> Option<Source> {
        let source = self.selected_source()?.clone();
        let saved = sources::describe(id, &self.monitors, &self.windows)?;
        self.source_choices.retain(|(source, _)| source.id != id);
        self.source_choices.push((source.clone(), saved));
        Some(source)
    }

    /// Sem sessão para confirmar as escolhas feitas durante a preparação, a última passa a
    /// valer. Se a janela já fechou, fica o aviso de fonte ausente, não o monitor em silêncio.
    pub(super) fn keep_pending_choice(&mut self) {
        let Some((chosen, saved)) = self.source_choices.pop() else { return };
        self.source_choices.clear();
        self.pinned = self.pin_if_listed(&chosen);
        self.config.source = Some(saved);
    }

    /// Só prende o handle que ainda é a mesma tela ou janela (o título pode ter mudado).
    fn pin_if_listed(&self, chosen: &Source) -> Option<SourceId> {
        let mut listed = self.monitors.iter().chain(&self.windows);
        listed.any(|now| now.matches_capture(chosen)).then_some(chosen.id)
    }

    pub(super) fn refresh_sources(&mut self) {
        self.monitors = (self.system.monitors)();
        // O Windows não lista janelas escondidas. A escolhida continua na lista enquanto
        // existir: sem isso a escolha cairia sozinha no monitor.
        let selected = self.source;
        self.windows = merge_windows((self.system.windows)(), &self.windows, |id| {
            selected == Some(id) && !(self.system.source_gone)(id)
        });
        self.select_source();
    }

    /// Ajusta a seleção às listas atuais.
    pub(super) fn select_source(&mut self) {
        if let Some(id) = self.pinned
            && !self.monitors.iter().chain(&self.windows).any(|source| source.id == id)
            && (!matches!(id, SourceId::Window(_)) || (self.system.source_gone)(id))
        {
            self.pinned = None;
        }
        // Durante a transmissão a escolha não muda sozinha: a tela passaria a mostrar
        // algo que não está no ar.
        if matches!(self.stream, Stream::Idle) {
            let saved = self.config.source.as_ref();
            let (monitors, windows) = (&self.monitors, &self.windows);
            self.source = idle_source(saved, self.source, self.pinned, monitors, windows);
            // Uma que só entrou no lugar dela, com outro título, não é fixada.
            if self.source_matches_choice() {
                self.pinned = self.source;
            }
        }
    }

    /// Desfaz na tela uma troca de fonte ou formato que não deu certo, e avisa.
    pub(super) fn sync_choice(&mut self) {
        let Stream::Live(session) = &self.stream else {
            return;
        };
        for closed in session.take_closed_sources() {
            if self.pinned == Some(closed) {
                self.pinned = None;
            }
            self.source_choices.retain(|(source, _)| source.id != closed);
        }
        let rejected = session.rejected_switches();
        let (_, quality) = session.quality();
        self.config.resolution = quality.resolution;
        // Em 4K, a preferência de 60 fps continua guardada.
        if quality.fps != self.config.sent_fps() {
            self.config.fps = quality.fps;
        }
        // O teto de publicação da VPS vale só nesta live, inclusive ao cancelar a conexão.
        if session.vps_room.is_none() {
            self.config.max_bitrate_kbps = quality.max_bitrate_kbps;
        }
        let (active, expected) = session.active_source();
        if let Some(index) = self.source_choices.iter().position(|(source, _)| {
            source.id == active && expected.as_ref().is_none_or(|s| s == source)
        }) {
            let (chosen, saved) = self.source_choices.remove(index);
            // Se a lista mudou, salva o que foi escolhido, mas só prende o handle que ainda
            // é a mesma tela ou janela.
            self.pinned = self.pin_if_listed(&chosen);
            self.config.source = Some(saved);
        }
        // Cada recusa vale uma vez, para não desfazer uma escolha mais recente.
        if self.rejected_seen != rejected {
            self.rejected_seen = rejected;
            let (requested, _) = session.video_choice();
            self.source = Some(requested);
            self.notify(session.video_switch_problem().unwrap_or(SWITCH_FAILED));
        }
    }
}
