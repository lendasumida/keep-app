//! Thread de vídeo: captura, converte e codifica no ritmo pedido.

use std::{
    os::windows::io::AsRawHandle,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    Graphics::Direct3D11::ID3D11Texture2D,
    System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, WaitForSingleObject,
    },
};

use super::{
    black::BlackWatch,
    capture::{Grabber, Picture, rebuild_method},
    convert::Converter,
    desktop::{MonitorRecoveryExhausted, device_lost},
    encoder::{self, Encoder, Format, Packet},
    gpu::Gpu,
    layout::{video_size, worth_reopening},
    sources::{Source, SourceId},
};
use crate::{
    com::ComGuard,
    config::{MonitorCapture, Resolution},
};

#[path = "pipeline_light.rs"]
mod light_output;
use light_output::{LightProducer, LightSink, with_encoder_slot};

#[cfg(test)]
#[path = "pipeline_idle_test.rs"]
mod idle_test;

/// Quanto a captura e o encoder podem levar para ficar prontos.
const START_LIMIT: Duration = Duration::from_secs(20);
/// A sessão pode encerrar mesmo com o driver preso na captura ou na própria limpeza.
const STOP_WAIT_MS: u32 = 1_000;
/// A troca de fonte pode reabrir a captura e o encoder. Dê a mesma margem da abertura.
const STALL_LIMIT: Duration = START_LIMIT;
const STALLED: &str = "a captura ou o codificador deixou de responder. Reinicie o Keep";
const CLEANUP_PENDING: &str =
    "a captura ainda não foi liberada. Se o problema persistir, reinicie o Keep";
/// Intervalo mínimo entre quadros completos pedidos pelos espectadores.
const KEYFRAME_SPACING: Duration = Duration::from_millis(500);
/// A espera pela recuperação local congela a imagem. Limita só as novas tentativas.
const RECOVERY_KEYFRAME_SPACING: Duration = Duration::from_millis(100);
/// Falhas próximas antes de desistir do encoder da placa.
const FAILURE_LIMIT: u32 = 3;
const RETRY_PAUSE: Duration = Duration::from_millis(500);
/// Quanto o vídeo precisa seguir bem depois de uma falha da placa para ela deixar de contar.
const STEADY: Duration = Duration::from_secs(10);
/// Um encoder que recebe quadros e não devolve nada por este tempo está com defeito.
const OUTPUT_LIMIT: Duration = Duration::from_secs(2);
/// Quanto cada quadro sem resposta pode contar, no máximo: o relógio também anda com o PC
/// suspenso ou enquanto outra janela abre.
const SILENT_STEP: Duration = Duration::from_millis(250);
#[cfg(test)]
const MUTE_ONCE: u32 = 1;
#[cfg(test)]
const ALWAYS_MUTE: u32 = 2;
/// Cala o encoder e para a fonte, que segue parada depois de reaberta: uma janela escondida.
#[cfg(test)]
const MUTE_AND_FREEZE: u32 = 3;
/// O encoder funciona, mas a captura falha, inclusive depois de reaberta: sem entregar nada
/// ou depois de uma imagem.
#[cfg(test)]
const BREAK_SOURCE: u32 = 4;
#[cfg(test)]
const STUTTER_SOURCE: u32 = 5;
const SILENT: &str = "o encoder deixou de responder; inicie a transmissão novamente";
const CRASHED: &str = "erro interno no Keep; inicie a transmissão novamente";
const FORMAT_PROBE_LIMIT: Duration = Duration::from_secs(1);
const SOFTWARE_BOUNDS: (u32, u32) = (1280, 720);
const SOFTWARE_FPS: u32 = 30;
/// Tempo sem mudar para um tamanho novo da fonte valer.
const RESIZE_SETTLE: Duration = Duration::from_secs(1);
/// Espera antes de tentar de novo um tamanho em que o vídeo não abriu.
const RESIZE_RETRY: Duration = Duration::from_secs(5);
/// Tentativas num mesmo tamanho antes de desistir dele.
const RESIZE_ATTEMPTS: u32 = 3;
pub const SWITCH_FAILED: &str = "Não foi possível mudar a imagem. A anterior continua no ar. Se a \
     janela estiver escondida (como em outra área de trabalho), traga-a de volta e escolha de novo.";
const MINIMIZED: &str =
    "A janela transmitida está minimizada: quem assiste não vê nada novo até você restaurá-la.";
const WAITING: &str =
    "A janela transmitida está minimizada: quem assiste vê uma tela preta até você restaurá-la.";
/// Maior vídeo da tela preta mostrada enquanto se espera uma janela minimizada.
const WAITING_BOUNDS: (u32, u32) = (1920, 1080);
const BLACK: &str =
    "A imagem transmitida está preta. Em jogos, use tela cheia em janela (sem bordas).";
const MONITOR_WAITING: &str =
    "O Keep está tentando retomar a captura. Se o monitor foi reconectado, selecione-o novamente.";
/// Espera antes de pedir de novo um limite que o codificador recusou.
const RATE_RETRY: Duration = Duration::from_secs(5);
const RATE_REFUSED: &str =
    "O codificador não aceitou o novo limite de vídeo. O Keep vai tentar de novo.";

