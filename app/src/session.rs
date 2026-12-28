//! Uma transmissão: junta captura, sala e espectadores.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, watch},
};
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;

use crate::{
    audio::{
        FRAME_DURATION,
        engine::{AudioEngine, SharedSelection},
        opus::OpusEncoder,
    },
    bitrate::{
        Controller, FrameRate, LIGHT_START_KBPS, MIN_ROOM_KBPS, RELAY_CEILING_KBPS, RoomBudget,
        UPLOAD_BUDGET_KBPS, VideoProfile,
    },
    config::{MAX_BITRATE_KBPS, Resolution, STEP_KBPS},
    diagnostics::{AudioProbe, AudioStage, Diagnostics},
    rtc::{AudienceEntry, Host},
    server::{Room, Server},
    signal::{self, Event, Frame, Hello},
    video::{
        pipeline::{
            LightControl, VideoControl, VideoFrame, VideoPipeline, VideoQuality, VideoSettings,
            VideoStatus,
        },
        sources::{Source, SourceId},
    },
    whip::{VpsRoom, WhipPeer},
};

/// Quadros prontos que podem esperar pela rede.
pub(crate) const VIDEO_QUEUE: usize = 4;
/// Na VPS, o envio espaçado de um IDR pode passar de 120 ms. Reservar até
/// 200 ms a 60 fps para os quadros dependentes, sem esperar a fila encher.
const VPS_VIDEO_QUEUE: usize = 12;
const AUDIO_QUEUE: usize = 25;
/// A VPS recebe uma cópia só, então comporta qualquer qualidade oferecida.
pub(crate) const VPS_CEILING_KBPS: u32 = MAX_BITRATE_KBPS;
/// Espera antes de descer um degrau, para uma conexão que ainda negocia a rota.
const STEP_DOWN_AFTER: Duration = Duration::from_secs(2);
/// Espera antes de voltar, para quem entra e sai não reabrir o encoder a toda hora.
const STEP_UP_AFTER: Duration = Duration::from_secs(30);

/// O teto do vídeo no ar: o da resolução enviada, até o limite de quem transmite.
fn video_ceiling_kbps(video: &VideoStatus, quality: VideoQuality) -> u32 {
    let sent = Resolution::containing(video.width, video.height);
    quality.max_bitrate_kbps.min(sent.ceiling_kbps(quality.fps))
}

/// Se todos cabem em `room_kbps` recebendo `kbps`. Quem está na retransmissão não recebe
/// mais que o teto dela, e todos dividem o mesmo vídeo.
fn room_fits(kbps: u32, room_kbps: u32, audience: &[AudienceEntry]) -> bool {
    let relayed = audience.iter().any(|&(_, _, relay)| relay == Some(true));
    kbps <= STEP_KBPS
        || (!relayed && audience.len() as u64 * u64::from(kbps) <= u64::from(room_kbps))
}

/// O degrau da sala inteira: melhor todos um pouco abaixo do que alguém em 540p.
#[derive(Default)]
struct RoomStep {
    lowered: bool,
    since: Option<Instant>,
    asked: Option<Instant>,
}

impl RoomStep {
    /// Uma vez por segundo. Devolve o degrau a pedir, quando há o que pedir; `applied` é o
    /// que está no ar. Uma troca recusada só é pedida de novo depois de uma espera.
    fn update(&mut self, now: Instant, fits: bool, applied: bool) -> Option<bool> {
        if fits == self.lowered {
            let since = *self.since.get_or_insert(now);
            let wait = if fits { STEP_UP_AFTER } else { STEP_DOWN_AFTER };
            if now.saturating_duration_since(since) >= wait {
                self.lowered = !fits;
                self.since = None;
                self.asked = None;
            }
        } else {
            self.since = None;
        }
        let waiting =
            self.asked.is_some_and(|at| now.saturating_duration_since(at) < STEP_UP_AFTER);
        if self.lowered == applied || waiting {
            return None;
        }
        self.asked = Some(now);
        Some(self.lowered)
    }
}

#[derive(Default)]
pub(crate) struct LightRecovery {
    progress: Option<(u64, Instant)>,
    attempts: usize,
    deadline: Option<Instant>,
    idle_since: Option<Instant>,
    flowing_since: Option<Instant>,
    last_frames: u64,
}

impl LightRecovery {
    pub(crate) fn watch(&mut self, control: &LightControl, now: Instant, frames: u64) {
        if control.bitrate_kbps.load(Ordering::Acquire) == 0 {
            self.progress = None;
            return;
        }
        let progress = self.progress.get_or_insert((frames, now));
        if frames != progress.0 {
            *progress = (frames, now);
        } else if now - progress.1 >= Duration::from_secs(4) && control.suspend() {
            log::warn!("vídeo leve sem quadros por quatro segundos; envio leve suspenso");
        }
    }

    pub(crate) fn update(
        &mut self,
        control: &LightControl,
        now: Instant,
        demand: bool,
        frames: u64,
    ) {
        const DELAYS: [u64; 2] = [5, 10];
        const RESET: Duration = Duration::from_secs(30);
        let flowing = frames != std::mem::replace(&mut self.last_frames, frames);
        if !demand {
            self.deadline = None;
            self.flowing_since = None;
            if now - *self.idle_since.get_or_insert(now) >= RESET {
                self.attempts = 0;
            }
            return;
        }
        self.idle_since = None;
        if !control.unavailable.load(Ordering::Acquire) {
            self.deadline = None;
            if !flowing {
                self.flowing_since = None;
            } else if now - *self.flowing_since.get_or_insert(now) >= RESET {
                self.attempts = 0;
            }
            return;
        }
        self.flowing_since = None;
        if !control.retryable.load(Ordering::Acquire) {
            self.deadline = None;
            return;
        }
        let Some(&delay) = DELAYS.get(self.attempts) else { return };
        if now >= *self.deadline.get_or_insert(now + Duration::from_secs(delay)) {
            self.attempts += 1;
            self.deadline = None;
            // Só libera a próxima decisão RTC. A taxa continua zero até nova
            // confirmação de demanda e reserva, mesmo que o receptor saia agora.
            control.unavailable.store(false, Ordering::Release);
            log::info!("vídeo leve: nova tentativa de hardware {}/{}", self.attempts, DELAYS.len());
        }
    }
}

type VideoCounters = [Option<Arc<AtomicU64>>; 2];

fn video_counters() -> VideoCounters {
    std::array::from_fn(|_| Some(Arc::default()))
}

fn take_video_bytes(counters: &VideoCounters) -> [Option<u64>; 2] {
    counters.each_ref().map(|n| n.as_ref().map(|v| v.swap(0, Ordering::Relaxed)))
}

pub(crate) fn vps_video_queue(
    full_drops: Arc<AtomicU64>,
) -> (impl FnMut(VideoFrame) -> bool, mpsc::Receiver<VideoFrame>) {
    let (tx, rx) = mpsc::channel(VPS_VIDEO_QUEUE);
    (video_sink(tx, full_drops, None), rx)
}

pub(crate) fn video_sink(
    sender: mpsc::Sender<VideoFrame>,
    full_drops: Arc<AtomicU64>,
    encoded_bytes: Option<Arc<AtomicU64>>,
) -> impl FnMut(VideoFrame) -> bool {
    let mut needs_keyframe = false;
    move |frame| {
        if let Some(bytes) = &encoded_bytes {
            bytes.fetch_add(frame.data.len() as u64, Ordering::Relaxed);
        }
        // Quadros H.264 podem depender do que foi descartado. Só retoma depois
        // de enfileirar um quadro que o espectador consiga decodificar sozinho.
        if needs_keyframe && !frame.keyframe {
            // Sem tentar enviar, o quadro ainda se perde se a fila continua
            // cheia. Contar só os reenvios esconderia a saturação real.
            if sender.capacity() == 0 {
                full_drops.fetch_add(1, Ordering::Relaxed);
            }
            return false;
        }
        match sender.try_send(frame) {
            Ok(()) => {
                needs_keyframe = false;
                true
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                full_drops.fetch_add(1, Ordering::Relaxed);
                needs_keyframe = true;
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                // O receptor sumiu: a sessão está encerrando, não é congestionamento.
                needs_keyframe = true;
                false
            }
        }
    }
}

/// Fração de quadros perdidos enquanto a fila de envio estava cheia, lida uma vez por
/// segundo.
#[derive(Default)]
pub(crate) struct DropMeter {
    /// Perdas de janelas sem nenhum quadro codificado, levadas para a próxima.
    pending: u64,
}

impl DropMeter {
    pub(crate) fn publish(&mut self, host: &Host, encoded: u64, main: u64, light: u64) {
        *host.source_pressure.lock().unwrap() =
            [self.sample(encoded, main), (light as f32 / 30.0).min(1.0)];
    }

    fn sample(&mut self, encoded: u64, drops: u64) -> f32 {
        self.pending += drops;
        if encoded == 0 {
            return 0.0;
        }
        let drops = std::mem::take(&mut self.pending);
        (drops as f32 / encoded as f32).min(1.0)
    }
}

pub struct Options {
    pub server: Server,
    pub video: VideoSettings,
    pub source: SourceId,
    /// Identidade conferida pela janela; diagnósticos que escolhem sua própria fonte não precisam.
    pub expected_source: Option<Source>,
    pub max_bitrate_kbps: u32,
    /// O máximo de vídeo somado de todos os espectadores. O modo VPS não usa.
    pub room_limit_kbps: u32,
    pub audio: SharedSelection,
}

