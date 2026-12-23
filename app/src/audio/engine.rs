//! Mantém as capturas em dia com a seleção do usuário e entrega o áudio mixado.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::Result;

use super::{
    FRAME_DURATION, FRAME_LEN,
    capture::{Capture, CaptureKind, default_device_id},
    mixer::{Gain, SourceBuffer, soft_clip},
    sessions::{self, AudioApp, Process},
};
use crate::config::{AudioMode, AudioSelection, EXCEPT_REQUIRED};

/// Intervalo para notar apps abertos, fechados ou troca de dispositivo.
const RESCAN: Duration = Duration::from_millis(1500);
/// Em "tudo, menos um app", intervalo para notar o app abrindo: até lá, o som dele é
/// transmitido junto com o do computador.
const WATCH: Duration = Duration::from_millis(200);
/// Limite de instâncias independentes do mesmo programa.
const MAX_ROOTS: usize = 8;

/// Seleção compartilhada com a interface: mudanças valem durante a transmissão.
pub type SharedSelection = Arc<Mutex<AudioSelection>>;

struct ProgramRoute {
    mode: AudioMode,
    apps: BTreeSet<String>,
    except: Option<String>,
}

impl ProgramRoute {
    fn is_compatible_with(&self, current: &AudioSelection) -> bool {
        // Em Apps, acrescentar seleções não revoga nenhuma das capturas já autorizadas.
        // Mantém o som delas enquanto o WASAPI abre as novas.
        self.mode == current.mode
            && self.except == current.except
            && (self.apps == current.apps
                || (self.mode == AudioMode::Apps && self.apps.is_subset(&current.apps)))
    }
}

#[derive(Default)]
struct PublishedSources {
    programs: Option<ProgramRoute>,
    buffers: Vec<(CaptureKind, Arc<SourceBuffer>)>,
}

impl PublishedSources {
    fn new(selection: &AudioSelection, buffers: Vec<(CaptureKind, Arc<SourceBuffer>)>) -> Self {
        let programs = ProgramRoute {
            mode: selection.mode,
            apps: selection.apps.clone(),
            except: selection.except.clone(),
        };
        Self { programs: Some(programs), buffers }
    }
}

type Sources = Mutex<PublishedSources>;

struct Mix {
    programs: [f32; FRAME_LEN],
    microphone: [f32; FRAME_LEN],
    programs_gain: Gain,
    microphone_gain: Gain,
    programs_were_silent: bool,
    microphone_was_silent: bool,
}

impl Default for Mix {
    fn default() -> Self {
        Self {
            programs: [0.0; FRAME_LEN],
            microphone: [0.0; FRAME_LEN],
            programs_gain: Gain::default(),
            microphone_gain: Gain::default(),
            programs_were_silent: false,
            microphone_was_silent: false,
        }
    }
}

impl Mix {
    fn frame(&mut self, sources: &Sources, selection: &Mutex<AudioSelection>) -> &[f32] {
        let (sources, programs_volume, microphone_volume) = {
            // Lê a escolha e a publicação juntas. O gerenciador solta a seleção antes de
            // publicar e nunca adquire as travas na ordem oposta.
            let current = selection.lock().unwrap_or_else(|e| e.into_inner());
            let sources = sources.lock().unwrap_or_else(|e| e.into_inner());
            // Ao desmutar, a captura anterior ainda pode incluir o app que deve ficar de fora.
            let programs_volume = (!current.programs_muted
                && current.mode != AudioMode::Off
                && current.volume != 0
                && sources
                    .programs
                    .as_ref()
                    .is_some_and(|route| route.is_compatible_with(&current)))
            .then_some(current.volume);
            let microphone_volume = (current.microphone && current.microphone_volume != 0)
                .then_some(current.microphone_volume);
            (sources, programs_volume, microphone_volume)
        };
        // Em silêncio descarta a fila inteira; ao religar, limpa de novo para não tocar
        // o que entrou entre o último bloco mudo e este.
        let discard_programs = programs_volume.is_none() || self.programs_were_silent;
        let discard_microphone = microphone_volume.is_none() || self.microphone_was_silent;
        self.programs_were_silent = programs_volume.is_none();
        self.microphone_was_silent = microphone_volume.is_none();
        self.programs.fill(0.0);
        self.microphone.fill(0.0);
        for (kind, source) in &sources.buffers {
            let (group, discard) = if *kind == CaptureKind::Microphone {
                (&mut self.microphone, discard_microphone)
            } else {
                (&mut self.programs, discard_programs)
            };
            if discard {
                source.clear();
            } else {
                source.mix_into(group);
            }
        }
        drop(sources);
        if let Some(volume) = programs_volume.filter(|_| !discard_programs) {
            self.programs_gain.apply(&mut self.programs, volume as f32 / 100.0);
        }
        if let Some(volume) = microphone_volume.filter(|_| !discard_microphone) {
            self.microphone_gain.apply(&mut self.microphone, volume as f32 / 100.0);
            for (output, voice) in self.programs.iter_mut().zip(&self.microphone) {
                *output += voice;
            }
        }
        soft_clip(&mut self.programs);
        &self.programs
    }
}