#[derive(Clone, Copy, Debug)]
pub struct VideoSettings {
    pub resolution: Resolution,
    pub fps: u32,
    pub monitor_capture: MonitorCapture,
    /// Estica imagens mais estreitas que 16:9 até preencher a tela.
    pub stretch: bool,
    /// Ignora o encoder da placa (diagnóstico).
    pub force_software: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoQuality {
    pub resolution: Resolution,
    pub fps: u32,
    pub max_bitrate_kbps: u32,
}

pub struct VideoFrame {
    pub(crate) encoder_format: Option<Format>,
    pub data: Vec<u8>,
    /// Instante em que o quadro entrou no encoder, contado do início do vídeo.
    pub time: Duration,
    pub keyframe: bool,
    pub(crate) light_generation: Option<u64>,
    pub(crate) bitrate_kbps: u32,
}

#[derive(Default)]
pub(crate) struct LightControl {
    #[cfg(test)]
    pub(crate) reserved: Option<Arc<dyn super::capture::ReservedWindow>>,
    #[cfg(test)]
    pub(crate) pattern_paced: bool,
    #[cfg(test)]
    pub(crate) published: AtomicU64,
    #[cfg(test)]
    pub(crate) encoded: AtomicU64,
    #[cfg(test)]
    pub(crate) suppressed: AtomicU64,
    #[cfg(test)]
    pub(crate) queue_refused: AtomicU64,
    /// Zero desliga o codificador. Os demais valores pedem a variante leve.
    pub bitrate_kbps: AtomicU32,
    pub keyframe_wanted: Arc<AtomicBool>,
    pub repair: Arc<LightRepair>,
    /// Só um worker de hardware vivo admite uma nova tentativa.
    pub retryable: AtomicBool,
    pub unavailable: AtomicBool,
    pub generation: Arc<AtomicU64>,
    pub idle_generation: Arc<AtomicU64>,
}

impl LightControl {
    pub(crate) fn deactivate(&self) {
        // Publicar o motivo antes da geração. Uma revogação concorrente por
        // falha avança além dessa marca e permite reavaliar a compatibilidade.
        let next = self.generation.load(Ordering::Acquire).wrapping_add(1);
        self.idle_generation.store(next, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn suspend(&self) -> bool {
        if self.unavailable.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.bitrate_kbps.store(0, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.keyframe_wanted.store(false, Ordering::Release);
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct VideoStatus {
    #[cfg(test)]
    pub(crate) synthetic_input: Option<(SourceId, u32, u32)>,
    #[cfg(test)]
    pub(crate) flash: Option<(Instant, Duration, u32)>,
    pub encoder: String,
    pub hardware: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    pub dropped_frames: u64,
    /// Soma dos bytes aceitos pela fila de envio, não o tamanho atual dela.
    pub enqueued_bytes: u64,
    /// Aviso que não interrompe a transmissão.
    pub problem: Option<String>,
    /// O vídeo parou de vez.
    pub failure: Option<String>,
    /// Situação passageira que faz quem assiste ver uma imagem parada ou preta.
    pub notice: Option<&'static str>,
    /// A última troca pedida falhou: a imagem anterior continua no ar. Só outra troca
    /// apaga este aviso.
    pub switch_problem: Option<&'static str>,
    /// O último limite de vídeo que o codificador aceitou.
    pub bitrate_kbps: u32,
    /// O codificador recusou o limite pedido.
    pub rate_problem: Option<&'static str>,
}

pub struct VideoControl {
    pub bitrate_kbps: AtomicU32,
    /// Teto temporário de quadros por segundo; 0 usa o configurado.
    pub fps_limit: AtomicU32,
    pub keyframe_wanted: Arc<AtomicBool>,
    /// A fonte e a qualidade pedidas, sob uma trava só.
    choice: Mutex<CaptureChoice>,
    active: Mutex<ActiveChoice>,
    status: Mutex<VideoStatus>,
    /// Marcado pela captura e consumido somente pela sessão, uma vez por segundo.
    progressed: AtomicBool,
    rejected: AtomicU32,
    #[cfg(test)]
    mute: AtomicU32,
}

#[derive(Clone, PartialEq, Eq)]
struct CaptureChoice {
    source: SourceId,
    stretch: bool,
    expected: Option<Source>,
    quality: VideoQuality,
    /// A sala não comporta a resolução pedida: envia um degrau abaixo, para todos.
    crowded: bool,
}

impl CaptureChoice {
    /// A resolução que vai para o encoder. A pedida continua em `quality`.
    fn sent_resolution(&self) -> Resolution {
        let VideoQuality { resolution, fps, max_bitrate_kbps } = self.quality;
        resolution.fitting(fps, if self.crowded { 0 } else { max_bitrate_kbps })
    }

    fn changes_format(&self, on_air: &Self) -> bool {
        // Esticar uma fonte estreita também pode mudar as dimensões codificadas.
        self.stretch != on_air.stretch
            || self.sent_resolution() != on_air.sent_resolution()
            || self.quality.fps != on_air.quality.fps
    }

    fn probe_format_change(
        &self,
        on_air: &Self,
        candidate: Format,
        fps_limit: &AtomicU32,
        probe: impl FnOnce(u32) -> Result<Vec<Packet>>,
    ) -> Result<Option<FormatProbe>> {
        if !self.changes_format(on_air) {
            return Ok(None);
        }
        // O MFT pode devolver o IDR de uma entrada anterior. Manter a cadência
        // de toda a prova fixa, inclusive se o controlador mudar durante a espera.
        let fps = limited_fps(candidate.fps, fps_limit);
        let kbps = effective_kbps(candidate.bitrate_kbps, candidate.fps, fps);
        let packets = probe(fps)?;
        let first = packets.first().ok_or_else(|| anyhow!("prova sem quadro"))?;
        let rate = Rate { kbps, fps, since: first.time };
        Ok(Some(FormatProbe { packets, rate }))
    }
}

struct ActiveChoice {
    choice: CaptureChoice,
    frozen: bool,
    closed_signal: Option<Arc<AtomicBool>>,
    closed: Vec<SourceId>,
}

impl ActiveChoice {
    fn new(choice: CaptureChoice) -> Self {
        Self { choice, frozen: false, closed_signal: None, closed: Vec::new() }
    }

    fn observe_closed(&mut self) {
        if self.closed_signal.as_ref().is_some_and(|closed| closed.load(Ordering::Acquire)) {
            self.record_closed();
        }
    }

    fn record_closed(&mut self) {
        if self.closed_signal.take().is_some() {
            self.closed.push(self.choice.source);
        }
    }
}

impl VideoControl {
    /// Pedidos sem vídeo por trás, para os testes da janela.
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn inert(source: SourceId) -> Self {
        let quality =
            VideoQuality { resolution: Resolution::P1080, fps: 60, max_bitrate_kbps: 8_000 };
        let choice =
            CaptureChoice { source, stretch: false, expected: None, quality, crowded: false };
        Self {
            bitrate_kbps: AtomicU32::new(0),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            choice: Mutex::new(choice.clone()),
            active: Mutex::new(ActiveChoice::new(choice)),
            status: Mutex::default(),
            progressed: AtomicBool::default(),
            rejected: AtomicU32::new(0),
            #[cfg(test)]
            mute: AtomicU32::new(0),
        }
    }

    pub fn set_source(&self, source: SourceId) {
        let mut choice = lock(&self.choice);
        choice.source = source;
        choice.expected = None;
    }

    pub(crate) fn set_verified_source(&self, source: Source) {
        let mut choice = lock(&self.choice);
        choice.source = source.id;
        choice.expected = Some(source);
    }

    pub fn set_stretch(&self, stretch: bool) {
        lock(&self.choice).stretch = stretch;
    }

    pub(crate) fn set_quality(&self, quality: VideoQuality) {
        lock(&self.choice).quality = quality;
    }

    /// Pede o degrau abaixo (ou a volta), sem mudar a qualidade escolhida pela pessoa.
    pub(crate) fn set_crowded(&self, crowded: bool) {
        lock(&self.choice).crowded = crowded;
    }

    /// Se o vídeo no ar está um degrau abaixo porque a sala não o comporta.
    pub(crate) fn crowded(&self) -> bool {
        lock(&self.active).choice.crowded
    }

    pub(crate) fn sent_resolution(&self) -> Resolution {
        lock(&self.active).choice.sent_resolution()
    }

    pub(crate) fn quality(&self) -> (VideoQuality, VideoQuality) {
        let wanted = lock(&self.choice);
        (wanted.quality, lock(&self.active).choice.quality)
    }

    pub(crate) fn switch_problem(&self) -> Option<&'static str> {
        lock(&self.status).switch_problem
    }

    /// O que não muda o formato enviado não requer trocar o encoder nem a captura.
    fn apply_bitrate_only(
        &self,
        wanted: &CaptureChoice,
        apply: impl FnOnce(u32) -> Result<()>,
    ) -> bool {
        let ceiling = wanted.quality.max_bitrate_kbps;
        if let Err(error) = apply(ceiling) {
            log::warn!("limite de bitrate recusado: {error:#}");
            self.reject_switch(wanted, RATE_REFUSED);
            return false;
        }
        let latest = lock(&self.choice);
        let mut active = lock(&self.active);
        if *latest != *wanted || active.frozen {
            return false;
        }
        // A resolução pedida também pode mudar sem mudar a enviada.
        active.choice.quality = wanted.quality;
        active.choice.crowded = wanted.crowded;
        lock(&self.status).switch_problem = None;
        true
    }

    fn reject_switch(&self, wanted: &CaptureChoice, message: &'static str) {
        let mut choice = lock(&self.choice);
        // Um pedido mais novo, feito enquanto este falhava, não é desfeito.
        let active = lock(&self.active);
        if *choice != *wanted || active.frozen {
            return;
        }
        choice.clone_from(&active.choice);
        lock(&self.status).switch_problem = Some(message);
        self.rejected.fetch_add(1, Ordering::Release);
    }

    pub fn status(&self) -> VideoStatus {
        lock(&self.status).clone()
    }

    /// A fonte e o formato pedidos. Depois de uma troca que falhou, voltam a ser os que
    /// estão no ar.
    pub fn requested(&self) -> (SourceId, bool) {
        let choice = lock(&self.choice);
        (choice.source, choice.stretch)
    }

    /// A fonte já aberta pela captura, que pode ser diferente do pedido em andamento.
    pub(crate) fn active_source(&self) -> (SourceId, Option<Source>) {
        let active = lock(&self.active);
        (active.choice.source, active.choice.expected.clone())
    }

    pub(crate) fn freeze_switches(&self) {
        lock(&self.active).frozen = true;
    }

    #[cfg(debug_assertions)]
    pub(crate) fn finish_inert_switch(&self, accepted: bool) {
        let wanted = lock(&self.choice).clone();
        switch(self, &mut (), &wanted, |_, _| {
            if accepted { Ok(((), None)) } else { Err(anyhow!("recusa simulada")) }
        });
    }

    /// Quantas trocas pedidas falharam desde o começo.
    pub fn rejected_switches(&self) -> u32 {
        self.rejected.load(Ordering::Acquire)
    }

    pub(crate) fn take_closed_sources(&self) -> Vec<SourceId> {
        let mut active = lock(&self.active);
        active.observe_closed();
        std::mem::take(&mut active.closed)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn mark_inert_source_closed(&self, source: SourceId) {
        lock(&self.active).closed.push(source);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct VideoPipeline {
    pub control: Arc<VideoControl>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    last_check: Option<Instant>,
    stalled_for: Duration,
}

enum Outputs {
    Main,
    WithLight(Arc<LightControl>, LightSink),
    Vps,
}

impl VideoPipeline {
    fn new(control: Arc<VideoControl>, stop: Arc<AtomicBool>, thread: JoinHandle<()>) -> Self {
        Self { control, stop, thread: Some(thread), last_check: None, stalled_for: Duration::ZERO }
    }

    /// Uma vez por segundo, antes das consultas à rede, nas duas formas de transmissão.
    pub(crate) fn checked_status(&mut self, now: Instant) -> Result<VideoStatus, String> {
        let last = self.last_check.replace(now);
        if self.control.progressed.swap(false, Ordering::Relaxed) {
            self.stalled_for = Duration::ZERO;
        } else if let Some(last) = last {
            let elapsed = now.saturating_duration_since(last);
            // Após perder várias consultas (por exemplo, durante uma suspensão),
            // dê ao driver um novo prazo, mesmo se ele já demorava antes da pausa.
            if elapsed > Duration::from_secs(5) {
                self.stalled_for = Duration::ZERO;
            } else {
                self.stalled_for += elapsed.min(Duration::from_secs(2));
            }
        }
        if self.stalled_for >= STALL_LIMIT {
            lock(&self.control.status).failure.get_or_insert_with(|| STALLED.to_owned());
        }
        let video = self.control.status();
        if let Some(error) = &video.failure {
            self.stop.store(true, Ordering::Release);
            self.control.freeze_switches();
            return Err(format!("O vídeo parou: {error}"));
        }
        Ok(video)
    }

    /// Só retorna depois que captura e encoder estão prontos. `sink` devolve `false`
    /// quando precisou descartar o quadro.
    pub fn start(
        settings: VideoSettings,
        source: SourceId,
        bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        Self::start_verified(settings, source, None, bitrate_kbps, u32::MAX, sink)
    }

    pub(crate) fn start_verified(
        settings: VideoSettings,
        source: SourceId,
        expected: Option<Source>,
        bitrate_kbps: u32,
        max_bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        Self::start_outputs(
            settings,
            source,
            expected,
            bitrate_kbps,
            max_bitrate_kbps,
            sink,
            Outputs::Main,
        )
    }

    pub(crate) fn start_vps(
        settings: VideoSettings,
        source: SourceId,
        expected: Option<Source>,
        bitrate_kbps: u32,
        max_bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        Self::start_outputs(
            settings,
            source,
            expected,
            bitrate_kbps,
            max_bitrate_kbps,
            sink,
            Outputs::Vps,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_with_light(
        settings: VideoSettings,
        source: SourceId,
        expected: Option<Source>,
        bitrate_kbps: u32,
        max_bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
        light: Arc<LightControl>,
        light_sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        Self::start_outputs(
            settings,
            source,
            expected,
            bitrate_kbps,
            max_bitrate_kbps,
            sink,
            Outputs::WithLight(light, Box::new(light_sink)),
        )
    }

    fn start_outputs(
        mut settings: VideoSettings,
        source: SourceId,
        expected: Option<Source>,
        bitrate_kbps: u32,
        max_bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
        outputs: Outputs,
    ) -> Result<Self> {
        settings.fps = settings.fps.min(settings.resolution.max_fps());
        let quality =
            VideoQuality { resolution: settings.resolution, fps: settings.fps, max_bitrate_kbps };
        let choice =
            CaptureChoice { source, stretch: settings.stretch, expected, quality, crowded: false };
        let control = Arc::new(VideoControl {
            bitrate_kbps: AtomicU32::new(bitrate_kbps),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            choice: Mutex::new(choice.clone()),
            active: Mutex::new(ActiveChoice::new(choice)),
            status: Mutex::default(),
            progressed: AtomicBool::default(),
            rejected: AtomicU32::new(0),
            #[cfg(test)]
            mute: AtomicU32::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = {
            let (control, stop) = (control.clone(), stop.clone());
            std::thread::Builder::new().name("video".into()).spawn(move || {
                supervise(&control, &ready_tx, || {
                    run(settings, &control, &stop, sink, outputs, &ready_tx)
                });
            })?
        };
        wait_until_ready(ready_rx, &stop, START_LIMIT)?;
        Ok(Self::new(control, stop, thread))
    }
}

/// Roda a thread do vídeo até o fim. Uma falha fica no estado, de onde a sessão encerra a
/// live e diz por quê: sem isso, ela seguiria no ar sem imagem.
fn supervise(
    control: &VideoControl,
    ready: &mpsc::Sender<Result<()>>,
    work: impl FnOnce() -> Result<()>,
) {
    if let Err(error) = contained(work) {
        log::error!("vídeo interrompido: {error:#}");
        lock(&control.status).failure.get_or_insert_with(|| format!("{error:#}"));
        let _ = ready.send(Err(error));
    }
}

/// Um pânico vira um erro comum. Os detalhes já foram para o registro (`logging::init`).
fn contained(work: impl FnOnce() -> Result<()>) -> Result<()> {
    // Nada do que `work` deixou pela metade é usado depois: a etapa cai junto com ele, e as
    // travas do estado aceitam um valor deixado por um pânico.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err(anyhow!(CRASHED)))
}

/// Espera a thread do vídeo dizer que está pronta. Passado o prazo, manda parar: ela
/// pode estar presa no driver, então não é esperada, e termina assim que ele responder.
fn wait_until_ready(
    ready: mpsc::Receiver<Result<()>>,
    stop: &AtomicBool,
    limit: Duration,
) -> Result<()> {
    ready.recv_timeout(limit).unwrap_or_else(|_| {
        stop.store(true, Ordering::Release);
        Err(anyhow!("o vídeo não iniciou a tempo"))
    })
}

impl Drop for VideoPipeline {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // O JoinHandle mantém o identificador aberto durante a espera. Só fazemos
            // join depois de o Windows confirmar a saída, inclusive dos destrutores.
            let handle = HANDLE(thread.as_raw_handle());
            if unsafe { WaitForSingleObject(handle, STOP_WAIT_MS) } == WAIT_OBJECT_0 {
                let _ = thread.join();
            } else {
                lock(&self.control.status)
                    .failure
                    .get_or_insert_with(|| CLEANUP_PENDING.to_owned());
                log::warn!("a thread de vídeo não parou a tempo. Ela vai sair se o driver voltar");
            }
        }
    }
}

/// Aplica uma troca de fonte ou formato pedida pela pessoa. Se a nova imagem não abrir, o
/// pedido volta a ser o que está no ar: a tela nunca pode mostrar uma janela enquanto
/// outra é transmitida.
#[cfg(any(test, debug_assertions))]
fn switch<S>(
    control: &VideoControl,
    stage: &mut S,
    wanted: &CaptureChoice,
    open: impl FnOnce(&S, &CaptureChoice) -> Result<(S, Option<Arc<AtomicBool>>)>,
) -> bool {
    switch_committing(control, stage, wanted, None, open, || {})
}

fn switch_committing<S>(
    control: &VideoControl,
    stage: &mut S,
    wanted: &CaptureChoice,
    light: Option<&LightProducer>,
    open: impl FnOnce(&S, &CaptureChoice) -> Result<(S, Option<Arc<AtomicBool>>)>,
    committing: impl FnOnce(),
) -> bool {
    with_encoder_slot(light, || {
        let (new, closed_signal) = open(stage, wanted)?;
        let choice = lock(&control.choice);
        let mut active = lock(&control.active);
        if active.frozen || *choice != *wanted {
            return Ok(false);
        }
        committing();
        active.observe_closed();
        let old = std::mem::replace(stage, new);
        active.choice.clone_from(wanted);
        active.closed_signal = closed_signal;
        lock(&control.status).switch_problem = None;
        drop(active);
        drop(choice);
        drop(old);
        Ok(true)
    })
    .unwrap_or_else(|error| {
        log::warn!("troca de fonte ou formato falhou: {error:#}");
        control.reject_switch(wanted, SWITCH_FAILED);
        false
    })
}

/// No redimensionamento e na recuperação a etapa antiga também continua viva
/// durante a abertura. Devolva a vaga somente depois de substituí-la.
fn reopen_stage<S>(
    stage: &mut S,
    light: Option<&LightProducer>,
    open: impl FnOnce(&S) -> Result<S>,
) -> Result<()> {
    with_encoder_slot(light, || {
        *stage = open(stage)?;
        Ok(())
    })
}

/// Tudo que depende da fonte e do tamanho do vídeo.
struct Stage {
    #[cfg(test)]
    synthetic_input: Option<(SourceId, u32, u32)>,
    source: SourceId,
    grabber: Grabber,
    closed: bool,
    converter: Converter,
    encoder: Encoder,
    rate: RateLimit,
    fps: u32,
    /// Tamanho do vídeo e o limite usado para chegar a ele.
    size: (u32, u32),
    bounds: (u32, u32),
    /// Tamanho da fonte para o qual o vídeo foi feito. Se a captura reaberta informar
    /// outro antes do primeiro quadro, isto impede de reabrir sem parar.
    made_for: (u32, u32),
    /// Última imagem convertida, para repetir quando preciso.
    latest: Option<ID3D11Texture2D>,
    black: Option<BlackWatch>,
    /// A janela estava minimizada ao abrir, quando o Windows informa um tamanho mínimo e
    /// não entrega imagem: vai uma tela preta, e o vídeo é refeito depois que ela voltar.
    opened_minimized: bool,
    /// O que vai no ar é a tela preta da espera.
    black_on_air: bool,
    silence: Silence,
}

/// Há quanto tempo o encoder recebe quadros sem devolver nenhuma imagem. De vez em quando é
/// normal; para sempre, deixaria a live no ar sem imagem.
#[derive(Default)]
struct Silence {
    last: Option<Instant>,
    total: Duration,
}

impl Silence {
    fn check(&mut self, now: Instant, produced: bool) -> Result<()> {
        if produced {
            *self = Self::default();
            return Ok(());
        }
        if let Some(last) = self.last.replace(now) {
            self.total += now.saturating_duration_since(last).min(SILENT_STEP);
        }
        anyhow::ensure!(self.total < OUTPUT_LIMIT, SILENT);
        Ok(())
    }
}

/// Avisa uma vez quando o tamanho da fonte para de mudar, para não refazer o vídeo
/// enquanto uma janela é arrastada ou o monitor troca de modo.
#[derive(Default)]
struct Settled {
    size: (u32, u32),
    since: Option<Instant>,
    /// Vezes seguidas em que o vídeo não abriu neste tamanho.
    failures: u32,
}

impl Settled {
    fn check(&mut self, now: Instant, size: (u32, u32)) -> bool {
        if size != self.size {
            self.size = size;
            self.since = Some(now);
            self.failures = 0;
        }
        self.since.take_if(|since| now.duration_since(*since) >= RESIZE_SETTLE).is_some()
    }

    /// O vídeo não abriu no tamanho assentado: `check` volta a avisar depois de um tempo,
    /// até esgotar as tentativas. Devolve se é a primeira falha da sequência.
    fn retry_later(&mut self, now: Instant) -> bool {
        self.failures += 1;
        if self.failures < RESIZE_ATTEMPTS {
            self.since = Some(now + (RESIZE_RETRY - RESIZE_SETTLE));
        }
        self.failures == 1
    }

    fn succeeded(&mut self) {
        self.failures = 0;
    }

    /// Como `check`, para uma janela que pode estar minimizada: enquanto ela está assim
    /// nada conta, e a espera recomeça quando voltar.
    fn check_restored(&mut self, now: Instant, size: (u32, u32), minimized: bool) -> bool {
        if minimized {
            *self = Self::default();
            return false;
        }
        self.check(now, size)
    }
}

/// Reabrir só para mudar de tamanho não vale perder o encoder da placa.
fn loses_card(before: bool, after: bool) -> bool {
    before && !after
}

// Um pedido de recuperação do perfil leve vale apenas por uma geração.
// O encoder pode combinar pedidos de vários espectadores no mesmo IDR.
#[derive(Default)]
pub(crate) struct LightRepair {
    urgent: Mutex<Option<(Instant, u64)>>,
    hint: Mutex<Option<(Instant, u64)>>,
}

impl LightRepair {
    pub(crate) fn request(&self, now: Instant, generation: u64) {
        *lock(&self.urgent) = Some((now, generation));
    }

    pub(crate) fn hint(&self, now: Instant, generation: u64) {
        *lock(&self.hint) = Some((now, generation));
    }

    fn consume(&self, now: Instant, generation: u64) -> bool {
        Self::recent(&self.urgent, now, generation, Duration::from_millis(150))
    }

    fn recent(
        slot: &Mutex<Option<(Instant, u64)>>,
        now: Instant,
        generation: u64,
        ttl: Duration,
    ) -> bool {
        let mut pending = lock(slot);
        let Some((at, source)) = *pending else { return false };
        // Uma imagem já enfileirada não pode gastar o pedido da geração seguinte.
        if generation != source {
            return false;
        }
        *pending = None;
        now.saturating_duration_since(at) < ttl
    }
}

/// Atende pedidos de quadro completo, sem exagerar.
#[derive(Default)]
pub(crate) struct KeyframeGate {
    last_request: Option<Instant>,
    last_hint: Option<Instant>,
    last_recovery: Option<Instant>,
    recovering: bool,
}

impl KeyframeGate {
    pub(crate) fn take_light(
        &mut self,
        now: Instant,
        wanted: &AtomicBool,
        repair: &LightRepair,
        generation: u64,
    ) -> bool {
        // O aviso só interessa à próxima captura. Se já há uma chave ou o
        // encoder está ocupado, descartá-lo sem criar dívida de recuperação.
        let hint = LightRepair::recent(&repair.hint, now, generation, Duration::from_millis(50));
        // Uma perda local já exige uma chave. O pedido de retorno não
        // pode cortar o intervalo mínimo nem deixar uma duplicata.
        if self.recovering {
            if !self.take(now, wanted) {
                return false;
            }
            if repair.consume(now, generation) {
                wanted.swap(false, Ordering::AcqRel);
            }
            return true;
        }
        if self
            .last_recovery
            .is_none_or(|at| now.saturating_duration_since(at) >= RECOVERY_KEYFRAME_SPACING)
            && repair.consume(now, generation)
        {
            self.last_recovery = Some(now);
            self.last_request = Some(now);
            wanted.swap(false, Ordering::AcqRel);
            return true;
        }
        if self.take(now, wanted) {
            return true;
        }
        if hint
            && self.last_hint.is_none_or(|at| now.saturating_duration_since(at) >= KEYFRAME_SPACING)
            && self
                .last_request
                .is_none_or(|at| now.saturating_duration_since(at) >= KEYFRAME_SPACING)
        {
            self.last_hint = Some(now);
            return true;
        }
        false
    }

    pub(crate) fn take(&mut self, now: Instant, wanted: &AtomicBool) -> bool {
        if self.recovering {
            if self.last_recovery.is_some_and(|at| now - at < RECOVERY_KEYFRAME_SPACING) {
                return false;
            }
            self.last_recovery = Some(now);
            self.last_request = Some(now);
            return true;
        }
        if self.last_request.is_none_or(|at| now - at >= KEYFRAME_SPACING)
            && wanted.swap(false, Ordering::AcqRel)
        {
            self.last_request = Some(now);
            return true;
        }
        false
    }
}

/// O limite de vídeo que o codificador está usando, que pode não ser o pedido.
struct RateLimit {
    accepted_kbps: u32,
    /// Quando o codificador recusou pela última vez, se ainda não aceitou.
    refused_at: Option<Instant>,
}

fn limited_fps(encoder_fps: u32, limit: &AtomicU32) -> u32 {
    match limit.load(Ordering::Relaxed) {
        0 => encoder_fps,
        fps => encoder_fps.min(fps),
    }
}

fn effective_kbps(nominal_kbps: u32, encoder_fps: u32, fps: u32) -> u32 {
    nominal_kbps.saturating_mul(fps) / encoder_fps
}

impl RateLimit {
    /// `kbps`: o limite com que o codificador foi aberto.
    fn new(kbps: u32) -> Self {
        Self { accepted_kbps: kbps, refused_at: None }
    }

    fn problem(&self) -> Option<&'static str> {
        self.refused_at.map(|_| RATE_REFUSED)
    }

    /// O limite efetivo segue a cadência atual, mesmo sem um ajuste aceito pelo codificador.
    fn apply(
        &mut self,
        target: u32,
        (encoder_fps, fps): (u32, u32),
        current: u32,
        now: Instant,
        set: impl FnOnce(u32) -> Result<()>,
    ) {
        let fps = fps.max(1);
        let wanted = target.saturating_mul(encoder_fps) / fps;
        self.accepted_kbps = effective_kbps(current, encoder_fps, fps);
        if wanted != current {
            if self.refused_at.is_some_and(|at| now.duration_since(at) < RATE_RETRY) {
                return;
            }
            if let Err(error) = set(wanted) {
                // Uma vez por sequência de recusas, para não encher o registro.
                if self.refused_at.is_none() {
                    log::warn!("o codificador recusou o limite de {wanted} kbps: {error:#}");
                }
                self.refused_at = Some(now);
                return;
            }
        }
        self.accepted_kbps = effective_kbps(wanted, encoder_fps, fps);
        self.refused_at = None;
    }
}

struct FormatProbe {
    packets: Vec<Packet>,
    rate: Rate,
}

/// A taxa e a cadência com que as entradas passaram a ser codificadas em `since`.
#[derive(Clone, Copy)]
struct Rate {
    kbps: u32,
    fps: u32,
    since: Duration,
}

/// O que se anuncia sobre os quadros que entraram no encoder a partir de `rate.since`.
#[derive(Clone, Copy)]
struct Label {
    format: Format,
    rate: Rate,
}

/// Acompanha as mudanças de taxa. Com a placa ocupada, um quadro sai do encoder depois de
/// a taxa já ter mudado; ele leva o rótulo da época em que entrou.
struct RateEpoch {
    rate: Rate,
    last: Option<Label>,
    previous: Option<Label>,
}

impl RateEpoch {
    fn new(kbps: u32, fps: u32) -> Self {
        Self { rate: Rate { kbps, fps, since: Duration::ZERO }, last: None, previous: None }
    }

    fn for_batch(
        &mut self,
        kbps: u32,
        now: Duration,
        format: Format,
        proof: Option<&FormatProbe>,
    ) -> BatchFormat {
        let proven = proof.map(|proof| Label {
            format: Format { fps: proof.rate.fps, bitrate_kbps: proof.rate.kbps, ..format },
            rate: proof.rate,
        });
        if let Some(proven) = proven {
            // O encoder é outro: os rótulos do anterior não valem para ele.
            *self = Self { rate: proven.rate, last: Some(proven), previous: None };
        }
        // Mesmo com os mesmos kbps efetivos, a compensação de FPS muda
        // a cadência de entrada e o formato anunciado ao receptor.
        if self.rate.kbps != kbps || self.rate.fps != format.fps {
            self.previous = self.last;
            self.rate = Rate { kbps, fps: format.fps, since: now };
        }
        let current = Label { format, rate: self.rate };
        self.last = Some(current);
        match proven {
            // A época nova vale só para as próximas entradas, nunca para o IDR.
            Some(proven) => BatchFormat { current: proven, previous: None },
            None => BatchFormat { current, previous: self.previous },
        }
    }
}

struct BatchFormat {
    current: Label,
    previous: Option<Label>,
}

impl BatchFormat {
    fn frame(&self, packet: Packet) -> VideoFrame {
        // Mais antigo que as duas épocas: a taxa é desconhecida e o envio o recusa.
        let label = [Some(self.current), self.previous]
            .into_iter()
            .flatten()
            .find(|label| packet.time >= label.rate.since);
        VideoFrame {
            encoder_format: label.map(|label| label.format),
            data: packet.data,
            time: packet.time,
            keyframe: packet.keyframe,
            light_generation: None,
            bitrate_kbps: label.map_or(u32::MAX, |label| label.rate.kbps),
        }
    }
}

fn probe_packets((width, height): (u32, u32), mut packets: Vec<Packet>) -> Option<Vec<Packet>> {
    // Usar a mesma prova do emissor antes de liberar a etapa que ainda funciona.
    let index = packets.iter().position(|packet| {
        packet.keyframe && super::h264::active_sps(&packet.data, width, height).is_some()
    })?;
    packets.drain(..index);
    Some(packets)
}

impl Stage {
    fn new(
        gpu: &Gpu,
        source: SourceId,
        grabber: Grabber,
        settings: VideoSettings,
        software: bool,
        bitrate_kbps: u32,
        buffer_bytes: Option<u32>,
    ) -> Result<Self> {
        let opened_minimized = source.is_minimized();
        let format = |bounds: (u32, u32), fps| {
            let picture = if opened_minimized {
                (bounds.0.min(WAITING_BOUNDS.0), bounds.1.min(WAITING_BOUNDS.1))
            } else {
                grabber.size()
            };
            // Nos testes 1080p, amplie o padrão sintético de 720p no conversor da GPU
            // para exercitar o encoder no tamanho solicitado.
            #[cfg(test)]
            let picture = if source == SourceId::TestPattern && bounds == (1920, 1080) {
                bounds
            } else {
                picture
            };
            let (width, height) = video_size(picture, bounds, settings.stretch);
            Format { width, height, fps, bitrate_kbps }
        };
        let hardware = (!software && !settings.force_software)
            .then(|| {
                let format = format(settings.resolution.bounds(), settings.fps);
                Encoder::hardware_for_output(gpu, format, buffer_bytes)
                    .map(|encoder| (encoder, format, settings.resolution.bounds()))
            })
            .and_then(|result| {
                result.inspect_err(|error| log::warn!("sem encoder na placa: {error:#}")).ok()
            });
        let (encoder, format, bounds) = match hardware {
            Some(ready) => ready,
            None => {
                // No processador, limita o custo.
                let bounds = settings.resolution.bounds();
                let bounds = (bounds.0.min(SOFTWARE_BOUNDS.0), bounds.1.min(SOFTWARE_BOUNDS.1));
                let format = format(bounds, settings.fps.min(SOFTWARE_FPS));
                (Encoder::software(gpu, format)?, format, bounds)
            }
        };
        let mut converter = Converter::new(gpu, format.width, format.height, settings.stretch)?;
        // Quem assiste não fica com a imagem anterior na tela enquanto a janela não volta.
        let latest = if opened_minimized {
            Some(converter.black()?)
        } else if let Some(picture) = grabber.cached_desktop_picture() {
            Some(converter.convert(&picture)?)
        } else {
            None
        };
        grabber.limit_rate(format.fps);
        let made_for = grabber.size();
        Ok(Self {
            #[cfg(test)]
            synthetic_input: None,
            made_for,
            source,
            grabber,
            closed: false,
            converter,
            encoder,
            rate: RateLimit::new(bitrate_kbps),
            fps: format.fps,
            size: (format.width, format.height),
            bounds,
            latest,
            black_on_air: opened_minimized,
            black: BlackWatch::new(gpu, (format.width, format.height))
                .inspect_err(|error| log::warn!("sem aviso de tela preta: {error:#}"))
                .ok(),
            opened_minimized,
            silence: Silence::default(),
        })
    }

    /// Herda a última imagem da etapa anterior. A fonte pode não entregar outra tão cedo, como
    /// uma janela escondida, e o vídeo reaberto ficaria sem nada para enviar.
    fn keep_picture(&mut self, old: &Self) -> Result<()> {
        // Com o monitor em espera, a captura cuida do que mostrar.
        if self.latest.is_none()
            && !self.grabber.monitor_waiting()
            && let Some(picture) = &old.latest
        {
            self.latest = Some(self.converter.convert_owned(picture, old.size)?);
            self.black_on_air = old.black_on_air;
        }
        Ok(())
    }

    fn report_format(&self, control: &VideoControl) {
        let mut status = lock(&control.status);
        #[cfg(test)]
        {
            status.synthetic_input = self.synthetic_input;
        }
        status.encoder.clone_from(&self.encoder.name);
        status.hardware = self.encoder.is_hardware();
        (status.width, status.height) = self.size;
        status.fps = self.fps;
        status.problem = None;
        status.bitrate_kbps = self.rate.accepted_kbps;
        status.rate_problem = None;
    }

    fn report_closure(&mut self, control: &VideoControl) {
        if !self.closed {
            self.closed = true;
            lock(&control.active).record_closed();
            lock(&control.status).problem =
                Some("A tela ou janela compartilhada foi fechada. Escolha outra.".to_owned());
        }
    }

    fn notice(&mut self, now: Instant) -> Option<&'static str> {
        if self.grabber.monitor_waiting() {
            return Some(MONITOR_WAITING);
        }
        if self.source.is_minimized() {
            return Some(if self.black_on_air { WAITING } else { MINIMIZED });
        }
        let image = self.latest.as_ref()?;
        self.black.as_mut()?.check(now, image).then_some(BLACK)
    }

    /// A fonte cresceu (como ao sair de um jogo em 4:3) ou mudou de proporção, e o vídeo
    /// pode acompanhar.
    fn outgrown(&self, stretch: bool) -> bool {
        let source = self.grabber.size();
        source != self.made_for && worth_reopening(source, self.size, self.bounds, stretch)
    }

    /// O encoder reparte o bitrate pelos quadros por segundo com que foi aberto. Com menos
    /// quadros que isso, cada um recebe proporcionalmente mais.
    fn set_rate(&mut self, bitrate_kbps: u32, fps: u32) {
        let current = self.encoder.bitrate_kbps();
        let encoder = &mut self.encoder;
        self.rate.apply(bitrate_kbps, (self.fps, fps), current, Instant::now(), |kbps| {
            encoder.set_bitrate(kbps)
        });
    }

    /// O teto só vira preferência ativa se o encoder já o respeitar ou aceitar a redução.
    fn confirm_bitrate_ceiling(&mut self, ceiling: u32, fps: u32) -> Result<()> {
        let max_at_encoder_rate = ceiling.saturating_mul(self.fps) / fps.max(1);
        if self.encoder.bitrate_kbps() > max_at_encoder_rate {
            self.encoder.set_bitrate(max_at_encoder_rate)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn probe_format(
        &mut self,
        started: Instant,
        stop: &AtomicBool,
        fps_limit: &AtomicU32,
    ) -> Result<Vec<Packet>> {
        self.probe_at_fps(started, stop, limited_fps(self.fps, fps_limit))
    }

    /// Antes de descartar a etapa antiga, exige um quadro completo da nova. Envia o
    /// resultado da prova após a troca, para que quadros seguintes tenham essa referência.
    fn probe_at_fps(
        &mut self,
        started: Instant,
        stop: &AtomicBool,
        fps: u32,
    ) -> Result<Vec<Packet>> {
        let deadline = Instant::now() + FORMAT_PROBE_LIMIT;
        let mut keyframes = KeyframeGate::default();
        let wanted = AtomicBool::new(true);
        let mut now = Instant::now();
        while now < deadline && !stop.load(Ordering::Acquire) {
            // Uma recusa do encoder não pode condenar a troca: pede de novo na
            // próxima tentativa (o portão limita a um pedido a cada 500 ms).
            wanted.store(true, Ordering::Release);
            let packets = self.step(now - started, &mut keyframes, &wanted, false)?;
            if let Some(packets) = probe_packets(self.size, packets) {
                return Ok(packets);
            }
            let next = (now + Duration::from_secs(1) / fps).min(deadline);
            pause(stop, next.saturating_duration_since(Instant::now()));
            now = Instant::now();
        }
        Err(anyhow!("o novo formato não produziu um quadro completo"))
    }

    /// Um passo do vídeo. Não devolve nada se não houver o que enviar.
    fn step(
        &mut self,
        time: Duration,
        keyframes: &mut KeyframeGate,
        wanted: &AtomicBool,
        refresh_desktop: bool,
    ) -> Result<Vec<Packet>> {
        self.update_picture(refresh_desktop)?;
        self.encode_latest(
            || time,
            keyframes,
            wanted,
            #[cfg(test)]
            None,
        )
    }

    fn update_picture(&mut self, refresh_desktop: bool) -> Result<Option<Picture>> {
        // Lida mesmo na espera: é por ela que se sabe o tamanho quando a janela volta.
        let mut picture = self.grabber.picture()?;
        if refresh_desktop && picture.is_none() {
            // Uma candidata descartada pode ter lido o último quadro da duplicação
            // compartilhada, inclusive o preto que sinaliza uma interrupção.
            picture = self.grabber.cached_desktop_picture();
        }
        match picture {
            Some(picture) if !(self.opened_minimized && self.source.is_minimized()) => {
                #[cfg(test)]
                {
                    self.synthetic_input = self.grabber.synthetic_input(&picture)?;
                }
                self.latest = Some(self.converter.convert(&picture)?);
                self.black_on_air = false;
                return Ok(Some(picture));
            }
            // Minimizada enquanto o vídeo abria: sem isto, nada seria enviado, e a
            // imagem anterior ficaria na tela de quem assiste.
            _ if self.latest.is_none() && self.source.is_minimized() => {
                self.latest = Some(self.converter.black()?);
                self.opened_minimized = true;
                self.black_on_air = true;
            }
            _ => {}
        }
        Ok(None)
    }

    fn encode_latest(
        &mut self,
        timestamp: impl FnOnce() -> Duration,
        keyframes: &mut KeyframeGate,
        wanted: &AtomicBool,
        #[cfg(test)] test_clock: Option<Instant>,
    ) -> Result<Vec<Packet>> {
        // Ainda que a captura não entregue nada novo, o encoder segue no ritmo do laço.
        let Some(image) = &self.latest else {
            return Ok(Vec::new());
        };
        if keyframes.take(Instant::now(), wanted) {
            log::debug!("Main: pedido de IDR ao encoder");
            self.encoder.force_keyframe();
        }
        #[cfg(test)]
        let ready = test_clock.map(|start| start.elapsed());
        let time = timestamp();
        #[cfg(test)]
        assert!(ready.is_none_or(|at| time >= at), "PTS anterior ao preparo ou ao pedido de IDR");
        let packets = self.encoder.encode(image, time)?;
        self.silence.check(Instant::now(), !packets.is_empty())?;
        Ok(packets)
    }
}

/// Depois de uma recusa, só um quadro completo aceito encerra a recuperação.
fn record_send(
    keyframes: &mut KeyframeGate,
    status: &mut VideoStatus,
    bytes: u64,
    queued: bool,
    keyframe: bool,
) {
    status.frames += 1;
    if queued {
        status.enqueued_bytes += bytes;
        if keyframe {
            keyframes.recovering = false;
        }
    } else {
        status.dropped_frames += 1;
        keyframes.recovering = true;
    }
}

/// Com o processador ocupado, a thread do vídeo espera a vez do jogo. O áudio e a rede
/// ficam na prioridade normal, para não picotar.
fn yield_processor_to_games() {
    let lowered = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    if let Err(error) = lowered {
        log::warn!("prioridade da thread de vídeo não ajustada: {error}");
    }
}

fn run(
    mut settings: VideoSettings,
    control: &VideoControl,
    stop: &Arc<AtomicBool>,
    mut sink: impl FnMut(VideoFrame) -> bool,
    outputs: Outputs,
    ready: &mpsc::Sender<Result<()>>,
) -> Result<()> {
    let _com = ComGuard::new()?;
    encoder::startup()?;
    let mut gpu = Gpu::new()?;
    gpu.yield_to_games();
    yield_processor_to_games();
    let mut bitrate = control.bitrate_kbps.load(Ordering::Relaxed);
    let mut on_air = lock(&control.choice).clone();
    let vps = matches!(outputs, Outputs::Vps);
    let open_stage = |gpu: &Gpu, choice: &CaptureChoice, grabber, settings, software, rate| {
        let resolution = choice.sent_resolution();
        let settings = VideoSettings { resolution, ..settings };
        let VideoQuality { fps, max_bitrate_kbps, .. } = choice.quality;
        let ceiling = max_bitrate_kbps.min(resolution.ceiling_kbps(fps));
        let buffer_bytes = if vps {
            encoder::vps_buffer_bytes(ceiling, fps)
        } else {
            encoder::direct_buffer_bytes(ceiling)
        };
        Stage::new(gpu, choice.source, grabber, settings, software, rate, Some(buffer_bytes))
    };
    let light = match outputs {
        Outputs::WithLight(control, sink) => Some((control, sink)),
        Outputs::Main | Outputs::Vps => None,
    };
    let mut recovery = Recovery::default();
    let mut device_recovery = DeviceRecovery::default();
    let open = Grabber::open_verified;
    #[cfg(test)]
    let reserved = light.as_ref().and_then(|(light, _)| light.reserved.clone());
    #[cfg(test)]
    let open = |gpu: &Gpu, source, expected: Option<&Source>, method| match &reserved {
        Some(guard) => Grabber::open_reserved(gpu, source, guard.clone()),
        None => open(gpu, source, expected, method),
    };
    let grabber = open(&gpu, on_air.source, on_air.expected.as_ref(), settings.monitor_capture)?;
    let stage = open_stage(&gpu, &on_air, grabber, settings, recovery.software, bitrate)?;
    lock(&control.active).closed_signal = stage.grabber.closed_signal();
    stage.report_format(control);
    if ready.send(Ok(())).is_err() {
        // Ninguém ficou esperando: não há para quem enviar vídeo.
        return Ok(());
    }

    let started = Instant::now();
    let mut light = light.and_then(|(control, sink)| {
        LightProducer::spawn(control, sink, started, settings.force_software, stop.clone())
    });
    let mut next = started;
    let mut rate_epoch = RateEpoch::new(bitrate, stage.fps);
    let mut keyframes = KeyframeGate::default();
    // A fonte entregou alguma imagem desde a última falha.
    let mut fresh = false;
    let mut checked = started;
    let mut resized = Settled::default();
    // `None` só enquanto o dispositivo perdido é recriado.
    let mut slot = Some(stage);
    let mut lost = String::new();
    let mut lost_desktop = false;

    while !stop.load(Ordering::Acquire) {
        // Conta voltas, inclusive durante a recuperação do dispositivo e com janela
        // minimizada. Nesses casos, ficar sem quadros novos é normal.
        control.progressed.store(true, Ordering::Relaxed);
        #[cfg(test)]
        if let Some(guard) = &reserved {
            anyhow::ensure!(slot.is_some() && guard.permits(on_air.source));
        }
        if slot.is_none() {
            // A primeira tentativa é imediata; as seguintes esperam o driver reiniciar.
            if device_recovery.attempted() {
                pause(stop, DEVICE_RETRY_PAUSE);
                if stop.load(Ordering::Acquire) {
                    break;
                }
            }
            // Só placa de vídeo: o WARP faria o vídeo cair no encoder por software.
            let rebuilt = device_recovery.rebuild(anyhow!("{lost}"), || {
                let fresh = Gpu::new_hardware()?;
                fresh.yield_to_games();
                let grabber = open(
                    &fresh,
                    on_air.source,
                    on_air.expected.as_ref(),
                    rebuild_method(settings.monitor_capture, lost_desktop),
                )?;
                let new_stage =
                    open_stage(&fresh, &on_air, grabber, settings, recovery.software, bitrate)?;
                Ok((fresh, new_stage))
            })?;
            if let Some((fresh, new_stage)) = rebuilt {
                lock(&control.active).closed_signal = new_stage.grabber.closed_signal();
                new_stage.report_format(control);
                control.keyframe_wanted.store(true, Ordering::Release);
                resized = Settled::default();
                slot = Some(new_stage);
                // O dispositivo antigo só sai depois de o novo estar em uso.
                gpu = fresh;
            }
            continue;
        }
        let Some(stage) = slot.as_mut() else { continue };
        #[cfg(test)]
        match control.mute.load(Ordering::Acquire) {
            0 => {}
            ALWAYS_MUTE => stage.encoder.mute(),
            fault @ (BREAK_SOURCE | STUTTER_SOURCE) => {
                if let Grabber::Test(test) = &mut stage.grabber {
                    test.broken = Some((fault == STUTTER_SOURCE, 0));
                }
                control.mute.store(0, Ordering::Release);
            }
            // Só este encoder; o que for reaberto funciona.
            once => {
                stage.encoder.mute();
                if let (MUTE_AND_FREEZE, Grabber::Test(test)) = (once, &mut stage.grabber) {
                    test.paused = true;
                }
                control.mute.store(0, Ordering::Release);
            }
        }
        let fps = limited_fps(stage.fps, &control.fps_limit);
        next += Duration::from_secs(1) / fps;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            // Atrasado: pula quadros em vez de tentar recuperar.
            next = now;
        }
        if let Some(light) = &mut light {
            light.poll();
        }

        if stage.grabber.is_closed() {
            stage.report_closure(control);
        }
        let mut first_packets = None;
        let mut refresh_desktop = false;
        let wanted = lock(&control.choice).clone();
        if wanted != on_air {
            let changing_source =
                wanted.source != on_air.source || wanted.expected != on_air.expected;
            let changing_stretch = wanted.stretch != on_air.stretch;
            let changing_format = wanted.changes_format(&on_air);
            if !changing_source && !changing_format {
                if control
                    .apply_bitrate_only(&wanted, |kbps| stage.confirm_bitrate_ceiling(kbps, fps))
                {
                    on_air = wanted;
                }
            } else if switch_committing(
                control,
                stage,
                &wanted,
                light.as_ref(),
                |stage, wanted| {
                    // Não se sabe quando uma janela escondida voltará a ter imagem. A recusa é
                    // só aqui, para a recuperação do encoder poder reabri-la; minimizada passa,
                    // com a tela preta.
                    if changing_source && wanted.source.is_hidden() {
                        return Err(anyhow!("a janela escolhida está escondida"));
                    }
                    let grabber = if !changing_source {
                        stage.grabber.reopen(&gpu)?
                    } else if let Some(grabber) =
                        stage.grabber.reuse_desktop(wanted.source, wanted.expected.as_ref())
                    {
                        grabber
                    } else {
                        open(
                            &gpu,
                            wanted.source,
                            wanted.expected.as_ref(),
                            settings.monitor_capture,
                        )?
                    };
                    let settings = VideoSettings {
                        stretch: wanted.stretch,
                        resolution: wanted.quality.resolution,
                        fps: wanted.quality.fps,
                        ..settings
                    };
                    let closed = grabber.closed_signal();
                    let mut stage = open_stage(
                        &gpu,
                        wanted,
                        grabber,
                        settings,
                        recovery.software,
                        bitrate.min(wanted.quality.max_bitrate_kbps),
                    )?;
                    anyhow::ensure!(!stage.grabber.is_closed(), "a tela ou janela foi fechada");
                    first_packets = wanted.probe_format_change(
                        &on_air,
                        stage.encoder.format(),
                        &control.fps_limit,
                        |fps| stage.probe_at_fps(started, stop, fps),
                    )?;
                    Ok((stage, closed))
                },
                || {
                    if (changing_source || changing_stretch)
                        && let Some(light) = &light
                    {
                        light.revoke();
                    }
                },
            ) {
                if let Some(light) = &mut light {
                    if changing_source || changing_stretch {
                        light.reset_image();
                    } else {
                        light.image_changed();
                    }
                }
                on_air = wanted;
                settings.stretch = on_air.stretch;
                settings.resolution = on_air.quality.resolution;
                settings.fps = on_air.quality.fps;
                keyframes = KeyframeGate::default();
                resized = Settled::default();
                // A prova de formato já começa com um quadro completo; pedir outro
                // agora só geraria um pico. Sem prova (troca de fonte), ele é preciso.
                control.keyframe_wanted.store(first_packets.is_none(), Ordering::Release);
                if first_packets.is_some() {
                    next = Instant::now();
                }
                stage.report_format(control);
            } else {
                first_packets = None;
                if changing_format {
                    refresh_desktop = true;
                    next = Instant::now();
                }
            }
        } else if !stage.closed
            && resized.check_restored(
                Instant::now(),
                stage.grabber.size(),
                stage.source.is_minimized(),
            )
            && (stage.opened_minimized || stage.outgrown(settings.stretch))
        {
            let source_size = stage.grabber.size();
            let reopened = reopen_stage(stage, light.as_ref(), |stage| {
                let grabber = stage.grabber.reopen(&gpu)?;
                let new = open_stage(&gpu, &on_air, grabber, settings, recovery.software, bitrate)?;
                anyhow::ensure!(
                    !loses_card(stage.encoder.is_hardware(), new.encoder.is_hardware()),
                    "o encoder da placa não abriu no novo tamanho"
                );
                Ok(new)
            });
            match reopened {
                Ok(()) => {
                    if let Some(light) = &mut light {
                        light.image_changed();
                    }
                    stage.made_for = source_size;
                    stage.report_format(control);
                    resized.succeeded();
                }
                Err(error) => {
                    // Uma vez por sequência de falhas, para não encher o registro.
                    if resized.retry_later(Instant::now()) {
                        log::warn!("o vídeo continua no tamanho anterior: {error:#}");
                    }
                }
            }
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if !stage.grabber.is_desktop() && stage.source.is_gone() {
                stage.report_closure(control);
            }
            let notice = stage.notice(checked);
            lock(&control.status).notice = notice;
        }

        bitrate = control.bitrate_kbps.load(Ordering::Relaxed).min(on_air.quality.max_bitrate_kbps);
        let fps = limited_fps(stage.fps, &control.fps_limit);
        stage.set_rate(bitrate, fps);
        let batch = rate_epoch.for_batch(
            stage.rate.accepted_kbps,
            started.elapsed(),
            // A cadência efetiva pode ser menor que a nominal do MFT.
            Format { fps, ..stage.encoder.format() },
            first_packets.as_ref(),
        );
        {
            let mut status = lock(&control.status);
            status.fps = fps;
            status.bitrate_kbps = stage.rate.accepted_kbps;
            status.rate_problem = stage.rate.problem();
        }

        let packets = match first_packets {
            Some(proof) => {
                if let Some(light) = &mut light {
                    light.publish(&gpu, stage, false);
                }
                Ok(proof.packets)
            }
            None => stage.update_picture(refresh_desktop).and_then(|picture| {
                #[cfg(test)]
                if let (Some(guard), Some(input)) = (&reserved, &picture) {
                    guard.picture(&gpu, input, input.capture_ticks()?)?;
                }
                if let Some(light) = &mut light {
                    light.publish(&gpu, stage, picture.is_some());
                }
                fresh |= picture.is_some();
                drop(picture);
                // Como no leve, datar a entrada no encoder. Durante a captura
                // e a conversão, o worker leve pode avançar o PTS da trilha.
                #[cfg(test)]
                let flash = stage.grabber.last_fhd_flash();
                stage.encode_latest(
                    #[cfg(not(test))]
                    || started.elapsed(),
                    #[cfg(test)]
                    || {
                        let pts = started.elapsed();
                        if let Some(seq) = flash {
                            lock(&control.status).flash = Some((started + pts, pts, seq));
                        }
                        pts
                    },
                    &mut keyframes,
                    &control.keyframe_wanted,
                    #[cfg(test)]
                    Some(started),
                )
            }),
        };
        match packets {
            Ok(packets) => {
                for packet in packets {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    recovery.succeeded(Instant::now(), fresh);
                    device_recovery.succeeded();
                    let bytes = packet.data.len() as u64;
                    let keyframe = packet.keyframe;
                    if keyframe && super::h264::can_start_track(&packet.data) {
                        log::debug!("Main: IDR emitido em {:?}", packet.time);
                    }
                    let frame = batch.frame(packet);
                    #[cfg(test)]
                    {
                        lock(&control.status).synthetic_input = stage.synthetic_input;
                    }
                    let queued = sink(frame);
                    let mut status = lock(&control.status);
                    record_send(&mut keyframes, &mut status, bytes, queued, keyframe);
                }
            }
            Err(error) => {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                fresh = false;
                if error.is::<MonitorRecoveryExhausted>() {
                    return Err(error);
                }
                if device_lost(&error) || unsafe { gpu.device.GetDeviceRemovedReason().is_err() } {
                    // Vale para qualquer fonte. A etapa antiga é solta já, antes de qualquer
                    // reabertura: ela segura a duplicação DXGI, e o DXGI não admite duas da
                    // mesma saída. O laço recria no começo da próxima volta.
                    lost = format!("{error:#}");
                    lost_desktop = stage.grabber.is_desktop();
                    if let Some(light) = &mut light {
                        light.device_lost();
                    }
                    slot = None;
                    continue;
                }
                if stage.closed || stage.grabber.is_closed() {
                    continue;
                }
                if recovery.retry(stage, error, light.as_ref(), |stage, software| {
                    let grabber = stage.grabber.reopen(&gpu)?;
                    let mut new = open_stage(&gpu, &on_air, grabber, settings, software, bitrate)?;
                    if let Err(error) = new.keep_picture(stage) {
                        log::warn!("a última imagem se perdeu ao reabrir o vídeo: {error:#}");
                    }
                    Ok(new)
                })? {
                    stage.report_format(control);
                    if let Some(light) = &mut light {
                        light.image_changed();
                    }
                } else {
                    // Um respiro para o driver antes da próxima tentativa.
                    std::thread::sleep(RETRY_PAUSE);
                }
            }
        }
    }
    Ok(())
}

/// As falhas do encoder e o que fazer depois de cada uma.
#[derive(Default)]
struct Recovery {
    failures: u32,
    failed_at: Option<Instant>,
    /// O encoder da placa desistiu: o vídeo passou para o processador.
    software: bool,
}

impl Recovery {
    /// Um quadro saiu. Com imagem nova (`fresh`) entre as falhas, a live nunca encerra sozinha;
    /// repetir a última não prova nada, porque a captura pode estar quebrada. As falhas da placa
    /// só são esquecidas depois de um tempo: um encoder que reabre, entrega uma imagem e para de
    /// novo ficaria nisso para sempre, sem passar para o processador.
    fn succeeded(&mut self, now: Instant, fresh: bool) {
        let steady = self.failed_at.is_none_or(|at| now.saturating_duration_since(at) >= STEADY);
        if steady || (fresh && self.software) {
            self.failures = 0;
        } else if fresh {
            self.failures = self.failures.min(FAILURE_LIMIT - 1);
        }
    }

    /// Recomeça a etapa depois de uma falha: erros de driver costumam ser passageiros. Se
    /// ela não reabrir (`false`), a anterior segue valendo e a próxima falha conta. Só
    /// desiste quando o encoder por software também esgota as tentativas, ou quando a
    /// troca para ele não abre nenhuma vez.
    fn retry<S>(
        &mut self,
        stage: &mut S,
        error: anyhow::Error,
        light: Option<&LightProducer>,
        mut open: impl FnMut(&S, bool) -> Result<S>,
    ) -> Result<bool> {
        self.failures += 1;
        self.failed_at = Some(Instant::now());
        log::warn!("falha ao codificar ({}): {error:#}", self.failures);
        // Em software, um limite de falhas; antes disso, um para a placa e um para a troca.
        let limit = if self.software { FAILURE_LIMIT } else { 2 * FAILURE_LIMIT };
        if self.failures >= limit {
            return Err(error);
        }
        let software = self.software || self.failures >= FAILURE_LIMIT;
        let mut reopened = reopen_stage(stage, light, |stage| open(stage, software));
        if software && !self.software {
            match &reopened {
                // Só conta como trocado quando a etapa por software abre de fato.
                Ok(()) => {
                    log::warn!("trocando para o encoder por software");
                    self.software = true;
                    self.failures = 0;
                }
                // A etapa que falhou não pode ficar no ar: a placa ganha outra chance.
                Err(error) => {
                    log::warn!("o encoder por software não abriu: {error:#}");
                    reopened = reopen_stage(stage, light, |stage| open(stage, false));
                }
            }
        }
        match reopened {
            Ok(()) => Ok(true),
            Err(error) => {
                log::warn!("o vídeo não reabriu: {error:#}");
                Ok(false)
            }
        }
    }
}

/// Quantas vezes seguidas o dispositivo de vídeo é recriado antes de desistir.
const DEVICE_REBUILDS: u32 = 3;
const DEVICE_LOST: &str = "a placa de vídeo deixou de responder; inicie a transmissão novamente";

/// Um reset de driver leva de 1 a 5 s: cada tentativa depois da primeira espera isto.
const DEVICE_RETRY_PAUSE: Duration = Duration::from_secs(2);

/// Dorme em pedaços curtos, para a transmissão poder ser parada durante a espera.
fn pause(stop: &AtomicBool, total: Duration) {
    let end = Instant::now() + total;
    while !stop.load(Ordering::Acquire) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// As perdas seguidas do dispositivo de vídeo (reset de driver). Um quadro que sai zera a
/// conta: perdas espaçadas nunca esgotam o limite.
#[derive(Default)]
struct DeviceRecovery {
    attempts: u32,
}

impl DeviceRecovery {
    fn succeeded(&mut self) {
        self.attempts = 0;
    }

    /// Já houve uma tentativa desde o último quadro que saiu: a próxima espera o driver.
    fn attempted(&self) -> bool {
        self.attempts > 0
    }

    /// Recria o que dependia do dispositivo perdido. Se não abrir (`None`), a tentativa
    /// conta e a próxima passagem do laço tenta de novo; esgotadas, encerra com o erro
    /// original na cadeia.
    fn rebuild<T>(
        &mut self,
        error: anyhow::Error,
        open: impl FnOnce() -> Result<T>,
    ) -> Result<Option<T>> {
        if self.attempts >= DEVICE_REBUILDS {
            return Err(error.context(DEVICE_LOST));
        }
        self.attempts += 1;
        log::warn!(
            "dispositivo de vídeo perdido, recriando ({}/{DEVICE_REBUILDS}): {error:#}",
            self.attempts
        );
        match open() {
            Ok(new) => Ok(Some(new)),
            Err(error) => {
                log::warn!("o dispositivo de vídeo não foi recriado: {error:#}");
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
pub(crate) use tests::format_switch_frames;

#[cfg(test)]
mod tests {
    use super::*;

    // Baseline restrito, 80 × 45 macroblocos, SPS 0, PPS 0, IDR.
    pub(super) const KEY_720: &[u8] = &[
        0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 0xda, 0x01, 0x40, 0x16, 0xe4, 0, 0, 0, 1, 0x68, 0xce,
        0x38, 0x80, 0, 0, 1, 0x65, 0xb8, 0x49, 0x3c,
    ];

    // Entrada para o teste cruzado do emissor. Só o MFT é substituído: a troca,
    // a seleção do primeiro IDR e os metadados de envio usam o caminho normal.
    pub(crate) fn format_switch_frames(
        (encoder_fps, opening_kbps): (u32, u32),
        (limit, next_limit): (u32, u32),
        target: u32,
    ) -> [VideoFrame; 4] {
        let control = control(OLD);
        control.bitrate_kbps.store(6000, Ordering::Relaxed);
        control.fps_limit.store(limit, Ordering::Relaxed);
        let on_air = lock(&control.choice).clone();
        let mut stage = Format { width: 1920, height: 1080, fps: 60, bitrate_kbps: 6000 };
        let mut epoch = RateEpoch::new(6000, stage.fps);
        let key =
            |ms| Packet { data: KEY_720.to_vec(), time: Duration::from_millis(ms), keyframe: true };
        control.set_quality(VideoQuality {
            resolution: Resolution::P720,
            fps: encoder_fps,
            max_bitrate_kbps: opening_kbps,
        });
        let wanted = lock(&control.choice).clone();
        let mut first = None;
        assert!(switch(&control, &mut stage, &wanted, |_, choice| {
            let candidate =
                Format { width: 1280, height: 720, fps: encoder_fps, bitrate_kbps: opening_kbps };
            first = choice.probe_format_change(&on_air, candidate, &control.fps_limit, |_| {
                control.bitrate_kbps.store(target, Ordering::Relaxed);
                control.fps_limit.store(next_limit, Ordering::Relaxed);
                let delta = Packet {
                    data: vec![0, 0, 1, 0x41, 0xe2, 0x2a],
                    time: Duration::from_millis(133),
                    keyframe: false,
                };
                probe_packets((1280, 720), vec![key(100), delta]).ok_or_else(|| anyhow!("IDR"))
            })?;
            Ok((candidate, None))
        }));
        let mut rate = RateLimit::new(stage.bitrate_kbps);
        let fps = limited_fps(stage.fps, &control.fps_limit);
        rate.apply(
            control.bitrate_kbps.load(Ordering::Relaxed),
            (stage.fps, fps),
            stage.bitrate_kbps,
            Instant::now(),
            |kbps| {
                stage.bitrate_kbps = kbps;
                Ok(())
            },
        );
        let batch = epoch.for_batch(
            rate.accepted_kbps,
            Duration::from_millis(150),
            Format { fps, ..stage },
            first.as_ref(),
        );
        let mut packets = first.unwrap().packets.into_iter();
        let proof = batch.frame(packets.next().unwrap());
        let delta = batch.frame(packets.next().unwrap());
        // Uma saída comum do MFT chega depois de outro ajuste, sem prova da taxa antiga.
        let batch = epoch.for_batch(
            2000,
            Duration::from_millis(200),
            Format { fps, bitrate_kbps: 2000, ..stage },
            None,
        );
        [proof, delta, batch.frame(key(140)), batch.frame(key(210))]
    }

    #[test]
    fn switch_encoder_fps_alone_after_the_proof_does_not_relabel_a_delayed_output() {
        for (before, after, nominal) in [(60, 30, 1500), (30, 60, 3000)] {
            let control = control(OLD);
            let on_air = lock(&control.choice).clone();
            let mut wanted = on_air.clone();
            wanted.quality.resolution = Resolution::P720;
            let candidate = Format { width: 1280, height: 720, fps: 60, bitrate_kbps: nominal };
            let key = |ms| Packet {
                data: KEY_720.to_vec(),
                time: Duration::from_millis(ms),
                keyframe: true,
            };
            control.fps_limit.store(before, Ordering::Relaxed);
            let proof = wanted
                .probe_format_change(&on_air, candidate, &control.fps_limit, |_| Ok(vec![key(100)]))
                .unwrap()
                .unwrap();
            let mut epoch = RateEpoch::new(6000, 60);
            let batch = epoch.for_batch(
                1500,
                Duration::from_millis(150),
                Format { fps: before, ..candidate },
                Some(&proof),
            );
            assert_eq!(batch.frame(key(100)).bitrate_kbps, 1500);
            // A troca de FPS é posterior à prova. O controle compensa a
            // taxa nominal e mantém os mesmos 1.500 efetivos.
            let adjusted = Format { fps: after, bitrate_kbps: 1500 * 60 / after, ..candidate };
            let batch = epoch.for_batch(1500, Duration::from_millis(200), adjusted, None);
            let late = batch.frame(key(170));
            assert_eq!(late.bitrate_kbps, 1500);
            assert_eq!(late.encoder_format.unwrap().fps, before);
            let new = batch.frame(key(210));
            assert_eq!(new.bitrate_kbps, 1500);
            assert_eq!(new.encoder_format.unwrap().fps, after);
        }
    }

    #[test]
    fn switch_encoder_delayed_proof_keeps_the_input_cadence_across_a_limit_change() {
        for (limits, fps, kbps) in [((30, 0), 30, 2000), ((0, 30), 60, 4000)] {
            let [key, delta, late, next] = format_switch_frames((60, 4000), limits, 2000);
            for frame in [key, delta, late] {
                let format = frame.encoder_format.unwrap();
                assert_eq!(
                    (format.fps, format.bitrate_kbps, frame.bitrate_kbps),
                    (fps, kbps, kbps)
                );
            }
            assert_eq!(next.bitrate_kbps, 2000);
            assert_ne!(next.encoder_format.unwrap().fps, fps);
        }
    }

    #[test]
    fn a_late_frame_keeps_the_label_of_the_limit_it_was_encoded_with() {
        let at = Duration::from_millis;
        let packet = |ms| Packet { data: vec![1], time: at(ms), keyframe: false };
        let format = |bitrate_kbps| Format { width: 1920, height: 1080, fps: 60, bitrate_kbps };
        let label = |batch: &BatchFormat, ms| {
            let frame = batch.frame(packet(ms));
            (frame.bitrate_kbps, frame.encoder_format)
        };
        let mut epoch = RateEpoch::new(8000, 60);
        epoch.for_batch(8000, at(10), format(8000), None);
        let batch = epoch.for_batch(9000, at(30), format(9000), None);
        assert_eq!(label(&batch, 10), (8000, Some(format(8000))));
        assert_eq!(label(&batch, 30), (9000, Some(format(9000))));

        // Na volta seguinte, sem outra mudança, o atrasado ainda é reconhecido.
        let batch = epoch.for_batch(9000, at(50), format(9000), None);
        assert_eq!(label(&batch, 10), (8000, Some(format(8000))));

        // Só o que veio antes das duas últimas taxas fica sem rótulo.
        let batch = epoch.for_batch(10_000, at(70), format(10_000), None);
        assert_eq!(label(&batch, 10), (u32::MAX, None));
        assert_eq!(label(&batch, 50), (9000, Some(format(9000))));

        // O encoder reaberto com a mesma taxa muda o tamanho anunciado, não a época.
        let small = |kbps| Format { width: 1280, height: 720, ..format(kbps) };
        epoch.for_batch(10_000, at(90), small(10_000), None);
        let batch = epoch.for_batch(9000, at(110), small(9000), None);
        assert_eq!(label(&batch, 90), (10_000, Some(small(10_000))));
    }

    #[test]
    fn a_proof_forgets_the_labels_of_the_previous_encoder() {
        let at = Duration::from_millis;
        let format = |fps, bitrate_kbps| Format { width: 1920, height: 1080, fps, bitrate_kbps };
        let mut epoch = RateEpoch::new(8000, 60);
        epoch.for_batch(8000, at(10), format(60, 8000), None);
        epoch.for_batch(9000, at(30), format(60, 9000), None);
        let proof =
            FormatProbe { packets: Vec::new(), rate: Rate { kbps: 4000, fps: 30, since: at(100) } };
        let packet = |ms| Packet { data: vec![1], time: at(ms), keyframe: false };
        let batch = epoch.for_batch(4000, at(150), format(30, 4000), Some(&proof));
        assert_eq!(batch.frame(packet(20)).bitrate_kbps, u32::MAX);
        let batch = epoch.for_batch(4000, at(170), format(30, 4000), None);
        assert_eq!(batch.frame(packet(40)).bitrate_kbps, u32::MAX);
        assert_eq!(batch.frame(packet(120)).bitrate_kbps, 4000);
    }

    pub(super) fn control(source: SourceId) -> VideoControl {
        let quality =
            VideoQuality { resolution: Resolution::P1080, fps: 60, max_bitrate_kbps: 8_000 };
        let choice =
            CaptureChoice { source, stretch: false, expected: None, quality, crowded: false };
        VideoControl {
            bitrate_kbps: AtomicU32::new(4_000),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            choice: Mutex::new(choice.clone()),
            active: Mutex::new(ActiveChoice::new(choice)),
            status: Mutex::default(),
            progressed: AtomicBool::default(),
            rejected: AtomicU32::new(0),
            mute: AtomicU32::new(0),
        }
    }

    const OLD: SourceId = SourceId::Monitor(1);
    const NEW: SourceId = SourceId::Window(2);
    const OTHER: SourceId = SourceId::Window(3);

    #[test]
    fn a_crowded_room_lowers_what_is_sent_and_keeps_the_choice() {
        let control = control(OLD);
        let asked = VideoQuality {
            resolution: Resolution::P1440,
            fps: 60,
            max_bitrate_kbps: crate::config::MAX_BITRATE_KBPS,
        };
        let apply = || {
            let wanted = lock(&control.choice).clone();
            let changed = wanted.changes_format(&lock(&control.active).choice);
            assert!(switch(&control, &mut (), &wanted, |_, _| Ok(((), None))));
            changed
        };
        control.set_quality(asked);
        assert!(apply());
        assert_eq!(control.sent_resolution(), Resolution::P1440);
        control.set_crowded(true);
        assert!(apply(), "descer um degrau reabre o encoder");
        assert_eq!(control.sent_resolution(), Resolution::P1080);
        assert_eq!(control.quality(), (asked, asked), "a escolha da pessoa não muda");

        // 1080p já é o que está no ar: aceita sem reabrir, com a escolha nova.
        let full_hd = VideoQuality { resolution: Resolution::P1080, ..asked };
        control.set_quality(full_hd);
        let wanted = lock(&control.choice).clone();
        assert!(!wanted.changes_format(&lock(&control.active).choice));
        assert!(control.apply_bitrate_only(&wanted, |_| Ok(())));
        assert_eq!(control.quality(), (full_hd, full_hd));
        control.set_crowded(false);
        let wanted = lock(&control.choice).clone();
        assert!(!wanted.changes_format(&lock(&control.active).choice));
    }

    #[test]
    #[ignore = "requer dois encoders de hardware no Windows"]
    fn hardware_annex_b_sps_for_both_profiles() {
        let (tx, rx) = mpsc::channel();
        let observe = |label: &'static str| {
            let tx = tx.clone();
            move |frame: VideoFrame| {
                if frame.keyframe && super::super::h264::can_start_track(&frame.data) {
                    let sps = super::super::h264::sps_triplet(&frame.data).unwrap();
                    let _ = tx.send((label, sps));
                }
                true
            }
        };
        let light = Arc::new(LightControl::default());
        light.bitrate_kbps.store(1_500, Ordering::Release);
        let video = VideoPipeline::start_with_light(
            VideoSettings {
                resolution: Resolution::P1080,
                fps: 60,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            SourceId::TestPattern,
            None,
            8_000,
            8_000,
            observe("Main"),
            light,
            observe("Light"),
        )
        .unwrap();
        assert!(video.control.status().hardware);
        let mut seen = std::collections::HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        while seen.len() < 2 {
            let (label, sps) =
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
            eprintln!("{label}: {sps:02x?}");
            let [profile, constraints, level] = sps;
            assert!(
                super::super::h264::constrained_baseline([profile, constraints]),
                "{label} incompatível com Constrained Baseline: {sps:02x?}"
            );
            if label == "Light" {
                // 960×540 a 30 exige 2040 MB/quadro e 61200 MB/s. O nível 3.0
                // só admite 1620 e 40500; 3.1 é também o teto negociado.
                assert_eq!(level, 31, "Light precisa de nível 3.1: {sps:02x?}");
            }
            seen.insert(label);
        }
    }

    #[test]
    #[ignore = "T9 offline: dois encoders de hardware e padrão sintético, sem transporte"]
    fn dual_pattern_light_cadence_offline() {
        let light = Arc::new(LightControl { pattern_paced: true, ..LightControl::default() });
        let (tx, rx) = mpsc::channel();
        let mut refuse_first = true;
        let video = VideoPipeline::start_with_light(
            VideoSettings {
                resolution: Resolution::P1080,
                fps: 60,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            SourceId::FhdPattern,
            None,
            20_000,
            20_000,
            |_| true,
            light.clone(),
            move |frame| {
                // Perder o primeiro IDR só no aquecimento e exigir recuperação.
                if std::mem::take(&mut refuse_first) {
                    assert!(frame.keyframe);
                    return false;
                }
                tx.send(frame.time).is_ok()
            },
        )
        .unwrap();
        assert!(video.control.status().hardware);
        light.bitrate_kbps.store(1_500, Ordering::Release);
        let warm = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(light.queue_refused.load(Ordering::Relaxed), 1);
        let skipped = light.suppressed.load(Ordering::Relaxed);
        assert!(skipped > 0, "esperava deltas retidos até a próxima chave");
        assert!(light.encoded.load(Ordering::Relaxed) >= skipped + 2);
        eprintln!("Aquecimento: uma recusa, {skipped} saídas retidas até o IDR");
        let cutoff = Instant::now() + Duration::from_secs(10);
        let mut times = Vec::new();
        while Instant::now() < cutoff {
            let t = rx.recv_timeout(Duration::from_millis(500)).unwrap();
            if t < warm + Duration::from_secs(1) {
                continue;
            }
            times.push(t);
            if t >= times[0] + Duration::from_secs(6) {
                break;
            }
        }
        let elapsed = *times.last().unwrap() - times[0];
        let rate = (times.len() - 1) as f64 / elapsed.as_secs_f64();
        let max_gap = times.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        let published = light.published.load(Ordering::Relaxed);
        eprintln!(
            "Leve: {rate:.2} FPS; maior intervalo {max_gap:?}; {published} imagens enviadas ao worker"
        );
        assert!(published >= times.len() as u64);
        assert!(elapsed >= Duration::from_secs(6) && rate >= 28.5);
        assert!(times.windows(2).all(|w| w[1] > w[0]) && max_gap < Duration::from_millis(250));
    }

    #[test]
    #[ignore = "usa dois encoders de hardware no Windows com imagem sintética"]
    fn the_light_encoder_runs_on_demand_at_30_fps() {
        let (main_tx, main_rx) = mpsc::sync_channel(100);
        let (light_tx, light_rx) = mpsc::sync_channel(100);
        let (stalled_tx, stalled_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let stall = Arc::new(AtomicBool::new(false));
        let stall_output = stall.clone();
        let light = Arc::new(LightControl::default());
        let video = VideoPipeline::start_with_light(
            VideoSettings {
                resolution: Resolution::P720,
                fps: 30,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            SourceId::TestPattern,
            None,
            4_000,
            4_000,
            move |frame| main_tx.try_send(frame.time).is_ok(),
            light.clone(),
            move |frame| {
                if stall_output.swap(false, Ordering::AcqRel) {
                    let _ = stalled_tx.send(());
                    let _ = release_rx.recv_timeout(Duration::from_secs(5));
                }
                light_tx.try_send((frame.time, frame.keyframe)).is_ok()
            },
        )
        .unwrap();
        if !video.control.status().hardware {
            return super::super::skipped(
                "the_light_encoder_runs_on_demand_at_30_fps",
                "sem MFT principal de hardware",
            );
        }
        let main_time = main_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(light_rx.try_recv().is_err());

        // A saída leve repete a última imagem mesmo quando o principal só recebe 1 Hz.
        video.control.fps_limit.store(1, Ordering::Release);
        light.bitrate_kbps.store(900, Ordering::Release);
        let Ok((first, keyframe)) = light_rx.recv_timeout(Duration::from_secs(4)) else {
            if light.unavailable.load(Ordering::Acquire) {
                return super::super::skipped(
                    "the_light_encoder_runs_on_demand_at_30_fps",
                    "segundo MFT indisponível",
                );
            }
            panic!("a saída leve não entregou o primeiro quadro");
        };
        assert!(keyframe);
        assert!(first > main_time);
        let mut previous = first;
        for _ in 0..25 {
            let (time, _) = light_rx.recv_timeout(Duration::from_millis(250)).unwrap();
            assert!(time > previous);
            previous = time;
        }
        assert!(
            (Duration::from_millis(750)..Duration::from_millis(1100)).contains(&(previous - first)),
            "25 quadros leves ocuparam {:?}",
            previous - first
        );

        stall.store(true, Ordering::Release);
        stalled_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let last_main = main_rx.try_iter().last().unwrap_or(main_time);
        assert!(main_rx.recv_timeout(Duration::from_secs(2)).unwrap() > last_main);

        light.bitrate_kbps.store(0, Ordering::Release);
        release_tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        while light_rx.try_recv().is_ok() {}
        assert!(light_rx.recv_timeout(Duration::from_millis(150)).is_err());
    }

    #[test]
    #[ignore = "usa dois encoders de hardware no Windows com uma imagem sintética parada"]
    fn light_demand_can_start_on_a_cached_picture() {
        let _com = ComGuard::new().unwrap();
        encoder::startup().unwrap();
        let gpu = Gpu::new().unwrap();
        let settings = VideoSettings {
            resolution: Resolution::P720,
            fps: 30,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        };
        let source = SourceId::TestPattern;
        let grabber = Grabber::open(&gpu, source).unwrap();
        let mut stage = Stage::new(&gpu, source, grabber, settings, false, 4_000, None).unwrap();
        if !stage.encoder.is_hardware() {
            return super::super::skipped(
                "light_demand_can_start_on_a_cached_picture",
                "sem MFT principal de hardware",
            );
        }
        assert!(stage.update_picture(false).unwrap().is_some());
        let Grabber::Test(pattern) = &mut stage.grabber else { unreachable!() };
        pattern.paused = true;

        let (tx, rx) = mpsc::sync_channel(4);
        let control = Arc::new(LightControl::default());
        let mut producer = LightProducer::spawn(
            control.clone(),
            Box::new(move |frame| tx.try_send(frame).is_ok()),
            Instant::now(),
            false,
            Arc::default(),
        )
        .unwrap();
        control.bitrate_kbps.store(900, Ordering::Release);

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            producer.poll();
            let picture = stage.update_picture(false).unwrap();
            assert!(picture.is_none());
            producer.publish(&gpu, &stage, false);
            if let Ok(frame) = rx.recv_timeout(Duration::from_millis(33)) {
                assert!(frame.keyframe);
                break;
            }
            assert!(
                !control.unavailable.load(Ordering::Acquire),
                "MFT leve ou conversão NV12 recusou a imagem parada"
            );
            assert!(Instant::now() < deadline, "sem quadro de partida da saída leve");
        }

        // Falha injetada depois da primeira saída real, sem nova captura.
        let old = control.generation.load(Ordering::Acquire);
        assert!(control.suspend());
        producer.poll();
        let mut retry = crate::session::LightRecovery::default();
        let t = Instant::now();
        retry.update(&control, t, true, 1);
        std::thread::sleep(Duration::from_millis(100));
        while rx.try_recv().is_ok() {}
        retry.update(&control, t + Duration::from_secs(5), true, 1);
        assert!(!control.unavailable.load(Ordering::Acquire));
        control.bitrate_kbps.store(900, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            producer.poll();
            producer.publish(&gpu, &stage, false);
            if let Ok(frame) = rx.recv_timeout(Duration::from_millis(33)) {
                assert_eq!(frame.light_generation, Some(old + 1));
                assert!(frame.keyframe && crate::video::h264::can_start_track(&frame.data));
                eprintln!("leve: IDR após reabertura de hardware, geração {old} → {}", old + 1);
                break;
            }
            assert!(Instant::now() < deadline, "sem IDR após reabertura do leve");
        }
    }

    #[test]
    fn a_refused_frame_requests_a_keyframe_and_counts_the_drop() {
        let mut gate = KeyframeGate::default();
        let mut status = VideoStatus::default();

        record_send(&mut gate, &mut status, 120, false, false);
        assert_eq!(status.frames, 1);
        assert_eq!(status.dropped_frames, 1);
        assert_eq!(status.enqueued_bytes, 0);
        assert!(gate.recovering);

        record_send(&mut gate, &mut status, 120, true, true);
        assert_eq!(status.frames, 2);
        assert_eq!(status.dropped_frames, 1);
        assert_eq!(status.enqueued_bytes, 120);
        assert!(!gate.recovering);
    }

    #[test]
    fn an_encoder_that_only_takes_frames_is_an_error_after_a_while() {
        let start = Instant::now();
        let mut silence = Silence::default();
        let frame = |i: u32| start + Duration::from_secs(1) * i / 60;
        let failed = (0..600).find(|&i| silence.check(frame(i), false).is_err());
        assert_eq!(failed, Some(120), "dois segundos a 60 quadros por segundo");
    }

    #[test]
    fn any_output_starts_the_count_again() {
        let start = Instant::now();
        let mut silence = Silence::default();
        for i in 0..600 {
            // Uma saída por segundo já é um encoder que responde.
            silence.check(start + Duration::from_secs(1) * i / 60, i % 60 == 59).unwrap();
        }
    }

    #[test]
    fn a_long_pause_is_not_taken_for_a_silent_encoder() {
        let start = Instant::now();
        let mut silence = Silence::default();
        silence.check(start, false).unwrap();
        // O PC dormiu, ou abrir outra janela demorou: a pausa inteira vale um quadro lento.
        let back = start + Duration::from_secs(3600);
        for i in 0..60 {
            silence.check(back + Duration::from_secs(1) * i / 60, false).unwrap();
        }
        silence.check(back + Duration::from_secs(1), true).unwrap();
    }

    #[test]
    fn a_panic_in_the_video_thread_ends_the_live_with_a_reason() {
        let control = control(OLD);
        let (ready, answer) = mpsc::channel();
        supervise(&control, &ready, || panic!("de propósito"));
        assert_eq!(control.status().failure.as_deref(), Some(CRASHED));
        assert!(answer.try_recv().unwrap().is_err(), "quem espera o início também é avisado");
    }

    #[test]
    fn a_video_that_stops_on_request_is_not_a_failure() {
        let control = control(OLD);
        let (ready, answer) = mpsc::channel();
        supervise(&control, &ready, || Ok(()));
        assert!(control.status().failure.is_none());
        assert!(answer.try_recv().is_err());
    }

    #[test]
    fn dropping_video_does_not_wait_forever_for_a_stuck_driver() {
        let (release, blocked) = mpsc::channel::<()>();
        let (done, finished) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            // Como um driver que só volta depois de o encerramento desistir dele.
            let _ = blocked.recv_timeout(Duration::from_secs(6));
            let _ = done.send(stopping.load(Ordering::Acquire));
        });
        let control = Arc::new(control(OLD));
        let video = VideoPipeline::new(control.clone(), stop, thread);
        let started = Instant::now();
        drop(video);
        assert!(started.elapsed() < Duration::from_secs(3), "a parada ficou presa no driver");
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(2)).unwrap());
        let failure = control.status().failure.expect("a janela precisa avisar sobre o driver");
        assert!(failure.contains("captura") && failure.contains("Keep"));
    }

    #[test]
    fn stopping_video_waits_for_normal_cleanup() {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let (done, finished) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            pause(&stopping, Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
            done.send(stopping.load(Ordering::Acquire)).unwrap();
        });
        let control = Arc::new(control(OLD));
        drop(VideoPipeline::new(control.clone(), stop, thread));
        assert!(finished.try_recv().unwrap());
        assert!(control.status().failure.is_none());
    }

    #[test]
    fn a_video_loop_stuck_after_startup_ends_the_live_and_rejects_late_switches() {
        let mut video =
            VideoPipeline::new(Arc::new(control(OLD)), Arc::default(), std::thread::spawn(|| {}));
        video.control.set_source(NEW);
        let choice = lock(&video.control.choice).clone();
        let now = Instant::now();
        for second in 0..20 {
            video.checked_status(now + Duration::from_secs(second)).unwrap();
        }
        let error = video.checked_status(now + Duration::from_secs(20)).unwrap_err();
        assert!(error.contains("vídeo") && error.contains("Keep"));
        assert!(video.stop.load(Ordering::Acquire));

        // O driver finalmente respondeu a uma troca já iniciada na sessão encerrada.
        assert!(!switch(&video.control, &mut (), &choice, |_, _| Ok(((), None))));
        assert_eq!(video.control.active_source().0, OLD);
        let (ready, _) = mpsc::channel();
        supervise(&video.control, &ready, || Err(anyhow!("falha tardia")));
        assert_eq!(video.checked_status(now + Duration::from_secs(21)).unwrap_err(), error);
    }

    #[test]
    fn a_responsive_loop_needs_no_frames_and_a_suspended_pc_gets_time_to_resume() {
        let mut video =
            VideoPipeline::new(Arc::new(control(OLD)), Arc::default(), std::thread::spawn(|| {}));
        let now = Instant::now();
        for second in 0..20 {
            video.checked_status(now + Duration::from_secs(second)).unwrap();
        }
        let back = now + Duration::from_secs(19 + 3600);
        video.checked_status(back).expect("o PC acabou de acordar");
        video.control.progressed.store(true, Ordering::Relaxed);
        for second in 1..=60 {
            // O dispositivo demora para reabrir e a janela continua sem imagem.
            if second % 5 == 0 {
                video.control.progressed.store(true, Ordering::Relaxed);
            }
            let status = video.checked_status(back + Duration::from_secs(second)).unwrap();
            assert_eq!(status.frames, 0);
        }
        assert!(!video.stop.load(Ordering::Acquire));
        lock(&video.control.status).failure = Some(CRASHED.to_owned());
        let reason = video.checked_status(back + Duration::from_secs(61)).unwrap_err();
        assert!(reason.contains(CRASHED), "uma falha conhecida não deve esperar o prazo");
    }

    /// O brilho no centro de cada uma das seis barras da imagem sintética.
    fn bars(gpu: &Gpu, texture: &ID3D11Texture2D) -> [u8; 6] {
        use windows::Win32::Graphics::Direct3D11::*;
        let mut description = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut description) };
        let (width, height) = (description.Width as usize, description.Height as usize);
        description.Usage = D3D11_USAGE_STAGING;
        description.BindFlags = 0;
        description.MiscFlags = 0;
        description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            gpu.device.CreateTexture2D(&description, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            gpu.context.CopyResource(&staging, texture);
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            let row = mapped.pData.cast::<u8>().add(height / 2 * mapped.RowPitch as usize);
            let bars = std::array::from_fn(|i| *row.add(width * (2 * i + 1) / 12));
            gpu.context.Unmap(&staging, 0);
            bars
        }
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn a_reopened_stage_still_has_the_last_picture_to_send() {
        let _com = ComGuard::new().unwrap();
        encoder::startup().unwrap();
        let gpu = Gpu::new_hardware().unwrap();
        let settings = VideoSettings {
            resolution: Resolution::P1080,
            fps: 60,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        };
        let open = |software| {
            let grabber = Grabber::open(&gpu, SourceId::TestPattern).unwrap();
            Stage::new(&gpu, SourceId::TestPattern, grabber, settings, software, 4_000, None)
                .unwrap()
        };
        let mut old = open(false);
        old.update_picture(false).unwrap().expect("a imagem sintética");
        let sent = bars(&gpu, old.latest.as_ref().unwrap());
        for software in [false, true] {
            // Como uma janela escondida, a fonte não entrega mais nada: `update_picture` não roda.
            let mut new = open(software);
            assert!(new.latest.is_none());
            old.black_on_air = software;
            new.keep_picture(&old).unwrap();
            assert_eq!(new.black_on_air, software, "o aviso acompanha a imagem herdada");
            let kept = bars(&gpu, new.latest.as_ref().unwrap());
            let same = sent.iter().zip(kept).all(|(old, new)| old.abs_diff(new) <= 3);
            assert!(same, "outra imagem, ou cortada (software: {software}): {sent:?} {kept:?}");
            let mut gate = KeyframeGate::default();
            let started = Instant::now();
            let packets = (0..30)
                .find_map(|_| {
                    let packets = new
                        .encode_latest(
                            || started.elapsed(),
                            &mut gate,
                            &AtomicBool::default(),
                            None,
                        )
                        .unwrap();
                    (!packets.is_empty()).then_some(packets)
                })
                .expect("sem imagem depois de reabrir");
            assert!(packets[0].keyframe, "software: {software}");
        }

        // A tela preta de quem abriu minimizado não dá lugar à imagem antiga.
        let mut new = open(false);
        let black = new.converter.black().unwrap();
        new.latest = Some(black.clone());
        new.keep_picture(&old).unwrap();
        assert_eq!(new.latest, Some(black));
    }

    fn synthetic(sent: mpsc::Sender<bool>) -> VideoPipeline {
        synthetic_with_sink(move |frame| {
            let _ = sent.send(frame.keyframe);
            true
        })
    }

    fn synthetic_with_sink(sink: impl FnMut(VideoFrame) -> bool + Send + 'static) -> VideoPipeline {
        VideoPipeline::start(
            VideoSettings {
                resolution: Resolution::P720,
                fps: 30,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            SourceId::TestPattern,
            4_000,
            sink,
        )
        .unwrap()
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn a_blocked_video_loop_can_return_late_without_publishing_again() {
        let (sent, frames) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let mut video = synthetic_with_sink(move |_| {
            let _ = sent.send(());
            blocked.recv_timeout(Duration::from_secs(5)).is_ok()
        });
        // Acelera apenas o relógio da sessão. O laço real precisa dar sinais de vida.
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut second = 0;
        for _ in 0..100 {
            frames.recv_timeout(Duration::from_secs(5)).unwrap();
            // Uma volta do laço pode entregar vários pacotes. Só avance o relógio
            // no primeiro deles, para iniciar o bloqueio com o prazo inteiro.
            if video.control.progressed.load(Ordering::Relaxed) {
                video.checked_status(at(second)).unwrap();
                second += 1;
                if second == 26 {
                    break;
                }
            }
            release.send(()).unwrap();
        }
        assert_eq!(second, 26, "o laço não sinalizou progresso");
        // A última chamada não voltou. Não há mais sinais de vida nem erro do encoder.
        for second in 26..45 {
            video.checked_status(at(second)).unwrap();
        }
        assert!(video.checked_status(at(45)).unwrap_err().contains(STALLED));
        release.send(()).unwrap();
        assert_eq!(
            frames.recv_timeout(Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn the_picture_comes_back_when_the_encoder_goes_silent() {
        for mute in [MUTE_ONCE, MUTE_AND_FREEZE] {
            let (sent, frames) = mpsc::channel();
            let video = synthetic(sent);
            frames.recv_timeout(Duration::from_secs(5)).unwrap();
            video.control.mute.store(mute, Ordering::Release);
            while video.control.mute.load(Ordering::Acquire) != 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let silent = Instant::now();
            std::thread::sleep(Duration::from_millis(200));
            while frames.try_recv().is_ok() {}
            let keyframe = frames
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("a imagem não voltou (caso {mute})"));
            eprintln!("caso {mute}: imagem de volta após {:?}", silent.elapsed());
            assert!(keyframe, "quem assiste recomeça por um quadro completo");
            assert!(video.control.status().failure.is_none());
        }
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn encoders_that_stay_silent_end_the_live_with_a_reason() {
        let (sent, frames) = mpsc::channel();
        let video = synthetic(sent);
        frames.recv_timeout(Duration::from_secs(5)).unwrap();
        video.control.mute.store(ALWAYS_MUTE, Ordering::Release);
        assert_eq!(failure_of(&video, Duration::from_secs(40)), SILENT);
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn a_silent_capture_failure_never_freezes_the_live_on_the_last_picture() {
        let (sent, frames) = mpsc::channel();
        let video = synthetic(sent);
        frames.recv_timeout(Duration::from_secs(5)).unwrap();
        video.control.mute.store(BREAK_SOURCE, Ordering::Release);
        let failure = failure_of(&video, Duration::from_secs(10));
        assert_eq!(failure, "a captura falhou de propósito");
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn a_silent_failure_after_each_new_picture_does_not_end_the_live() {
        let (sent, frames) = mpsc::channel();
        let video = synthetic(sent);
        frames.recv_timeout(Duration::from_secs(5)).unwrap();
        video.control.mute.store(STUTTER_SOURCE, Ordering::Release);
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!(video.control.status().failure, None);
        assert!(!video.control.status().hardware, "a placa já devia ter dado a vez");
        while frames.try_recv().is_ok() {}
        frames.recv_timeout(Duration::from_secs(1)).expect("a live tem imagem");
    }

    fn failure_of(video: &VideoPipeline, limit: Duration) -> String {
        let start = Instant::now();
        loop {
            if let Some(failure) = video.control.status().failure {
                eprintln!("encerrou após {:?}: {failure}", start.elapsed());
                return failure;
            }
            assert!(start.elapsed() < limit, "a live seguiu sem imagem nova e sem aviso");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_failed_format_change_keeps_the_old_encoder_and_bitrate_ceiling() {
        let control = control(OLD);
        let (_, initial) = control.quality();
        let quality =
            VideoQuality { resolution: Resolution::P720, fps: 30, max_bitrate_kbps: 3_000 };
        control.set_quality(quality);
        assert_eq!(control.quality(), (quality, initial));
        let wanted = lock(&control.choice).clone();
        let mut stage = "encoder atual";
        assert!(!switch(&control, &mut stage, &wanted, |_, _| Err(anyhow!("recusa simulada"))));
        assert_eq!(stage, "encoder atual");
        assert_eq!(control.quality(), (initial, initial));
        assert_eq!(control.rejected_switches(), 1);
    }

    #[test]
    fn the_bitrate_ceiling_can_be_accepted_without_opening_a_new_capture() {
        let control = control(OLD);
        let (_, initial) = control.quality();
        let quality = VideoQuality { max_bitrate_kbps: 3_000, ..initial };
        control.set_quality(quality);
        let wanted = lock(&control.choice).clone();
        assert!(control.apply_bitrate_only(&wanted, |kbps| {
            assert_eq!(kbps, 3_000);
            Ok(())
        }));
        assert_eq!(control.quality(), (quality, quality));
        assert_eq!(control.active_source().0, OLD);
    }

    #[test]
    fn a_refused_bitrate_ceiling_is_not_applied_or_saved() {
        let control = control(OLD);
        let (_, initial) = control.quality();
        control.set_quality(VideoQuality { max_bitrate_kbps: 3_000, ..initial });
        let wanted = lock(&control.choice).clone();
        assert!(!control.apply_bitrate_only(&wanted, |_| Err(anyhow!("recusado"))));
        assert_eq!(control.quality(), (initial, initial));
        assert_eq!(control.switch_problem(), Some(RATE_REFUSED));
    }

    #[test]
    #[ignore = "usa encoder do Windows e apenas imagem sintética"]
    fn changing_live_quality_keeps_sending_and_produces_a_new_keyframe() {
        let (sent, frames) = mpsc::sync_channel(2);
        let video = VideoPipeline::start(
            VideoSettings {
                resolution: Resolution::P1080,
                fps: 60,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            SourceId::TestPattern,
            6_000,
            move |frame| {
                let _ = sent.try_send((frame.time, frame.keyframe));
                true
            },
        )
        .unwrap();
        let (mut before, _) = frames.recv_timeout(Duration::from_secs(5)).unwrap();
        let original_fps = video.control.status().fps;
        for (quality, fps) in [
            (VideoQuality { resolution: Resolution::P720, fps: 30, max_bitrate_kbps: 3_000 }, 30),
            (
                VideoQuality { resolution: Resolution::P1080, fps: 60, max_bitrate_kbps: 6_000 },
                original_fps,
            ),
        ] {
            video.control.set_quality(quality);
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                let wait = deadline.saturating_duration_since(Instant::now());
                let (time, keyframe) = frames.recv_timeout(wait).expect("o vídeo deixou de enviar");
                assert_eq!(video.control.rejected_switches(), 0);
                let status = video.control.status();
                if time > before
                    && keyframe
                    && video.control.quality().1 == quality
                    && status.fps == fps
                    && status.bitrate_kbps <= quality.max_bitrate_kbps
                {
                    before = time;
                    break;
                }
                assert!(Instant::now() < deadline, "novo formato não confirmado: {status:?}");
            }
        }
    }

    #[test]
    #[ignore = "precisa de um monitor local; codifica sem gravar ou enviar o vídeo"]
    fn desktop_duplication_keeps_encoding_for_a_minute_and_after_a_format_change() {
        let _monitor = super::super::desktop::monitor_test_guard();
        let monitor = crate::video::sources::monitors().into_iter().next().unwrap();
        let (sent, frames) = mpsc::sync_channel(1);
        let video = VideoPipeline::start_verified(
            VideoSettings {
                resolution: Resolution::P720,
                fps: 30,
                monitor_capture: MonitorCapture::Compatibility,
                stretch: false,
                force_software: false,
            },
            monitor.id,
            Some(monitor),
            4_000,
            8_000,
            move |frame| {
                let _ = sent.try_send((frame.time, frame.keyframe));
                true
            },
        )
        .unwrap();
        let check_capture = || {
            let status = video.control.status();
            assert!(status.failure.is_none());
            assert_ne!(status.notice, Some(MONITOR_WAITING));
            assert_ne!(status.notice, Some(BLACK));
        };
        let (first, _) = frames.recv_timeout(Duration::from_secs(5)).unwrap();
        let before_switch = loop {
            let (time, _) = frames.recv_timeout(Duration::from_secs(5)).unwrap();
            check_capture();
            if time.saturating_sub(first) >= Duration::from_secs(60) {
                break time;
            }
        };
        video.control.set_stretch(true);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let (time, keyframe) = frames.recv_timeout(wait).unwrap();
            assert_eq!(video.control.rejected_switches(), 0);
            check_capture();
            if time > before_switch && lock(&video.control.active).choice.stretch && keyframe {
                break;
            }
        }
    }

    #[test]
    fn a_refused_limit_reports_the_rate_at_the_new_frame_cadence() {
        let start = Instant::now();
        let mut rate = RateLimit::new(8_000);
        let refuse = |_| Err(anyhow!("recusado"));
        rate.apply(3_000, (60, 30), 8_000, start, refuse);
        assert_eq!((rate.accepted_kbps, rate.problem()), (4_000, Some(RATE_REFUSED)));
    }

    #[test]
    #[ignore = "precisa de processamento de vídeo no Windows; usa somente uma imagem sintética"]
    fn the_real_encoder_reports_the_outcome_of_a_rate_change() {
        let (sent, frames) = mpsc::sync_channel(1);
        let video = VideoPipeline::start(
            VideoSettings {
                resolution: Resolution::P720,
                fps: 30,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            SourceId::TestPattern,
            6_000,
            move |_| {
                let _ = sent.try_send(());
                true
            },
        )
        .unwrap();
        assert_eq!(video.control.status().bitrate_kbps, 6_000);
        video.control.bitrate_kbps.store(3_000, Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            frames.recv_timeout(wait).expect("o vídeo sintético não continuou");
            let status = video.control.status();
            if status.rate_problem.is_some() {
                assert_eq!((status.bitrate_kbps, status.rate_problem), (6_000, Some(RATE_REFUSED)));
                println!("O encoder real recusou o ajuste (hardware: {}).", status.hardware);
                break;
            }
            if status.bitrate_kbps == 3_000 {
                println!("O encoder real aceitou o ajuste (hardware: {}).", status.hardware);
                break;
            }
            assert!(Instant::now() < deadline, "nenhum resultado do ajuste");
        }
    }

    #[test]
    fn a_refused_limit_is_not_taken_as_applied() {
        let refuse = |_| -> Result<()> { Err(anyhow!("recusado")) };
        let too_soon = |_| -> Result<()> { panic!("pediu cedo demais") };
        let start = Instant::now();
        let mut rate = RateLimit::new(8_000);

        rate.apply(5_000, (60, 60), 8_000, start, refuse);
        assert_eq!((rate.accepted_kbps, rate.problem()), (8_000, Some(RATE_REFUSED)));
        // O vídeo passa por aqui a cada quadro, e o limite pedido continua mudando.
        let soon = start + RATE_RETRY - Duration::from_millis(1);
        rate.apply(4_000, (60, 60), 8_000, soon, too_soon);
        assert_eq!((rate.accepted_kbps, rate.problem()), (8_000, Some(RATE_REFUSED)));

        let later = start + RATE_RETRY;
        let mut asked = None;
        rate.apply(5_000, (60, 30), 8_000, later, |kbps| {
            asked = Some(kbps);
            Ok(())
        });
        assert_eq!((asked, rate.accepted_kbps, rate.problem()), (Some(10_000), 5_000, None));

        // O pedido voltar ao que o codificador já tem encerra a recusa, sem chamá-lo.
        rate.apply(3_000, (60, 60), 10_000, later, refuse);
        rate.apply(10_000, (60, 60), 10_000, later, too_soon);
        assert_eq!((rate.accepted_kbps, rate.problem()), (10_000, None));
    }

    #[test]
    fn a_switch_that_fails_puts_the_request_back_to_what_is_on_air() {
        let control = control(OLD);
        let mut stage = 1;
        control.set_source(NEW);
        control.set_stretch(true);
        let wanted = lock(&control.choice).clone();
        switch(&control, &mut stage, &wanted, |_, _| Err(anyhow!("janela")));
        assert_eq!(stage, 1);
        // A tela lê daqui: nunca mostra uma coisa enquanto se transmite outra.
        assert_eq!(control.requested(), (OLD, false));
        assert_eq!(control.active_source().0, OLD);
        assert_eq!(control.rejected_switches(), 1);
        assert_eq!(control.status().switch_problem, Some(SWITCH_FAILED));
    }

    #[test]
    fn a_newer_choice_made_while_a_switch_fails_is_kept() {
        let control = control(OLD);
        let mut stage = 1;
        control.set_source(NEW);
        let wanted = lock(&control.choice).clone();
        switch(&control, &mut stage, &wanted, |_, _| {
            control.set_source(OTHER);
            Err(anyhow!("janela"))
        });
        assert_eq!(control.requested(), (OTHER, false));
        assert_eq!(control.active_source().0, OLD);
        assert_eq!(control.rejected_switches(), 0);
    }

    #[test]
    fn an_opening_window_cannot_go_on_air_after_the_user_returns_to_the_monitor() {
        let control = control(OLD);
        let mut stage = 1;
        control.set_source(NEW);
        let wanted = lock(&control.choice).clone();
        assert!(!switch_committing(
            &control,
            &mut stage,
            &wanted,
            None,
            |_, _| {
                control.set_source(OLD);
                Ok((2, None))
            },
            || panic!("a geração do leve não pode mudar numa troca não confirmada"),
        ));
        assert_eq!((stage, control.active_source().0), (1, OLD));
    }

    #[test]
    fn a_switch_that_works_goes_on_air_and_clears_the_warning() {
        let control = control(OLD);
        let mut stage = 1;
        lock(&control.status).switch_problem = Some(SWITCH_FAILED);
        control.set_source(NEW);
        let wanted = lock(&control.choice).clone();
        switch(&control, &mut stage, &wanted, |_, wanted| {
            assert_eq!((wanted.source, wanted.stretch), (NEW, false));
            Ok((2, None))
        });
        assert_eq!(stage, 2);
        assert_eq!(control.requested(), (NEW, false));
        assert_eq!(control.active_source().0, NEW);
        assert_eq!(control.status().switch_problem, None);
        assert_eq!(control.rejected_switches(), 0);
    }

    #[test]
    fn a_switch_that_finishes_during_stop_cannot_replace_the_last_active_source() {
        let control = control(OLD);
        let mut stage = 1;
        control.set_source(NEW);
        let wanted = lock(&control.choice).clone();
        switch(&control, &mut stage, &wanted, |_, _| {
            control.freeze_switches();
            Ok((2, None))
        });
        assert_eq!((stage, control.active_source().0), (1, OLD));
    }

    #[test]
    fn a_window_minimized_again_before_settling_is_still_reopened_later() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let settle = RESIZE_SETTLE.as_millis() as u64;
        let (size, mut settled) = ((1280, 720), Settled::default());
        // Aberta minimizada, restaurada e minimizada de novo antes de o tamanho valer.
        assert!(!settled.check_restored(at(0), size, true));
        assert!(!settled.check_restored(at(100), size, false));
        assert!(!settled.check_restored(at(200), size, true));
        // A espera passada não pode ser gasta com a janela minimizada.
        assert!(!settled.check_restored(at(200 + settle), size, true));
        // Restaurada de vez, com o mesmo tamanho: a espera recomeça e vale uma vez.
        let back = 10_000;
        assert!(!settled.check_restored(at(back), size, false));
        assert!(settled.check_restored(at(back + settle), size, false));
        assert!(!settled.check_restored(at(back + 2 * settle), size, false));
    }

    #[test]
    fn a_stage_that_cannot_reopen_does_not_end_the_video() {
        let mut recovery = Recovery::default();
        let mut stage = 1;
        let reopened =
            recovery.retry(&mut stage, anyhow!("encode"), None, |_, _| Err(anyhow!("driver")));
        assert!(!reopened.unwrap());
        assert_eq!(stage, 1, "a etapa anterior continua");
        let reopened = recovery.retry(&mut stage, anyhow!("encode"), None, |_, software| {
            assert!(!software);
            Ok(2)
        });
        assert!(reopened.unwrap());
        assert_eq!(stage, 2);
    }

    #[test]
    fn the_video_gives_up_only_after_the_software_encoder_fails_too() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        let mut asked = Vec::new();
        let given_up = loop {
            let result = recovery.retry(&mut stage, anyhow!("encode"), None, |_, software| {
                asked.push(software);
                Err(anyhow!("driver"))
            });
            if let Err(error) = result {
                break error;
            }
        };
        // Três tentativas na placa e três no processador, mesmo sem reabrir nenhuma vez. Quando
        // o processador não abre, a placa ganha outra chance na mesma hora.
        assert_eq!(asked, [false, false, true, false, true, false, true, false]);
        assert_eq!(given_up.to_string(), "encode");
    }

    #[test]
    fn the_software_encoder_gets_all_its_attempts_once_it_opens() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        let mut refused = false;
        // Só abre por software na segunda tentativa de trocar.
        let mut open = |_: &i32, software: bool| {
            anyhow::ensure!(!software || std::mem::replace(&mut refused, true), "driver");
            Ok(i32::from(software))
        };
        for _ in 0..4 {
            recovery.retry(&mut stage, anyhow!("encode"), None, &mut open).unwrap();
        }
        assert!(recovery.software);
        // Já em software: mais duas falhas são toleradas, a terceira encerra.
        for _ in 0..2 {
            recovery.retry(&mut stage, anyhow!("encode"), None, &mut open).unwrap();
        }
        assert!(recovery.retry(&mut stage, anyhow!("encode"), None, &mut open).is_err());
    }

    #[test]
    fn a_card_that_recovers_is_not_swapped_for_the_processor() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        for _ in 0..3 {
            let failed = |_: &i32, _| Err(anyhow!("driver"));
            recovery.retry(&mut stage, anyhow!("encode"), None, failed).unwrap();
        }
        // A troca não abriu e a placa voltou a codificar: o vídeo continua nela.
        recovery.succeeded(Instant::now() + STEADY, true);
        assert!(!recovery.software);
        recovery
            .retry(&mut stage, anyhow!("encode"), None, |_, software| {
                assert!(!software);
                Ok(1)
            })
            .unwrap();
    }

    #[test]
    fn a_picture_that_goes_through_clears_the_failures() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        for i in 0..10 {
            recovery
                .retry(&mut stage, anyhow!("encode"), None, |_, software| Ok(i32::from(software)))
                .unwrap();
            // Uma tela parada também conta: a imagem repetida saiu durante todo esse tempo.
            recovery.succeeded(Instant::now() + STEADY, i % 2 == 0);
        }
        assert_eq!(stage, 0, "falhas espaçadas não trocam de encoder");
    }

    #[test]
    fn a_card_that_fails_right_after_each_picture_is_swapped() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        for _ in 0..FAILURE_LIMIT {
            // Reabre, entrega uma imagem e para de novo: sem trocar, isso não teria fim.
            recovery.succeeded(Instant::now(), true);
            recovery
                .retry(&mut stage, anyhow!("encode"), None, |_, software| Ok(i32::from(software)))
                .unwrap();
        }
        assert_eq!(stage, 1, "passa para o processador");
    }

    #[test]
    fn a_live_that_still_has_pictures_never_ends_by_itself() {
        for software_opens in [true, false] {
            let mut recovery = Recovery::default();
            let mut stage = 0;
            for _ in 0..50 {
                let reopened = recovery
                    .retry(&mut stage, anyhow!("encode"), None, |_, software| {
                        anyhow::ensure!(!software || software_opens, "sem encoder por software");
                        Ok(i32::from(software))
                    })
                    .expect("encerrou uma live que tem imagem");
                assert!(reopened, "ficou com a etapa que falhou");
                recovery.succeeded(Instant::now(), true);
            }
            assert_eq!(recovery.software, software_opens);
        }
    }

    #[test]
    fn repeating_the_old_picture_does_not_keep_a_broken_live_on_air() {
        for software_opens in [true, false] {
            let mut recovery = Recovery::default();
            let mut stage = 0;
            let ended = (0..50).any(|_| {
                let result = recovery.retry(&mut stage, anyhow!("captura"), None, |_, software| {
                    anyhow::ensure!(!software || software_opens, "sem encoder por software");
                    Ok(i32::from(software))
                });
                recovery.succeeded(Instant::now(), false);
                result.is_err()
            });
            assert!(ended, "congelada para sempre (software: {software_opens})");
        }
    }

    #[test]
    fn a_lost_device_is_rebuilt_and_the_video_goes_on() {
        let mut device = DeviceRecovery::default();
        let rebuilt = device.rebuild(anyhow!("removido"), || Ok(7)).unwrap();
        assert_eq!(rebuilt, Some(7));
    }

    #[test]
    fn a_rebuild_that_does_not_open_counts_as_an_attempt() {
        let mut device = DeviceRecovery::default();
        for _ in 0..DEVICE_REBUILDS {
            let rebuilt = device.rebuild(anyhow!("removido"), || Err::<i32, _>(anyhow!("driver")));
            assert_eq!(rebuilt.unwrap(), None);
        }
        let error = device.rebuild(anyhow!("removido"), || Ok(1)).unwrap_err();
        assert_eq!(error.to_string(), DEVICE_LOST);
        assert_eq!(
            DEVICE_LOST,
            "a placa de vídeo deixou de responder; inicie a transmissão novamente"
        );
        assert!(format!("{error:#}").contains("removido"));
    }

    #[test]
    fn rebuilds_that_open_use_up_the_attempts_too() {
        let mut device = DeviceRecovery::default();
        for _ in 0..DEVICE_REBUILDS {
            assert_eq!(device.rebuild(anyhow!("removido"), || Ok(1)).unwrap(), Some(1));
        }
        let error = device.rebuild(anyhow!("removido"), || Ok(1)).unwrap_err();
        assert_eq!(error.to_string(), DEVICE_LOST);
    }

    #[test]
    fn a_picture_that_goes_through_resets_the_device_attempts() {
        let mut device = DeviceRecovery::default();
        for _ in 0..2 {
            device.rebuild(anyhow!("removido"), || Ok(1)).unwrap();
        }
        device.succeeded();
        for _ in 0..DEVICE_REBUILDS {
            assert_eq!(device.rebuild(anyhow!("removido"), || Ok(1)).unwrap(), Some(1));
        }
        assert!(device.rebuild(anyhow!("removido"), || Ok(1)).is_err());
    }

    #[test]
    fn only_the_attempts_after_the_first_wait_for_the_driver() {
        let mut device = DeviceRecovery::default();
        assert!(!device.attempted());
        device.rebuild(anyhow!("removido"), || Err::<i32, _>(anyhow!("driver"))).unwrap();
        assert!(device.attempted());
        device.rebuild(anyhow!("removido"), || Ok(1)).unwrap();
        assert!(device.attempted(), "recriar sem quadro saindo ainda espera");
        device.succeeded();
        assert!(!device.attempted());
    }

    #[test]
    fn the_wait_between_attempts_ends_early_when_the_video_is_stopped() {
        let stop = AtomicBool::new(true);
        let start = Instant::now();
        pause(&stop, Duration::from_secs(30));
        assert!(start.elapsed() < Duration::from_secs(1));
        let stop = AtomicBool::new(false);
        let start = Instant::now();
        pause(&stop, Duration::from_millis(120));
        assert!(start.elapsed() >= Duration::from_millis(120));
    }

    #[test]
    fn a_video_that_starts_too_late_is_told_to_stop() {
        let (ready, waiting) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        // Faz o papel da thread presa na inicialização: só avisa depois do prazo.
        let (release, released) = mpsc::channel::<()>();
        let late = std::thread::spawn(move || {
            released.recv().unwrap();
            ready.send(Ok(())).is_err()
        });
        assert!(wait_until_ready(waiting, &stop, Duration::from_millis(20)).is_err());
        assert!(stop.load(Ordering::Acquire));
        release.send(()).unwrap();
        assert!(late.join().unwrap(), "o aviso atrasado não tem quem receba");
    }

    #[test]
    fn a_video_that_starts_in_time_keeps_running() {
        let (ready, waiting) = mpsc::channel();
        let stop = AtomicBool::new(false);
        ready.send(Ok(())).unwrap();
        assert!(wait_until_ready(waiting, &stop, Duration::from_secs(1)).is_ok());
        assert!(!stop.load(Ordering::Acquire));
        // Uma falha relatada pela própria thread chega a quem esperava.
        let (ready, waiting) = mpsc::channel();
        ready.send(Err(anyhow!("sem encoder"))).unwrap();
        let error = wait_until_ready(waiting, &stop, Duration::from_secs(1)).unwrap_err();
        assert_eq!(error.to_string(), "sem encoder");
    }

    #[test]
    #[ignore = "usa encoder do Windows e imagens sintéticas"]
    fn a_rejected_format_probe_reuses_the_current_desktop_picture() {
        let _com = ComGuard::new().unwrap();
        encoder::startup().unwrap();
        let gpu = Gpu::new().unwrap();
        let source = SourceId::TestPattern;
        let settings = VideoSettings {
            resolution: Resolution::P720,
            fps: 30,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        };
        let grabber = Grabber::open_verified(&gpu, source, None, settings.monitor_capture).unwrap();
        let mut stage = Stage::new(&gpu, source, grabber, settings, false, 6_000, None).unwrap();
        let wanted = AtomicBool::new(false);
        let mut gate = KeyframeGate::default();
        stage.step(Duration::ZERO, &mut gate, &wanted, false).unwrap();
        let old = stage.latest.clone().unwrap();

        // A candidata já consumiu o quadro preto da interrupção e foi rejeitada.
        let desktop = super::super::desktop::tests::interrupted_desktop(gpu);
        stage.grabber = Grabber::Desktop(std::rc::Rc::new(std::cell::RefCell::new(desktop)));
        assert!(stage.grabber.monitor_waiting());
        stage.step(Duration::from_millis(33), &mut gate, &wanted, true).unwrap();
        assert_ne!(stage.latest.as_ref(), Some(&old), "não volta à imagem anterior à interrupção");
    }

    #[test]
    #[ignore = "usa encoder H.264 com suporte a 60 fps no Windows e imagem sintética"]
    fn stationary_source_keeps_encoding_at_30_and_60_fps() {
        let _com = ComGuard::new().unwrap();
        encoder::startup().unwrap();
        let gpu = Gpu::new().unwrap();
        let source = SourceId::TestPattern;

        for fps in [30, 60] {
            let settings = VideoSettings {
                resolution: Resolution::P720,
                fps,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            };
            let grabber =
                Grabber::open_verified(&gpu, source, None, settings.monitor_capture).unwrap();
            let mut stage =
                Stage::new(&gpu, source, grabber, settings, false, 6_000, None).unwrap();
            assert_eq!(stage.fps, fps, "a prova precisa do encoder na taxa solicitada");
            let set_paused = |stage: &mut Stage, paused| {
                let Grabber::Test(pattern) = &mut stage.grabber else { unreachable!() };
                pattern.paused = paused;
            };
            let wanted = AtomicBool::new(false);
            let mut gate = KeyframeGate::default();
            set_paused(&mut stage, true);
            assert!(stage.step(Duration::ZERO, &mut gate, &wanted, false).unwrap().is_empty());
            assert!(stage.latest.is_none());

            set_paused(&mut stage, false);
            stage.step(Duration::ZERO, &mut gate, &wanted, false).unwrap();
            let original = stage.latest.clone().unwrap();
            set_paused(&mut stage, true);

            let period = Duration::from_secs(1) / fps;
            let started = Instant::now();
            let window = Duration::from_secs(2);
            let mut times = Vec::new();
            for tick in 1..=fps * 2 {
                let deadline = started + period * tick;
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                let elapsed = started.elapsed();
                if elapsed >= window {
                    break;
                }
                let packets = stage.step(elapsed, &mut gate, &wanted, false).unwrap();
                if started.elapsed() >= window {
                    break;
                }
                times.extend(packets.into_iter().map(|packet| packet.time));
            }
            assert_eq!(stage.latest.as_ref(), Some(&original));
            assert!(
                times.len() >= (fps * 2 * 95 / 100) as usize,
                "{fps} fps: só {} quadros codificados em dois segundos de imagem parada",
                times.len()
            );
            assert!(times
                .windows(2)
                .all(|pair| pair[1] > pair[0] && pair[1] - pair[0] < Duration::from_millis(250)));

            set_paused(&mut stage, false);
            stage.step(started.elapsed(), &mut gate, &wanted, false).unwrap();
            assert_ne!(stage.latest.as_ref(), Some(&original), "usa a primeira imagem nova");
        }
    }

    #[test]
    fn a_new_size_counts_only_after_it_stays() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut settled = Settled::default();
        assert!(!settled.check(at(0), (1280, 960)));
        assert!(!settled.check(at(500), (1920, 1080)), "mudou antes de assentar");
        assert!(!settled.check(at(1400), (1920, 1080)));
        assert!(settled.check(at(1500), (1920, 1080)));
        assert!(!settled.check(at(9000), (1920, 1080)), "avisa uma vez só");
    }

    #[test]
    fn a_size_that_could_not_be_opened_is_tried_again_later() {
        let start = Instant::now();
        let at = |wait: Duration| start + wait;
        let (size, mut settled) = ((1920, 1080), Settled::default());
        assert!(!settled.check(at(Duration::ZERO), size));
        assert!(settled.check(at(RESIZE_SETTLE), size));
        settled.retry_later(at(RESIZE_SETTLE));
        let again = RESIZE_SETTLE + RESIZE_RETRY;
        assert!(!settled.check(at(again - Duration::from_millis(1)), size));
        assert!(settled.check(at(again), size));
        assert!(!settled.check(at(again + RESIZE_RETRY), size), "avisa uma vez só");
        // Um tamanho novo não herda a espera longa.
        settled.retry_later(at(again));
        assert!(!settled.check(at(again), (1280, 720)));
        assert!(settled.check(at(again + RESIZE_SETTLE), (1280, 720)));
    }

    #[test]
    fn a_size_that_keeps_failing_is_given_up_until_it_changes() {
        let mut now = Instant::now();
        let (size, mut settled) = ((1920, 1080), Settled::default());
        assert!(!settled.check(now, size));
        now += RESIZE_SETTLE;
        assert!(settled.check(now, size));
        assert!(settled.retry_later(now), "a primeira falha vai para o registro");
        for _ in 1..RESIZE_ATTEMPTS {
            now += RESIZE_RETRY;
            assert!(settled.check(now, size));
            assert!(!settled.retry_later(now), "as seguintes não repetem o aviso");
        }
        now += 10 * RESIZE_RETRY;
        assert!(!settled.check(now, size), "desistiu deste tamanho");
        // Um tamanho novo recomeça a conta.
        let size = (1280, 720);
        assert!(!settled.check(now, size));
        now += RESIZE_SETTLE;
        assert!(settled.check(now, size));
        assert!(settled.retry_later(now));
        // Um vídeo que abre também: a próxima falha é a primeira de outra sequência.
        now += RESIZE_RETRY;
        assert!(settled.check(now, size));
        settled.succeeded();
        assert!(settled.retry_later(now));
        // A minimização zera junto.
        assert!(!settled.check_restored(now, size, true));
        assert!(settled.retry_later(now));
    }

    #[test]
    fn only_leaving_the_card_for_the_processor_loses_it() {
        assert!(loses_card(true, false));
        assert!(!loses_card(true, true));
        assert!(!loses_card(false, false), "quem já está em software não é afetado");
        assert!(!loses_card(false, true));
    }

    #[test]
    fn light_keyframes_tolerate_a_bounded_return_without_accelerating_regular_feedback() {
        let wanted = AtomicBool::new(true);
        let mut gate = KeyframeGate::default();
        let repair = LightRepair::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        assert!(gate.take_light(at(0), &wanted, &repair, 7));
        repair.request(at(19), 7);
        assert!(gate.take_light(at(20), &wanted, &repair, 7));
        repair.request(at(90), 7);
        assert!(!gate.take_light(at(119), &wanted, &repair, 7));
        assert!(gate.take_light(at(120), &wanted, &repair, 7));
        repair.request(at(200), 7);
        assert!(gate.take_light(at(220), &wanted, &repair, 7));
        wanted.store(true, Ordering::Release);
        assert!(!gate.take_light(at(320), &wanted, &repair, 7));
        assert!(!gate.take_light(at(719), &wanted, &repair, 7));
        assert!(gate.take_light(at(720), &wanted, &repair, 7));
    }

    #[test]
    fn light_keyframes_ignore_late_hints_and_never_consume_another_viewers_request() {
        let wanted = AtomicBool::new(false);
        let repair = LightRepair::default();
        let mut gate = KeyframeGate::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        repair.hint(at(0), 7);
        assert!(!gate.take_light(at(15), &wanted, &repair, 6));
        assert!(gate.take_light(at(33), &wanted, &repair, 7));
        repair.hint(at(35), 7);
        assert!(!gate.take_light(at(50), &wanted, &repair, 7));
        // Uma PLI de C ainda tem a mesma cota. A antecipação de B não a usa.
        wanted.store(true, Ordering::Release);
        assert!(gate.take_light(at(60), &wanted, &repair, 7));
        repair.hint(at(520), 7);
        assert!(!gate.take_light(at(549), &wanted, &repair, 7));
        assert!(!gate.take_light(at(560), &wanted, &repair, 7));
        repair.hint(at(580), 7);
        assert!(!gate.take_light(at(640), &wanted, &repair, 7));
        repair.hint(at(650), 7);
        assert!(gate.take_light(at(651), &wanted, &repair, 7));
        repair.request(at(660), 7);
        assert!(gate.take_light(at(670), &wanted, &repair, 7));
        repair.request(at(710), 7);
        assert!(!gate.take_light(at(769), &wanted, &repair, 7));
        assert!(gate.take_light(at(770), &wanted, &repair, 7));
        repair.hint(at(1300), 7);
        repair.request(at(1300), 7);
        assert!(gate.take_light(at(1301), &wanted, &repair, 7));
        assert!(!gate.take_light(at(1310), &wanted, &repair, 7));
    }

    #[test]
    fn light_keyframes_expire_on_restart_and_never_relax_local_recovery() {
        let wanted = AtomicBool::new(false);
        let mut gate = KeyframeGate::default();
        let repair = LightRepair::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        repair.request(at(0), 7);
        assert!(!gate.take_light(at(10), &wanted, &repair, 8));
        repair.request(at(15), 8);
        assert!(!gate.take_light(at(180), &wanted, &repair, 8));
        repair.request(at(200), 8);
        assert!(!gate.take_light(at(201), &wanted, &repair, 7));
        wanted.store(true, Ordering::Release);
        gate.recovering = true;
        assert!(gate.take_light(at(202), &wanted, &repair, 8));
        gate.recovering = false;
        assert!(!gate.take_light(at(251), &wanted, &repair, 8));
        assert!(!gate.take_light(at(302), &wanted, &repair, 8));
        assert!(!gate.take_light(at(802), &wanted, &repair, 8));
    }

    #[test]
    fn keyframes_are_spaced() {
        let wanted = AtomicBool::new(false);
        let mut gate = KeyframeGate::default();
        let now = Instant::now();
        assert!(!gate.take(now, &wanted));
        wanted.store(true, Ordering::Release);
        assert!(gate.take(now, &wanted));
        wanted.store(true, Ordering::Release);
        assert!(!gate.take(now + Duration::from_millis(499), &wanted));
        assert!(wanted.load(Ordering::Acquire), "o pedido continua pendente");
        assert!(gate.take(now + Duration::from_millis(500), &wanted));
    }

    #[test]
    fn a_local_drop_can_request_a_keyframe_right_after_a_normal_request() {
        let wanted = AtomicBool::new(true);
        let mut gate = KeyframeGate::default();
        let mut status = VideoStatus::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        assert!(gate.take(at(0), &wanted));

        record_send(&mut gate, &mut status, 120, false, false);
        assert!(gate.take(at(17), &wanted), "a recuperação local não espera 500 ms");
        record_send(&mut gate, &mut status, 120, false, true);
        wanted.store(true, Ordering::Release);
        assert!(!gate.take(at(116), &wanted), "não força quadros-chave em rajada");
        assert!(gate.take(at(117), &wanted), "o quadro-chave anterior foi recusado");
        assert!(wanted.load(Ordering::Acquire), "o pedido normal continua pendente");

        record_send(&mut gate, &mut status, 120, true, true);
        assert!(!gate.take(at(217), &wanted), "o quadro aceito encerrou a recuperação");
        assert!(gate.take(at(617), &wanted), "o pedido normal respeita seu intervalo");
    }
}