impl Options {
    /// O teto de partida, antes de a captura dizer o tamanho enviado.
    fn ceiling_kbps(&self) -> u32 {
        self.max_bitrate_kbps.min(self.video.resolution.ceiling_kbps(self.video.fps))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Connecting,
    Live,
    Reconnecting,
    /// Terminou sozinha; o texto diz o motivo.
    Ended(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProfileStatus {
    pub copies: u32,
    pub turn: u32,
    pub unknown: u32,
    pub target_kbps: u32,
    /// Payload H.264 produzido antes da fila, não tráfego de rede.
    pub measured_kbps: Option<u32>,
}

fn estimated_video_kbps(main: u32, rate: u32, light: u32, low: u32) -> u64 {
    (u64::from(main) * u64::from(rate)).saturating_add(u64::from(light) * u64::from(low))
}

#[derive(Default)]
struct ProfileMeter {
    previous: Option<(Instant, u64)>,
    format: Option<(u32, u32, u32, bool)>,
    audience: Vec<AudienceEntry>,
    parallel_light: Vec<u64>,
    active: [bool; 2],
}

impl ProfileMeter {
    const MAX_AGE: Duration = Duration::from_millis(1500);

    // Uma segunda cópia altera a janela mesmo que o perfil em exibição
    // permaneça o mesmo para todos os espectadores.
    fn observe_parallel(&mut self, mut generations: Vec<u64>) {
        generations.sort_unstable();
        if self.parallel_light != generations {
            self.previous = None;
            self.parallel_light = generations;
        }
    }

    // O HUD recebe o formato a cada 100 ms, antes da próxima janela de bytes.
    fn current(
        &mut self,
        now: Instant,
        generation: u64,
        video: &VideoStatus,
        same_audience: bool,
    ) -> bool {
        let same_format =
            self.format == Some((video.width, video.height, video.fps, video.hardware));
        if same_audience
            && same_format
            && self.previous.is_some_and(|(at, old)| {
                old == generation && now.duration_since(at) <= Self::MAX_AGE
            })
        {
            return true;
        }
        self.previous = None;
        false
    }

    fn sample(
        &mut self,
        now: Instant,
        (generation, video): (u64, &VideoStatus),
        mut audience: Vec<AudienceEntry>,
        bytes: [Option<u64>; 2],
        targets: [u32; 2],
    ) -> [ProfileStatus; 2] {
        let format = (video.width, video.height, video.fps, video.hardware);
        let stable = self.format.replace(format) == Some(format);
        // O primeiro tick é imediato; não extrapolar frações nem pausas longas.
        audience.sort_unstable();
        let elapsed = self
            .previous
            .replace((now, generation))
            .filter(|(_, old)| *old == generation && self.audience == audience)
            .map(|(then, _)| now.duration_since(then).as_millis())
            .filter(|ms| (900..=Self::MAX_AGE.as_millis()).contains(ms));
        let mut profiles =
            targets.map(|target_kbps| ProfileStatus { target_kbps, ..Default::default() });
        for &(_, i, relay) in &audience {
            profiles[i].copies += 1;
            profiles[i].turn += u32::from(relay == Some(true));
            profiles[i].unknown += u32::from(relay.is_none());
        }
        for (i, profile) in profiles.iter_mut().enumerate() {
            let active = targets[i] != 0;
            if (i != 0 || stable)
                && active
                && self.active[i]
                && let (Some(ms), Some(n)) = (elapsed, bytes[i])
            {
                profile.measured_kbps = u32::try_from(u128::from(n) * 8 / ms).ok();
            }
            self.active[i] = active;
        }
        self.audience = audience;
        profiles
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub profiles: Option<[ProfileStatus; 2]>,
    /// RTP leve ativo junto ao Full HD, já incluído na audiência do principal.
    pub parallel_light_copies: u32,
    pub phase: Phase,
    pub viewers: Vec<String>,
    /// Aumenta a cada atualização que trouxe mais espectadores durante a live.
    pub audience_growth: u64,
    pub connected: u32,
    pub bitrate_kbps: u32,
    pub video: VideoStatus,
    pub audio_level: f32,
    pub audio_problem: Option<String>,
}

impl Status {
    pub fn estimated_video_kbps(&self) -> Option<u64> {
        let [main, mut light] = self.profiles?;
        light.copies = light.copies.saturating_add(self.parallel_light_copies);
        let rate = |p: ProfileStatus| if p.copies == 0 { Some(0) } else { p.measured_kbps };
        Some(estimated_video_kbps(main.copies, rate(main)?, light.copies, rate(light)?))
    }

    fn update_viewers(&mut self, viewers: Vec<String>) {
        if self.phase == Phase::Live && viewers.len() > self.viewers.len() {
            self.audience_growth += 1;
        }
        self.viewers = viewers;
    }
}

pub struct Session {
    /// Link para compartilhar, com a marca desta transmissão.
    pub link: String,
    /// Início, em segundos desde 1970.
    pub started: u64,
    pub vps_room: Option<Arc<VpsRoom>>,
    video: Arc<VideoControl>,
    room_limit_kbps: Arc<AtomicU32>,
    status: Arc<Mutex<Status>>,
    stop: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<()>>,
    runtime: Option<Runtime>,
}

/// A janela ainda pode consultar o motivo depois que a tarefa de parada
/// descartou a sessão e esperou a captura terminar.
pub struct StopReport {
    status: Arc<Mutex<Status>>,
    video: Arc<VideoControl>,
}

impl StopReport {
    pub fn failure(&self) -> Option<String> {
        if let Phase::Ended(reason) = &self.status.lock().unwrap_or_else(|e| e.into_inner()).phase {
            return Some(reason.clone());
        }
        self.video.status().failure.map(|reason| format!("O vídeo parou: {reason}"))
    }
}

fn runtime() -> Result<Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("keep-net")
        .enable_all()
        .build()?)
}

struct AudioCapture {
    audio: AudioEngine,
    audio_rx: mpsc::Receiver<(Vec<u8>, Duration, Instant)>,
    audio_probe: Option<Arc<AudioProbe>>,
    audio_faults: Arc<AudioFaults>,
}

impl AudioCapture {
    fn start(selection: SharedSelection) -> Result<Self> {
        Self::start_from(
            selection,
            #[cfg(test)]
            None,
        )
    }

    fn start_from(
        selection: SharedSelection,
        #[cfg(test)] fixed: Option<(u32, &crate::audio::capture::Capture)>,
    ) -> Result<Self> {
        let (audio_tx, audio_rx) = mpsc::channel(AUDIO_QUEUE);
        let mut opus = OpusEncoder::new()?;
        let audio_probe = Diagnostics::requested().then(|| Arc::new(AudioProbe::new()));
        let audio_faults = Arc::new(AudioFaults::default());
        let faults = audio_faults.clone();
        let producer = audio_probe.clone();
        let mut next_audio = Duration::ZERO;
        let encode = move |samples: &[f32]| {
            // O tempo de mídia avança mesmo quando o encode ou a fila falham.
            let captured_at = next_audio;
            next_audio += FRAME_DURATION;
            let start = producer.as_ref().map(|_| Instant::now());
            let encoded = opus.encode(samples);
            faults.encoded(encoded.is_ok());
            if let (Some(p), Some(start)) = (&producer, start) {
                p.observe(AudioStage::Opus, start.elapsed(), encoded.is_err());
            }
            if let Ok(packet) = encoded {
                let result = audio_tx.try_send((packet, captured_at, Instant::now()));
                if let Some(p) = &producer {
                    let stage = if matches!(result, Err(mpsc::error::TrySendError::Closed(_))) {
                        AudioStage::Closed
                    } else {
                        AudioStage::Queue
                    };
                    p.observe(stage, Duration::ZERO, result.is_err());
                }
            }
        };
        let audio = AudioEngine::start_monitored(
            selection,
            audio_probe.clone(),
            #[cfg(test)]
            fixed,
            encode,
        )?;
        Ok(Self { audio, audio_rx, audio_probe, audio_faults })
    }
}

#[cfg(test)]
type TestAudioRx = mpsc::Receiver<(Vec<u8>, Duration, Instant)>;

#[cfg(test)]
pub(crate) fn dispatch_test_process(
    host: &mut crate::rtc::Host,
    pid: u32,
    capture: &crate::audio::capture::Capture,
) -> Result<(AudioEngine, TestAudioRx)> {
    let AudioCapture { audio, audio_rx, audio_probe, audio_faults } =
        AudioCapture::start_from(SharedSelection::default(), Some((pid, capture)))?;
    host.set_audio_monitor(audio_probe, audio_faults);
    Ok((audio, audio_rx))
}

impl Session {
    /// Prepara captura e encoder e só então pede a sala (o que publica o aviso no Discord).
    /// Bloqueia: chame fora da thread da interface.
    pub fn start(options: Options, open_room: impl FnOnce() -> Result<Room>) -> Result<Self> {
        let runtime = runtime()?;

        let (video_tx, video_rx) = mpsc::channel::<VideoFrame>(VIDEO_QUEUE);
        let (light_tx, light_rx) = mpsc::channel::<VideoFrame>(VIDEO_QUEUE);
        let video_full_drops = Arc::new(AtomicU64::new(0));
        let light_full_drops = Arc::new(AtomicU64::new(0));
        let light_frames = Arc::new(AtomicU64::new(0));
        // A interface e o diagnóstico compartilham uma única leitura por segundo.
        let encoded_bytes = video_counters();
        let light = Arc::new(LightControl::default());
        let light_sink = {
            let frames = light_frames.clone();
            let mut send = video_sink(light_tx, light_full_drops.clone(), encoded_bytes[1].clone());
            move |frame| {
                frames.fetch_add(1, Ordering::Relaxed);
                send(frame)
            }
        };
        let ceiling = options.ceiling_kbps();
        let room_limit_kbps = Arc::new(AtomicU32::new(options.room_limit_kbps));
        let video = VideoPipeline::start_with_light(
            options.video,
            options.source,
            options.expected_source,
            Controller::new(ceiling).update(Default::default()),
            options.max_bitrate_kbps,
            video_sink(video_tx, video_full_drops.clone(), encoded_bytes[0].clone()),
            light.clone(),
            light_sink,
        )
        .context("não foi possível iniciar o vídeo")?;
        let AudioCapture { audio, audio_rx, audio_probe, audio_faults } =
            AudioCapture::start(options.audio)?;

        let room = open_room()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let session = base36(now.as_millis());
        let link = format!("{}?v={session}", room.room_url);

        let status = Arc::new(Mutex::new(Status::default()));
        let (stop, stopping) = watch::channel(false);
        let control = video.control.clone();
        let (signal_tx, signal_rx) = mpsc::unbounded_channel();
        let mut host = Host::new(
            options.server.clone(),
            room.room_id.clone(),
            room.token.clone(),
            signal_tx,
            control.keyframe_wanted.clone(),
        )?;
        let exclusive = Arc::get_mut(&mut host).expect("a sala ainda não iniciou");
        exclusive.set_audio_monitor(audio_probe.clone(), audio_faults.clone());
        exclusive.set_light_control(&light);
        exclusive.enable_adaptive_delivery();
        let driver = Driver {
            audio_faults,
            audio_probe,
            host,
            video,
            audio,
            status: status.clone(),
            controller: Controller::new(ceiling),
            room_limit_kbps: room_limit_kbps.clone(),
            step: RoomStep::default(),
            frame_rate: FrameRate::default(),
            relayed: false,
            video_full_drops,
            light,
            light_full_drops,
            light_frames,
            encoded_bytes,
        };
        let url = options.server.host_socket_url(&room.room_id);
        let hello = Hello { token: room.token.clone(), name: room.host_name.clone(), session };
        let task = runtime.spawn(driver.run(
            url,
            hello,
            signal_rx,
            [video_rx, light_rx],
            audio_rx,
            stopping,
        ));

        Ok(Self {
            link,
            started: now.as_secs(),
            vps_room: None,
            video: control,
            room_limit_kbps,
            status,
            stop,
            task: Some(task),
            runtime: Some(runtime),
        })
    }

    /// Abre a sala da VPS só depois de preparar a captura e o mixer.
    pub fn start_vps(
        options: Options,
        open_room: impl FnOnce() -> Result<VpsRoom>,
    ) -> Result<Self> {
        let runtime = runtime()?;
        let limit = options.max_bitrate_kbps.min(VPS_CEILING_KBPS);
        let ceiling = options.ceiling_kbps();
        let video_full_drops = Arc::new(AtomicU64::new(0));
        let (sink, video_rx) = vps_video_queue(video_full_drops.clone());
        let video = VideoPipeline::start_vps(
            options.video,
            options.source,
            options.expected_source,
            Controller::new(ceiling).update(Default::default()),
            limit,
            sink,
        )
        .context("não foi possível iniciar o vídeo")?;
        let audio = AudioCapture::start(options.audio)?;
        let room = Arc::new(open_room()?);
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let status = Arc::new(Mutex::new(Status::default()));
        let (stop, stopping) = watch::channel(false);
        let control = video.control.clone();
        let mut controller = Controller::new(ceiling);
        controller.set_upload_ceiling(VPS_CEILING_KBPS);
        let driver = VpsDriver { video, video_rx, video_full_drops, audio, controller };
        let task = runtime.spawn(driver.run(room.clone(), status.clone(), stopping));
        Ok(Self {
            link: room.watch_url.clone(),
            started,
            vps_room: Some(room),
            video: control,
            room_limit_kbps: Arc::new(AtomicU32::new(options.room_limit_kbps)),
            status,
            stop,
            task: Some(task),
            runtime: Some(runtime),
        })
    }

    /// Uma transmissão sem captura, sala nem rede, para os testes da janela.
    #[cfg(any(debug_assertions, test))]
    pub fn inert(source: SourceId, phase: Phase) -> Self {
        Self {
            link: "https://keep.invalid/s/teste?v=1".to_owned(),
            started: 0,
            vps_room: None,
            video: Arc::new(VideoControl::inert(source)),
            room_limit_kbps: Arc::new(AtomicU32::new(UPLOAD_BUDGET_KBPS)),
            status: Arc::new(Mutex::new(Status { phase, ..Status::default() })),
            stop: watch::channel(false).0,
            task: None,
            runtime: None,
        }
    }

    /// Muda a fase de uma transmissão inventada, como a sala faria.
    #[cfg(debug_assertions)]
    pub fn set_inert_phase(&self, phase: Phase) {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).phase = phase;
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Sinaliza agora, antes mesmo que a tarefa de parada comece a executar.
    /// Só o descarte da sessão espera a rede e a captura.
    pub fn request_stop(&self) -> StopReport {
        let _ = self.stop.send(true);
        StopReport { status: self.status.clone(), video: self.video.clone() }
    }

    /// Só a fase, sem copiar o resto do estado.
    pub fn phase(&self) -> Phase {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).phase.clone()
    }

    /// A plateia atual (só quando no ar) e o marcador de entradas, sem copiar os nomes.
    pub fn audience(&self) -> (Option<usize>, u64) {
        // O receptor WHIP não informa quantas pessoas estão assistindo.
        if self.vps_room.is_some() {
            return (None, 0);
        }
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        ((status.phase == Phase::Live).then_some(status.viewers.len()), status.audience_growth)
    }

    /// Entrega uma lista de espectadores a uma sessão de teste.
    #[cfg(debug_assertions)]
    pub fn set_inert_viewers(&self, viewers: Vec<String>) {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).update_viewers(viewers);
    }