pub struct AudioEngine {
    stop: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    problem: Arc<Mutex<Option<String>>>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioEngine {
    /// `sink` recebe blocos de 20 ms em estéreo intercalado, em ritmo constante.
    pub fn start(
        selection: SharedSelection,
        sink: impl FnMut(&[f32]) + Send + 'static,
    ) -> Result<Self> {
        Self::start_monitored(
            selection,
            None,
            #[cfg(test)]
            None,
            sink,
        )
    }

    pub(crate) fn start_monitored(
        selection: SharedSelection,
        probe: Option<Arc<crate::diagnostics::AudioProbe>>,
        #[cfg(test)] fixed: Option<(u32, &Capture)>,
        mut sink: impl FnMut(&[f32]) + Send + 'static,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU32::new(0));
        let problem = Arc::new(Mutex::new(None));
        let sources = Arc::<Sources>::default();

        let start_manager = || {
            let (stop, sources, problem) = (stop.clone(), sources.clone(), problem.clone());
            let selection = selection.clone();
            let probe = probe.clone();
            std::thread::Builder::new()
                .name("audio-manager".into())
                .spawn(move || manage(&selection, &sources, &problem, &stop, probe))
        };
        #[cfg(not(test))]
        let manager = Some(start_manager()?);
        // Em bancada não iniciar o gerenciador: ele resolveria um nome para
        // todos os processos do mesmo executável e voltaria a enumerá-los.
        #[cfg(test)]
        let manager = if let Some((pid, capture)) = fixed {
            let current = selection.lock().unwrap();
            anyhow::ensure!(current.mode == AudioMode::Apps && !current.microphone);
            let buffers = vec![(CaptureKind::Process(pid), capture.buffer.clone())];
            *sources.lock().unwrap() = PublishedSources::new(&current, buffers);
            if let Some(p) = &probe {
                let _ = capture.buffer.probe.set(p.clone());
            }
            None
        } else {
            Some(start_manager()?)
        };
        let mixer = {
            let (stop, level) = (stop.clone(), level.clone());
            std::thread::Builder::new().name("audio-mixer".into()).spawn(move || {
                let mut mix = Mix::default();
                let mut next = Instant::now();
                while !stop.load(Ordering::Acquire) {
                    next += FRAME_DURATION;
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else if now - next > Duration::from_millis(500) {
                        // O computador dormiu ou travou: não tenta recuperar o atraso.
                        next = now;
                    }
                    if let Some(p) = &probe {
                        p.observe(crate::diagnostics::AudioStage::Mixer, next.elapsed(), false);
                    }
                    let frame = mix.frame(&sources, &selection);
                    let peak = frame.iter().fold(0f32, |peak, s| peak.max(s.abs()));
                    level.store(peak.to_bits(), Ordering::Relaxed);
                    sink(frame);
                }
            })?
        };

        Ok(Self { stop, level, problem, threads: manager.into_iter().chain([mixer]).collect() })
    }

    /// Pico do último bloco, de 0 a 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Mensagem sobre uma fonte que não pôde ser capturada.
    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// O que capturar e, se algo precisou ficar mudo, o motivo.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub captures: HashSet<CaptureKind>,
    pub blocked: Option<String>,
    app_roots: Vec<u32>,
}

impl Plan {
    fn available_captures(
        &self,
        available: impl Iterator<Item = CaptureKind>,
        processes: &[Process],
    ) -> HashSet<CaptureKind> {
        let mut captures = HashSet::new();
        let mut roots = Vec::new();
        for kind in available {
            match kind {
                CaptureKind::Process(pid) => {
                    if self.app_roots.contains(&pid) {
                        roots.push(pid);
                    }
                }
                _ if self.captures.contains(&kind) => {
                    captures.insert(kind);
                }
                _ => {}
            }
        }
        // Um filho marcado só perde a captura quando a do pai já estiver disponível.
        if roots.len() > 1 {
            roots = sessions::prune_descendants(processes, roots);
        }
        captures.extend(roots.into_iter().map(CaptureKind::Process));
        captures
    }
}

/// Os processos vistos do app deixado de fora, enquanto a escolha for a mesma. Quando ele
/// fecha, um WebView2 dele pode continuar tocando para outra cópia, e só o PID do pai morto
/// ainda diz de quem é o som.
///
/// Limite conhecido: não dá para saber de quem é um WebView2 que já estava sem dono antes de
/// a live começar, e o som dele é transmitido.
#[derive(Default)]
struct ExcludedApp {
    exe: Option<String>,
    pids: HashSet<u32>,
    /// Os WebView2 do app que já perderam o dono: continuam dele mesmo que o PID do pai
    /// passe a outro programa.
    webviews: Vec<Process>,
}

impl ExcludedApp {
    /// Anota os processos abertos e devolve os WebView2 sem dono que são do app.
    fn orphans(&mut self, selection: &AudioSelection, processes: Option<&[Process]>) -> Vec<u32> {
        let exe = selection.valid_exception().filter(|_| selection.mode == AudioMode::SystemExcept);
        if self.exe.as_deref() != exe {
            *self = Self { exe: exe.map(str::to_owned), ..Default::default() };
        }
        // Sem a listagem, o som já fica bloqueado; o que se sabe vale para a próxima.
        if let (Some(exe), Some(processes)) = (exe, processes) {
            // Um PID que hoje é de outro programa não diz mais nada sobre o app.
            for process in processes {
                if process.exe == exe {
                    self.pids.insert(process.pid);
                } else {
                    self.pids.remove(&process.pid);
                }
            }
            self.webviews.retain(|webview| processes.contains(webview));
            let ownerless = sessions::root_pids(processes, sessions::WEBVIEW_HOST);
            for process in processes.iter().filter(|p| ownerless.contains(&p.pid)) {
                if self.pids.contains(&process.parent) && !self.webviews.contains(process) {
                    self.webviews.push(process.clone());
                }
            }
        }
        self.webviews.iter().map(|webview| webview.pid).collect()
    }
}

/// Quais capturas a seleção atual pede. `processes` é `None` quando o Windows não deixou
/// listar os programas abertos. `orphans` são os WebView2 que o app deixado de fora largou
/// (veja [`ExcludedApp`]): contam como mais raízes dele.
pub fn plan(selection: &AudioSelection, processes: Option<&[Process]>, orphans: &[u32]) -> Plan {
    let mut plan = Plan::default();
    match selection.mode {
        AudioMode::Apps => {
            if processes.is_none() && !selection.apps.is_empty() {
                plan.blocked = Some(
                    "Não foi possível conferir os programas abertos. O som dos apps marcados não \
                     está sendo transmitido."
                        .to_owned(),
                );
            }
            let list = processes.unwrap_or_default();
            for exe in &selection.apps {
                plan.app_roots.extend(sessions::root_pids(list, exe).into_iter().take(MAX_ROOTS));
            }
            // Um app marcado pode ter sido aberto por outro marcado: sua árvore já está na
            // captura do primeiro.
            plan.captures.extend(
                sessions::prune_descendants(list, plan.app_roots.clone())
                    .into_iter()
                    .map(CaptureKind::Process),
            );
        }
        AudioMode::SystemExcept => match except(selection.valid_exception(), processes, orphans) {
            Ok(kind) => {
                plan.captures.insert(kind);
            }
            Err(reason) => plan.blocked = Some(reason),
        },
        AudioMode::System => {
            plan.captures.insert(CaptureKind::System);
        }
        AudioMode::Off => {}
    }
    if selection.microphone {
        plan.captures.insert(CaptureKind::Microphone);
    }
    plan
}

/// A captura de "tudo, menos um app". Sem app válido escolhido ou sem garantia de que ele
/// fica de fora, o som do computador não é capturado: é melhor ficar mudo que transmitir
/// o que deveria ficar fora.
fn except(
    exe: Option<&str>,
    processes: Option<&[Process]>,
    orphans: &[u32],
) -> Result<CaptureKind, String> {
    let Some(exe) = exe else {
        return Err(EXCEPT_REQUIRED.to_owned());
    };
    let Some(processes) = processes else {
        return Err("Não foi possível conferir os programas abertos. O som do computador não \
                    está sendo transmitido, para o app deixado de fora não vazar. O som do computador volta quando for \
                    possível conferir os programas abertos de novo."
            .to_owned());
    };
    let mut roots = sessions::root_pids(processes, exe);
    let copies = roots.clone();
    roots.extend(orphans);
    // Com o app fechado não há o que excluir.
    if roots.is_empty() {
        return Ok(CaptureKind::System);
    }
    // O Windows deixa de fora uma única árvore de processos.
    sessions::covering_root(processes, &roots).map(CaptureKind::AllExcept).ok_or_else(|| {
        let name = AudioApp::display_name(exe);
        if copies.is_empty() {
            format!(
                "{name} fechou, mas deixou mais de um processo aberto, e o Windows só deixa um de \
                 fora. O som do computador não está sendo transmitido; ele volta quando só um \
                 ficar aberto: espere ou reinicie o computador."
            )
        } else if sessions::covering_root(processes, &copies).is_some() {
            format!(
                "{name} está aberto e ainda tem processo de uma cópia que fechou, e o Windows só \
                 deixa um de fora. O som do computador não está sendo transmitido; ele volta \
                 quando só um ficar aberto: feche o app e espere."
            )
        } else {
            format!(
                "{name} está aberto mais de uma vez, e o Windows só deixa uma cópia de fora. O \
                 som do computador não está sendo transmitido; ele volta quando só uma cópia \
                 ficar aberta: feche as outras ou reabra o app."
            )
        }
    })
}

/// O que dizer quando uma captura não abre.
fn failure_text(kind: CaptureKind) -> &'static str {
    match kind {
        CaptureKind::Microphone => "Microfone indisponível.",
        CaptureKind::System => "Áudio do sistema indisponível.",
        CaptureKind::AllExcept(_) => {
            "O som do computador não está sendo transmitido: não foi possível capturá-lo \
             deixando o app de fora."
        }
        CaptureKind::Process(_) => "Não foi possível capturar o áudio de um dos apps.",
    }
}

