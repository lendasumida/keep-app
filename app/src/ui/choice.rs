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
/// Monitores são lembrados pela posição.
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
        SavedSource::Monitor { .. } => None,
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
        SavedSource::Monitor { index } => format!("Monitor {}", index + 1),
        SavedSource::Window { title, .. } => widgets::shorten(title, 40),
    }
}

/// O que dizer quando a escolha lembrada não está disponível e o atalho não pode valer.
pub(super) fn missing_text(saved: &SavedSource) -> String {
    let action = match saved {
        SavedSource::Monitor { .. } => "Conecte-o ou escolha outra tela",
        SavedSource::Window { .. } => "Abra a janela ou inicie a transmissão pelo Keep",
    };
    format!("“{}” não está disponível. {action}.", saved_name(saved))
}

/// O que a tela mostra como escolhido enquanto a transmissão está no ar.
pub(super) struct Choice<'a> {
    pub(super) source: &'a mut Option<SourceId>,
    pub(super) stretch: &'a mut bool,
}

/// Depois de uma troca que falhou, a tela volta a mostrar o que o vídeo está pedindo, que
/// é o que está no ar. `true` uma vez por falha.
pub(super) fn follow_rejected_switch(
    seen: &mut u32,
    rejected: u32,
    requested: (SourceId, bool),
    choice: Choice,
) -> bool {
    if *seen == rejected {
        return false;
    }
    *seen = rejected;
    (*choice.source, *choice.stretch) = (Some(requested.0), requested.1);
    true
}

impl KeepApp {
    /// A tela selecionada é a que a pessoa escolheu (ou ela nunca escolheu).
    fn source_matches_choice(&self) -> bool {
        let Some(saved) = &self.config.source else {
            return true;
        };
        self.source.is_some_and(|id| {
            sources::describe(id, &self.monitors, &self.windows).as_ref() == Some(saved)
        })
    }

    /// As listas precisam ser relidas: a escolha lembrada não é a selecionada, ou a
    /// selecionada foi fechada.
    pub(super) fn needs_refresh(&self) -> bool {
        !self.source_matches_choice() || self.source.is_some_and(self.system.source_gone)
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
            self.config.source = sources::describe(id, &self.monitors, &self.windows);
            self.pinned = Some(id);
        }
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
        let rejected = session.rejected_switches();
        let requested = session.video_choice();
        let shown = self.source;
        let choice = Choice { source: &mut self.source, stretch: &mut self.config.stretch };
        if !follow_rejected_switch(&mut self.rejected_seen, rejected, requested, choice) {
            return;
        }
        self.live_stretch = self.config.stretch;
        // Lembra a fonte que ficou no ar; se ela já foi fechada, a lembrança não muda.
        // Quando só o formato falhou, a janela lembrada continua a mesma.
        if self.source != shown
            && let Some(saved) =
                self.source.and_then(|id| sources::describe(id, &self.monitors, &self.windows))
        {
            self.config.source = Some(saved);
            self.pinned = self.source;
        }
        self.notify(SWITCH_FAILED);
    }
}