    /// Só o aviso sobre a imagem, sem copiar o resto do estado.
    pub fn video_notice(&self) -> Option<&'static str> {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).video.notice
    }

    /// Só o problema do som, pelo mesmo motivo.
    pub fn audio_problem(&self) -> Option<String> {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).audio_problem.clone()
    }

    /// Quantas trocas de fonte ou formato falharam.
    pub fn rejected_switches(&self) -> u32 {
        self.video.rejected_switches()
    }

    pub fn video_switch_problem(&self) -> Option<&'static str> {
        self.video.switch_problem()
    }

    /// A fonte e o formato que o vídeo está pedindo.
    pub fn video_choice(&self) -> (SourceId, bool) {
        self.video.requested()
    }

    pub fn active_source(&self) -> (SourceId, Option<Source>) {
        self.video.active_source()
    }

    pub fn freeze_switches(&self) {
        self.video.freeze_switches();
    }

    pub fn take_closed_sources(&self) -> Vec<SourceId> {
        self.video.take_closed_sources()
    }

    #[cfg(debug_assertions)]
    pub fn mark_inert_source_closed(&self, source: SourceId) {
        self.video.mark_inert_source_closed(source);
    }

    #[cfg(debug_assertions)]
    pub fn finish_inert_switch(&self, accepted: bool) {
        self.video.finish_inert_switch(accepted);
    }

    /// Liga ou desliga a imagem esticada sem derrubar ninguém.
    pub fn set_stretch(&self, stretch: bool) {
        self.video.set_stretch(stretch);
    }

    /// Formato e teto pedidos para a sala existente.
    pub fn set_quality(&self, mut quality: VideoQuality) {
        quality.fps = quality.fps.min(quality.resolution.max_fps());
        if self.vps_room.is_some() {
            quality.max_bitrate_kbps = quality.max_bitrate_kbps.min(VPS_CEILING_KBPS);
        }
        self.video.set_quality(quality);
    }

    /// O máximo de vídeo da sala inteira. Vale em até um segundo, sem reabrir o vídeo.
    pub fn set_room_limit(&self, kbps: u32) {
        let kbps = kbps.clamp(MIN_ROOM_KBPS, UPLOAD_BUDGET_KBPS);
        if self.room_limit_kbps.swap(kbps, Ordering::Relaxed) != kbps {
            log::info!("total da sala: {kbps} kbps");
        }
    }

    pub fn room_limit(&self) -> u32 {
        self.room_limit_kbps.load(Ordering::Relaxed)
    }

    /// Qualidade pedida e aceita, respectivamente.
    pub fn quality(&self) -> (VideoQuality, VideoQuality) {
        self.video.quality()
    }

    /// A resolução enviada quando ela está um degrau abaixo da escolhida, e se foi por
    /// causa da sala (senão, foi pelo limite).
    pub fn lowered_resolution(&self) -> Option<(Resolution, bool)> {
        let sent = self.video.sent_resolution();
        (sent != self.quality().1.resolution).then(|| (sent, self.video.crowded()))
    }

    /// Troca a tela ou janela sem derrubar ninguém.
    pub fn set_source(&self, source: SourceId) {
        self.video.set_source(source);
    }

    pub fn set_verified_source(&self, source: Source) {
        self.video.set_verified_source(source);
    }

    fn shutdown(&mut self, limit: Duration) {
        let _ = self.stop.send(true);
        if let (Some(runtime), Some(task)) = (self.runtime.take(), self.task.take()) {
            let result = runtime.block_on(async { tokio::time::timeout(limit, task).await });
            runtime.shutdown_timeout(Duration::from_secs(1));
            // A rede pode ter consumido o prazo antes de a captura ser liberada.
            // A tarefa também pode ter saído com pânico em vez de confirmar a parada.
            if !matches!(result, Ok(Ok(()))) && self.video.status().failure.is_none() {
                let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
                if !matches!(status.phase, Phase::Ended(_)) {
                    status.phase = Phase::Ended(
                        "Não foi possível confirmar o fim da transmissão. Se a captura continuar ativa, reinicie o Keep.".into(),
                    );
                }
            }
        }
    }
}

