//! Thread de vídeo: captura, converte e codifica no ritmo pedido.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use windows::Win32::{
    Graphics::Direct3D11::ID3D11Texture2D,
    System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
};

use super::{
    black::BlackWatch,
    capture::{Grabber, rebuild_method},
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

/// Quanto a captura e o encoder podem levar para ficar prontos.
const START_LIMIT: Duration = Duration::from_secs(20);
/// Intervalo mínimo entre quadros completos pedidos pelos espectadores.
const KEYFRAME_SPACING: Duration = Duration::from_millis(500);
/// Falhas seguidas antes de desistir do encoder da placa.
const FAILURE_LIMIT: u32 = 3;
const RETRY_PAUSE: Duration = Duration::from_millis(500);
const SOFTWARE_BOUNDS: (u32, u32) = (1280, 720);
const SOFTWARE_FPS: u32 = 30;
/// Depois da última mudança, continua codificando para a imagem ganhar nitidez.
const SETTLE: Duration = Duration::from_millis(250);
/// Com a imagem parada, um quadro de tempos em tempos.
const KEEPALIVE: Duration = Duration::from_secs(1);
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

pub struct VideoFrame {
    pub data: Vec<u8>,
    /// Instante da captura, contado do início do vídeo. Os intervalos variam: com a
    /// tela parada quase nada é enviado.
    pub time: Duration,
    pub keyframe: bool,
}

#[derive(Clone, Debug, Default)]
pub struct VideoStatus {
    pub encoder: String,
    pub hardware: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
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
    /// A fonte e o formato (esticado ou não) pedidos, sob uma trava só.
    choice: Mutex<CaptureChoice>,
    active: Mutex<ActiveChoice>,
    status: Mutex<VideoStatus>,
    rejected: AtomicU32,
}

#[derive(Clone, PartialEq, Eq)]
struct CaptureChoice {
    source: SourceId,
    stretch: bool,
    expected: Option<Source>,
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
    #[cfg(debug_assertions)]
    pub(crate) fn inert(source: SourceId) -> Self {
        let choice = CaptureChoice { source, stretch: false, expected: None };
        Self {
            bitrate_kbps: AtomicU32::new(0),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            choice: Mutex::new(choice.clone()),
            active: Mutex::new(ActiveChoice::new(choice)),
            status: Mutex::default(),
            rejected: AtomicU32::new(0),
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
}

impl VideoPipeline {
    /// Só retorna depois que captura e encoder estão prontos. `sink` devolve `false`
    /// quando precisou descartar o quadro.
    pub fn start(
        settings: VideoSettings,
        source: SourceId,
        bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        Self::start_verified(settings, source, None, bitrate_kbps, sink)
    }

    pub(crate) fn start_verified(
        settings: VideoSettings,
        source: SourceId,
        expected: Option<Source>,
        bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        let choice = CaptureChoice { source, stretch: settings.stretch, expected };
        let control = Arc::new(VideoControl {
            bitrate_kbps: AtomicU32::new(bitrate_kbps),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            choice: Mutex::new(choice.clone()),
            active: Mutex::new(ActiveChoice::new(choice)),
            status: Mutex::default(),
            rejected: AtomicU32::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = {
            let (control, stop) = (control.clone(), stop.clone());
            std::thread::Builder::new().name("video".into()).spawn(move || {
                if let Err(error) = run(settings, &control, &stop, sink, &ready_tx) {
                    log::error!("vídeo interrompido: {error:#}");
                    lock(&control.status).failure = Some(format!("{error:#}"));
                    let _ = ready_tx.send(Err(error));
                }
            })?
        };
        wait_until_ready(ready_rx, &stop, START_LIMIT)?;
        Ok(Self { control, stop, thread: Some(thread) })
    }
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
            let _ = thread.join();
        }
    }
}

/// Aplica uma troca de fonte ou formato pedida pela pessoa. Se a nova imagem não abrir, o
/// pedido volta a ser o que está no ar: a tela nunca pode mostrar uma janela enquanto
/// outra é transmitida.
fn switch<S>(
    control: &VideoControl,
    stage: &mut S,
    wanted: &CaptureChoice,
    open: impl FnOnce(&S, &CaptureChoice) -> Result<(S, Option<Arc<AtomicBool>>)>,
) -> bool {
    match open(stage, wanted) {
        Ok((new, closed_signal)) => {
            let choice = lock(&control.choice);
            let mut active = lock(&control.active);
            if !active.frozen && *choice == *wanted {
                active.observe_closed();
                let old = std::mem::replace(stage, new);
                active.choice.clone_from(wanted);
                active.closed_signal = closed_signal;
                lock(&control.status).switch_problem = None;
                drop(active);
                drop(choice);
                drop(old);
                return true;
            }
        }
        Err(error) => {
            log::warn!("troca de fonte ou formato falhou: {error:#}");
            let mut choice = lock(&control.choice);
            // Um pedido mais novo, feito enquanto este falhava, não é desfeito.
            let active = lock(&control.active);
            if *choice != *wanted || active.frozen {
                return false;
            }
            choice.clone_from(&active.choice);
            lock(&control.status).switch_problem = Some(SWITCH_FAILED);
            control.rejected.fetch_add(1, Ordering::Release);
        }
    }
    false
}

/// Tudo que depende da fonte e do tamanho do vídeo.
struct Stage {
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
    cadence: Cadence,
    black: Option<BlackWatch>,
    /// A janela estava minimizada ao abrir, quando o Windows informa um tamanho mínimo e
    /// não entrega imagem: vai uma tela preta, e o vídeo é refeito depois que ela voltar.
    opened_minimized: bool,
    /// O que vai no ar é a tela preta da espera.
    black_on_air: bool,
}

/// Decide quando vale a pena codificar.
#[derive(Default)]
struct Cadence {
    changed: Option<Instant>,
    encoded: Option<Instant>,
}

impl Cadence {
    fn due(&mut self, now: Instant, changed: bool, forced: bool) -> bool {
        if changed {
            self.changed = Some(now);
        }
        let settling = self.changed.is_some_and(|at| now.duration_since(at) < SETTLE);
        let stale = self.encoded.is_none_or(|at| now.duration_since(at) >= KEEPALIVE);
        let due = changed || forced || settling || stale;
        if due {
            self.encoded = Some(now);
        }
        due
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

/// Atende pedidos de quadro completo, sem exagerar.
#[derive(Default)]
struct KeyframeGate(Option<Instant>);

impl KeyframeGate {
    fn take(&mut self, wanted: &AtomicBool) -> bool {
        let allowed = self.0.is_none_or(|at| at.elapsed() >= KEYFRAME_SPACING)
            && wanted.swap(false, Ordering::AcqRel);
        if allowed {
            self.0 = Some(Instant::now());
        }
        allowed
    }
}

/// O limite de vídeo que o codificador está usando, que pode não ser o pedido.
struct RateLimit {
    accepted_kbps: u32,
    /// Quando o codificador recusou pela última vez, se ainda não aceitou.
    refused_at: Option<Instant>,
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
        self.accepted_kbps = current.saturating_mul(fps) / encoder_fps;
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
        self.accepted_kbps = wanted.saturating_mul(fps) / encoder_fps;
        self.refused_at = None;
    }
}

impl Stage {
    fn new(
        gpu: &Gpu,
        source: SourceId,
        grabber: Grabber,
        settings: VideoSettings,
        software: bool,
        bitrate_kbps: u32,
    ) -> Result<Self> {
        let opened_minimized = source.is_minimized();
        let format = |bounds: (u32, u32), fps| {
            let picture = if opened_minimized {
                (bounds.0.min(WAITING_BOUNDS.0), bounds.1.min(WAITING_BOUNDS.1))
            } else {
                grabber.size()
            };
            let (width, height) = video_size(picture, bounds, settings.stretch);
            Format { width, height, fps, bitrate_kbps }
        };
        let hardware = (!software && !settings.force_software)
            .then(|| {
                let format = format(settings.resolution.bounds(), settings.fps);
                Encoder::hardware(gpu, format)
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
            cadence: Cadence::default(),
            black: BlackWatch::new(gpu)
                .inspect_err(|error| log::warn!("sem aviso de tela preta: {error:#}"))
                .ok(),
            opened_minimized,
        })
    }

    fn report_format(&self, control: &VideoControl) {
        let mut status = lock(&control.status);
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
        self.black.as_mut()?.check(now, image, self.size).then_some(BLACK)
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

    /// Um passo do vídeo. Não devolve nada se não houver o que enviar.
    fn step(
        &mut self,
        time: Duration,
        keyframes: &mut KeyframeGate,
        wanted: &AtomicBool,
    ) -> Result<Vec<Packet>> {
        // Lida mesmo na espera: é por ela que se sabe o tamanho quando a janela volta.
        let changed = match self.grabber.picture()? {
            Some(picture) if !(self.opened_minimized && self.source.is_minimized()) => {
                self.latest = Some(self.converter.convert(&picture)?);
                self.black_on_air = false;
                true
            }
            // Minimizada enquanto o vídeo abria: sem isto, nada seria enviado, e a
            // imagem anterior ficaria na tela de quem assiste.
            _ if self.latest.is_none() && self.source.is_minimized() => {
                self.latest = Some(self.converter.black()?);
                self.opened_minimized = true;
                self.black_on_air = true;
                true
            }
            _ => false,
        };
        let Some(image) = &self.latest else {
            return Ok(Vec::new());
        };
        let keyframe = keyframes.take(wanted);
        if !self.cadence.due(Instant::now(), changed, keyframe) {
            return Ok(Vec::new());
        }
        if keyframe {
            self.encoder.force_keyframe();
        }
        self.encoder.encode(image, time)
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
    stop: &AtomicBool,
    mut sink: impl FnMut(VideoFrame) -> bool,
    ready: &mpsc::Sender<Result<()>>,
) -> Result<()> {
    let _com = ComGuard::new()?;
    encoder::startup()?;
    let mut gpu = Gpu::new()?;
    gpu.yield_to_games();
    yield_processor_to_games();
    let mut bitrate = control.bitrate_kbps.load(Ordering::Relaxed);
    let mut on_air = lock(&control.choice).clone();
    let mut recovery = Recovery::default();
    let mut device_recovery = DeviceRecovery::default();
    let grabber = Grabber::open_verified(
        &gpu,
        on_air.source,
        on_air.expected.as_ref(),
        settings.monitor_capture,
    )?;
    let stage = Stage::new(&gpu, on_air.source, grabber, settings, recovery.software, bitrate)?;
    lock(&control.active).closed_signal = stage.grabber.closed_signal();
    stage.report_format(control);
    if ready.send(Ok(())).is_err() {
        // Ninguém ficou esperando: não há para quem enviar vídeo.
        return Ok(());
    }

    let started = Instant::now();
    let mut next = started;
    let mut keyframes = KeyframeGate::default();
    let mut checked = started;
    let mut resized = Settled::default();
    // `None` só enquanto o dispositivo perdido é recriado.
    let mut slot = Some(stage);
    let mut lost = String::new();
    let mut lost_desktop = false;

    while !stop.load(Ordering::Acquire) {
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
                let grabber = Grabber::open_verified(
                    &fresh,
                    on_air.source,
                    on_air.expected.as_ref(),
                    rebuild_method(settings.monitor_capture, lost_desktop),
                )?;
                let new_stage = Stage::new(
                    &fresh,
                    on_air.source,
                    grabber,
                    settings,
                    recovery.software,
                    bitrate,
                )?;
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
        let limit = control.fps_limit.load(Ordering::Relaxed);
        let fps = if limit == 0 { stage.fps } else { stage.fps.min(limit) };
        next += Duration::from_secs(1) / fps;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            // Atrasado: pula quadros em vez de tentar recuperar.
            next = now;
        }

        if stage.grabber.is_closed() {
            stage.report_closure(control);
        }
        let wanted = lock(&control.choice).clone();
        if wanted != on_air {
            let changing_source =
                wanted.source != on_air.source || wanted.expected != on_air.expected;
            if switch(control, stage, &wanted, |stage, wanted| {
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
                    Grabber::open_verified(
                        &gpu,
                        wanted.source,
                        wanted.expected.as_ref(),
                        settings.monitor_capture,
                    )?
                };
                let settings = VideoSettings { stretch: wanted.stretch, ..settings };
                let closed = grabber.closed_signal();
                let stage =
                    Stage::new(&gpu, wanted.source, grabber, settings, recovery.software, bitrate)?;
                anyhow::ensure!(!stage.grabber.is_closed(), "a tela ou janela foi fechada");
                Ok((stage, closed))
            }) {
                on_air = wanted;
                settings.stretch = on_air.stretch;
                stage.report_format(control);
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
            let reopened = stage.grabber.reopen(&gpu).and_then(|grabber| {
                let new =
                    Stage::new(&gpu, stage.source, grabber, settings, recovery.software, bitrate)?;
                anyhow::ensure!(
                    !loses_card(stage.encoder.is_hardware(), new.encoder.is_hardware()),
                    "o encoder da placa não abriu no novo tamanho"
                );
                Ok(new)
            });
            match reopened {
                Ok(new) => {
                    *stage = new;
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

        bitrate = control.bitrate_kbps.load(Ordering::Relaxed);
        stage.set_rate(bitrate, fps);
        {
            let mut status = lock(&control.status);
            status.fps = fps;
            status.bitrate_kbps = stage.rate.accepted_kbps;
            status.rate_problem = stage.rate.problem();
        }

        match stage.step(started.elapsed(), &mut keyframes, &control.keyframe_wanted) {
            Ok(packets) => {
                for packet in packets {
                    recovery.succeeded();
                    device_recovery.succeeded();
                    lock(&control.status).frames += 1;
                    let frame = VideoFrame {
                        data: packet.data,
                        time: packet.time,
                        keyframe: packet.keyframe,
                    };
                    if !sink(frame) {
                        control.keyframe_wanted.store(true, Ordering::Release);
                    }
                }
            }
            Err(error) => {
                if error.is::<MonitorRecoveryExhausted>() {
                    return Err(error);
                }
                if device_lost(&error) || unsafe { gpu.device.GetDeviceRemovedReason().is_err() } {
                    // Vale para qualquer fonte. A etapa antiga é solta já, antes de qualquer
                    // reabertura: ela segura a duplicação DXGI, e o DXGI não admite duas da
                    // mesma saída. O laço recria no começo da próxima volta.
                    lost = format!("{error:#}");
                    lost_desktop = stage.grabber.is_desktop();
                    slot = None;
                    continue;
                }
                if stage.closed || stage.grabber.is_closed() {
                    continue;
                }
                if recovery.retry(stage, error, |stage, software| {
                    let grabber = stage.grabber.reopen(&gpu)?;
                    Stage::new(&gpu, stage.source, grabber, settings, software, bitrate)
                })? {
                    stage.report_format(control);
                } else {
                    // Um respiro para o driver antes da próxima tentativa.
                    std::thread::sleep(RETRY_PAUSE);
                }
            }
        }
    }
    Ok(())
}

/// As falhas seguidas do encoder e o que fazer depois de cada uma.
#[derive(Default)]
struct Recovery {
    failures: u32,
    /// O encoder da placa desistiu: o vídeo passou para o processador.
    software: bool,
}

impl Recovery {
    fn succeeded(&mut self) {
        self.failures = 0;
    }

    /// Recomeça a etapa depois de uma falha: erros de driver costumam ser passageiros. Se
    /// ela não reabrir (`false`), a anterior segue valendo e a próxima falha conta. Só
    /// desiste quando o encoder por software também esgota as tentativas, ou quando a
    /// troca para ele não abre nenhuma vez.
    fn retry<S>(
        &mut self,
        stage: &mut S,
        error: anyhow::Error,
        open: impl FnOnce(&S, bool) -> Result<S>,
    ) -> Result<bool> {
        self.failures += 1;
        log::warn!("falha ao codificar ({}): {error:#}", self.failures);
        // Em software, um limite de falhas; antes disso, um para a placa e um para a troca.
        let limit = if self.software { FAILURE_LIMIT } else { 2 * FAILURE_LIMIT };
        if self.failures >= limit {
            return Err(error);
        }
        let software = self.software || self.failures >= FAILURE_LIMIT;
        match open(stage, software) {
            Ok(new) => {
                *stage = new;
                // Só conta como trocado quando a etapa por software abre de fato.
                if software && !self.software {
                    log::warn!("trocando para o encoder por software");
                    self.software = true;
                    self.failures = 0;
                }
                Ok(true)
            }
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
mod tests {
    use super::*;

    fn control(source: SourceId) -> VideoControl {
        let choice = CaptureChoice { source, stretch: false, expected: None };
        VideoControl {
            bitrate_kbps: AtomicU32::new(4_000),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            choice: Mutex::new(choice.clone()),
            active: Mutex::new(ActiveChoice::new(choice)),
            status: Mutex::default(),
            rejected: AtomicU32::new(0),
        }
    }

    const OLD: SourceId = SourceId::Monitor(1);
    const NEW: SourceId = SourceId::Window(2);
    const OTHER: SourceId = SourceId::Window(3);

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
        switch(&control, &mut stage, &wanted, |_, _| {
            control.set_source(OLD);
            Ok((2, None))
        });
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
        let reopened = recovery.retry(&mut stage, anyhow!("encode"), |_, _| Err(anyhow!("driver")));
        assert!(!reopened.unwrap());
        assert_eq!(stage, 1, "a etapa anterior continua");
        let reopened = recovery.retry(&mut stage, anyhow!("encode"), |_, software| {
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
            let result = recovery.retry(&mut stage, anyhow!("encode"), |_, software| {
                asked.push(software);
                Err(anyhow!("driver"))
            });
            if let Err(error) = result {
                break error;
            }
        };
        // Três tentativas na placa e três no processador, mesmo sem reabrir nenhuma vez.
        assert_eq!(asked, [false, false, true, true, true]);
        assert_eq!(given_up.to_string(), "encode");
    }

    #[test]
    fn the_software_encoder_gets_all_its_attempts_once_it_opens() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        let mut attempt = 0;
        // Só abre por software na segunda tentativa de trocar.
        let mut open = |_: &i32, software: bool| {
            attempt += 1;
            if attempt == 3 { Err(anyhow!("driver")) } else { Ok(i32::from(software)) }
        };
        for _ in 0..4 {
            recovery.retry(&mut stage, anyhow!("encode"), &mut open).unwrap();
        }
        assert!(recovery.software);
        // Já em software: mais duas falhas são toleradas, a terceira encerra.
        for _ in 0..2 {
            recovery.retry(&mut stage, anyhow!("encode"), &mut open).unwrap();
        }
        assert!(recovery.retry(&mut stage, anyhow!("encode"), &mut open).is_err());
    }

    #[test]
    fn a_card_that_recovers_is_not_swapped_for_the_processor() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        for _ in 0..3 {
            let failed = |_: &i32, _| Err(anyhow!("driver"));
            recovery.retry(&mut stage, anyhow!("encode"), failed).unwrap();
        }
        // A troca não abriu e a placa voltou a codificar: o vídeo continua nela.
        recovery.succeeded();
        assert!(!recovery.software);
        recovery
            .retry(&mut stage, anyhow!("encode"), |_, software| {
                assert!(!software);
                Ok(1)
            })
            .unwrap();
    }

    #[test]
    fn a_picture_that_goes_through_clears_the_failures() {
        let mut recovery = Recovery::default();
        let mut stage = 0;
        for _ in 0..10 {
            recovery
                .retry(&mut stage, anyhow!("encode"), |_, software| Ok(i32::from(software)))
                .unwrap();
            recovery.succeeded();
        }
        assert_eq!(stage, 0, "falhas espaçadas não trocam de encoder");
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
    fn a_still_picture_is_encoded_only_to_settle_and_keep_alive() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut cadence = Cadence::default();
        assert!(cadence.due(at(0), true, false));
        assert!(cadence.due(at(100), false, false), "ganhando nitidez");
        assert!(!cadence.due(at(300), false, false));
        assert!(!cadence.due(at(1000), false, false));
        assert!(cadence.due(at(1100), false, false), "um quadro por segundo");
        assert!(!cadence.due(at(1200), false, false));
        assert!(cadence.due(at(1300), false, true), "espectador novo");
        assert!(cadence.due(at(1400), true, false), "a tela mudou");
        assert!(cadence.due(at(1600), false, false));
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
    fn keyframes_are_spaced() {
        let wanted = AtomicBool::new(false);
        let mut gate = KeyframeGate::default();
        assert!(!gate.take(&wanted));
        wanted.store(true, Ordering::Release);
        assert!(gate.take(&wanted));
        wanted.store(true, Ordering::Release);
        assert!(!gate.take(&wanted));
        assert!(wanted.load(Ordering::Acquire), "o pedido continua pendente");
    }
}