/// O aviso que a pessoa vê, juntando o que ficou mudo de propósito e o que falhou.
fn problem_text(blocked: Option<String>, failures: BTreeSet<&'static str>) -> Option<String> {
    let parts: Vec<String> =
        blocked.into_iter().chain(failures.into_iter().map(str::to_owned)).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Listar os processos é a parte cara da verificação; só os modos por app precisam.
fn needs_processes(selection: &AudioSelection) -> bool {
    match selection.mode {
        AudioMode::Apps => !selection.apps.is_empty(),
        AudioMode::SystemExcept => selection.valid_exception().is_some(),
        AudioMode::System | AudioMode::Off => false,
    }
}

/// Se os programas abertos precisam ser conferidos a cada `WATCH`: só quando um app deve
/// ficar de fora, porque aí a demora para notá-lo vaza o som dele.
fn watches(selection: &AudioSelection) -> bool {
    selection.mode == AudioMode::SystemExcept && selection.valid_exception().is_some()
}

/// Se esta falha de listagem é nova e merece ir para o log: enquanto ela persiste, a
/// conferência se repete várias vezes por segundo.
fn newly_failing(failing: &mut bool, failed: bool) -> bool {
    let was = std::mem::replace(failing, failed);
    failed && !was
}

/// Os volumes e o mudo dos programas valem na mistura, sem listar os apps ou refazer capturas.
fn captures_changed(applied: Option<&AudioSelection>, current: &AudioSelection) -> bool {
    applied.is_none_or(|applied| {
        // Desmontada campo a campo: um campo novo obriga a decidir aqui.
        let AudioSelection {
            mode,
            apps,
            except,
            microphone,
            volume: _,
            microphone_volume: _,
            programs_muted: _,
        } = current;
        (mode, apps, except, microphone)
            != (&applied.mode, &applied.apps, &applied.except, &applied.microphone)
    })
}

/// Tira do mapa o que não deve mais valer e o devolve, sem soltar nada ainda: quem chama
/// decide o que fazer antes de largar (e esperar) cada valor.
fn revoke<K: Eq + std::hash::Hash + Copy, C>(
    captures: &mut HashMap<K, C>,
    keep: impl Fn(&K, &C) -> bool,
) -> Vec<C> {
    let revoked: Vec<K> =
        captures.iter().filter(|(kind, capture)| !keep(kind, capture)).map(|(k, _)| *k).collect();
    revoked.into_iter().filter_map(|kind| captures.remove(&kind)).collect()
}

fn manage(
    selection: &SharedSelection,
    sources: &Sources,
    problem: &Mutex<Option<String>>,
    stop: &AtomicBool,
    probe: Option<Arc<crate::diagnostics::AudioProbe>>,
) {
    let mut captures = HashMap::<CaptureKind, Capture>::new();
    let mut applied = None;
    let mut scanned = Instant::now();
    // O plano da última passada completa e a hora da última listagem de programas.
    let mut planned = Plan::default();
    let mut listed = Instant::now();
    let mut listing_failing = false;
    let mut excluded = ExcludedApp::default();
    // Falhas já registradas: cada uma é tentada de novo a cada verificação.
    let mut reported = HashSet::new();
    while !stop.load(Ordering::Acquire) {
        // A escolha só é copiada quando há o que conferir; a trava é solta antes disso.
        let due = {
            let current = selection.lock().unwrap_or_else(|e| e.into_inner());
            let full = captures_changed(applied.as_ref(), &current) || scanned.elapsed() >= RESCAN;
            (full || (watches(&current) && listed.elapsed() >= WATCH))
                .then(|| (current.clone(), full))
        };
        if let Some((current, full)) = due {
            let processes = if needs_processes(&current) {
                let result = sessions::processes();
                listed = Instant::now();
                if newly_failing(&mut listing_failing, result.is_err())
                    && let Err(error) = &result
                {
                    log::warn!("não foi possível listar processos: {error:#}");
                }
                result.ok()
            } else {
                Some(Vec::new())
            };
            let orphans = excluded.orphans(&current, processes.as_deref());
            let next = plan(&current, processes.as_deref(), &orphans);
            // Fora de hora, só um plano diferente justifica mexer nas capturas: o
            // dispositivo e o que falhou ao abrir esperam a próxima `RESCAN`.
            if !full && next == planned {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            let processes = processes.as_deref().unwrap_or_default();
            let available = next.available_captures(
                captures.iter().filter_map(|(&kind, capture)| capture.is_alive().then_some(kind)),
                processes,
            );
            let wanted = &next.captures;
            let revoked = revoke(&mut captures, |kind, capture| {
                available.contains(kind)
                    && capture.is_alive()
                    && (capture.device_id.is_none()
                        || capture.device_id == default_device_id(*kind))
            });
            if !revoked.is_empty() {
                // O mixer deixa de ler as fontes revogadas antes de esperar pelas threads
                // delas: parar uma captura pode demorar, e o som antigo não pode continuar.
                publish_sources(sources, &current, &captures);
                for capture in &revoked {
                    capture.buffer.clear();
                }
            }
            drop(revoked);
            let mut failures = BTreeSet::new();
            reported.retain(|kind| wanted.contains(kind));
            for &kind in wanted {
                // Com o motor parando, abrir o que falta só atrasaria o encerramento.
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if captures.contains_key(&kind) {
                    continue;
                }
                match Capture::start(kind) {
                    Ok(capture) => {
                        if let Some(p) = &probe {
                            let _ = capture.buffer.probe.set(p.clone());
                        }
                        reported.remove(&kind);
                        captures.insert(kind, capture);
                    }
                    Err(error) => {
                        if reported.insert(kind) {
                            log::warn!("não foi possível capturar {kind:?}: {error:#}");
                        }
                        failures.insert(failure_text(kind));
                    }
                }
            }
            *problem.lock().unwrap_or_else(|e| e.into_inner()) =
                problem_text(next.blocked.clone(), failures);
            let replaced = if current.mode == AudioMode::Apps {
                let available = next.available_captures(
                    captures
                        .iter()
                        .filter_map(|(&kind, capture)| capture.is_alive().then_some(kind)),
                    processes,
                );
                // Troca a publicação inteira para nunca misturar pai e filho no mesmo bloco.
                revoke(&mut captures, |kind, _| available.contains(kind))
            } else {
                Vec::new()
            };
            publish_sources(sources, &current, &captures);
            drop(replaced);
            planned = next;
            applied = Some(current);
            scanned = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    *sources.lock().unwrap_or_else(|e| e.into_inner()) = PublishedSources::default();
}

fn publish_sources(
    sources: &Sources,
    selection: &AudioSelection,
    captures: &HashMap<CaptureKind, Capture>,
) {
    let buffers = captures.iter().map(|(&kind, capture)| (kind, capture.buffer.clone())).collect();
    let published = PublishedSources::new(selection, buffers);
    *sources.lock().unwrap_or_else(|e| e.into_inner()) = published;
}

#[cfg(test)]
mod revocation_tests {
    use super::*;

    #[test]
    fn revoked_captures_leave_the_map_before_anything_waits_on_them() {
        let mut captures: HashMap<u32, &str> = HashMap::from([(1, "fica"), (2, "sai"), (3, "sai")]);
        let mut revoked = revoke(&mut captures, |_, name| *name == "fica");
        revoked.sort_unstable();
        assert_eq!(revoked, ["sai", "sai"]);
        assert_eq!(captures.len(), 1);
        assert!(revoke(&mut captures, |_, _| true).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::{super::sessions::tests::webview_apps, *};

    /// O plano sem nenhum WebView2 largado pelo app deixado de fora.
    fn plan(selection: &AudioSelection, processes: Option<&[Process]>) -> Plan {
        super::plan(selection, processes, &[])
    }

    fn processes() -> Vec<Process> {
        let p = |pid, parent, exe: &str| Process { pid, parent, exe: exe.into() };
        vec![p(10, 1, "game.exe"), p(20, 1, "discord.exe"), p(21, 20, "discord.exe")]
    }

    #[test]
    fn captures_only_marked_apps_plus_microphone() {
        let selection = AudioSelection {
            apps: ["game.exe".to_owned(), "closed.exe".to_owned()].into(),
            microphone: true,
            ..Default::default()
        };
        assert_eq!(
            plan(&selection, Some(&processes())).captures,
            HashSet::from([CaptureKind::Process(10), CaptureKind::Microphone])
        );
    }

    #[test]
    fn excluding_a_closed_app_captures_the_whole_system() {
        let mut selection = AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some("discord.exe".into()),
            ..Default::default()
        };
        let captured = |selection: &AudioSelection| plan(selection, Some(&processes())).captures;
        assert_eq!(captured(&selection), HashSet::from([CaptureKind::AllExcept(20)]));
        selection.except = Some("closed.exe".into());
        assert_eq!(captured(&selection), HashSet::from([CaptureKind::System]));
    }

    #[test]
    fn one_app_inside_another_tree_is_excluded_from_the_top() {
        let selection = AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some("discord.exe".into()),
            ..Default::default()
        };
        // O Discord reaberto por um auxiliar dele mesmo continua na mesma árvore.
        let mut nested = processes();
        nested.push(Process { pid: 30, parent: 31, exe: "discord.exe".into() });
        nested.push(Process { pid: 31, parent: 20, exe: "helper.exe".into() });
        assert_eq!(
            plan(&selection, Some(&nested)).captures,
            HashSet::from([CaptureKind::AllExcept(20)])
        );
    }

    #[test]
    fn says_why_the_marked_apps_are_silent_when_programs_cannot_be_listed() {
        let mut selection =
            AudioSelection { apps: ["game.exe".to_owned()].into(), ..Default::default() };
        let silent = plan(&selection, None);
        assert!(silent.captures.is_empty());
        assert!(silent.blocked.unwrap().contains("não está sendo transmitido"));
        // Sem app marcado não há som para perder.
        selection.apps.clear();
        assert_eq!(plan(&selection, None).blocked, None);
    }

    #[test]
    fn every_silent_source_is_reported() {
        let none = BTreeSet::new;
        assert_eq!(problem_text(None, none()), None);
        let both = BTreeSet::from([
            failure_text(CaptureKind::Microphone),
            failure_text(CaptureKind::Process(1)),
        ]);
        let text = problem_text(None, both).unwrap();
        assert!(text.contains("Microfone indisponível."), "{text}");
        assert!(text.contains("um dos apps"), "{text}");
        // O motivo de ficar mudo vem primeiro, sem esconder o microfone.
        let mic = BTreeSet::from([failure_text(CaptureKind::Microphone)]);
        assert_eq!(
            problem_text(Some("Motivo.".into()), mic).as_deref(),
            Some("Motivo. Microfone indisponível.")
        );
        // "Tudo, menos um app" que não abre deixa o computador inteiro mudo.
        let text = failure_text(CaptureKind::AllExcept(1));
        assert!(text.starts_with("O som do computador não está sendo transmitido"), "{text}");
    }

    #[test]
    fn mutes_the_computer_when_the_excluded_app_cannot_be_left_out() {
        let selection = AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some("discord.exe".into()),
            microphone: true,
            ..Default::default()
        };
        // Uma segunda cópia, aberta à parte: nada do computador pode ser capturado.
        let mut twice = processes();
        twice.push(Process { pid: 30, parent: 1, exe: "discord.exe".into() });
        for list in [Some(twice.as_slice()), None] {
            let plan = plan(&selection, list);
            // O microfone não depende disso.
            assert_eq!(plan.captures, HashSet::from([CaptureKind::Microphone]));
            assert!(plan.blocked.is_some());
        }
        let reason = plan(&selection, Some(&twice)).blocked.unwrap();
        assert!(reason.starts_with("Discord está aberto mais de uma vez"), "{reason}");
        // "Desligado" parecia falar dos alto-falantes; e o aviso do Windows corta em 255.
        for list in [Some(twice.as_slice()), None] {
            let reason = plan(&selection, list).blocked.unwrap();
            assert!(reason.contains("não está sendo transmitido"), "{reason}");
            assert!(reason.chars().count() + 30 < 255, "{reason}");
        }
        assert_eq!(plan(&selection, Some(&processes())).blocked, None);
    }

    #[test]
    fn missing_exclusion_never_requests_system_audio() {
        let listed = processes();
        for except in [None, Some(String::new()), Some("   ".to_owned())] {
            for processes in [None, Some(listed.as_slice())] {
                for microphone in [false, true] {
                    let selection = AudioSelection {
                        mode: AudioMode::SystemExcept,
                        except: except.clone(),
                        microphone,
                        ..Default::default()
                    };
                    let result = plan(&selection, processes);
                    assert!(result.blocked.is_some(), "{selection:?}");
                    assert!(!result.captures.contains(&CaptureKind::System), "{selection:?}");
                    assert_eq!(result.captures.contains(&CaptureKind::Microphone), microphone);
                    assert_eq!(result.captures.len(), usize::from(microphone), "{selection:?}");
                }
            }
        }
    }

    #[test]
    fn a_saved_webview_exclusion_never_requests_system_audio() {
        // Gravado por uma versão que listava todos os apps WebView2 com esse nome.
        let apps = webview_apps();
        let mut orphan = processes();
        orphan.push(Process { pid: 30, parent: 77, exe: sessions::WEBVIEW_HOST.into() });
        let closed = processes();
        for except in [sessions::WEBVIEW_HOST, "MSEdgeWebView2.exe", " msedgewebview2.exe "] {
            for list in [Some(apps.as_slice()), Some(&orphan), Some(&closed), None] {
                let selection = AudioSelection {
                    mode: AudioMode::SystemExcept,
                    except: Some(except.to_owned()),
                    microphone: true,
                    ..Default::default()
                };
                let plan = plan(&selection, list);
                assert_eq!(plan.captures, HashSet::from([CaptureKind::Microphone]), "{except:?}");
                assert_eq!(plan.blocked.as_deref(), Some(EXCEPT_REQUIRED), "{except:?}");
            }
        }
    }

    #[test]
    fn a_webview_app_is_captured_or_left_out_by_its_own_name() {
        let list = webview_apps();
        let mut selection =
            AudioSelection { apps: ["whatsapp.root.exe".to_owned()].into(), ..Default::default() };
        let captured = |selection: &AudioSelection| plan(selection, Some(&list)).captures;
        assert_eq!(captured(&selection), HashSet::from([CaptureKind::Process(10)]));
        // O nome comum, marcado antes, não leva ao ar o som de nenhum dos dois.
        selection.apps = [sessions::WEBVIEW_HOST.to_owned()].into();
        assert!(captured(&selection).is_empty());
        selection.mode = AudioMode::SystemExcept;
        selection.except = Some("whatsapp.root.exe".into());
        assert_eq!(captured(&selection), HashSet::from([CaptureKind::AllExcept(10)]));
    }

    fn excluding(exe: &str) -> AudioSelection {
        AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some(exe.into()),
            ..Default::default()
        }
    }

    /// O que o motor faz a cada conferência, com a memória do app deixado de fora.
    fn scan(
        excluded: &mut ExcludedApp,
        selection: &AudioSelection,
        list: Option<&[Process]>,
    ) -> Plan {
        let orphans = excluded.orphans(selection, list);
        super::plan(selection, list, &orphans)
    }

    fn without(list: &[Process], pids: &[u32]) -> Vec<Process> {
        list.iter().filter(|p| !pids.contains(&p.pid)).cloned().collect()
    }

    #[test]
    fn a_webview_left_behind_by_the_excluded_app_stays_out() {
        let selection = excluding("whatsapp.root.exe");
        let mut excluded = ExcludedApp::default();
        let open = webview_apps();
        let captured = |plan: Plan| plan.captures;
        assert_eq!(
            captured(scan(&mut excluded, &selection, Some(&open))),
            HashSet::from([CaptureKind::AllExcept(10)])
        );
        let closed = without(&open, &[10]);
        // Vale enquanto o WebView2 durar, não só na primeira conferência.
        for _ in 0..3 {
            assert_eq!(
                captured(scan(&mut excluded, &selection, Some(&closed))),
                HashSet::from([CaptureKind::AllExcept(11)])
            );
            // Uma listagem que falha não apaga o que já se sabe.
            assert!(scan(&mut excluded, &selection, None).blocked.is_some());
        }
        let gone = without(&closed, &[11, 12]);
        assert_eq!(
            captured(scan(&mut excluded, &selection, Some(&gone))),
            HashSet::from([CaptureKind::System])
        );
    }

    #[test]
    fn a_webview_left_behind_with_another_copy_open_blocks_the_computer_sound() {
        let selection = excluding("whatsapp.root.exe");
        let mut excluded = ExcludedApp::default();
        let mut list = webview_apps();
        list.push(Process { pid: 50, parent: 1, exe: "whatsapp.root.exe".into() });
        assert!(scan(&mut excluded, &selection, Some(&list)).blocked.is_some(), "duas cópias");
        // A cópia que abriu o WebView2 fecha, e ele segue tocando para a outra.
        let plan = scan(&mut excluded, &selection, Some(&without(&list, &[10])));
        assert!(plan.captures.is_empty(), "{plan:?}");
        let reason = plan.blocked.unwrap();
        assert!(reason.starts_with("Whatsapp está aberto e ainda tem"), "{reason}");
        let plan = scan(&mut excluded, &selection, Some(&without(&list, &[10, 11, 12])));
        assert_eq!(plan.captures, HashSet::from([CaptureKind::AllExcept(50)]));
    }

    #[test]
    fn the_reason_does_not_talk_about_copies_when_only_webviews_are_left() {
        let selection = excluding("whatsapp.root.exe");
        let mut excluded = ExcludedApp::default();
        let mut list = webview_apps();
        list.push(Process { pid: 13, parent: 10, exe: sessions::WEBVIEW_HOST.into() });
        scan(&mut excluded, &selection, Some(&list));
        // O app fechou e deixou dois WebView2, um ao lado do outro.
        let closed = without(&list, &[10]);
        let plan = scan(&mut excluded, &selection, Some(&closed));
        assert!(plan.captures.is_empty(), "{plan:?}");
        let left = plan.blocked.unwrap();
        assert!(left.starts_with("Whatsapp fechou, mas deixou"), "{left}");
        // Aberto uma vez só, com os dois ainda por perto.
        let mut again = closed.clone();
        again.push(Process { pid: 50, parent: 1, exe: "whatsapp.root.exe".into() });
        let one = scan(&mut excluded, &selection, Some(&again)).blocked.unwrap();
        assert!(one.starts_with("Whatsapp está aberto e ainda tem"), "{one}");
        // Com duas cópias de verdade, o motivo é esse.
        again.push(Process { pid: 60, parent: 1, exe: "whatsapp.root.exe".into() });
        let two = scan(&mut excluded, &selection, Some(&again)).blocked.unwrap();
        assert!(two.starts_with("Whatsapp está aberto mais de uma vez"), "{two}");
        for reason in [left, one, two] {
            assert!(reason.contains("O som do computador não está sendo transmitido"), "{reason}");
            assert!(reason.contains("ele volta quando"), "{reason}");
            assert!(reason.chars().count() + 30 < 255, "{reason}");
        }
        // Quando só um fica, o som volta sem ele.
        let plan = scan(&mut excluded, &selection, Some(&without(&closed, &[13])));
        assert_eq!(plan.captures, HashSet::from([CaptureKind::AllExcept(11)]));
    }

    #[test]
    fn a_webview_left_behind_by_another_app_does_not_change_the_exclusion() {
        let selection = excluding("discord.exe");
        let mut excluded = ExcludedApp::default();
        let mut list = webview_apps();
        list.push(Process { pid: 40, parent: 1, exe: "discord.exe".into() });
        let whatsapp_closed = without(&list, &[10]);
        for list in [&list, &whatsapp_closed] {
            let plan = scan(&mut excluded, &selection, Some(list));
            assert_eq!(plan.captures, HashSet::from([CaptureKind::AllExcept(40)]));
        }
        let both_closed = without(&whatsapp_closed, &[40]);
        let plan = scan(&mut excluded, &selection, Some(&both_closed));
        assert_eq!(plan.captures, HashSet::from([CaptureKind::System]));
    }

    #[test]
    fn a_remembered_pid_now_used_by_another_program_does_not_count() {
        let selection = excluding("whatsapp.root.exe");
        let mut excluded = ExcludedApp::default();
        let app = Process { pid: 10, parent: 1, exe: "whatsapp.root.exe".into() };
        scan(&mut excluded, &selection, Some(&[app]));
        let mut list = vec![
            Process { pid: 10, parent: 1, exe: "raycast.exe".into() },
            Process { pid: 11, parent: 10, exe: sessions::WEBVIEW_HOST.into() },
        ];
        let system = HashSet::from([CaptureKind::System]);
        assert_eq!(scan(&mut excluded, &selection, Some(&list)).captures, system);
        // Nem depois que esse outro programa fecha.
        list.remove(0);
        assert_eq!(scan(&mut excluded, &selection, Some(&list)).captures, system);
    }

    #[test]
    fn a_webview_already_left_behind_stays_out_when_the_parent_pid_is_reused() {
        let selection = excluding("whatsapp.root.exe");
        let mut excluded = ExcludedApp::default();
        let open = webview_apps();
        let mut list = without(&open, &[10]);
        scan(&mut excluded, &selection, Some(&open));
        scan(&mut excluded, &selection, Some(&list));
        list.push(Process { pid: 10, parent: 1, exe: "editor.exe".into() });
        let plan = scan(&mut excluded, &selection, Some(&list));
        assert_eq!(plan.captures, HashSet::from([CaptureKind::AllExcept(11)]));
    }

    #[test]
    fn changing_the_exclusion_or_the_mode_forgets_the_old_app() {
        let selection = excluding("whatsapp.root.exe");
        let system = AudioSelection { mode: AudioMode::System, ..selection.clone() };
        let open = webview_apps();
        let closed = without(&open, &[10]);
        for other in [excluding("discord.exe"), system] {
            let mut excluded = ExcludedApp::default();
            scan(&mut excluded, &selection, Some(&open));
            let plan = scan(&mut excluded, &other, Some(&closed));
            assert_eq!(plan.captures, HashSet::from([CaptureKind::System]));
            let plan = scan(&mut excluded, &selection, Some(&closed));
            assert_eq!(plan.captures, HashSet::from([CaptureKind::System]), "lembrou");
        }
        // Volumes e mudo não são outra escolha.
        let mut excluded = ExcludedApp::default();
        scan(&mut excluded, &selection, Some(&open));
        let louder = AudioSelection { volume: 200, programs_muted: true, ..selection };
        let plan = scan(&mut excluded, &louder, Some(&closed));
        assert_eq!(plan.captures, HashSet::from([CaptureKind::AllExcept(11)]));
    }

    #[test]
    fn each_blocked_reason_says_what_brings_the_computer_sound_back() {
        let selection = |except: Option<&str>| AudioSelection {
            mode: AudioMode::SystemExcept,
            except: except.map(str::to_owned),
            ..Default::default()
        };
        let mut twice = processes();
        twice.push(Process { pid: 30, parent: 1, exe: "discord.exe".into() });
        let choose =
            ("Escolha qual app fica de fora.", "só volta a ser transmitido depois dessa escolha.");
        let listing = (
            "Não foi possível conferir os programas abertos.",
            "O som do computador volta quando for possível conferir os programas abertos de novo.",
        );
        let copies = (
            "Discord está aberto mais de uma vez",
            "ele volta quando só uma cópia ficar aberta: feche as outras ou reabra o app.",
        );
        let cases = [
            (plan(&selection(None), Some(&processes())), choose),
            (plan(&selection(Some("  ")), None), choose),
            (plan(&selection(Some("discord.exe")), None), listing),
            (plan(&selection(Some("discord.exe")), Some(&twice)), copies),
        ];
        for (plan, (start, resume)) in cases {
            let reason = plan.blocked.unwrap();
            assert!(reason.starts_with(start), "{reason}");
            assert!(reason.contains(resume), "{reason}");
            assert!(reason.contains("O som do computador"), "{reason}");
            assert!(reason.chars().count() + 30 < 255, "{reason}");
        }
    }

    #[test]
    fn blocking_and_resuming_the_exclusion_drops_the_old_system_audio() {
        let valid = AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some("discord.exe".into()),
            ..Default::default()
        };
        let missing = AudioSelection { except: None, ..valid.clone() };
        let list = processes();
        let alive = || [CaptureKind::AllExcept(20)].into_iter();
        // O plano bloqueado deixa de querer a captura em andamento: o motor a revoga e
        // limpa a fila dela (`revoke` e `buffer.clear()` em `run`).
        let kept = plan(&valid, Some(&list)).available_captures(alive(), &list);
        assert!(kept.contains(&CaptureKind::AllExcept(20)));
        assert!(plan(&missing, Some(&list)).available_captures(alive(), &list).is_empty());

        let source = Arc::new(SourceBuffer::default());
        let sources = Mutex::new(PublishedSources::new(
            &valid,
            vec![(CaptureKind::AllExcept(20), source.clone())],
        ));
        let mut selection = Mutex::new(valid.clone());
        let mut mix = Mix::default();
        let mut draw = |current: &AudioSelection| {
            *selection.get_mut().unwrap() = current.clone();
            mix.frame(&sources, &selection).to_vec()
        };
        source.push(&[0.25; FRAME_LEN * 2]);
        assert!(draw(&valid).iter().all(|&s| s == 0.25));
        // Bloqueado: o som que sobrou na fila é descartado, não tocado.
        source.push(&[0.5; FRAME_LEN * 2]);
        assert!(draw(&missing).iter().all(|&s| s == 0.0));
        let mut left = [0.0; FRAME_LEN];
        source.mix_into(&mut left);
        assert!(left.iter().all(|&s| s == 0.0), "ainda há áudio antigo na fila");
        // Reativado: o que entrou durante o bloqueio não aparece; só o som novo.
        source.push(&[0.5; FRAME_LEN * 2]);
        assert!(draw(&valid).iter().all(|&s| s == 0.0), "repetiu som antigo");
        source.push(&[0.125; FRAME_LEN * 2]);
        assert!(draw(&valid).iter().all(|&s| s == 0.125));
    }

    #[test]
    fn processes_are_listed_only_when_an_app_is_named() {
        let mut selection = AudioSelection::default();
        assert!(!needs_processes(&selection));
        selection.apps.insert("game.exe".into());
        assert!(needs_processes(&selection));
        selection.mode = AudioMode::SystemExcept;
        assert!(!needs_processes(&selection));
        selection.except = Some("discord.exe".into());
        assert!(needs_processes(&selection));
        selection.mode = AudioMode::System;
        assert!(!needs_processes(&selection));
    }

    #[test]
    fn only_leaving_an_app_out_is_watched_closely() {
        let mut selection = AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some("discord.exe".into()),
            apps: ["game.exe".to_owned()].into(),
            ..Default::default()
        };
        assert!(watches(&selection));
        for mode in [AudioMode::Apps, AudioMode::System, AudioMode::Off] {
            selection.mode = mode;
            assert!(!watches(&selection), "{:?}", selection.mode);
        }
        selection.mode = AudioMode::SystemExcept;
        for blank in [None, Some(String::new()), Some("  ".to_owned())] {
            selection.except = blank;
            assert!(!watches(&selection));
            assert!(!needs_processes(&selection));
        }
    }

    #[test]
    fn opening_the_excluded_app_changes_the_plan() {
        let selection = AudioSelection {
            mode: AudioMode::SystemExcept,
            except: Some("discord.exe".into()),
            ..Default::default()
        };
        let mut list = vec![Process { pid: 10, parent: 1, exe: "game.exe".into() }];
        let closed = plan(&selection, Some(&list));
        // Um programa sem relação não refaz as capturas.
        list.push(Process { pid: 40, parent: 1, exe: "editor.exe".into() });
        assert_eq!(plan(&selection, Some(&list)), closed);
        list.push(Process { pid: 20, parent: 1, exe: "discord.exe".into() });
        assert_ne!(plan(&selection, Some(&list)), closed);
    }

    #[test]
    fn a_listing_that_keeps_failing_is_logged_once() {
        let mut failing = false;
        assert!(!newly_failing(&mut failing, false));
        assert!(newly_failing(&mut failing, true));
        assert!(!newly_failing(&mut failing, true));
        // Depois de voltar a funcionar, uma falha nova é avisada de novo.
        assert!(!newly_failing(&mut failing, false));
        assert!(newly_failing(&mut failing, true));
    }

    #[test]
    fn changing_gains_or_muting_programs_keeps_the_captures() {
        let applied = AudioSelection::default();
        let changed = |change: fn(&mut AudioSelection)| {
            let mut current = applied.clone();
            change(&mut current);
            captures_changed(Some(&applied), &current)
        };
        assert!(captures_changed(None, &applied), "a primeira vez sempre captura");
        assert!(!changed(|_| {}));
        assert!(!changed(|selection| selection.volume = 250));
        assert!(!changed(|selection| selection.microphone_volume = 75));
        assert!(!changed(|selection| selection.programs_muted = true));
        assert!(changed(|selection| selection.mode = AudioMode::System));
        assert!(changed(|selection| selection.microphone = true));
        assert!(changed(|selection| selection.except = Some("discord.exe".into())));
        assert!(changed(|selection| {
            selection.apps.insert("game.exe".into());
        }));
    }

    #[test]
    fn off_captures_nothing() {
        let selection = AudioSelection { mode: AudioMode::Off, ..Default::default() };
        assert_eq!(plan(&selection, Some(&processes())), Plan::default());
    }

    #[test]
    fn turning_off_the_microphone_removes_only_its_capture() {
        let mut selection = AudioSelection {
            mode: AudioMode::System,
            microphone: true,
            programs_muted: true,
            ..Default::default()
        };
        let captures = |selection: &AudioSelection| plan(selection, None).captures;
        assert_eq!(
            captures(&selection),
            HashSet::from([CaptureKind::System, CaptureKind::Microphone])
        );
        selection.microphone = false;
        assert_eq!(captures(&selection), HashSet::from([CaptureKind::System]));
    }

    #[test]
    fn each_gain_only_changes_its_own_group() {
        let programs = Arc::new(SourceBuffer::default());
        let microphone = Arc::new(SourceBuffer::default());
        let mut selection = AudioSelection {
            mode: AudioMode::System,
            volume: 50,
            microphone: true,
            ..Default::default()
        };
        let sources = Mutex::new(PublishedSources::new(
            &selection,
            vec![
                (CaptureKind::System, programs.clone()),
                (CaptureKind::Microphone, microphone.clone()),
            ],
        ));
        let mut mix = Mix::default();
        programs.push(&[0.25; FRAME_LEN * 2]);
        microphone.push(&[0.125; FRAME_LEN * 2]);
        let frame = mix.frame(&sources, &Mutex::new(selection.clone()));
        assert_eq!(frame[FRAME_LEN - 1], 0.25);

        selection.microphone_volume = 50;
        programs.push(&[0.25; FRAME_LEN]);
        microphone.push(&[0.125; FRAME_LEN]);
        let frame = mix.frame(&sources, &Mutex::new(selection.clone()));
        assert_eq!(frame[FRAME_LEN - 1], 0.1875);

        selection.volume = 25;
        programs.push(&[0.25; FRAME_LEN]);
        microphone.push(&[0.125; FRAME_LEN]);
        let frame = mix.frame(&sources, &Mutex::new(selection));
        assert_eq!(frame[FRAME_LEN - 1], 0.125);
    }

    #[test]
    fn a_loud_program_does_not_limit_the_microphone() {
        let programs = Arc::new(SourceBuffer::default());
        let microphone = Arc::new(SourceBuffer::default());
        let selection = AudioSelection {
            mode: AudioMode::System,
            volume: 300,
            microphone: true,
            microphone_volume: 300,
            ..Default::default()
        };
        let sources = Mutex::new(PublishedSources::new(
            &selection,
            vec![
                (CaptureKind::System, programs.clone()),
                (CaptureKind::Microphone, microphone.clone()),
            ],
        ));
        let selection = Mutex::new(selection);
        let mut mix = Mix::default();
        programs.push(&[-0.5; FRAME_LEN]);
        microphone.push(&[0.1; FRAME_LEN]);
        for _ in 0..200 {
            programs.push(&[-0.5; FRAME_LEN]);
            microphone.push(&[0.1; FRAME_LEN]);
            mix.frame(&sources, &selection);
        }
        programs.push(&[-0.5; FRAME_LEN]);
        microphone.push(&[0.1; FRAME_LEN]);
        let frame = mix.frame(&sources, &selection);
        // Limite de 0,95 no programa; microfone confortável a 0,3 mesmo assim.
        assert!((frame[FRAME_LEN - 1] - -0.65).abs() < 0.001);
    }

    #[test]
    fn keeps_selected_child_until_the_parent_capture_is_available() {
        let processes = [
            Process { pid: 10, parent: 1, exe: "parent.exe".into() },
            Process { pid: 20, parent: 10, exe: "child.exe".into() },
        ];
        let mut selection = AudioSelection {
            apps: ["parent.exe".into(), "child.exe".into()].into(),
            ..Default::default()
        };
        let parent = CaptureKind::Process(10);
        let child = CaptureKind::Process(20);
        let both_marked = plan(&selection, Some(&processes));
        assert_eq!(both_marked.captures, HashSet::from([parent]));
        assert_eq!(
            both_marked.available_captures([child].into_iter(), &processes),
            HashSet::from([child])
        );
        assert_eq!(
            both_marked.available_captures([parent, child].into_iter(), &processes),
            HashSet::from([parent])
        );
        selection.apps.remove("child.exe");
        let parent_only = plan(&selection, Some(&processes));
        assert!(parent_only.available_captures([child].into_iter(), &processes).is_empty());
    }

    #[test]
    fn adding_an_app_keeps_the_existing_program_audible_while_capture_opens() {
        let game = Arc::new(SourceBuffer::default());
        let mut selection = AudioSelection {
            mode: AudioMode::Apps,
            apps: ["game.exe".into()].into(),
            ..Default::default()
        };
        let sources = Mutex::new(PublishedSources::new(
            &selection,
            vec![(CaptureKind::Process(10), game.clone())],
        ));
        let mut mix = Mix::default();
        game.push(&[0.25; FRAME_LEN * 2]);
        assert!(mix.frame(&sources, &Mutex::new(selection.clone())).iter().all(|&s| s == 0.25));

        // A seleção já inclui o Discord, mas o WASAPI ainda está abrindo sua captura.
        selection.apps.insert("discord.exe".into());
        game.push(&[0.25; FRAME_LEN]);
        assert!(mix.frame(&sources, &Mutex::new(selection)).iter().all(|&s| s == 0.25));
    }

    #[test]
    fn unmuting_after_changing_the_route_waits_for_the_matching_publication() {
        type RouteChange = (AudioMode, CaptureKind, fn(&mut AudioSelection));
        let changes: [RouteChange; 3] = [
            (AudioMode::System, CaptureKind::System, |s| s.mode = AudioMode::SystemExcept),
            (AudioMode::SystemExcept, CaptureKind::AllExcept(20), |s| {
                s.except = Some("game.exe".into());
            }),
            (AudioMode::Apps, CaptureKind::Process(20), |s| {
                s.apps.remove("discord.exe");
            }),
        ];
        for (mode, old_kind, change) in changes {
            let programs = Arc::new(SourceBuffer::default());
            let microphone = Arc::new(SourceBuffer::default());
            let current = AudioSelection {
                mode,
                except: Some("discord.exe".into()),
                apps: ["discord.exe".into(), "game.exe".into()].into(),
                microphone: true,
                ..Default::default()
            };
            let mut sources = Mutex::new(PublishedSources::new(
                &current,
                vec![(old_kind, programs.clone()), (CaptureKind::Microphone, microphone.clone())],
            ));
            let mut selection = Mutex::new(current);
            let mut mix = Mix::default();
            programs.push(&[0.5; FRAME_LEN * 2]);
            microphone.push(&[0.125; FRAME_LEN * 2]);
            assert_eq!(mix.frame(&sources, &selection)[0], 0.625);

            selection.get_mut().unwrap().programs_muted = true;
            microphone.push(&[0.125; FRAME_LEN]);
            assert!(mix.frame(&sources, &selection).iter().all(|&s| s == 0.125));

            let current = selection.get_mut().unwrap();
            change(current);
            current.programs_muted = false;
            // Dois blocos: passar só o primeiro poderia ser efeito da limpeza ao desmutar.
            for _ in 0..2 {
                programs.push(&[0.5; FRAME_LEN * 2]);
                microphone.push(&[0.125; FRAME_LEN]);
                assert!(mix.frame(&sources, &selection).iter().all(|&s| s == 0.125), "{mode:?}");
            }

            let current = selection.get_mut().unwrap();
            let new_kind = plan(current, Some(&processes()))
                .captures
                .into_iter()
                .find(|kind| *kind != CaptureKind::Microphone)
                .unwrap();
            let new_programs = Arc::new(SourceBuffer::default());
            *sources.get_mut().unwrap() = PublishedSources::new(
                current,
                vec![
                    (new_kind, new_programs.clone()),
                    (CaptureKind::Microphone, microphone.clone()),
                ],
            );
            microphone.push(&[0.125; FRAME_LEN]);
            assert!(mix.frame(&sources, &selection).iter().all(|&s| s == 0.125));
            new_programs.push(&[0.25; FRAME_LEN * 2]);
            microphone.push(&[0.125; FRAME_LEN]);
            assert!(mix.frame(&sources, &selection).iter().all(|&s| s == 0.375));
        }
    }

    #[test]
    fn volume_zero_silences_the_whole_block_without_affecting_the_other_group() {
        for (programs_volume, microphone_volume, kept) in [(0, 100, 0.125), (100, 0, 0.5)] {
            let programs = Arc::new(SourceBuffer::default());
            let microphone = Arc::new(SourceBuffer::default());
            let mut selection =
                AudioSelection { mode: AudioMode::System, microphone: true, ..Default::default() };
            let sources = Mutex::new(PublishedSources::new(
                &selection,
                vec![
                    (CaptureKind::System, programs.clone()),
                    (CaptureKind::Microphone, microphone.clone()),
                ],
            ));
            let mut mix = Mix::default();
            programs.push(&[0.5; FRAME_LEN * 2]);
            microphone.push(&[0.125; FRAME_LEN * 2]);
            assert_eq!(mix.frame(&sources, &Mutex::new(selection.clone()))[0], 0.625);

            programs.push(&[0.5; FRAME_LEN]);
            microphone.push(&[0.125; FRAME_LEN]);
            selection.volume = programs_volume;
            selection.microphone_volume = microphone_volume;
            let frame = mix.frame(&sources, &Mutex::new(selection));
            assert!(frame.iter().all(|&sample| sample == kept), "primeira amostra: {}", frame[0]);
        }
    }

    #[test]
    fn silent_groups_discard_queued_samples_and_start_with_fresh_audio() {
        for (kind, silent) in [
            (CaptureKind::System, None),
            (CaptureKind::System, Some(0)),
            (CaptureKind::Microphone, Some(0)),
        ] {
            let source = Arc::new(SourceBuffer::default());
            let selection =
                AudioSelection { mode: AudioMode::System, microphone: true, ..Default::default() };
            let sources =
                Mutex::new(PublishedSources::new(&selection, vec![(kind, source.clone())]));
            let mut selection = Mutex::new(selection);
            let mut mix = Mix::default();
            let mut draw = |volume: Option<u32>| {
                let current = selection.get_mut().unwrap();
                if kind == CaptureKind::Microphone {
                    current.microphone_volume = volume.unwrap();
                } else {
                    current.programs_muted = volume.is_none();
                    current.volume = volume.unwrap_or(100);
                }
                mix.frame(&sources, &selection).to_vec()
            };

            source.push(&[0.25; FRAME_LEN * 2]);
            assert!(draw(Some(100)).iter().all(|&s| s == 0.25));
            source.push(&[0.5; FRAME_LEN * 2]);
            draw(silent);
            let mut discarded = [0.0; FRAME_LEN];
            source.mix_into(&mut discarded);
            assert!(discarded.iter().all(|&s| s == 0.0), "{kind:?} ainda tem áudio na fila");

            // Uma captura pode preencher a fila de novo entre o último bloco mudo e o primeiro
            // bloco em que o usuário religou o som.
            source.push(&[0.5; FRAME_LEN * 2]);
            assert!(draw(Some(100)).iter().all(|&s| s == 0.0), "{kind:?} repetiu som antigo");
            source.push(&[0.125; FRAME_LEN * 2]);
            assert!(draw(Some(100)).iter().all(|&s| s == 0.125));
        }
    }
}