/// Encerrar é largar a sessão. Espera a sala ser avisada.
impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(8));
    }
}

struct VpsDriver {
    video: VideoPipeline,
    video_rx: mpsc::Receiver<VideoFrame>,
    video_full_drops: Arc<AtomicU64>,
    audio: AudioCapture,
    controller: Controller,
}

impl VpsDriver {
    fn report_failure(status: &Mutex<Status>, stop: &watch::Receiver<bool>, reason: String) {
        // A negociação ou a confirmação da sala pode voltar depois de um cancelamento.
        // O relatório ainda consulta a captura para avisar se a limpeza falhar.
        if !*stop.borrow() {
            status.lock().unwrap_or_else(|e| e.into_inner()).phase = Phase::Ended(reason);
        }
    }

    async fn run(
        self,
        room: Arc<VpsRoom>,
        status: Arc<Mutex<Status>>,
        mut stop: watch::Receiver<bool>,
    ) {
        let phase = |phase| status.lock().unwrap_or_else(|e| e.into_inner()).phase = phase;
        let control = self.video.control.clone();
        let mut peer = match WhipPeer::connect(room.clone(), control.keyframe_wanted.clone()).await
        {
            Ok(peer) => peer,
            Err(_) => {
                Self::report_failure(&status, &stop, "Não foi possível conectar à VPS.".to_owned());
                let _ = tokio::task::spawn_blocking(move || {
                    drop(self);
                    room.cancel();
                })
                .await;
                return;
            }
        };
        let Self { mut video, video_rx, video_full_drops, audio, mut controller } = self;
        let AudioCapture { audio, audio_rx, audio_probe, audio_faults } = audio;
        peer.media.publish(video_rx, audio_rx, audio_probe, audio_faults.clone());

        // A fila pode ter enchido durante a negociação, antes do primeiro envio.
        let initial = control.status();
        let mut frames = initial.frames;
        let mut last_drops = initial.dropped_frames;
        let mut window = Instant::now();
        video_full_drops.store(0, Ordering::Relaxed);
        let mut drops = DropMeter::default();
        let mut frame_rate = FrameRate::default();
        let mut warning = None;
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut meter = tokio::time::interval(Duration::from_millis(100));
        meter.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut ready = false;
        let mut connected = false;
        let mut disconnected = None;
        let ended = loop {
            if *stop.borrow() {
                break None;
            }
            tokio::select! {
                _ = stop.changed() => break None,
                _ = second.tick() => {
                    let video = match video.checked_status(Instant::now()) {
                        Ok(status) => status,
                        Err(reason) => break Some(reason),
                    };
                    let state = peer.pc.connection_state();
                    if matches!(state, RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
                        break Some("A conexão de vídeo com a VPS terminou.".to_owned());
                    }
                    if state == RTCPeerConnectionState::Connected {
                        disconnected = None;
                        if !connected {
                            connected = true;
                            log::info!("VPS conectada: envio H.264 espaçado, renovação de IDR em 1 s");
                            control.keyframe_wanted.store(true, Ordering::Release);
                        }
                        if !ready {
                            let room = room.clone();
                            ready = matches!(
                                tokio::task::spawn_blocking(move || room.ready()).await,
                                Ok(Ok(true))
                            );
                        }
                        if ready {
                            phase(Phase::Live);
                        }
                    } else {
                        connected = false;
                        if ready {
                            phase(Phase::Reconnecting);
                            let since = disconnected.get_or_insert_with(Instant::now);
                            if since.elapsed() > Duration::from_secs(10) {
                                break Some("A conexão com a VPS caiu.".to_owned());
                            }
                        }
                    }
                    if !ready && Instant::now() > deadline {
                        break Some("O MediaMTX não confirmou a publicação.".to_owned());
                    }
                    audio_faults.warn_pending(&mut warning);
                    let encoded = video.frames.saturating_sub(frames);
                    frames = video.frames;
                    let mut feedback = peer.media.feedback();
                    let full = video_full_drops.swap(0, Ordering::Relaxed);
                    if window.elapsed() >= Duration::from_secs(30) {
                        peer.media.log_window(video.dropped_frames.saturating_sub(last_drops), video.bitrate_kbps, video.fps);
                        last_drops = video.dropped_frames;
                        window = Instant::now();
                    }
                    feedback.sender_drops = drops.sample(encoded, full);
                    let (_, active) = control.quality();
                    controller.set_max_kbps(video_ceiling_kbps(&video, active));
                    let target = controller.update(feedback);
                    let current = control.bitrate_kbps.load(Ordering::Relaxed);
                    if let Some(bitrate) = controller.adjustment(current) {
                        control.bitrate_kbps.store(bitrate, Ordering::Relaxed);
                    }
                    let limit = frame_rate.limit(target, video.width, video.height, active.fps);
                    control.fps_limit.store(limit, Ordering::Relaxed);
                    log::debug!(target: "keep::video_diagnostics",
                        "VPS codificados={encoded} perdidos_fila={full} perda_rtcp={} alvo={target} encoder={} fps={}",
                        feedback.loss, video.bitrate_kbps, video.fps);
                }
                _ = meter.tick() => {
                    let video = control.status();
                    let (level, problem) = (audio.level(), audio.problem());
                    let mut state = status.lock().unwrap_or_else(|e| e.into_inner());
                    state.bitrate_kbps = video.bitrate_kbps;
                    state.video = video;
                    state.audio_level = level;
                    state.audio_problem = problem;
                }
            }
        };
        let last = control.status();
        peer.media.log_window(
            last.dropped_frames.saturating_sub(last_drops),
            last.bitrate_kbps,
            last.fps,
        );
        if let Some(reason) = ended {
            Self::report_failure(&status, &stop, reason);
        }
        peer.close().await;
        let _ = tokio::task::spawn_blocking(move || {
            drop((video, audio));
            audio_faults.warn_rest();
        })
        .await;
    }
}

struct Driver {
    audio_faults: Arc<AudioFaults>,
    audio_probe: Option<Arc<AudioProbe>>,
    host: Arc<Host>,
    video: VideoPipeline,
    audio: AudioEngine,
    status: Arc<Mutex<Status>>,
    controller: Controller,
    room_limit_kbps: Arc<AtomicU32>,
    frame_rate: FrameRate,
    step: RoomStep,
    /// Na última leitura, alguém recebia por um relay.
    relayed: bool,
    /// Quadros perdidos enquanto a fila de envio estava cheia, desde a última leitura.
    video_full_drops: Arc<AtomicU64>,
    light: Arc<LightControl>,
    light_full_drops: Arc<AtomicU64>,
    light_frames: Arc<AtomicU64>,
    encoded_bytes: VideoCounters,
}

impl Driver {
    async fn run(
        mut self,
        url: String,
        hello: Hello,
        signal_rx: mpsc::UnboundedReceiver<serde_json::Value>,
        video_rx: [mpsc::Receiver<VideoFrame>; 2],
        audio_rx: mpsc::Receiver<(Vec<u8>, Duration, Instant)>,
        mut stopping: watch::Receiver<bool>,
    ) {
        // A sinalização envia o que o host manda; fechar este canal encerra a sala.
        let (to_room, room_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let socket = tokio::spawn(signal::run(url, hello, room_rx, event_tx));
        let forward = tokio::spawn(forward(signal_rx, to_room));

        // Mídia em tarefas próprias, para nada atrasar o envio.
        let video_tasks = video_rx
            .into_iter()
            .zip([VideoProfile::Main, VideoProfile::Light])
            .map(|(mut video_rx, profile)| {
                let host = self.host.clone();
                tokio::spawn(async move {
                    while let Some(frame) = video_rx.recv().await {
                        host.send_video(profile, frame);
                    }
                })
            })
            .collect::<Vec<_>>();
        let audio_task = {
            let host = self.host.clone();
            tokio::spawn(host.dispatch_audio(audio_rx))
        };

        let started = Instant::now();
        // A fila pode ter enchido antes da rede, enquanto a sala era aberta e ninguém
        // a consumia. Isso não é congestionamento: a primeira janela começa agora.
        let initial = self.video.control.status();
        self.video_full_drops.store(0, Ordering::Relaxed);
        // Depois de uma pausa longa (suspensão, travada) os marcadores perdidos não
        // disparam em rajada.
        let mut diagnostics = crate::diagnostics::Diagnostics::enabled();
        let mut warning: Option<tokio::task::JoinHandle<()>> = None;
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut meter = tokio::time::interval(Duration::from_millis(100));
        meter.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut video_totals =
            (Instant::now(), initial.frames, initial.dropped_frames, initial.enqueued_bytes);
        let mut drop_meter = DropMeter::default();
        let mut profile_meter = ProfileMeter::default();
        let mut light_controller = Controller::new(LIGHT_START_KBPS);
        let mut last_light_demand = None;
        let mut recovery = LightRecovery::default();
        let mut budget = RoomBudget::new(self.room_limit_kbps.load(Ordering::Relaxed));
        let mut charged_kbps = 0;
        let mut main_target = self.video.control.bitrate_kbps.load(Ordering::Relaxed);
        let ended = loop {
            tokio::select! {
                _ = stopping.changed() => break None,
                event = events.recv() => match event {
                    Some(Event::Frame(frame)) => {
                        if let Some(reason) = self.handle(frame).await {
                            break Some(reason);
                        }
                    }
                    Some(Event::Disconnected(_)) => self.update(|s| {
                        if s.phase == Phase::Live {
                            s.phase = Phase::Reconnecting;
                        }
                    }),
                    None => break Some("A conexão com a sala foi encerrada.".to_owned()),
                },
                _ = second.tick() => {
                    let video = match self.video.checked_status(Instant::now()) {
                        Ok(status) => status,
                        Err(reason) => break Some(reason),
                    };
                    self.audio_faults.warn_pending(&mut warning);
                    let (since, frames, dropped, bytes) = std::mem::replace(
                        &mut video_totals,
                        (Instant::now(), video.frames, video.dropped_frames, video.enqueued_bytes),
                    );
                    let encoded = video.frames.saturating_sub(frames);
                    let discarded = video.dropped_frames.saturating_sub(dropped);
                    let full_drops = self.video_full_drops.swap(0, Ordering::Relaxed);
                    let light_full = self.light_full_drops.swap(0, Ordering::Relaxed);
                    drop_meter.publish(&self.host, encoded, full_drops, light_full);
                    let sent = video.enqueued_bytes.saturating_sub(bytes);
                    let offer = (sent.saturating_mul(8) / since.elapsed().as_millis().max(1) as u64)
                        .min(u64::from(main_target)) as u32;
                    let now = Instant::now();
                    let light_frames = self.light_frames.load(Ordering::Relaxed);
                    let generation = self.light.generation.load(Ordering::Acquire);
                    let encoded_bytes = take_video_bytes(&self.encoded_bytes);
                    recovery.watch(&self.light,now,light_frames);
                    let available = !self.light.unavailable.load(Ordering::Acquire);
                    let (_, active) = self.video.control.quality();
                    let full = video_ceiling_kbps(&video, active);
                    let room = self.room_limit_kbps.load(Ordering::Relaxed);
                    let (common, share) = budget.update(room, self.host.viewers(), charged_kbps);
                    let ceiling = full.min(share);
                    let quality = self.host.quality_feedback(
                        main_target.max(video.bitrate_kbps), offer,
                        available, crate::rtc::PolicyLimits {
                            configured: ceiling, common,
                            light_rate: self.host.light_rate(),
                            min_main_for_fps: self.frame_rate.probe_floor(video.width,video.height,active.fps),
                        },
                    ).await;
                    charged_kbps = quality.charged_kbps;
                    recovery.update(&self.light,now,quality.light_demand,light_frames);
                    let lowered = self.video.control.crowded();
                    // Já um degrau abaixo, conta a qualidade escolhida, para saber se ela volta
                    // a caber. Uma fonte pequena não chega às taxas que precisam descer.
                    let full = if lowered {
                        active.max_bitrate_kbps.min(active.resolution.ceiling_kbps(active.fps))
                    } else {
                        full
                    };
                    let fits = room_fits(full, room, &quality.audience);
                    if let Some(lower) = self.step.update(now, fits, lowered) {
                        log::info!("resolução {} por causa da sala", if lower { "reduzida" } else { "de volta" });
                        self.video.control.set_crowded(lower);
                    }
                    let [feedback, light_feedback] = quality.profiles;
                    let relayed = feedback.relayed;
                    if relayed != self.relayed {
                        self.relayed = relayed;
                        if relayed {
                            log::info!("o perfil principal usa retransmissão: teto de {RELAY_CEILING_KBPS} kbps");
                        } else {
                            log::info!("o perfil principal não usa mais retransmissão");
                        }
                    }
                    self.controller.set_max_kbps(ceiling);
                    self.controller.set_upload_ceiling(if quality.ceilings[0]==0 {ceiling} else {quality.ceilings[0]});
                    let target = self.controller.update(feedback);
                    main_target = target;
                    let current = self.video.control.bitrate_kbps.load(std::sync::atomic::Ordering::Relaxed);
                    if let Some(kbps) = self.controller.adjustment(current) {
                        self.video.control.bitrate_kbps.store(kbps, std::sync::atomic::Ordering::Relaxed);
                    }
                    // video.fps já inclui o limite adaptativo aplicado pelo encoder.
                    let limit = self.frame_rate.limit(target, video.width, video.height, active.fps);
                    self.video.control.fps_limit.store(limit, std::sync::atomic::Ordering::Relaxed);
                    if !available || self.light.unavailable.load(Ordering::Acquire) {
                        last_light_demand = None;
                    } else if quality.wants_light {
                        last_light_demand = Some(now);
                    }
                    let light_ceiling = quality.ceilings[1].max(LIGHT_START_KBPS);
                    let light_active = last_light_demand.is_some_and(|at| now - at < Duration::from_secs(30))
                        && !self.light.unavailable.load(Ordering::Relaxed);
                    let light_target = if light_active {
                        light_controller.set_max_kbps(light_ceiling);
                        light_controller.set_upload_ceiling(light_ceiling);
                        if self.light.bitrate_kbps.load(Ordering::Relaxed) == 0 {
                            light_ceiling.min(LIGHT_START_KBPS)
                        } else {
                            light_controller.update(light_feedback).max(LIGHT_START_KBPS)
                        }
                    } else {
                        light_controller = Controller::new(LIGHT_START_KBPS);
                        0
                    };
                    self.light.bitrate_kbps.store(light_target, Ordering::Relaxed);
                    profile_meter.observe_parallel(quality.parallel_light);
                    let profiles = profile_meter.sample(
                        now, (generation, &video), quality.audience, encoded_bytes, [target, light_target],
                    );
                    self.update(|s| {
                        s.profiles = Some(profiles);
                        s.parallel_light_copies = profile_meter.parallel_light.len() as u32;
                    });
                    if let Some(diag) = &mut diagnostics {
                        diag.sample(now, &video, generation, light_frames, crate::diagnostics::Summary {
                            audio: self.audio_probe.as_ref().and_then(|p| p.snapshot()),
                            copies: quality.copies, upload: quality.ceilings, media: self.host.take_media(),
                            charged_kbps: quality.charged_kbps,
                            encoded_bytes,
                            requested: self.video.control.bitrate_kbps.load(Ordering::Relaxed),
                            feedback, ceiling, target, limit, elapsed_ms: now.duration_since(since).as_millis(),
                            encoded, discarded, full_drops, sent, light_feedback, light_target, light_full,
                        });
                    }
                    if self.phase() == Phase::Connecting && started.elapsed() > Duration::from_secs(30) {
                        break Some("Não foi possível conectar à sala.".to_owned());
                    }
                }
                _ = meter.tick() => {
                    let (connected, same_audience) = self.host.delivery_status(
                        &profile_meter.audience, &profile_meter.parallel_light,
                    );
                    let video = self.video.control.status();
                    let current = profile_meter.current(
                        Instant::now(), self.light.generation.load(Ordering::Acquire), &video, same_audience,
                    );
                    let (level, problem) = (self.audio.level(), self.audio.problem());
                    self.update(|s| {
                        s.connected = connected;
                        if !current {
                            s.profiles = None;
                            s.parallel_light_copies = 0;
                        }
                        // O aceito pelo codificador, que pode não ser o pedido.
                        s.bitrate_kbps = video.bitrate_kbps;
                        s.video = video;
                        s.audio_level = level;
                        s.audio_problem = problem;
                    });
                }
            }
        };

        // Fecha a sala primeiro: o aviso no Discord muda e ninguém recebe imagem congelada.
        forward.abort();
        let _ = forward.await;
        // A despedida da sinalização leva até 3 s; passado isso a tarefa é abortada, para
        // encerrar a transmissão nunca depender de uma conexão travada.
        let socket_abort = socket.abort_handle();
        if tokio::time::timeout(Duration::from_secs(4), socket).await.is_err() {
            socket_abort.abort();
        }
        for task in video_tasks {
            task.abort();
        }
        audio_task.abort();
        let _ = audio_task.await;
        self.host.close().await;
        // A entrega terminou. A janela não depende da limpeza dos drivers para avisar.
        if let Some(reason) = ended {
            log::warn!("transmissão encerrada: {reason}");
            self.update(|s| s.phase = Phase::Ended(reason));
        }
        // Parar as threads de captura bloqueia.
        let faults = self.audio_faults.clone();
        let _ = tokio::task::spawn_blocking(move || {
            drop(self);
            faults.warn_rest();
        })
        .await;
    }

    /// Devolve o motivo quando a transmissão precisa terminar.
    async fn handle(&mut self, frame: Frame) -> Option<String> {
        match frame {
            Frame::Hosted { viewers, connections } => {
                let present: Vec<String> = connections.into_iter().map(|c| c.id).collect();
                self.host.sync(&present);
                let connected = self.host.connected();
                self.update(|s| {
                    s.viewers = viewers.into_iter().map(|v| v.name).collect();
                    s.connected = connected;
                    s.phase = Phase::Live;
                });
            }
            Frame::ViewerJoined { id } => self.host.offer_to(id),
            Frame::ViewerLeft { id } => self.host.remove(&id),
            Frame::Viewers { viewers } => self.set_viewers(viewers),
            Frame::Signal { from, data } => self.host.handle_signal(&from, data).await,
            Frame::Error { code, message } => match code.as_str() {
                "replaced" => return Some("A transmissão foi assumida em outro lugar.".to_owned()),
                "taken" => return Some("Esta sala pertence a outra pessoa.".to_owned()),
                "not-issued" => {
                    return Some(
                        "Esta sala não vale mais. Inicie a transmissão de novo.".to_owned(),
                    );
                }
                _ => log::warn!("a sala respondeu com erro {code}: {message}"),
            },
            Frame::Unknown => {}
        }
        None
    }

    fn set_viewers(&self, viewers: Vec<signal::Viewer>) {
        self.update(|s| s.update_viewers(viewers.into_iter().map(|v| v.name).collect()));
    }

    fn phase(&self) -> Phase {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).phase.clone()
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.status.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

/// Repassa as mensagens das conexões WebRTC para a sala.
async fn forward(
    mut from: mpsc::UnboundedReceiver<serde_json::Value>,
    to: mpsc::UnboundedSender<serde_json::Value>,
) {
    while let Some(message) = from.recv().await {
        if to.send(message).is_err() {
            break;
        }
    }
}

#[derive(Default)]
pub(crate) struct AudioFaults {
    opus: AtomicU64,
    write: AtomicU64,
    /// Blocos não entregues por atraso ou fila cheia, somados por espectador.
    late: AtomicU64,
    late_reported: Mutex<Option<Instant>>,
    #[cfg(test)]
    expired: AtomicU64,
}

/// Intervalo mínimo entre as linhas do registro sobre som atrasado.
const LATE_REPORT: Duration = Duration::from_secs(60);

impl AudioFaults {
    #[cfg(test)]
    pub(crate) fn delivery_losses(&self) -> (u64, u64) {
        (self.expired.load(Ordering::Relaxed), self.write.load(Ordering::Relaxed))
    }

    fn encoded(&self, ok: bool) {
        if !ok {
            self.opus.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn take(&self) -> (u64, u64) {
        (self.opus.swap(0, Ordering::Relaxed), self.write.swap(0, Ordering::Relaxed))
    }

    pub(crate) fn late(&self, blocks: u64) {
        self.late.fetch_add(blocks, Ordering::Relaxed);
    }

    /// Os blocos atrasados ainda não registrados, no máximo uma vez por minuto.
    fn take_late(&self, now: Instant) -> u64 {
        let mut reported = self.late_reported.lock().unwrap_or_else(|e| e.into_inner());
        if reported.is_some_and(|at| now.saturating_duration_since(at) < LATE_REPORT) {
            return 0;
        }
        let late = self.late.swap(0, Ordering::Relaxed);
        if late > 0 {
            *reported = Some(now);
        }
        late
    }

    fn warn_pending(&self, warning: &mut Option<tokio::task::JoinHandle<()>>) {
        if warning.as_ref().is_none_or(|task| task.is_finished()) {
            let counts = self.take();
            let late = self.take_late(Instant::now());
            if counts != (0, 0) || late > 0 {
                *warning = Some(tokio::task::spawn_blocking(move || {
                    Self::warn(counts);
                    Self::log_late(late);
                }));
            }
        }
    }

    /// No fim da transmissão, o que ainda não foi registrado.
    fn warn_rest(&self) {
        Self::warn(self.take());
        Self::log_late(self.late.swap(0, Ordering::Relaxed));
    }

    fn log_late(late: u64) {
        if late > 0 {
            log::info!("som: {late} blocos de 20 ms não entregues por atraso, somando quem ouve");
        }
    }

    fn warn((opus, write): (u64, u64)) {
        if opus > 0 {
            log::warn!("falhas ao codificar áudio Opus: {opus}");
        }
        if write > 0 {
            log::warn!("falhas na escrita de áudio: {write}");
        }
    }
}

// Controle da tarefa 6: reproduz a antiga fila sem limite de idade.
#[cfg(test)]
pub(crate) async fn consume_audio<F: Future<Output = bool>>(
    rx: mpsc::Receiver<(Vec<u8>, Option<Instant>)>,
    probe: Option<Arc<AudioProbe>>,
    faults: &AudioFaults,
    write: impl FnMut(Vec<u8>) -> F,
) {
    consume_audio_queue(rx, probe, faults, None, write).await;
}

pub(crate) async fn consume_audio_queue<T, F: Future<Output = bool>>(
    mut rx: mpsc::Receiver<(T, Option<Instant>)>,
    probe: Option<Arc<AudioProbe>>,
    faults: &AudioFaults,
    max_age: Option<Duration>,
    mut write: impl FnMut(T) -> F,
) {
    let mut resume = None;
    while let Some((packet, queued)) = rx.recv().await {
        if let Some(at) = queued {
            let age = at.elapsed();
            let late = max_age.is_some_and(|limit| age >= limit) || resume.is_some_and(|t| at < t);
            if let Some(p) = &probe {
                p.observe(AudioStage::Wait, age, late);
            }
            if late {
                faults.late(1);
                #[cfg(test)]
                faults.expired.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        }
        let start = Instant::now();
        let ok = write(packet).await;
        let elapsed = start.elapsed();
        // Depois de uma escrita travada não drenar a fila em rajada.
        if max_age.is_some_and(|limit| elapsed >= limit) {
            resume = Some(Instant::now());
        }
        if !ok {
            faults.write.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(p) = &probe {
            p.observe(AudioStage::Write, elapsed, !ok);
        }
    }
}

/// Mesmo formato de `session` que a versão web usa.
fn base36(mut value: u128) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit((value % 36) as u32, 36).expect("menor que 36"));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_timeout_is_not_a_success_and_keeps_the_first_failure() {
        for phase in [Phase::Live, Phase::Ended("A captura travou.".into())] {
            let mut session = Session::inert(SourceId::Monitor(1), phase.clone());
            let report = session.request_stop();
            let runtime = runtime().unwrap();
            // A rede ainda não terminou de fechar, a captura não confirmou a liberação.
            session.task = Some(runtime.spawn(std::future::pending()));
            session.runtime = Some(runtime);
            session.shutdown(Duration::from_millis(5));
            drop(session);
            let reason = report.failure().expect("a parada não foi confirmada");
            if let Phase::Ended(first) = phase {
                assert_eq!(reason, first);
            } else {
                assert!(reason.contains("confirmar") && reason.contains("Keep"));
            }
        }
    }

    #[test]
    fn cancelling_a_vps_connection_suppresses_a_late_negotiation_error() {
        for cancelled in [true, false] {
            let session = Session::inert(SourceId::Monitor(1), Phase::Connecting);
            let stop = session.stop.subscribe();
            // A janela já pediu para parar, mas a tarefa que descarta a sessão
            // ainda não executou. A negociação termina nesse intervalo.
            let report = cancelled.then(|| session.request_stop());
            VpsDriver::report_failure(&session.status, &stop, "Sem conexão".into());
            let report = report.unwrap_or_else(|| session.request_stop());
            assert_eq!(report.failure().is_none(), cancelled);
        }
    }

    #[test]
    fn the_ceiling_follows_the_size_on_air_and_never_raises_a_lower_limit() {
        let ceiling = |(width, height), fps, max_bitrate_kbps| {
            let video = VideoStatus { width, height, ..Default::default() };
            let quality = VideoQuality { resolution: Resolution::P2160, fps, max_bitrate_kbps };
            video_ceiling_kbps(&video, quality)
        };
        assert_eq!(ceiling((3840, 2160), 30, MAX_BITRATE_KBPS), 22_000);
        assert_eq!(ceiling((2560, 1440), 60, MAX_BITRATE_KBPS), 18_000);
        // 4K escolhido num monitor 1080p.
        assert_eq!(ceiling((1920, 1080), 30, MAX_BITRATE_KBPS), 7_000);
        assert_eq!(ceiling((3840, 2160), 30, 9_000), 9_000);
    }

    #[test]
    fn only_two_direct_viewers_fit_above_the_relay_ceiling() {
        let direct = |n: u64| (0..n).map(|id| (id, 0, Some(false))).collect::<Vec<_>>();
        let all = UPLOAD_BUDGET_KBPS;
        for kbps in [18_000, 22_000] {
            assert!(room_fits(kbps, all, &direct(0)) && room_fits(kbps, all, &direct(2)));
            assert!(!room_fits(kbps, all, &direct(3)));
            assert!(!room_fits(kbps, all, &[(1, 0, Some(true))]));
            // A rota ainda desconhecida não derruba a resolução.
            assert!(room_fits(kbps, all, &[(1, 0, None)]));
        }
        assert!(room_fits(11_000, all, &direct(10)), "abaixo disso não há degrau a descer");
        // Com um total menor, a resolução desce com menos gente.
        assert!(room_fits(18_000, 30_000, &direct(1)));
        assert!(!room_fits(18_000, 30_000, &direct(2)));
        assert!(!room_fits(18_000, 15_000, &direct(1)));
    }

    #[test]
    fn the_room_steps_down_soon_and_back_only_after_it_settles() {
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        let mut step = RoomStep::default();
        assert_eq!(step.update(at(0), true, false), None);
        // Uma oscilação de um segundo não troca nada.
        assert_eq!(step.update(at(1), false, false), None);
        assert_eq!(step.update(at(2), true, false), None);
        assert_eq!(step.update(at(3), false, false), None);
        assert_eq!(step.update(at(5), false, false), Some(true));
        // A troca recusada espera antes de ser pedida outra vez.
        assert_eq!(step.update(at(6), false, false), None);
        assert_eq!(step.update(at(35), false, false), Some(true));
        assert_eq!(step.update(at(36), false, true), None);
        // Voltar a caber precisa durar.
        assert_eq!(step.update(at(40), true, true), None);
        assert_eq!(step.update(at(60), false, true), None);
        assert_eq!(step.update(at(61), true, true), None);
        assert_eq!(step.update(at(90), true, true), None);
        assert_eq!(step.update(at(91), true, true), Some(false));
        assert_eq!(step.update(at(92), true, false), None);
    }

    #[test]
    fn light_retry_needs_stable_output_to_reset_the_episode() {
        let control = LightControl::default();
        control.retryable.store(true, Ordering::Release);
        let mut retry = LightRecovery::default();
        let t = Instant::now();
        let mut tick =
            |second, frames| retry.update(&control, t + Duration::from_secs(second), true, frames);
        control.suspend();
        tick(0, 0);
        tick(5, 0);
        assert!(!control.unavailable.load(Ordering::Acquire));
        tick(6, 1);
        control.suspend();
        tick(7, 1);
        tick(12, 1);
        assert!(control.unavailable.load(Ordering::Acquire), "um quadro não reinicia o episódio");
        tick(17, 1);
        assert!(!control.unavailable.load(Ordering::Acquire));
        for second in 18..=48 {
            tick(second, second);
        }
        control.suspend();
        tick(49, 48);
        tick(54, 48);
        assert!(!control.unavailable.load(Ordering::Acquire), "novo episódio após 30 s estáveis");
    }

    #[test]
    fn light_retry_has_a_hard_limit_and_never_starts_without_demand() {
        let t = Instant::now();
        let control = LightControl::default();
        let mut retry = LightRecovery::default();
        control.suspend();
        for second in 0..=30 {
            retry.update(&control, t + Duration::from_secs(second), true, 0);
            assert!(control.unavailable.load(Ordering::Acquire), "sem worker");
        }
        control.retryable.store(true, Ordering::Release);
        let mut attempts = Vec::new();
        for second in 31..=180 {
            retry.update(&control, t + Duration::from_secs(second), true, 0);
            if !control.unavailable.load(Ordering::Acquire) {
                attempts.push(second);
                control.suspend();
            }
        }
        assert_eq!(attempts, [36, 47]);
        for second in 181..=220 {
            retry.update(&control, t + Duration::from_secs(second), false, 0);
            assert!(control.unavailable.load(Ordering::Acquire));
        }
        for second in 221..=226 {
            retry.update(&control, t + Duration::from_secs(second), true, 0);
        }
        assert!(!control.unavailable.load(Ordering::Acquire));
        assert_eq!(control.bitrate_kbps.load(Ordering::Acquire), 0);
        assert!(!control.keyframe_wanted.load(Ordering::Acquire));
    }

    #[test]
    #[ignore = "microbenchmark local; rodar sozinho em release com KEEP_VIDEO_DIAGNOSTICS=0"]
    fn profile_metrics_cost() {
        use std::hint::black_box;
        assert!(!Diagnostics::requested());

        fn paired(name: &str, mut run: impl FnMut(bool) -> f64) {
            run(false);
            run(true);
            let mut times = [[0.; 12]; 3];
            for i in 0..12 {
                for enabled in [i % 2 == 0, i % 2 != 0] {
                    times[usize::from(enabled)][i] = run(enabled);
                }
                times[2][i] = times[1][i] - times[0][i];
            }
            for (label, mut values) in ["controle", "coleta", "delta"].into_iter().zip(times) {
                values.sort_by(f64::total_cmp);
                eprintln!(
                    "{name} {label} ns: {:.2} [{:.2}, {:.2}]",
                    (values[5] + values[6]) / 2.,
                    values[0],
                    values[11]
                );
            }
        }

        paired("sink/quadro", |enabled| {
            let counters = if enabled { video_counters() } else { [None, None] };
            let mut sinks = counters.each_ref().map(|counter| {
                let (tx, rx) = mpsc::channel(VIDEO_QUEUE);
                (video_sink(tx, Arc::default(), counter.clone()), rx)
            });
            let mut frame = VideoFrame {
                data: vec![0; 16000],
                time: Duration::ZERO,
                keyframe: true,
                encoder_format: None,
                light_generation: None,
                bitrate_kbps: 8000,
            };
            let start = Instant::now();
            for _ in 0..5000 {
                for ((send, rx), count) in sinks.iter_mut().zip([60, 30]) {
                    for _ in 0..count {
                        assert!(send(frame));
                        frame = rx.try_recv().unwrap();
                    }
                }
                if enabled {
                    black_box(take_video_bytes(&counters));
                }
            }
            start.elapsed().as_secs_f64() * 1e9 / (5000. * 90.)
        });

        for size in [4, 32] {
            let peers: Vec<AudienceEntry> =
                (0..size).rev().map(|i| (i, (i % 4 == 0) as usize, Some(i % 3 == 0))).collect();
            paired(&format!("audiência/{size}/ciclo"), |enabled| {
                let mut meter = ProfileMeter::default();
                let video = VideoStatus::default();
                let start = Instant::now();
                for second in 0..20000 {
                    let now = start + Duration::from_secs(second);
                    let mut audience = Vec::with_capacity(if enabled { peers.len() } else { 0 });
                    let mut counts = [0u32; 2];
                    for &entry in black_box(&peers) {
                        counts[entry.1] += 1;
                        if enabled {
                            audience.push(entry);
                        }
                    }
                    black_box(counts);
                    if enabled {
                        black_box(meter.sample(
                            now,
                            (1, &video),
                            audience,
                            [Some(125000), Some(25000)],
                            [8000, 2000],
                        ));
                    }
                    for _ in 0..10 {
                        let mut connected = 0;
                        let current = black_box(&peers).iter().copied().inspect(|entry| {
                            connected += u32::from(black_box(entry.0) < size);
                        });
                        if enabled {
                            let same = crate::rtc::same_audience(&meter.audience, current);
                            black_box(meter.current(now, 1, &video, same));
                        } else {
                            current.for_each(|_| {});
                        }
                        black_box(connected);
                    }
                }
                start.elapsed().as_secs_f64() * 1e9 / 20000.
            });
        }
    }

    #[test]
    fn profile_summary_invalidates_between_ticks() {
        let mut meter = ProfileMeter::default();
        let mut video = VideoStatus { width: 1920, ..Default::default() };
        let now = Instant::now();
        meter.sample(now, (1, &video), vec![], [Some(1000), None], [8000, 0]);
        assert!(meter.current(now, 1, &video, true));
        assert!(!meter.current(now, 2, &video, true));
        meter.sample(now, (1, &video), vec![], [Some(1000), None], [8000, 0]);
        assert!(!meter.current(now + Duration::from_secs(2), 1, &video, true));
        meter.sample(now, (1, &video), vec![], [Some(1000), None], [8000, 0]);
        video.width = 1280;
        assert!(!meter.current(now, 1, &video, true));
        video.width = 1920;
        assert_eq!(
            meter.sample(
                now + Duration::from_secs(1),
                (1, &video),
                vec![],
                [Some(1000), None],
                [8000, 0]
            )[0]
            .measured_kbps,
            None
        );
    }

    #[test]
    fn profile_summary_audience_change_discards_partial_window() {
        let video = VideoStatus::default();
        let start = Instant::now();
        let original = [(1, 0, Some(false)), (2, 1, Some(true))];
        for changed in [
            vec![original[0]],
            vec![original[0], original[1], (3, 0, None)],
            vec![(3, 0, Some(false)), original[1]],
            vec![(1, 1, Some(false)), (2, 0, Some(true))],
            vec![(1, 0, Some(true)), (2, 1, Some(false))],
            vec![(1, 0, None), original[1]],
        ] {
            let mut meter = ProfileMeter::default();
            let sample = |meter: &mut ProfileMeter, second| {
                let profiles = meter.sample(
                    start + Duration::from_secs(second),
                    (1, &video),
                    original.to_vec(),
                    [Some(125000), Some(25000)],
                    [10000, 2000],
                );
                Status { profiles: Some(profiles), ..Default::default() }.estimated_video_kbps()
            };
            assert_eq!(sample(&mut meter, 0), None);
            assert_eq!(sample(&mut meter, 1), Some(1200));
            let tick = start + Duration::from_millis(1100);
            let same = crate::rtc::same_audience(&meter.audience, original.into_iter().rev());
            assert!(meter.current(tick, 1, &video, same));
            let same = crate::rtc::same_audience(&meter.audience, changed.into_iter());
            assert!(!meter.current(tick, 1, &video, same));
            assert!(!meter.current(tick, 1, &video, true));
            assert_eq!(sample(&mut meter, 2), None);
            assert_eq!(sample(&mut meter, 3), Some(1200));
        }
    }

    #[test]
    fn profile_summary_route_change_at_slow_tick() {
        let mut meter = ProfileMeter::default();
        let start = Instant::now();
        for (second, route) in [None, Some(false), Some(true), Some(true)].into_iter().enumerate() {
            let profiles = meter.sample(
                start + Duration::from_secs(second as u64),
                (1, &VideoStatus::default()),
                vec![(1, 0, route)],
                [Some(125000), None],
                [8000, 0],
            );
            assert_eq!(profiles[0].measured_kbps, (second == 3).then_some(1000));
        }
    }

    #[test]
    fn profile_summary_parallel_light_costs_upload_without_another_viewer() {
        let mut meter = ProfileMeter::default();
        let start = Instant::now();
        let mut sample = |second, parallel: Vec<u64>, low| {
            let n = parallel.len() as u32;
            meter.observe_parallel(parallel);
            let profiles = meter.sample(
                start + Duration::from_secs(second),
                (1, &VideoStatus::default()),
                vec![(7, 0, Some(false)), (8, 0, Some(false))],
                [Some(1_500_000), low],
                [12_000, 2_000],
            );
            assert_eq!((profiles[0].copies, profiles[1].copies), (2, 0));
            Status { profiles: Some(profiles), parallel_light_copies: n, ..Default::default() }
                .estimated_video_kbps()
        };
        assert_eq!(sample(0, vec![7], Some(250_000)), None);
        assert_eq!(sample(1, vec![7], Some(250_000)), Some(26_000));
        assert_eq!(sample(2, vec![7], None), None);
        assert_eq!(sample(3, vec![8], Some(250_000)), None);
        assert_eq!(sample(4, vec![8], Some(187_500)), Some(25_500));
        assert_eq!(sample(5, vec![7, 8], Some(250_000)), None);
        assert_eq!(sample(6, vec![8, 7], Some(250_000)), Some(28_000));
        assert_eq!(sample(7, vec![], Some(250_000)), None);
        assert_eq!(sample(8, vec![], None), Some(24_000));
    }

    #[test]
    fn profile_summary_windows() {
        assert_eq!(estimated_video_kbps(3, 10000, 1, 2000), 32000);
        let mut meter = ProfileMeter::default();
        let start = Instant::now();
        let mut sample = |ms, generation, peer, index| {
            meter.sample(
                start + Duration::from_millis(ms),
                (generation, &VideoStatus::default()),
                vec![(peer, index, None)],
                [Some(125000), Some(0)],
                [10000, 2000],
            )
        };
        assert_eq!(sample(0, 1, 1, 0)[0].measured_kbps, None);
        assert_eq!(sample(100, 1, 1, 0)[0].measured_kbps, None);
        assert_eq!(sample(1100, 1, 1, 0)[0].measured_kbps, Some(1000));
        assert_eq!(sample(2100, 2, 1, 0)[0].measured_kbps, None);
        assert_eq!(sample(3100, 2, 2, 0)[0].measured_kbps, None);
        assert_eq!(sample(4100, 2, 2, 1)[1].measured_kbps, None);
        assert_eq!(sample(5100, 2, 2, 1)[1].measured_kbps, Some(0));
        assert_eq!(
            meter.sample(
                start + Duration::from_millis(6100),
                (2, &VideoStatus::default()),
                vec![(2, 1, None)],
                [None, None],
                [10000, 2000]
            )[1]
            .measured_kbps,
            None
        );
    }

    #[test]
    fn profile_summary_local_sink_without_diagnostics() {
        let counters = video_counters();
        let (tx, mut rx) = mpsc::channel(1);
        let mut send = video_sink(tx, Arc::default(), counters[0].clone());
        let mut meter = ProfileMeter::default();
        let start = Instant::now();
        let mut video = VideoStatus { width: 1920, height: 1080, fps: 60, ..Default::default() };
        for second in 0..4 {
            if second == 2 {
                video.fps = 30;
            }
            assert!(send(VideoFrame {
                data: vec![0; 125000],
                time: Duration::from_secs(second),
                keyframe: true,
                encoder_format: None,
                light_generation: None,
                bitrate_kbps: 8000,
            }));
            assert_eq!(rx.try_recv().unwrap().data.len(), 125000);
            let profiles = meter.sample(
                start + Duration::from_secs(second),
                (1, &video),
                vec![(1, 0, Some(true)), (2, 0, None)],
                take_video_bytes(&counters),
                [8000, 0],
            );
            assert_eq!((profiles[0].turn, profiles[0].unknown), (1, 1));
            let status = Status { profiles: Some(profiles), ..Default::default() };
            assert_eq!(status.estimated_video_kbps(), (second % 2 == 1).then_some(2000));
        }
    }

    #[test]
    fn a_full_video_queue_waits_for_an_enqueued_keyframe_before_resuming() {
        let (sender, mut receiver) = mpsc::channel(1);
        let drops = Arc::new(AtomicU64::new(0));
        let bytes = Arc::new(AtomicU64::new(0));
        let mut send = video_sink(sender, drops.clone(), Some(bytes.clone()));
        let frame = |time, keyframe| VideoFrame {
            encoder_format: None,
            data: vec![1; 10],
            time: Duration::from_millis(time),
            keyframe,
            light_generation: None,
            bitrate_kbps: 0,
        };

        assert!(send(frame(0, true)));
        assert!(!send(frame(17, false)), "a fila está cheia");
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert!(!send(frame(34, true)), "pedir um quadro-chave não basta se ele também caiu");
        assert_eq!(drops.load(Ordering::Relaxed), 2);
        assert!(receiver.try_recv().unwrap().keyframe);

        assert!(!send(frame(51, false)), "o quadro depende de uma referência perdida");
        assert_eq!(
            drops.load(Ordering::Relaxed),
            2,
            "esperar o quadro-chave com espaço na fila não é congestionamento"
        );
        assert!(receiver.try_recv().is_err());
        assert!(send(frame(68, true)));
        assert_eq!(receiver.try_recv().unwrap().time, Duration::from_millis(68));
        assert!(send(frame(85, false)));
        assert_eq!(bytes.load(Ordering::Relaxed), 60);
    }

    #[test]
    fn frames_held_while_the_queue_is_full_count_as_lost() {
        let (sender, _receiver) = mpsc::channel(1);
        let drops = Arc::new(AtomicU64::new(0));
        let mut send = video_sink(sender, drops.clone(), None);
        let frame = |time, keyframe| VideoFrame {
            encoder_format: None,
            data: Vec::new(),
            time: Duration::from_millis(time),
            keyframe,
            light_generation: None,
            bitrate_kbps: 0,
        };

        assert!(send(frame(0, true)));
        assert!(!send(frame(17, false)), "a fila está cheia");
        assert_eq!(drops.load(Ordering::Relaxed), 1);

        assert!(!send(frame(34, false)), "retido, mas a fila continua cheia");
        assert_eq!(
            drops.load(Ordering::Relaxed),
            2,
            "quadros retidos enquanto a fila está cheia também se perdem"
        );
    }

    #[test]
    fn a_closed_video_queue_is_not_congestion() {
        let (sender, receiver) = mpsc::channel(1);
        drop(receiver);
        let drops = Arc::new(AtomicU64::new(0));
        let mut send = video_sink(sender, drops.clone(), None);
        let frame = |keyframe| VideoFrame {
            encoder_format: None,
            data: Vec::new(),
            time: Duration::ZERO,
            keyframe,
            light_generation: None,
            bitrate_kbps: 0,
        };

        assert!(!send(frame(true)));
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        assert!(!send(frame(false)));
        assert_eq!(drops.load(Ordering::Relaxed), 0, "o receptor sumiu, não é congestionamento");
    }

    #[test]
    fn drops_from_a_window_without_frames_move_to_the_next_window() {
        let mut meter = DropMeter::default();
        assert_eq!(meter.sample(0, 3), 0.0);
        assert!((meter.sample(60, 0) - 3.0 / 60.0).abs() < 1e-6);
        assert_eq!(meter.sample(60, 0), 0.0);
        assert_eq!(meter.sample(1, 5), 1.0, "a fração nunca passa de 1");
    }

    #[test]
    fn session_marks_match_the_room_format() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
        assert!(base36(1_800_000_000_000).len() <= 20);
    }
}
#[tokio::test]
async fn audio_warnings_without_diagnostics() {
    let faults = AudioFaults::default();
    faults.encoded(false);
    faults.encoded(true);
    let (tx, rx) = mpsc::channel(1);
    tx.try_send((Vec::new(), None)).unwrap();
    drop(tx);
    consume_audio(rx, None, &faults, |_| std::future::ready(false)).await;
    assert_eq!(faults.take(), (1, 1));
    assert_eq!(faults.take(), (0, 0));
}

#[tokio::test]
async fn late_audio_is_reported_at_most_once_a_minute() {
    let faults = AudioFaults::default();
    let start = Instant::now();
    assert_eq!(faults.take_late(start), 0);

    let limit = Duration::from_millis(20);
    let (tx, rx) = mpsc::channel(2);
    tx.try_send((Vec::<u8>::new(), start.checked_sub(limit))).unwrap();
    tx.try_send((Vec::new(), Some(Instant::now() + limit))).unwrap();
    drop(tx);
    consume_audio_queue(rx, None, &faults, Some(limit), |_| std::future::ready(true)).await;
    assert_eq!(faults.take_late(start), 1, "só o que passou do prazo conta");

    faults.late(2);
    assert_eq!(faults.take_late(start + Duration::from_secs(59)), 0);
    assert_eq!(faults.take_late(start + LATE_REPORT), 2);
    assert_eq!(faults.take_late(start + 2 * LATE_REPORT), 0);
}
