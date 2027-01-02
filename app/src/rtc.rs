//! Uma conexão WebRTC por espectador, alimentada pelo vídeo e pelo áudio da sessão.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use anyhow::Result;
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use webrtc::{
    api::{
        API, APIBuilder,
        interceptor_registry::{configure_nack, configure_rtcp_reports},
        media_engine::{MIME_TYPE_H264, MIME_TYPE_OPUS, MediaEngine},
    },
    ice_transport::{
        ice_candidate::RTCIceCandidateInit, ice_candidate_pair::RTCIceCandidatePair,
        ice_candidate_type::RTCIceCandidateType, ice_server::RTCIceServer,
    },
    interceptor::registry::Registry,
    media::Sample,
    peer_connection::{
        RTCPeerConnection,
        configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        sdp::{sdp_type::RTCSdpType, session_description::RTCSessionDescription},
    },
    rtcp::{
        payload_feedbacks::{
            full_intra_request::FullIntraRequest, picture_loss_indication::PictureLossIndication,
            receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate,
        },
        receiver_report::ReceiverReport,
    },
    rtp::extension::{HeaderExtension, abs_send_time_extension::AbsSendTimeExtension},
    rtp_transceiver::{
        RTCPFeedback, RTCRtpTransceiverInit,
        rtp_codec::{
            RTCRtpCodecCapability, RTCRtpCodecParameters, RTCRtpHeaderExtensionCapability,
            RTPCodecType,
        },
        rtp_sender::RTCRtpSender,
        rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::{
        TrackLocal, TrackLocalContext, track_local_static_rtp::TrackLocalStaticRTP,
        track_local_static_sample::TrackLocalStaticSample,
    },
};

use crate::{
    audio::FRAME_DURATION,
    bitrate::{Feedback, ProfileHealth, RELAY_CEILING_KBPS, UPLOAD_BUDGET_KBPS, VideoProfile},
    diagnostics::{AudioProbe, AudioStage, CopyWindow},
    server::{IceServer, Server},
    session::{AudioFaults, consume_audio_queue},
    video::{h264, pipeline::VideoFrame},
};

#[cfg(test)]
use crate::bitrate::profile_ceilings;
use rtc_priority::{Evidence, Retry, RoomProbe};

#[derive(Clone, Copy)]
pub(crate) struct PolicyLimits {
    pub configured: u32,
    pub common: u32,
    pub light_rate: u32,
    pub min_main_for_fps: u32,
}

const ICE_REUSE: Duration = Duration::from_secs(30 * 60);
/// Quanto vale uma resposta sem relay: o bastante para quem entra junto não esperar um
/// por um, e pouco, porque o relay pode voltar logo.
const ICE_RETRY: Duration = Duration::from_secs(10);

/// A última lista de servidores ICE.
#[derive(Default)]
struct IceCache(Option<(Instant, Vec<RTCIceServer>)>);

impl IceCache {
    fn get(&self, now: Instant) -> Option<Vec<RTCIceServer>> {
        let (at, servers) = self.0.as_ref()?;
        let relay = servers.iter().any(|s| s.urls.iter().any(|u| u.starts_with("turn:")));
        let lifetime = if relay { ICE_REUSE } else { ICE_RETRY };
        (now.saturating_duration_since(*at) < lifetime).then(|| servers.clone())
    }

    fn put(&mut self, now: Instant, servers: Vec<RTCIceServer>) {
        self.0 = Some((now, servers));
    }
}
/// Um navegador anuncia poucos relays; o limite só evita acumular sem fim.
const MAX_RELAYS: usize = 32;
/// Relatórios mais antigos que isso não contam.
const FEEDBACK_TTL: Duration = Duration::from_secs(5);
const OPUS_FMTP: &str =
    "minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=160000";
/// Marca de envio em cada pacote. Sem ela a estimativa de banda do navegador erra feio.
const ABS_SEND_TIME: &str = "http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time";
const H264_FMTP: &str = "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f";
const VIDEO_PAYLOAD_TYPE: u8 = 102;

#[derive(Default)]
struct Reports {
    whip_requests: WhipRequests,
    // Só o RTCP de vídeo deste espectador pode reforçar a recuperação do leve.
    last_nack: Option<Instant>,
    /// Última estimativa de banda (REMB) deste navegador.
    estimate_kbps: Option<u32>,
    /// Estimativa que acabou de cair, ainda não tratada.
    backoff: Option<(u32, Instant)>,
    last_high_loss: Option<Instant>,
    fresh_estimate: Option<Instant>,
    // Últimos três REMBs para a parcela e transições anteriores para a saúde do leve.
    estimates: [Option<(u32, Instant)>; 3],
    // O menor REMB pode sair das três últimas amostras antes da decisão.
    lowest_estimate: Option<(u32, Instant)>,
    light_drop: Option<(u32, Instant)>,
    light_recovery: Option<(u32, Instant)>,
    fresh_loss: Option<(f32, Instant)>,
    /// Contador acumulado de perdas de cada SSRC, lido dos RRs.
    loss_counters: HashMap<u32, LossCounter>,
}

/// Um navegador relata poucas SSRCs; o limite só impede um RR forjado de crescer o mapa.
const MAX_LOSS_COUNTERS: usize = 8;

struct LossCounter {
    /// Contador no fim do ciclo anterior.
    start: u32,
    last: u32,
    highest: u32,
    /// Houve RR desta SSRC desde o último ciclo.
    fresh: bool,
}

// O contador RTCP tem 24 bits com sinal. Duplicatas podem fazê-lo diminuir.
fn new_losses(previous: u32, current: u32) -> u32 {
    let delta = current.wrapping_sub(previous) & 0xFF_FFFF;
    if delta > 0x7F_FFFF { 0 } else { delta }
}

impl Reports {
    /// A publicação tem um único receptor. A perda corta a taxa uma vez;
    /// nas leituras seguintes só impede a subida enquanto ainda for recente.
    fn whip_feedback(&mut self, now: Instant) -> Feedback {
        let recent = |at| now.saturating_duration_since(at) < FEEDBACK_TTL;
        let mut feedback = Feedback { viewers: 1, ..Default::default() };
        let backoff = self.backoff.take().and_then(|(rate, at)| recent(at).then_some(rate));
        let loss = self.fresh_loss.take().and_then(|(loss, at)| recent(at).then_some(loss));
        merge_report(
            &mut feedback,
            backoff,
            loss.unwrap_or_default(),
            self.last_high_loss.is_some_and(recent),
        );
        feedback
    }

    fn record_loss(&mut self, loss: f32, now: Instant) {
        if self.fresh_loss.is_none_or(|(old, at)| loss >= old || now - at >= FEEDBACK_TTL) {
            self.fresh_loss = Some((loss, now));
        }
        if loss >= crate::bitrate::HOLD_LOSS {
            self.last_high_loss = Some(now);
        }
    }

    /// Indica perda nova desde o RR anterior. O primeiro de cada SSRC só marca a base.
    fn count_lost(&mut self, ssrc: u32, total_lost: u32, sequence: u32) -> bool {
        let base =
            LossCounter { start: total_lost, last: total_lost, highest: sequence, fresh: false };
        if !self.loss_counters.contains_key(&ssrc) {
            if self.loss_counters.len() < MAX_LOSS_COUNTERS {
                self.loss_counters.insert(ssrc, base);
            }
            return false;
        }
        let counter = self.loss_counters.get_mut(&ssrc).unwrap();
        // A sequência estendida só cresce; se voltar, é outro fluxo e a base recomeça.
        if sequence < counter.highest {
            *counter = base;
            return false;
        }
        let lost = sequence > counter.highest && new_losses(counter.last, total_lost) > 0;
        counter.last = total_lost;
        counter.highest = sequence;
        counter.fresh = true;
        lost
    }

    /// Pacotes perdidos no ciclo, ou `None` sem RR medido. Vale a diferença líquida:
    /// sem RTX, o reenvio por NACK que chega no mesmo ciclo desconta do contador.
    /// Pacotes perdidos no ciclo atual, sem consumir a contagem.
    fn lost_packets(&self) -> Option<u32> {
        let mut total = None;
        for c in self.loss_counters.values().filter(|c| c.fresh) {
            total = Some(total.unwrap_or(0u32).saturating_add(new_losses(c.start, c.last)));
        }
        total
    }

    fn take_lost_packets(&mut self) -> Option<u32> {
        let total = self.lost_packets();
        for c in self.loss_counters.values_mut().filter(|c| c.fresh) {
            c.start = c.last;
            c.fresh = false;
        }
        total
    }

    /// A estimativa nunca passa muito do que o navegador recebe: com a tela parada ela é
    /// baixa sem haver problema, e sobe devagar. Só uma queda indica congestionamento.
    fn estimate(&mut self, kbps: u32) {
        self.estimate_at(kbps, Instant::now());
    }

    fn estimate_at(&mut self, kbps: u32, at: Instant) {
        if let Some(previous) = self.estimate_kbps
            && u64::from(kbps) * 10 < u64::from(previous) * 9
            && self.backoff.is_none_or(|(old, _)| kbps <= old)
        {
            self.backoff = Some((kbps, at));
        }
        self.estimate_kbps = Some(kbps);
        self.fresh_estimate = Some(at);
        if self.lowest_estimate.is_none_or(|(old, time)| kbps <= old || at - time > FEEDBACK_TTL) {
            self.lowest_estimate = Some((kbps, at));
        }
        // A última queda apaga a sequência saudável. A primeira recuperação
        // determina se a perda da janela já pode iniciar outra sequência.
        if let Some(sample) = self.estimates[0] {
            if sample.0 < crate::bitrate::LIGHT_START_KBPS {
                self.light_drop = Some(sample);
                self.light_recovery = None;
            } else {
                self.light_recovery.get_or_insert(sample);
            }
        }
        self.estimates.rotate_left(1);
        self.estimates[2] = Some((kbps, at));
    }
}

struct Peer {
    audio: Option<PeerAudio>,
    audio_track: Option<Arc<AudioTrack>>,
    /// Identifica esta tentativa, para ignorar trabalhos substituídos.
    generation: u64,
    pc: Option<Arc<RTCPeerConnection>>,
    /// Tarefas `read_feedback` desta tentativa; param quando o peer é descartado.
    feedback: Vec<tokio::task::JoinHandle<()>>,
    video: Option<PeerVideo>,
    /// Candidatos que chegaram antes da resposta.
    pending: Vec<RTCIceCandidateInit>,
    /// Candidatos locais até o envio da oferta desta tentativa.
    ice_before_offer: Option<Vec<Value>>,
    /// Identidade ICE da resposta aceita para esta tentativa BUNDLE.
    viewer_ufrag: Option<String>,
    answered: bool,
    reports: Arc<Mutex<Reports>>,
    /// Relays que este espectador anunciou nesta tentativa.
    relays: HashSet<SocketAddr>,
}

#[derive(Clone)]
struct OutboundVideo {
    data: Bytes,
    time: Duration,
    keyframe: bool,
    epoch: u64,
    starts_main_trial: bool,
    light_generation: Option<u64>,
    bitrate_kbps: u32,
}

#[derive(Default)]
struct CopyMetrics {
    writes: Mutex<WriteWindow>,
    audio_packets: AtomicU64,
    failures: AtomicU64,
    rtcp: AtomicU64,
    switches: AtomicU64,
    expired: AtomicU64,
}

// Ok(()) da API de amostras não confirma emissão de RTP. Excluir pausas
// observadas e medir apenas a volta da taxa nominal aceita pela API.
#[derive(Default)]
struct WriteWindow {
    bytes: [u64; 2],
    rate: [u32; 2],
    deadline: Option<Instant>,
    outcome: Option<&'static str>,
    previous_main: u32,
    before_cut: Option<u32>,
    recovery: Option<(Instant, u32)>,
    api_rate_return_ms: Option<u128>,
}

impl WriteWindow {
    fn api_accepted(&mut self, profile: usize, size: usize, rate: u32, now: Instant) {
        self.bytes[profile] += size as u64;
        self.rate[profile] = rate;
        if profile == 0
            && let Some((since, goal)) = self.recovery
            && rate >= goal
        {
            self.api_rate_return_ms = Some(now.saturating_duration_since(since).as_millis());
            self.recovery = None;
        }
    }

    fn sample(
        &mut self,
        copy: &mut CopyWindow,
        now: Instant,
        probing: bool,
        deadline: Option<Instant>,
    ) {
        copy.api_bytes = std::mem::take(&mut self.bytes);
        copy.api_frame_kbps = std::mem::take(&mut self.rate);
        copy.loan_left_ms = deadline.map(|end| end.saturating_duration_since(now).as_millis());
        copy.probe = self.outcome.take().unwrap_or(match (deadline, self.deadline) {
            (Some(_), _) if copy.loan_kbps > 0 => "active",
            (Some(_), _) => "qualified",
            (None, Some(_)) => "cancelled",
            _ => "none",
        });
        self.deadline = deadline;
        let main = if copy.target == Some(0) && !copy.paused { copy.ceiling_kbps } else { 0 };
        if main == 0 || probing || self.recovery.is_some_and(|(_, goal)| main < goal) {
            self.recovery = None;
        }
        if main == 0 {
            self.before_cut = None;
        } else if probing && main < self.previous_main {
            self.before_cut.get_or_insert(self.previous_main);
        } else if !probing
            && let Some(goal) = self.before_cut.take()
            && main >= goal
        {
            self.recovery = Some((now, goal));
        }
        self.previous_main = main;
        copy.awaiting_api_rate = self.recovery.is_some();
        copy.api_rate_return_ms = self.api_rate_return_ms.take();
    }
}

impl CopyMetrics {
    fn sample(
        &self,
        v: &PeerVideo,
        mut copy: CopyWindow,
        now: Instant,
        probing: bool,
    ) -> CopyWindow {
        let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
        let data = v.live.is_some() && v.lab.active_rate() > 0;
        copy.paused = v.paused && !data;
        copy.reserved_kbps = v.lab.active_rate() + v.charged_kbps();
        copy.profile = if data { VideoProfile::Main } else { v.profile }.index();
        copy.pending = v.pending.map(|(p, _)| p.index());
        copy.audio_packets = take(&self.audio_packets);
        copy.switches = take(&self.switches);
        copy.expired = take(&self.expired);
        copy.failures = take(&self.failures);
        copy.rtcp = take(&self.rtcp);
        let deadline = v.loan_until.filter(|_| probing && (copy.loan_kbps > 0 || v.proof > 0));
        self.writes.lock().unwrap().sample(&mut copy, now, probing, deadline);
        copy
    }
}

use rtc_h264::ReceiverCaps;

#[derive(Default)]
struct Binding {
    paused: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    codec: Option<RTCRtpCodecParameters>,
    caps: Option<ReceiverCaps>,
    negotiation: Option<(String, String)>,
    revision: u64,
}

impl Binding {
    fn set_codec(&mut self, codec: Option<RTCRtpCodecParameters>) {
        self.codec = codec;
        self.validate();
    }

    fn validate(&mut self) {
        self.revision += 1;
        self.caps = None;
        // Bind e resposta podem chegar em qualquer ordem.
        if let (Some(codec), Some((offer, answer))) = (&self.codec, &self.negotiation) {
            self.caps = ReceiverCaps::bound(offer, answer, codec);
            if self.caps.is_none() {
                log::warn!("vídeo bloqueado: vínculo H.264 incompatível");
            }
        }
    }
}

struct VideoTrack {
    inner: Arc<TrackLocalStaticSample>,
    binding: Arc<Mutex<Binding>>,
}

#[async_trait::async_trait]
impl TrackLocal for VideoTrack {
    async fn bind(&self, t: &TrackLocalContext) -> webrtc::error::Result<RTCRtpCodecParameters> {
        self.binding.lock().unwrap().set_codec(None);
        let codec = self.inner.bind(t).await?;
        let mut binding = self.binding.lock().unwrap();
        let paused = t.paused();
        binding.paused = Some(Arc::new(move || paused.load(Ordering::Acquire)));
        binding.set_codec(Some(codec.clone()));
        Ok(codec)
    }
    async fn unbind(&self, t: &TrackLocalContext) -> webrtc::error::Result<()> {
        self.binding.lock().unwrap().set_codec(None);
        self.inner.unbind(t).await
    }
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn rid(&self) -> Option<&str> {
        self.inner.rid()
    }
    fn stream_id(&self) -> &str {
        self.inner.stream_id()
    }
    fn kind(&self) -> RTPCodecType {
        self.inner.kind()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stream {
    format: (u32, u32, u32),
    sps: [u8; 3],
    generation: Option<u64>,
}

#[derive(Default)]
struct Router {
    streams: [Option<Stream>; 2],
    #[cfg(test)]
    rejected_sps: Option<[u8; 3]>,
}
impl Router {
    fn compatible(&self, p: VideoProfile, caps: &ReceiverCaps) -> bool {
        self.streams[p.index()].is_some_and(|s| {
            #[cfg(test)]
            if self.rejected_sps == Some(s.sps) {
                return false;
            }
            let (w, h, fps) = s.format;
            caps.accepts(s.sps, w, h, fps)
        })
    }
    fn eligible_profile(
        &self,
        caps: &ReceiverCaps,
        relay: bool,
        main_kbps: u32,
        light_ready: bool,
    ) -> Option<VideoProfile> {
        use VideoProfile::*;
        if self.compatible(Main, caps) && (!relay || main_kbps <= RELAY_CEILING_KBPS) {
            Some(Main)
        } else if light_ready && self.compatible(Light, caps) {
            Some(Light)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
struct QueuedPromotion {
    time: Duration,
    loan_until: Option<Instant>,
    light_generation: u64,
    required: u32,
    missed_main: bool,
}

struct PeerVideo {
    #[cfg(test)]
    t7_route: Option<fhd_lab::Route>,
    live: Option<fhd_lab::Live>,
    fhd: Option<Arc<fhd_lab::Channels>>,
    lab: fhd_lab::Switch,
    binding: Arc<Mutex<Binding>>,
    revision: u64,
    router: Router,
    selected: Option<bool>,
    reserved: u32,
    committed: u32,
    in_flight: u32,
    paused: bool,
    incompatible: bool,
    light_unavailable: bool,
    idle_veto: Option<u64>,
    metrics: Option<Arc<CopyMetrics>>,
    queue: mpsc::Sender<OutboundVideo>,
    needs_keyframe: bool,
    last_recovery: [Option<Instant>; 2],
    profile: VideoProfile,
    pending: Option<(VideoProfile, Instant)>,
    evidence: Evidence,
    retry: Retry,
    prefer_light: bool,
    negative_until: Option<Instant>,
    grant: [u32; 2],
    proof: u32,
    queued_promotion: Option<QueuedPromotion>,
    loan_until: Option<Instant>,
    protected: bool,
    last_queued: Option<Duration>,
    last_started: Option<Duration>,
    // O primeiro delta na taxa menor ainda depende dos quadros na fila.
    draining_main: Option<(Duration, u32)>,
    // Primeiro quadro da cadeia atual. A fila tem tempos estritamente crescentes.
    chain_since: Duration,
    full_in_window: bool,

    main_trial_until: Option<Instant>,
    /// Início da permanência atual no principal; uma troca ou pausa a recomeça.
    main_since: Option<Instant>,
    /// Início do tempo seguido no leve sem sinal ruim.
    light_since: Option<Instant>,
    spare_trial: bool,
    epoch: Arc<AtomicU64>,
    pending_relay: bool,
    promotion_ceiling: u32,
    awaiting_main_trial: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum VideoRoute {
    Ignored,
    Sent,
    Switched,
    WaitingForWrite,
    Recover,
}

impl PeerVideo {
    fn record_probe_end(&self, deadline: Option<Instant>, now: Instant) {
        if let Some(end) = deadline
            && let Some(m) = &self.metrics
        {
            m.writes.lock().unwrap().outcome.get_or_insert(if now >= end {
                "expired"
            } else {
                "cancelled"
            });
        }
    }

    fn expire_loan(&mut self, now: Instant) {
        if let Some(end) = self.loan_until.filter(|&end| now >= end) {
            self.record_probe_end(Some(end), now);
            self.loan_until = None;
            self.pause_video();
            self.proof = 0;
            if self.profile == VideoProfile::Light {
                self.prefer_light = true;
                self.evidence.promotion_failed(end);
            }
        }
    }

    fn charged_kbps(&self) -> u32 {
        self.reserved
            .max(self.committed)
            .max(self.in_flight)
            .max(self.lab.return_kbps)
            .max(self.draining_main.map_or(0, |(_, rate)| rate))
    }

    fn lower_reservation(&mut self, frame: &OutboundVideo) {
        if self.profile == VideoProfile::Main
            && !frame.keyframe
            && !self.needs_keyframe
            && frame.bitrate_kbps < self.reserved
            && let Some(last) = self.last_queued
            && self.last_started.is_none_or(|time| time < last)
        {
            let previous = self.draining_main.map_or(0, |(_, rate)| rate);
            self.draining_main = Some((last, previous.max(self.reserved)));
        }
        self.reserved = self.reserved.min(frame.bitrate_kbps);
        if self.profile == VideoProfile::Main {
            self.grant[0] = self.grant[0].min(self.reserved.max(self.promotion_ceiling));
        }
    }

    fn pause_video(&mut self) {
        if !self.paused {
            self.invalidate();
            self.paused = true;
            self.evidence.clear_samples(self.profile);
        }
        self.committed = 0;
        self.grant = [0; 2];
        self.protected = false;
        self.pending = None;
        self.main_trial_until = None;
        self.spare_trial = false;
        self.awaiting_main_trial = false;
        self.light_since = None;

        self.full_in_window = false;
    }

    fn resume_video(&mut self, target: VideoProfile) {
        if self.paused {
            self.paused = false;
            self.profile = target;
            self.evidence.clear_samples(self.profile);
            if target == VideoProfile::Main {
                self.prefer_light = false;
            }
        }
    }

    fn valid_at(&self, p: VideoProfile, now: Instant, reports: &Mutex<Reports>) -> bool {
        if p == VideoProfile::Light {
            return self.loan_until.is_none_or(|end| {
                now < end
                    && self.selected == Some(false)
                    && !self.incompatible
                    && self.router.streams[0].is_some()
            });
        }
        if self.proof == 0 {
            if self.spare_trial && self.profile == VideoProfile::Light {
                let r = reports.lock().unwrap_or_else(|e| e.into_inner());
                return !self.full_in_window
                    && r.fresh_loss.is_none_or(|(loss, _)| loss < crate::bitrate::HOLD_LOSS)
                    && !self.live.as_ref().is_some_and(|live| live.economy);
            }
            return true;
        }
        let r = reports.lock().unwrap_or_else(|e| e.into_inner());
        self.proof_valid(now, &r)
    }

    fn proof_valid(&self, now: Instant, r: &Reports) -> bool {
        self.selected == Some(false)
            && self.evidence.qualified(now, self.proof)
            && !self.full_in_window
            && r.fresh_loss.is_none_or(|(loss, _)| loss < 0.02)
            && r.light_drop.is_none()
            && r.estimates.iter().flatten().all(|&(v, _)| v >= self.proof)
    }

    fn sync_binding(&mut self) -> bool {
        let (revision, valid) = {
            let b = self.binding.lock().unwrap();
            (b.revision, b.caps.is_some())
        };
        if self.revision != revision {
            let selected = self.selected;
            self.reset_transport();
            self.selected = selected;
            self.revision = revision;
        }
        valid
    }

    fn bound(&self) -> bool {
        let b = self.binding.lock().unwrap();
        b.revision == self.revision && b.caps.is_some()
    }

    fn active(&self, light_generation: &AtomicU64) -> bool {
        !self.paused
            && self.reserved > 0
            && !self.needs_keyframe
            && !self.queue.is_closed()
            && self.bound()
            && self.router.streams[self.profile.index()].is_some_and(|s| {
                s.generation.is_none_or(|g| g == light_generation.load(Ordering::Acquire))
            })
    }

    // O IDR do principal ainda pode estar a caminho enquanto o RTP toca.
    // A reserva para voltar ao leve não comprova que ele esteja sendo enviado.
    fn data_delivery(&self, light_generation: &AtomicU64) -> Option<(VideoProfile, bool)> {
        let light = self.profile == VideoProfile::Light
            && self.active(light_generation)
            && self.lab.light_epoch == Some(self.epoch.load(Ordering::Acquire))
            && self.binding.lock().unwrap().paused.as_ref().is_some_and(|paused| !paused());
        if self.lab.key_sent {
            Some((VideoProfile::Main, light))
        } else {
            light.then_some((VideoProfile::Light, false))
        }
    }

    fn delivered(&self, light_generation: &AtomicU64) -> Option<(VideoProfile, bool)> {
        if self.live.is_some() && self.lab.active_rate() > 0 {
            self.data_delivery(light_generation)
        } else {
            self.active(light_generation).then_some((self.profile, false))
        }
    }

    fn can_request(&self, p: VideoProfile) -> bool {
        if p == VideoProfile::Light && self.light_unavailable {
            return false;
        }
        self.supports(p)
    }

    fn supports(&self, p: VideoProfile) -> bool {
        if p == VideoProfile::Light && self.idle_veto.is_some() {
            return false;
        }
        let b = self.binding.lock().unwrap();
        b.revision == self.revision
            && b.caps.as_ref().is_some_and(|caps| {
                self.router.streams[p.index()].is_none() || self.router.compatible(p, caps)
            })
    }

    fn sync_light_generation(&mut self, generation: u64, idle_generation: u64) {
        let light = VideoProfile::Light;
        if self.idle_veto != Some(generation) {
            self.idle_veto = None;
        }
        if let Some(stream) = self.router.streams[light.index()]
            && stream.generation != Some(generation)
        {
            // Não deixar o desligamento por ociosidade reabrir sozinho um
            // perfil rejeitado. Outro receptor ainda pode produzir novo SPS.
            if generation == idle_generation
                && stream.generation == generation.checked_sub(1)
                && !self.supports(light)
            {
                self.idle_veto = Some(generation);
            }
            self.router.streams[light.index()] = None;
            if self.profile == light {
                self.invalidate();
                self.evidence.clear_samples(light);
                self.pending = None;
                self.committed = 0;
            }
        }
    }

    fn lose_chain(&mut self) {
        self.needs_keyframe = true;
        self.draining_main = None;
    }

    fn invalidate(&mut self) {
        if self.queued_promotion.take().is_some() {
            self.committed = 0;
            self.pending = None;
            self.proof = 0;
        }
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.lose_chain();
        self.reserved = 0;
    }

    fn select(&mut self, route: Option<bool>) {
        if route != Some(false)
            && let Some(live) = &mut self.live
        {
            if self.selected == Some(false) {
                live.invalidate();
            }
            self.lab.cancel("route");
        }
        #[cfg(test)]
        if route == Some(true) {
            self.revoke_t7();
        }
        #[cfg(test)]
        if route != Some(false) && !self.t7_route.as_ref().is_some_and(|r| r.proven_prflx()) {
            self.lab.cancel("route");
        }
        if self.selected != route {
            if self.selected.is_some() || self.reserved > RELAY_CEILING_KBPS {
                self.invalidate();
            }
            self.protected = false;
            self.committed = 0;
            self.selected = route;
        }
    }

    fn authorize(
        &mut self,
        p: VideoProfile,
        frame: &OutboundVideo,
        format: Option<(u32, u32, u32)>,
        sets: Option<[u8; 3]>,
        changed: bool,
        available: u32,
    ) -> bool {
        if self.light_unavailable && p == VideoProfile::Light {
            return false;
        }
        if p == VideoProfile::Light && changed && sets.is_some() {
            self.idle_veto = None;
        }
        let stream = &mut self.router.streams[p.index()];
        let old = *stream;
        if changed {
            *stream = format.zip(sets).map(|(format, sps)| Stream {
                format,
                sps,
                generation: frame.light_generation,
            });
        } else if old
            .is_some_and(|s| Some(s.format) != format || s.generation != frame.light_generation)
        {
            *stream = None;
        }
        let reset = old != *stream;
        if reset && p == self.profile {
            self.invalidate();
        }
        let binding = self.binding.lock().unwrap();
        if binding.revision != self.revision {
            return false;
        }
        let Some(caps) = &binding.caps else { return false };
        let relay = self.selected.unwrap_or(true);
        let compatible = self.router.compatible(p, caps);
        if p == VideoProfile::Main && changed && frame.keyframe && sets.is_some() {
            if !compatible && !self.incompatible {
                log::warn!("principal incompatível: aguardando vídeo leve compatível");
            }
            self.incompatible = !compatible;
            if self.incompatible && self.pending.is_some_and(|(p, _)| p == VideoProfile::Main) {
                self.pending = None;
            }
        }
        // Uma decisão de saúde pode manter o leve mesmo com principal compatível.
        let light_ready = p == VideoProfile::Light
            && (crate::bitrate::LIGHT_START_KBPS..=crate::bitrate::LIGHT_CEILING_KBPS)
                .contains(&frame.bitrate_kbps);
        let preferred = self.router.eligible_profile(caps, relay, frame.bitrate_kbps, light_ready);
        let eligible = preferred == Some(p) || (light_ready && compatible);
        drop(binding);
        if self.paused {
            return false;
        }
        if !eligible
            || frame.bitrate_kbps < crate::bitrate::FLOOR_KBPS
            || frame.bitrate_kbps > available
        {
            if self.profile == p && !self.needs_keyframe {
                self.invalidate();
            }
            return false;
        }
        true
    }
    fn new(queue: mpsc::Sender<OutboundVideo>) -> Self {
        Self {
            binding: Default::default(),
            revision: 0,
            router: Default::default(),
            selected: None,
            reserved: 0,
            committed: 0,
            in_flight: 0,
            paused: false,
            incompatible: false,
            light_unavailable: false,
            idle_veto: None,
            queue,
            metrics: None,
            needs_keyframe: true,
            last_recovery: [None; 2],
            profile: VideoProfile::Main,
            pending: None,
            evidence: Evidence::new(VideoProfile::Main),
            retry: Retry::default(),
            prefer_light: false,
            negative_until: None,
            grant: [0; 2],
            proof: 0,
            queued_promotion: None,
            loan_until: None,
            protected: false,
            last_queued: None,
            last_started: None,
            draining_main: None,
            chain_since: Duration::ZERO,
            full_in_window: false,

            main_trial_until: None,
            main_since: None,
            light_since: None,
            spare_trial: false,
            epoch: Arc::default(),
            pending_relay: false,
            promotion_ceiling: UPLOAD_BUDGET_KBPS,
            awaiting_main_trial: false,
            live: None,
            fhd: None,
            #[cfg(test)]
            t7_route: None,
            lab: Default::default(),
        }
    }

    fn request_recovery(&mut self, profile: VideoProfile, now: Instant) -> bool {
        let needed = if profile == self.profile {
            self.needs_keyframe
        } else {
            self.pending.is_some_and(|(target, until)| target == profile && now < until)
        };
        let last = &mut self.last_recovery[profile.index()];
        if self.paused
            || !needed
            || self.queue.capacity() == 0
            || self.queue.is_closed()
            || last.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(500))
        {
            return false;
        }
        *last = Some(now);
        true
    }

    fn enqueue(&mut self, frame: &OutboundVideo) -> bool {
        if self.needs_keyframe && !frame.keyframe {
            self.full_in_window |= self.queue.capacity() == 0;
            return false;
        }
        if self.last_queued.is_some_and(|last| frame.time <= last) {
            self.lose_chain();
            return false;
        }
        let mut frame = frame.clone();
        frame.epoch = self.epoch.load(Ordering::Relaxed);
        let time = frame.time;
        let keyframe = frame.keyframe;
        let result = self.queue.try_send(frame);
        self.full_in_window |= matches!(result, Err(mpsc::error::TrySendError::Full(_)));
        if result.is_err() {
            self.lose_chain();
            return false;
        }
        self.last_queued = Some(time);
        // Uma falha tardia de antes deste IDR já não afeta os próximos deltas.
        if keyframe {
            self.chain_since = time;
            self.draining_main = None;
            self.needs_keyframe = false;
        }
        true
    }

    fn expire_switch(&mut self, now: Instant) -> bool {
        if let Some((target, deadline)) = self.pending
            && now >= deadline
        {
            self.pending = None;
            self.committed = 0;
            // Reinicia a sequência individual sem apagar a pressão da janela agregada.
            if let Some(m) = &self.metrics {
                m.expired.fetch_add(1, Ordering::Relaxed);
            }

            if target == VideoProfile::Main {
                if self.queued_promotion.is_some() {
                    self.invalidate();
                }
                self.proof = 0;
                self.prefer_light = true;
                self.evidence.promotion_failed(deadline);
            } else {
                self.evidence.clear_samples(self.profile);
            }
            log::info!("troca de vídeo para {target:?} expirou; mantido {:?}", self.profile);
            return true;
        }
        false
    }

    fn route(&mut self, profile: VideoProfile, frame: &OutboundVideo, now: Instant) -> VideoRoute {
        if self.paused {
            return VideoRoute::Ignored;
        }
        self.expire_switch(now);
        if self.queued_promotion.is_some() {
            return VideoRoute::Ignored;
        }
        if profile == self.profile {
            let mut frame = frame.clone();
            frame.starts_main_trial = frame.keyframe && self.awaiting_main_trial;
            return if self.enqueue(&frame) { VideoRoute::Sent } else { VideoRoute::Recover };
        }
        if self.pending.map(|(target, _)| target) != Some(profile) || !frame.keyframe {
            return VideoRoute::Ignored;
        }
        if profile == VideoProfile::Main
            && (frame.bitrate_kbps > self.promotion_ceiling
                || (self.pending_relay && frame.bitrate_kbps > RELAY_CEILING_KBPS))
        {
            return VideoRoute::Recover;
        }
        // Um quadro antigo ou uma fila cheia não efetivam a troca.
        if self.last_queued.is_some_and(|last| frame.time <= last) {
            return VideoRoute::Recover;
        }
        // Perder o candidato não quebra a cadeia de referências do perfil ativo.
        let mut frame = frame.clone();
        frame.starts_main_trial = profile == VideoProfile::Main;
        frame.epoch = self.epoch.load(Ordering::Relaxed);
        let time = frame.time;
        let rate = frame.bitrate_kbps;
        let promotion = if profile == VideoProfile::Main && self.proof > 0 {
            let Some(light_generation) = self.router.streams[1].and_then(|s| s.generation) else {
                return VideoRoute::Ignored;
            };
            Some(QueuedPromotion {
                time,
                loan_until: self.loan_until,
                light_generation,
                required: self.proof,
                missed_main: false,
            })
        } else {
            None
        };
        if self.queue.try_send(frame).is_err() {
            return VideoRoute::Recover;
        }
        self.last_queued = Some(time);
        if let Some(promotion) = promotion {
            // Ainda é Light: manter evidência e relatórios até o escritor
            // validar este IDR. Cobrar o maior custo, sem duas reservas.
            self.queued_promotion = Some(promotion);
            self.committed = rate;
            return VideoRoute::WaitingForWrite;
        }
        self.finish_switch(profile, time, now);
        VideoRoute::Switched
    }

    fn finish_switch(&mut self, profile: VideoProfile, time: Duration, now: Instant) {
        // A troca só vale após aceitar o IDR. Preserve a época e a ordem RTP
        // da fila, mas não deixe resultados anteriores afetarem o novo perfil.
        self.chain_since = time;
        self.draining_main = None;
        self.needs_keyframe = false;
        self.profile = profile;
        self.protected = false;
        self.proof = 0;
        if profile == VideoProfile::Main {
            self.loan_until = None;
            self.prefer_light = false;
        }

        self.pending = None;
        self.evidence.clear_samples(self.profile);
        self.full_in_window = false;
        self.awaiting_main_trial = profile == VideoProfile::Main;
        // Garante uma janela limitada mesmo que o primeiro IDR não chegue ao socket.
        self.main_trial_until =
            (profile == VideoProfile::Main).then_some(now + Duration::from_secs(5));
        self.main_since = (profile == VideoProfile::Main).then_some(now);
        self.queued_promotion = None;
    }

    fn reset_transport(&mut self) {
        if let Some(live) = &mut self.live {
            live.invalidate();
        }
        self.lab.cancel("transport");
        self.queued_promotion = None;
        self.committed = 0;
        self.idle_veto = None;
        self.incompatible = false;
        self.selected = None;
        self.reserved = 0;
        self.router = Router::default();
        self.last_recovery = [None; 2];

        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.lose_chain();
        self.pending = None;
        self.main_trial_until = None;
        self.spare_trial = false;
        self.awaiting_main_trial = false;
        self.full_in_window = false;
        self.evidence.clear_samples(self.profile);
        self.grant = [0; 2];
        self.protected = false;
        self.proof = 0;
        self.loan_until = None;
    }
}

/// Geração única do receptor, perfil efetivo e rota selecionada; sem reservas.
pub(crate) type AudienceEntry = (u64, usize, Option<bool>);

/// A amostra de 1 s já está ordenada. Não copiar nem ordenar os peers a cada 100 ms.
pub(crate) fn same_audience(
    expected: &[AudienceEntry],
    current: impl Iterator<Item = AudienceEntry>,
) -> bool {
    let mut count = 0;
    let mut same = true;
    for entry in current {
        count += 1;
        same &= expected.binary_search(&entry).is_ok();
    }
    same && count == expected.len()
}

pub(crate) struct QualityFeedback {
    pub charged_kbps: u32,
    pub audience: Vec<AudienceEntry>,
    /// Gerações que recebem um segundo fluxo sem outro espectador.
    pub parallel_light: Vec<u64>,
    pub copies: Vec<crate::diagnostics::CopyWindow>,
    pub profiles: [Feedback; 2],
    pub ceilings: [u32; 2],
    pub wants_light: bool,
    /// Demanda legítima mesmo durante a espera pelo segundo encoder.
    pub light_demand: bool,
}

type AudioItem = ((Bytes, Duration), Option<Instant>);

struct AudioTrack {
    metrics: Option<Arc<CopyMetrics>>,
    rtp: Arc<TrackLocalStaticRTP>,
    origin: u32,
    // A posse dura até o futuro anterior (inclusive a escrita) ser destruído.
    sequence: tokio::sync::Mutex<u16>,
}

impl AudioTrack {
    fn new(metrics: Option<Arc<CopyMetrics>>) -> Self {
        Self {
            metrics,
            rtp: Arc::new(TrackLocalStaticRTP::new(
                opus_capability(),
                "audio".into(),
                "keep".into(),
            )),
            origin: rand::random(),
            sequence: tokio::sync::Mutex::new(rand::random()),
        }
    }
}

struct PeerAudio {
    tx: mpsc::Sender<AudioItem>,
    writer: tokio::task::JoinHandle<()>,
}

impl Drop for PeerAudio {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

impl PeerAudio {
    fn new(
        track: Arc<AudioTrack>,
        probe: Option<Arc<AudioProbe>>,
        faults: Arc<AudioFaults>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<AudioItem>(5);
        let writer = tokio::spawn(async move {
            // Espera só nesta tarefa, antes de retirar e conferir a idade do bloco.
            let mut sequence = track.sequence.lock().await;
            // Sem DTX: só o início/reinício do escritor começa atividade.
            // Lacunas na linha do mixer podem ser descartes da fila.
            let mut start = true;
            consume_audio_queue(rx, probe, &faults, Some(FRAME_DURATION), |(data, at)| {
                let track = &track;
                // Opus: um pacote por bloco. Timestamp absoluto na linha do mixer,
                // independente de onde a escrita anterior foi cancelada.
                let ticks = (at.as_millis() * u128::from(crate::audio::SAMPLE_RATE) / 1000) as u32;
                *sequence = sequence.wrapping_add(1);
                let packet = webrtc::rtp::packet::Packet {
                    header: webrtc::rtp::header::Header {
                        version: 2,
                        marker: std::mem::take(&mut start),
                        sequence_number: *sequence,
                        timestamp: track.origin.wrapping_add(ticks),
                        ..Default::default()
                    },
                    payload: data,
                };
                async move {
                    let ext =
                        HeaderExtension::AbsSendTime(AbsSendTimeExtension::new(SystemTime::now()));
                    let result = track.rtp.write_rtp_with_extensions(&packet, &[ext]).await;
                    if matches!(result,Ok(n) if n > 0)
                        && let Some(m) = &track.metrics
                    {
                        m.audio_packets.fetch_add(1, Ordering::Relaxed);
                    }
                    result.is_ok()
                }
            })
            .await;
        });
        Self { tx, writer }
    }

    fn try_enqueue(&self, packet: Bytes, captured_at: Duration, queued: Instant) -> bool {
        self.tx.try_send(((packet, captured_at), Some(queued))).is_ok()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        for task in self.feedback.drain(..) {
            task.abort();
        }
    }
}

/// Garante que tarefas ainda sem dono parem se a conexão falhar antes de elas serem
/// entregues ao `Peer`.
struct FeedbackTasks(Vec<tokio::task::JoinHandle<()>>);

impl Drop for FeedbackTasks {
    fn drop(&mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

/// A resposta do espectador precisa ser, de fato, uma resposta.
fn is_answer(description: &RTCSessionDescription) -> bool {
    description.sdp_type == RTCSdpType::Answer
}

fn answer_accepts_video(sdp: &str) -> bool {
    let mut media = sdp.lines().map(str::trim).skip_while(|line| !line.starts_with("m=video "));
    let Some(video) = media.next() else { return false };
    let mut fields = video.split_ascii_whitespace();
    let _ = fields.next();
    let enabled = fields.next().is_some_and(|port| port != "0")
        && fields.skip(1).any(|payload| payload.parse() == Ok(VIDEO_PAYLOAD_TYPE));
    enabled
        && !media
            .take_while(|line| !line.starts_with("m="))
            .any(|line| matches!(line, "a=inactive" | "a=sendonly"))
}

impl Peer {
    // Sob a trava da sala, antes de retirar esta geração. O escritor de
    // dados e a sonda podem estar esperando espaço fora de `feedback`.
    // As reservas em voo continuam com seus donos até a drenagem.
    fn retire_delivery(&mut self) {
        if let Some(video) = &mut self.video {
            video.reset_transport();
        }
    }

    fn connected(&self) -> bool {
        self.answered
            && self
                .pc
                .as_ref()
                .is_some_and(|pc| pc.connection_state() == RTCPeerConnectionState::Connected)
    }

    fn accept_candidate(&mut self, candidate: &RTCIceCandidateInit) -> bool {
        if !matches_ice_generation(
            &candidate.candidate,
            candidate.username_fragment.as_deref(),
            self.viewer_ufrag.as_deref(),
        ) {
            return false;
        }
        self.note_candidate(&candidate.candidate);
        true
    }

    /// Guarda o endereço de um candidato, se for de relay.
    fn note_candidate(&mut self, line: &str) {
        if self.relays.len() < MAX_RELAYS
            && let Some(address) = relay_address(line)
        {
            self.relays.insert(address);
        }
    }
}

/// O endereço de um candidato "relay", na linha enviada pela sala ou na do SDP.
fn relay_address(line: &str) -> Option<SocketAddr> {
    // candidate:<base> <componente> <protocolo> <prioridade> <endereço> <porta> typ <tipo>
    let fields: Vec<&str> = line.trim_start_matches("a=").split_ascii_whitespace().collect();
    if fields.get(6..8) != Some(&["typ", "relay"][..]) || !fields[0].starts_with("candidate:") {
        return None;
    }
    Some(SocketAddr::new(fields[4].parse().ok()?, fields[5].parse().ok()?))
}

/// Se o par ICE em uso passa por um relay TURN, de um lado ou do outro. Vale o par
/// escolhido: relays apenas oferecidos não contam.
fn through_relay(pair: &RTCIceCandidatePair, announced: &HashSet<SocketAddr>) -> Option<bool> {
    let relay = RTCIceCandidateType::Relay;
    if pair.local.typ == relay || pair.remote.typ == relay {
        return Some(true);
    }
    // O pacote de um relay pode chegar antes do candidato dele. O par fica então com um
    // endereço "peer reflexive", igual ao anunciado depois.
    if pair.remote.typ != RTCIceCandidateType::Prflx {
        return [&pair.local, &pair.remote]
            .iter()
            .all(|c| matches!(c.typ, RTCIceCandidateType::Host | RTCIceCandidateType::Srflx))
            .then_some(false);
    }
    let ip = pair.remote.address.parse().ok()?;
    announced.contains(&SocketAddr::new(ip, pair.remote.port)).then_some(true)
}

/// Se alguma das rotas em uso passa por um relay.
#[cfg(test)]
fn any_through_relay<'a>(
    routes: impl IntoIterator<Item = &'a (RTCIceCandidatePair, HashSet<SocketAddr>)>,
) -> bool {
    routes.into_iter().any(|(pair, announced)| through_relay(pair, announced) == Some(true))
}

#[derive(Default)]
pub(crate) struct MediaTotals<T = u64> {
    pub bytes: [T; 2],
    pub idr: [T; 2],
    pub accepted: [T; 2],
}

/// Oferta do encoder compartilhado, antes da multiplicação por destinatário.
#[derive(Default)]
struct LightOffer {
    since: Option<Instant>,
    generation: u64,
    frames: VecDeque<(Instant, u64)>,
}

impl LightOffer {
    fn record(&mut self, generation: u64, at: Instant, bytes: usize) {
        if generation != self.generation {
            self.generation = generation;
            self.frames.clear();
        }
        // 5 s a 30 fps cabem com folga. Em excesso, atribuir os bytes
        // mais antigos ao instante seguinte, nunca a um anterior.
        if self.frames.len() == 256 {
            let (_, oldest) = self.frames.pop_front().unwrap();
            self.frames[0].1 = self.frames[0].1.saturating_add(oldest);
        }
        self.frames.push_back((at, bytes as u64));
    }

    fn take_window(&mut self, generation: u64, now: Instant) -> impl Fn(Instant) -> u32 + use<> {
        let since = self.since.replace(now).unwrap_or(now);
        let elapsed = now.saturating_duration_since(since);
        let valid = generation == self.generation && !elapsed.is_zero() && elapsed <= FEEDBACK_TTL;
        // Um quadro pode entrar depois de capturar `now`, antes de obter a trava.
        let count = self.frames.partition_point(|&(at, _)| at <= now);
        let mut prefixes = Vec::with_capacity(count);
        let mut total = 0u64;
        for (at, bytes) in self.frames.drain(..count) {
            if valid && at >= since && bytes > 0 {
                total = total.saturating_add(bytes);
                prefixes.push((at, total));
            }
        }
        move |at| {
            let end = prefixes.partition_point(|&(time, _)| time <= at);
            let Some(&(last, bytes)) = prefixes[..end].last() else { return 0 };
            // Medir bytes e tempo até o RTCP. Sem dois instantes distintos,
            // diluir o IDR isolado no ciclo, mesmo se ele chegou em `since`.
            let span = if last == prefixes[0].0 { elapsed } else { at.min(now) - since };
            let kbps = u128::from(bytes) * 8_000_000 / span.as_nanos();
            kbps.min(u128::from(u32::MAX)) as u32
        }
    }
}

/// Oferta recente do principal, para reconhecer um pico de quem transmite.
#[derive(Default)]
struct MainOffer(VecDeque<(Instant, u64)>);

impl MainOffer {
    const SECOND: Duration = Duration::from_secs(1);

    fn record(&mut self, at: Instant, bytes: usize) {
        // O RTCP pode ser avaliado até `FEEDBACK_TTL` depois de chegar.
        let oldest = FEEDBACK_TTL + 2 * Self::SECOND;
        while self.0.front().is_some_and(|&(t, _)| at.saturating_duration_since(t) > oldest) {
            self.0.pop_front();
        }
        self.0.push_back((at, bytes as u64));
    }

    /// Algum segundo entre os dois que antecedem `at` passou de 1,2 vez o teto. Vale o
    /// teto escolhido, não o alvo do momento: perder com a taxa já cortada é problema da
    /// rede de quem assiste.
    fn burst(&self, at: Instant, ceiling_kbps: u32) -> bool {
        let limit = u64::from(ceiling_kbps) * 1_000 / 8 * 12 / 10;
        let recent = |t: Instant| t <= at && at - t < 2 * Self::SECOND;
        let frames: Vec<_> = self.0.iter().filter(|&&(t, _)| recent(t)).collect();
        let (mut start, mut sum) = (0, 0);
        frames.iter().any(|&&(t, bytes)| {
            sum += bytes;
            while t - frames[start].0 >= Self::SECOND {
                sum -= frames[start].1;
                start += 1;
            }
            sum > limit
        })
    }
}

pub struct Host {
    adaptive_delivery: bool,
    #[cfg(test)]
    remote_lab: bool,
    #[cfg(test)]
    t7: bool,
    #[cfg(test)]
    fhd_viewer: Option<String>,
    probe: Mutex<RoomProbe>,
    #[cfg(any(test, feature = "capacity-probe"))]
    probe_kbps: Arc<AtomicU32>,
    #[cfg(any(test, feature = "capacity-probe"))]
    retired_probe: AtomicBool,
    light_rate: AtomicU32,
    light_offer: Mutex<LightOffer>,
    main_offer: Mutex<MainOffer>,
    pub(crate) source_pressure: Mutex<[f32; 2]>,
    metrics: Option<MediaTotals<AtomicU64>>,
    api: API,
    video_codec: RTCRtpCodecCapability,
    #[cfg(test)]
    gate: Arc<quality_test::Gate>,
    audio_probe: Option<Arc<AudioProbe>>,
    audio_faults: Arc<AudioFaults>,
    audio_clock: AtomicU64,
    server: Server,
    room_id: String,
    room_token: String,
    outgoing: mpsc::UnboundedSender<Value>,
    peers: Mutex<HashMap<String, Peer>>,
    // Lido e alterado somente sob a trava de peers. Inclui gerações já removidas.
    writing_kbps: AtomicU32,
    data_kbps: AtomicU32,
    common_kbps: AtomicU32,
    generations: AtomicU64,
    ice: tokio::sync::Mutex<IceCache>,
    /// Ligado quando alguém precisa de um quadro completo.
    keyframes: [Arc<AtomicBool>; 2],
    light_repair: Arc<crate::video::pipeline::LightRepair>,
    light_generation: Arc<AtomicU64>,
    idle_generation: Arc<AtomicU64>,
}

fn media_engine(video_codec: &RTCRtpCodecCapability) -> Result<(MediaEngine, Registry)> {
    let mut media = MediaEngine::default();
    media.register_codec(
        RTCRtpCodecParameters {
            capability: opus_capability(),
            payload_type: 111,
            ..Default::default()
        },
        RTPCodecType::Audio,
    )?;
    media.register_codec(
        RTCRtpCodecParameters {
            capability: video_codec.clone(),
            payload_type: VIDEO_PAYLOAD_TYPE,
            ..Default::default()
        },
        RTPCodecType::Video,
    )?;
    for kind in [RTPCodecType::Audio, RTPCodecType::Video] {
        media.register_header_extension(
            RTCRtpHeaderExtensionCapability { uri: ABS_SEND_TIME.to_owned() },
            kind,
            None,
        )?;
    }
    // Sem transport-cc de propósito: assim o navegador estima a banda e envia REMB.
    let registry = configure_rtcp_reports(configure_nack(Registry::new(), &mut media));
    Ok((media, registry))
}

async fn send_only(
    pc: &RTCPeerConnection,
    track: Arc<dyn TrackLocal + Send + Sync>,
) -> Result<Arc<RTCRtpSender>> {
    let transceiver = pc
        .add_transceiver_from_track(
            track,
            Some(RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Sendonly,
                send_encodings: Vec::new(),
            }),
        )
        .await?;
    Ok(transceiver.sender().await)
}

/// Uma publicação WHIP usa apenas o vídeo principal e o áudio do mixer.
/// Não há espectadores individuais, negociação de perfis ou canais de dados.
pub(crate) struct WhipMedia {
    video: Arc<TrackLocalStaticRTP>,
    audio: Arc<AudioTrack>,
    keyframe: Arc<AtomicBool>,
    reports: Arc<Mutex<Reports>>,
    max_send_ms: Arc<AtomicU64>,
    tasks: FeedbackTasks,
}

#[derive(Default)]
struct WhipRequests {
    pli: u32,
    fir: u32,
    loss: u32,
}

impl WhipMedia {
    pub(crate) fn prepare(keyframe: Arc<AtomicBool>) -> Result<(API, Self)> {
        let codec = h264_capability_for(H264_FMTP);
        let (media, registry) = media_engine(&codec)?;
        let api =
            APIBuilder::new().with_media_engine(media).with_interceptor_registry(registry).build();
        let tracks = Self {
            video: Arc::new(TrackLocalStaticRTP::new(codec, "video".into(), "keep".into())),
            audio: Arc::new(AudioTrack::new(None)),
            keyframe,
            reports: Arc::default(),
            max_send_ms: Arc::default(),
            tasks: FeedbackTasks(Vec::with_capacity(4)),
        };
        Ok((api, tracks))
    }

    pub(crate) async fn attach(&mut self, pc: &RTCPeerConnection) -> Result<()> {
        let video = self.video.clone() as Arc<dyn TrackLocal + Send + Sync>;
        for (track, is_video) in [(video, true), (self.audio.rtp.clone(), false)] {
            let sender = send_only(pc, track).await?;
            let params = sender.get_parameters().await;
            let encoding =
                params.encodings.first().ok_or_else(|| anyhow::anyhow!("trilha WHIP sem SSRC"))?;
            self.tasks.0.push(tokio::spawn(read_feedback(
                sender,
                self.reports.clone(),
                FeedbackTarget::whip(is_video, &self.keyframe, encoding.ssrc),
                None,
            )));
        }
        Ok(())
    }

    pub(crate) fn publish(
        &mut self,
        video_rx: mpsc::Receiver<VideoFrame>,
        mut audio_rx: mpsc::Receiver<(Vec<u8>, Duration, Instant)>,
        probe: Option<Arc<AudioProbe>>,
        faults: Arc<AudioFaults>,
    ) {
        self.tasks.0.push(tokio::spawn(rtc_whip::publish_video(
            self.video.clone(),
            self.keyframe.clone(),
            video_rx,
            self.max_send_ms.clone(),
        )));
        let audio = PeerAudio::new(self.audio.clone(), probe.clone(), faults.clone());
        self.tasks.0.push(tokio::spawn(async move {
            let mut flowing = false;
            while let Some((data, at, queued)) = audio_rx.recv().await {
                // Não despejar no escritor os blocos acumulados durante a negociação.
                // Eles também não contam como atraso: ainda não havia quem ouvisse.
                if queued.elapsed() >= FRAME_DURATION {
                    if flowing {
                        faults.late(1);
                    }
                    continue;
                }
                flowing = true;
                if !audio.try_enqueue(Bytes::from(data), at, queued) {
                    faults.late(1);
                    if let Some(p) = &probe {
                        p.observe(AudioStage::Queue, Duration::ZERO, true);
                    }
                }
            }
        }));
    }

    pub(crate) fn feedback(&self) -> Feedback {
        self.reports.lock().unwrap_or_else(|e| e.into_inner()).whip_feedback(Instant::now())
    }

    /// Contagem local, sem endereço da sala, identificadores ou conteúdo da captura.
    pub(crate) fn log_window(&self, drops: u64, kbps: u32, fps: u32) {
        let WhipRequests { pli, fir, loss } = std::mem::take(
            &mut self.reports.lock().unwrap_or_else(|e| e.into_inner()).whip_requests,
        );
        let peak = self.max_send_ms.swap(0, Ordering::Relaxed);
        log::info!(
            "VPS kbps={kbps} fps={fps} envio_max_ms={peak} descartes={drops} pli_recebidos={pli} fir_recebidos={fir} pedidos_por_perda_rr={loss}"
        );
    }
}

fn keyframe_sps(frame: &VideoFrame) -> Option<[u8; 3]> {
    let format = frame.encoder_format.filter(|_| frame.keyframe)?;
    h264::active_sps(&frame.data, format.width, format.height)
}

impl Host {
    pub fn new(
        server: Server,
        room_id: String,
        room_token: String,
        outgoing: mpsc::UnboundedSender<Value>,
        keyframe_wanted: Arc<AtomicBool>,
    ) -> Result<Arc<Self>> {
        Self::with_h264_fmtp(server, room_id, room_token, outgoing, keyframe_wanted, H264_FMTP)
    }

    fn with_h264_fmtp(
        server: Server,
        room_id: String,
        room_token: String,
        outgoing: mpsc::UnboundedSender<Value>,
        keyframe_wanted: Arc<AtomicBool>,
        fmtp: &str,
    ) -> Result<Arc<Self>> {
        Self::build(server, room_id, room_token, outgoing, keyframe_wanted, fmtp, APIBuilder::new())
    }

    fn build(
        server: Server,
        room_id: String,
        room_token: String,
        outgoing: mpsc::UnboundedSender<Value>,
        keyframe_wanted: Arc<AtomicBool>,
        fmtp: &str,
        builder: APIBuilder,
    ) -> Result<Arc<Self>> {
        let video_codec = h264_capability_for(fmtp);
        let (media, registry) = media_engine(&video_codec)?;
        #[cfg(test)]
        let (registry, gate) = quality_test::install(registry);
        let api = builder.with_media_engine(media).with_interceptor_registry(registry).build();

        Ok(Arc::new(Self {
            adaptive_delivery: false,
            #[cfg(test)]
            fhd_viewer: None,
            #[cfg(test)]
            remote_lab: false,
            #[cfg(test)]
            t7: false,
            metrics: crate::diagnostics::Diagnostics::requested().then(Default::default),
            api,
            video_codec,
            #[cfg(test)]
            gate,
            audio_probe: None,
            audio_faults: Arc::default(),
            audio_clock: AtomicU64::default(),
            server,
            room_id,
            room_token,
            outgoing,
            peers: Mutex::default(),
            writing_kbps: AtomicU32::default(),
            data_kbps: AtomicU32::default(),
            common_kbps: AtomicU32::new(UPLOAD_BUDGET_KBPS),
            generations: AtomicU64::new(0),
            ice: Default::default(),
            keyframes: [keyframe_wanted, Arc::default()],
            light_repair: Arc::default(),
            light_generation: Arc::default(),
            idle_generation: Arc::default(),
            probe: Default::default(),
            #[cfg(any(test, feature = "capacity-probe"))]
            probe_kbps: Default::default(),
            #[cfg(any(test, feature = "capacity-probe"))]
            retired_probe: Default::default(),
            light_rate: AtomicU32::new(0),
            light_offer: Mutex::default(),
            main_offer: Mutex::default(),
            source_pressure: Mutex::default(),
        }))
    }

    pub(crate) fn set_light_control(&mut self, control: &crate::video::pipeline::LightControl) {
        self.keyframes[VideoProfile::Light.index()] = control.keyframe_wanted.clone();
        self.light_repair = control.repair.clone();
        self.light_generation = control.generation.clone();
        self.idle_generation = control.idle_generation.clone();
    }

    pub(crate) fn take_media(&self) -> MediaTotals {
        let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
        self.metrics
            .as_ref()
            .map(|m| MediaTotals {
                bytes: m.bytes.each_ref().map(take),
                idr: m.idr.each_ref().map(take),
                accepted: m.accepted.each_ref().map(take),
            })
            .unwrap_or_default()
    }

    fn request_keyframe(&self, profile: VideoProfile) {
        if self.keyframes[profile.index()].swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(m) = &self.metrics {
            m.idr[profile.index()].fetch_add(1, Ordering::Relaxed);
        }
    }

    fn charged_kbps(&self, peers: &HashMap<String, Peer>) -> u32 {
        // A escrita de cada geração viva já está no total da sala.
        let writing = self.writing_kbps.load(Ordering::Relaxed);
        let writing = writing + self.data_kbps.load(Ordering::Relaxed);
        #[cfg(any(test, feature = "capacity-probe"))]
        let writing = writing + self.probe_kbps.load(Ordering::Acquire);
        writing
            + peers
                .values()
                .filter_map(|p| p.video.as_ref())
                .map(|v| v.charged_kbps() - v.in_flight)
                .sum::<u32>()
    }

    pub(crate) fn light_rate(&self) -> u32 {
        self.light_rate.load(Ordering::Acquire)
    }

    fn commit_video(
        &self,
        peers: &mut HashMap<String, Peer>,
        id: &str,
        generation: u64,
        target: VideoProfile,
        rate: u32,
    ) -> bool {
        let used = self.charged_kbps(peers);
        let budget = self.common_kbps.load(Ordering::Relaxed);
        let budget = self.rtp_budget(peers, budget);
        let protect_grants = self.adaptive_delivery && self.data_kbps.load(Ordering::Relaxed) > 0;
        #[cfg(test)]
        let protect_grants = protect_grants
            || self.fhd_viewer.is_some()
                && (self.retiring_data(peers) > 0 || self.fhd_viewer.as_deref() == Some(id));
        let light_spare = (target == VideoProfile::Light && protect_grants)
            .then(|| self.spare_after_grants(peers, id, budget));
        let Some(video) = peers
            .get_mut(id)
            .filter(|p| p.generation == generation && p.connected())
            .and_then(|p| p.video.as_mut())
        else {
            return false;
        };
        if let Some(spare) = light_spare {
            // Uma nova concessão Main pode depender de um IDR com taxa
            // menor. Até lá, o Light que já está na conta mantém sua vaga.
            let held = if self.adaptive_delivery && video.profile == target {
                video.reserved.max(video.lab.return_kbps)
            } else {
                0
            };
            if rate > spare.max(held) {
                return false;
            }
        }
        if rate > video.grant[target.index()]
            || (video.selected != Some(false) && rate > RELAY_CEILING_KBPS)
            || !video.can_request(target)
            || rate > budget.saturating_sub(used - video.charged_kbps())
        {
            return false;
        }
        video.committed = rate;
        true
    }

    fn video_now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = *self.gate.clock.lock().unwrap() {
            return now;
        }
        Instant::now()
    }

    pub(crate) fn send_video(&self, profile: VideoProfile, frame: VideoFrame) {
        if (profile == VideoProfile::Light) != frame.light_generation.is_some() {
            if profile == VideoProfile::Main {
                for peer in self.lock().values_mut() {
                    if let Some(v) = &mut peer.video {
                        v.lab.cancel("generation");
                    }
                    if let Some(p) = peer.video.as_mut().and_then(|v| v.queued_promotion.as_mut()) {
                        p.missed_main = true;
                    }
                }
            }
            return;
        }
        let format = frame.encoder_format.map(|f| (f.width, f.height, f.fps));
        let changed =
            frame.keyframe || h264::nal_types(&frame.data).any(|n| matches!(n, 5 | 7 | 8));
        let sets = keyframe_sps(&frame);
        let frame = OutboundVideo {
            keyframe: sets.is_some(),
            data: Bytes::from(frame.data),
            time: frame.time,
            epoch: 0,
            starts_main_trial: false,
            light_generation: frame.light_generation,
            bitrate_kbps: frame.bitrate_kbps,
        };
        if let Some(generation) = frame.light_generation {
            let mut offer = self.light_offer.lock().unwrap();
            if generation != self.light_generation.load(Ordering::Acquire) {
                return;
            }
            offer.record(generation, self.video_now(), frame.data.len());
            self.light_rate.store(frame.bitrate_kbps, Ordering::Release);
        } else {
            self.main_offer.lock().unwrap().record(self.video_now(), frame.data.len());
        }
        if let Some(m) = &self.metrics {
            m.bytes[profile.index()].fetch_add(frame.data.len() as u64, Ordering::Relaxed);
            m.accepted[profile.index()].store(frame.bitrate_kbps.into(), Ordering::Relaxed);
        }
        let mut peers = self.lock();
        let now = self.video_now();
        // Publicar a redução em todas as cópias antes de admitir outra.
        // Referências ainda na fila continuam na conta até a escrita ou o IDR.
        for peer in peers.values_mut() {
            let connected = peer.connected();
            let Some(v) = peer.video.as_mut() else { continue };
            if !connected {
                v.pause_video();
                continue;
            }
            v.sync_binding();
            v.expire_loan(now);
            // Mesmo um veto anterior a route pode cortar a cadeia do IDR na fila.
            if profile == VideoProfile::Main
                && let Some(p) = &mut v.queued_promotion
            {
                p.missed_main = true;
            }
            if v.profile == profile {
                v.lower_reservation(&frame);
            }
        }
        let mut used = self.charged_kbps(&peers);
        let budget = self.common_kbps.load(Ordering::Relaxed);
        let budget = self.rtp_budget(&peers, budget);
        let mut recipients: Vec<_> = peers.values_mut().filter(|peer| peer.connected()).collect();
        recipients.sort_unstable_by_key(|p| {
            // Priorizar quem pode liberar banda com este IDR, por redução
            // ou promoção. Uma escrita em voo continua cobrada em ambos os casos.
            let video = p.video.as_ref();
            let cheaper = frame.keyframe
                && profile == VideoProfile::Main
                && video.is_some_and(|v| match v.profile {
                    VideoProfile::Main => {
                        v.draining_main.is_some_and(|(_, rate)| rate > frame.bitrate_kbps)
                    }
                    VideoProfile::Light => {
                        v.pending.is_some_and(|(target, _)| target == profile)
                            && v.proof == 0
                            && v.reserved > frame.bitrate_kbps
                    }
                });
            (!cheaper, !video.is_some_and(|v| v.protected), p.generation)
        });
        for peer in recipients {
            let Some(video) = &mut peer.video else { continue };
            if profile == VideoProfile::Main && video.fhd.is_some() {
                video.lab.capture(self, &frame, format, sets, changed, now);
            }
            used -= video.charged_kbps();
            let route = if video.authorize(
                profile,
                &frame,
                format,
                sets,
                changed,
                budget.saturating_sub(used).min(video.grant[profile.index()]),
            ) && video.valid_at(profile, now, &peer.reports)
                && (video.proof == 0
                    || profile != VideoProfile::Main
                    || video.router.streams[1].is_some_and(|s| {
                        s.generation == Some(self.light_generation.load(Ordering::Acquire))
                    })) {
                video.route(profile, &frame, now)
            } else {
                VideoRoute::Ignored
            };
            if matches!(route, VideoRoute::Sent | VideoRoute::Switched) {
                video.reserved = frame.bitrate_kbps;
                if video.pending.is_none() {
                    video.committed = 0;
                }
                if profile == VideoProfile::Main && video.selected == Some(false) {
                    video.protected = true;
                }
            }
            used += video.charged_kbps();
            match route {
                VideoRoute::Switched => {
                    if let Some(m) = &video.metrics {
                        m.switches.fetch_add(1, Ordering::Relaxed);
                    }
                    *peer.reports.lock().unwrap_or_else(|e| e.into_inner()) = Reports::default();
                    log::info!("espectador {}: vídeo {profile:?}", peer.generation);
                }
                VideoRoute::Recover | VideoRoute::Ignored => {
                    if video.can_request(profile) && video.request_recovery(profile, now) {
                        self.request_keyframe(profile);
                    }
                }
                VideoRoute::Sent | VideoRoute::WaitingForWrite => {}
            }
        }
    }

    pub(crate) fn set_audio_monitor(
        &mut self,
        probe: Option<Arc<AudioProbe>>,
        faults: Arc<AudioFaults>,
    ) {
        self.audio_probe = probe;
        self.audio_faults = faults;
    }

    pub(crate) async fn dispatch_audio(
        self: Arc<Self>,
        mut rx: mpsc::Receiver<(Vec<u8>, Duration, Instant)>,
    ) {
        while let Some((data, at, queued)) = rx.recv().await {
            self.audio_clock.store((at + FRAME_DURATION).as_micros() as u64, Ordering::Relaxed);
            self.offer_audio(Bytes::from(data), at, queued);
        }
    }

    /// Retorna a aceitação pelas filas, não a confirmação de entrega RTP.
    pub async fn send_audio(&self, data: Vec<u8>, duration: Duration) -> bool {
        if duration != FRAME_DURATION {
            return false;
        }
        let at = self.audio_clock.fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
        self.offer_audio(Bytes::from(data), Duration::from_micros(at), Instant::now())
    }

    fn offer_audio(&self, packet: Bytes, at: Duration, queued: Instant) -> bool {
        let peers = self.lock();
        let wait = queued.elapsed();
        let stale = wait >= FRAME_DURATION;
        if let Some(p) = &self.audio_probe {
            p.observe(AudioStage::Wait, wait, stale);
        }
        let listeners = peers.values().filter_map(|p| p.audio.as_ref());
        if stale {
            self.audio_faults.late(listeners.count() as u64);
            return false;
        }
        let mut accepted = true;
        for audio in listeners {
            if !audio.try_enqueue(packet.clone(), at, queued) {
                accepted = false;
                self.audio_faults.late(1);
                if let Some(p) = &self.audio_probe {
                    p.observe(AudioStage::Queue, Duration::ZERO, true);
                }
            }
        }
        accepted
    }

    fn audio_state(&self, id: &str, generation: u64, connected: bool) {
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(id).filter(|p| p.generation == generation) else { return };
        if !connected {
            peer.audio = None;
        } else if peer.audio.is_none()
            && let Some(track) = &peer.audio_track
        {
            peer.audio = Some(PeerAudio::new(
                track.clone(),
                self.audio_probe.clone(),
                self.audio_faults.clone(),
            ));
        }
    }

    /// Cria (ou recria) a conexão de um espectador e envia a oferta.
    pub fn offer_to(self: &Arc<Self>, viewer: String) {
        let generation = self.generations.fetch_add(1, Ordering::Relaxed) + 1;
        let mut peers = self.lock();
        if let Some(previous) = peers.get_mut(&viewer) {
            previous.retire_delivery();
        }
        let previous = peers.insert(
            viewer.clone(),
            Peer {
                generation,
                pc: None,
                feedback: Vec::new(),
                video: None,
                audio: None,
                audio_track: None,
                pending: Vec::new(),
                ice_before_offer: Some(Vec::new()),
                viewer_ufrag: None,
                answered: false,
                reports: Arc::default(),
                relays: HashSet::new(),
            },
        );
        drop(peers);
        close_later(previous.and_then(|mut p| p.pc.take()));
        let host = self.clone();
        tokio::spawn(async move {
            if let Err(error) = host.connect(&viewer, generation).await {
                log::warn!("não foi possível conectar um espectador: {error:#}");
                host.remove_if(&viewer, generation);
            }
        });
    }

    /// Refaz as conexões que não chegaram a ficar prontas e descarta quem saiu.
    pub fn sync(self: &Arc<Self>, present: &[String]) {
        let gone: Vec<String> =
            self.lock().keys().filter(|id| !present.contains(id)).cloned().collect();
        for id in gone {
            self.remove(&id);
        }
        for id in present {
            let connected = self.lock().get(id).is_some_and(|peer| {
                peer.pc
                    .as_ref()
                    .is_some_and(|pc| pc.connection_state() == RTCPeerConnectionState::Connected)
            });
            if !connected {
                self.offer_to(id.clone());
            }
        }
    }

    async fn connect(self: &Arc<Self>, viewer: &str, generation: u64) -> Result<()> {
        let configuration =
            RTCConfiguration { ice_servers: self.ice_servers().await, ..Default::default() };
        let pc = Arc::new(self.api.new_peer_connection(configuration).await?);
        let reports = {
            let mut peers = self.lock();
            match peers.get_mut(viewer).filter(|p| p.generation == generation) {
                Some(peer) => {
                    peer.pc = Some(pc.clone());
                    Some(peer.reports.clone())
                }
                None => None,
            }
        };
        let Some(reports) = reports else {
            pc.close().await?;
            return Ok(());
        };

        let video = media_track(self.video_codec.clone(), "video");
        let binding = Arc::default();
        let bound = Arc::new(VideoTrack { inner: video.clone(), binding: Arc::clone(&binding) })
            as Arc<dyn TrackLocal + Send + Sync>;
        let metrics = self.metrics.as_ref().map(|_| Arc::new(CopyMetrics::default()));
        let mut feedback = FeedbackTasks(Vec::with_capacity(3));
        let audio = Arc::new(AudioTrack::new(metrics.clone()));
        for (track, is_video) in [(bound, true), (audio.rtp.clone(), false)] {
            let sender = send_only(&pc, track).await?;
            feedback.0.push(tokio::spawn(read_feedback(
                sender,
                reports.clone(),
                is_video.then(|| {
                    FeedbackTarget::Viewer(Arc::downgrade(self), viewer.to_owned(), generation)
                }),
                metrics.clone(),
            )));
        }
        let (tx, rx) = mpsc::channel(4);
        let mut peer_video = PeerVideo::new(tx);
        let offer_channels = self.adaptive_delivery;
        #[cfg(test)]
        let offer_channels = offer_channels || self.fhd_viewer.as_deref() == Some(viewer);
        if offer_channels {
            match fhd_lab::Channels::create(&pc, Arc::downgrade(self), viewer, generation).await {
                Ok(channels) => {
                    if self.adaptive_delivery {
                        peer_video.live = Some(fhd_lab::Live::new(generation));
                        feedback.0.push(self.monitor_delivery(
                            viewer.to_owned(),
                            generation,
                            channels.clone(),
                        ));
                    }
                    peer_video.fhd = Some(channels);
                }
                Err(_) if self.adaptive_delivery => log::debug!("canais de vídeo indisponíveis"),
                Err(e) => return Err(e),
            }
        }
        #[cfg(test)]
        if self.t7 {
            peer_video.t7_route = Some(fhd_lab::Route::new(&pc, generation, self.remote_lab));
        }
        peer_video.binding = binding;
        peer_video.metrics = metrics.clone();
        feedback.0.push(tokio::spawn(write_video(
            video,
            rx,
            peer_video.epoch.clone(),
            self.light_generation.clone(),
            (Arc::downgrade(self), viewer.to_owned(), generation),
            metrics,
        )));
        // Daqui em diante o `Peer` é o dono das tarefas: descartá-lo (falha, troca ou saída
        // do espectador) as encerra. Se esta tentativa já foi substituída, elas param aqui.
        {
            let mut peers = self.lock();
            if let Some(peer) = peers.get_mut(viewer).filter(|p| p.generation == generation) {
                peer.video = Some(peer_video);
                peer.audio_track = Some(audio);
                peer.feedback = std::mem::take(&mut feedback.0);
            }
        }

        // Fracos: a conexão guarda estes callbacks e não pode manter o host (nem a si mesma) viva.
        let weak = Arc::downgrade(self);
        let id = viewer.to_owned();
        pc.on_ice_candidate(Box::new(move |candidate| {
            if let (Some(host), Some(candidate)) = (weak.upgrade(), candidate) {
                match candidate.to_json() {
                    Ok(init) => host.signal(&id, generation, json!({ "candidate": init })),
                    Err(error) => log::warn!("candidato ICE inválido: {error}"),
                }
            }
            Box::pin(async {})
        }));
        let weak = Arc::downgrade(self);
        let id = viewer.to_owned();
        pc.dtls_transport().ice_transport().on_selected_candidate_pair_change(Box::new(
            move |pair| {
                if let Some(host) = weak.upgrade()
                    && let Some(peer) =
                        host.lock().get_mut(&id).filter(|p| p.generation == generation)
                    && let Some(video) = &mut peer.video
                {
                    video.lab.observe_pair(&pair);
                    if let Some(live) = &mut video.live {
                        live.observe(Some(&pair));
                    }
                    #[cfg(test)]
                    if video.t7_route.as_ref().is_some_and(|r| r.changed(&pair)) {
                        video.revoke_t7();
                    }
                    video.select(through_relay(&pair, &peer.relays));
                }
                Box::pin(async {})
            },
        ));
        let weak = Arc::downgrade(self);
        let id = viewer.to_owned();
        pc.on_peer_connection_state_change(Box::new(move |state| {
            if let Some(host) = weak.upgrade() {
                log::info!("espectador {id}: {state}");
                #[cfg(test)]
                if host.t7
                    && matches!(
                        state,
                        RTCPeerConnectionState::Disconnected
                            | RTCPeerConnectionState::Failed
                            | RTCPeerConnectionState::Closed
                    )
                {
                    host.revoke_t7(&id, generation);
                }
                match state {
                    RTCPeerConnectionState::Connected => {
                        host.audio_state(&id, generation, true);
                        host.reset_peer_video(&id, generation);
                        let id = id.clone();
                        tokio::spawn(async move { host.refresh_route(&id, generation).await });
                    }
                    RTCPeerConnectionState::Disconnected => {
                        host.audio_state(&id, generation, false);
                        host.reset_peer_video(&id, generation);
                    }
                    RTCPeerConnectionState::Failed => host.remove_if(&id, generation),
                    _ => {}
                }
            }
            Box::pin(async {})
        }));

        let offer = pc.create_offer(None).await?;
        pc.set_local_description(offer.clone()).await?;
        self.signal(viewer, generation, json!({ "sdp": offer }));
        Ok(())
    }

    async fn refresh_route(&self, id: &str, generation: u64) {
        let pc = self
            .lock()
            .get(id)
            .filter(|p| p.generation == generation && p.connected())
            .and_then(|p| p.pc.clone());
        let Some(pc) = pc else { return };
        let pair = pc.dtls_transport().ice_transport().get_selected_candidate_pair().await;
        if let Some(peer) =
            self.lock().get_mut(id).filter(|p| p.generation == generation && p.connected())
            && let Some(video) = &mut peer.video
        {
            video.select(pair.as_ref().and_then(|pair| through_relay(pair, &peer.relays)));
        }
    }

    fn reset_peer_video(&self, id: &str, generation: u64) {
        let mut peers = self.lock();
        if let Some(peer) = peers.get_mut(id).filter(|peer| peer.generation == generation)
            && let Some(video) = &mut peer.video
        {
            video.reset_transport();
            *peer.reports.lock().unwrap_or_else(|e| e.into_inner()) = Reports::default();
            if video.sync_binding() && video.can_request(video.profile) {
                self.request_keyframe(video.profile);
            }
        }
    }

    /// Resposta ou candidato vindos de um espectador.
    pub async fn handle_signal(&self, viewer: &str, data: Value) {
        if let Some(sdp) = data.get("sdp") {
            let Ok(mut answer) = serde_json::from_value::<RTCSessionDescription>(sdp.clone())
            else {
                log::warn!("resposta SDP inválida");
                return;
            };
            if !is_answer(&answer) {
                log::warn!("SDP inesperado ignorado: {:?}", answer.sdp_type);
                return;
            }
            let target = self.lock().get(viewer).and_then(|peer| {
                // Uma segunda resposta para a mesma tentativa não vale.
                if peer.answered {
                    return None;
                }
                peer.pc.clone().map(|pc| (pc, peer.generation))
            });
            let Some((pc, generation)) = target else {
                return;
            };
            let fragment = answer_ufrag(&answer.sdp).map(str::to_owned);
            // Sem trickle, a própria resposta já contém candidatos. A pilha
            // descarta o ufrag ao importá-los, por isso a conferência é aqui.
            answer.sdp = answer
                .sdp
                .split_inclusive('\n')
                .filter(|line| {
                    !line.starts_with("a=candidate:")
                        || matches_ice_generation(line, None, fragment.as_deref())
                })
                .collect();
            let accepts_video = answer_accepts_video(&answer.sdp);
            if let Err(error) = pc.set_remote_description(answer.clone()).await {
                log::warn!("resposta recusada: {error}");
                return;
            }
            let offer = pc.local_description().await;
            // Só vale para a tentativa a que a resposta se destinava.
            let pending = match self.lock().get_mut(viewer) {
                Some(peer) if peer.generation == generation => {
                    peer.viewer_ufrag = fragment;
                    answer.sdp.lines().for_each(|line| peer.note_candidate(line));
                    peer.answered = true;
                    let connected = peer.connected();
                    if !accepts_video {
                        peer.video = None;
                    } else if let Some(video) = &mut peer.video {
                        let mut b = video.binding.lock().unwrap();
                        b.negotiation = offer.map(|o| (o.sdp, answer.sdp));
                        b.validate();
                        if b.caps.is_some() && connected {
                            self.request_keyframe(video.profile);
                        }
                    }
                    std::mem::take(&mut peer.pending)
                        .into_iter()
                        .filter(|candidate| peer.accept_candidate(candidate))
                        .collect::<Vec<_>>()
                }
                _ => return,
            };
            for candidate in pending {
                add_candidate(&pc, candidate).await;
            }
            self.refresh_route(viewer, generation).await;
        } else if let Some(candidate) = data.get("candidate") {
            let Ok(candidate) = serde_json::from_value::<RTCIceCandidateInit>(candidate.clone())
            else {
                return;
            };
            // Só há transporte por UDP. O Firefox também anuncia endereços TCP (porta 9),
            // que seriam tentados à toa.
            if !is_udp(&candidate.candidate) {
                return;
            }
            let ready = self.lock().get_mut(viewer).and_then(|peer| {
                if peer.answered {
                    if !peer.accept_candidate(&candidate) {
                        return None;
                    }
                    return peer.pc.clone().map(|pc| (pc, candidate));
                }
                if peer.pending.len() < 100 {
                    peer.pending.push(candidate);
                }
                None
            });
            if let Some((pc, candidate)) = ready {
                add_candidate(&pc, candidate).await;
            }
        }
    }

    pub fn remove(&self, viewer: &str) {
        self.remove_generation(viewer, None);
    }

    /// Remove o espectador só se a tentativa `generation` ainda for a atual. Conferir e
    /// remover sob a mesma trava: entre duas, uma tentativa nova pode entrar no lugar.
    fn remove_if(&self, viewer: &str, generation: u64) {
        self.remove_generation(viewer, Some(generation));
    }

    fn remove_generation(&self, viewer: &str, generation: Option<u64>) {
        let removed = {
            let mut peers = self.lock();
            let Some(peer) = peers.get_mut(viewer) else { return };
            if generation.is_some_and(|expected| peer.generation != expected) {
                return;
            }
            peer.retire_delivery();
            peers.remove(viewer)
        };
        close_later(removed.and_then(|mut peer| peer.pc.take()));
    }

    /// Fecha todas as conexões ao mesmo tempo, com 2 s no total: um espectador travado não
    /// pode atrasar o encerramento de quem sobra.
    pub async fn close(&self) {
        let peers: Vec<Peer> = {
            let mut peers = self.lock();
            for peer in peers.values_mut() {
                peer.retire_delivery();
            }
            peers.drain().map(|(_, peer)| peer).collect()
        };
        let closes = peers.into_iter().map(|mut peer| {
            let pc = peer.pc.take();
            peer.audio = None;
            async move {
                if let Some(pc) = pc {
                    let _ = pc.close().await;
                }
                // O peer só é largado aqui, depois do fechamento.
                drop(peer);
            }
        });
        let _ =
            tokio::time::timeout(Duration::from_secs(2), futures_util::future::join_all(closes))
                .await;
    }

    pub fn connected(&self) -> u32 {
        self.lock()
            .values()
            .filter(|p| {
                p.pc.as_ref()
                    .is_some_and(|pc| pc.connection_state() == RTCPeerConnectionState::Connected)
            })
            .count() as u32
    }

    #[cfg(test)]
    pub(crate) fn audience_status(&self, expected: &[AudienceEntry]) -> (u32, bool) {
        self.delivery_status(expected, &[])
    }

    /// Mesmo percurso de `connected`, conferindo a entrega e a rota já conhecida pelo envio.
    pub(crate) fn delivery_status(
        &self,
        expected: &[AudienceEntry],
        parallel_light: &[u64],
    ) -> (u32, bool) {
        let peers = self.lock();
        let mut connected = 0;
        let mut parallel = 0;
        let mut same_parallel = true;
        let current = peers.values().filter_map(|peer| {
            if peer.pc.as_ref()?.connection_state() != RTCPeerConnectionState::Connected {
                return None;
            }
            connected += 1;
            if !peer.answered {
                return None;
            }
            let video = peer.video.as_ref()?;
            let (profile, extra) = video.delivered(&self.light_generation)?;
            if extra {
                parallel += 1;
                same_parallel &= parallel_light.binary_search(&peer.generation).is_ok();
            }
            Some((peer.generation, profile.index(), video.selected))
        });
        let same =
            same_audience(expected, current) && same_parallel && parallel == parallel_light.len();
        (connected, same)
    }

    /// Lê apenas rotas selecionadas, sem segurar a trava enquanto consulta o ICE.
    async fn selected_routes(&self) -> HashMap<String, (u64, bool)> {
        let connected: Vec<_> = self
            .lock()
            .iter()
            .filter(|(_, peer)| peer.connected())
            .filter_map(|(id, peer)| {
                Some((id.clone(), peer.generation, peer.pc.as_ref()?.clone(), peer.relays.clone()))
            })
            .collect();
        let mut routes = HashMap::with_capacity(connected.len());
        for (id, generation, pc, announced) in connected {
            let transport = pc.dtls_transport();
            if let Some(pair) = transport.ice_transport().get_selected_candidate_pair().await
                && let Some(relay) = through_relay(&pair, &announced)
            {
                routes.insert(id, (generation, relay));
            }
        }
        routes
    }

    /// Quantas pessoas conectadas dividem o vídeo, inclusive quem ainda espera por ele.
    pub(crate) fn viewers(&self) -> u32 {
        self.lock().values().filter(|p| p.video.is_some() && p.connected()).count() as u32
    }

    pub async fn relayed(&self) -> bool {
        self.selected_routes()
            .await
            .into_iter()
            .any(|(id, (generation, relay))| relay && self.is_current(&id, generation))
    }

    pub(crate) async fn quality_feedback(
        &self,
        main_target: u32,
        main_offer: u32,
        can_light: bool,
        limits: PolicyLimits,
    ) -> QualityFeedback {
        let routes = self.selected_routes().await;
        self.feedback_for_routes(
            main_target,
            main_offer,
            can_light,
            &routes,
            limits,
            Instant::now(),
        )
    }

    fn feedback_for_routes(
        &self,
        main_target: u32,
        main_offer: u32,
        can_light: bool,
        routes: &HashMap<String, (u64, bool)>,
        mut limits: PolicyLimits,
        now: Instant,
    ) -> QualityFeedback {
        use VideoProfile::{Light, Main};
        let mut peers = self.lock();
        self.common_kbps.store(limits.common.min(UPLOAD_BUDGET_KBPS), Ordering::Relaxed);
        self.revoke_excess_data(&mut peers);
        let mut room = Vec::new();
        let mut active_light_kbps = 0;
        let mut signals = HashMap::new();
        let mut profiles = [Feedback::default(); 2];
        let mut audience = Vec::new();
        let mut parallel_light = Vec::new();
        let mut copies = Vec::new();
        let generation = self.light_generation.load(Ordering::Acquire);
        let light_offer = self.light_offer.lock().unwrap().take_window(generation, now);
        // Perda ao mesmo tempo em mais de uma cópia principal aponta para um pico de
        // quem transmite, não para a rede de um espectador. Lido antes de consumir.
        // Cada cópia principal com relatório recente: geração, em tentativa, perdendo.
        let heard: Vec<(u64, bool, bool)> = peers
            .values()
            .filter_map(|peer| {
                let v = peer.video.as_ref()?;
                let reports = peer.reports.lock().unwrap_or_else(|e| e.into_inner());
                let trial = v.spare_trial || v.main_trial_until.is_some_and(|end| now < end);
                let losing = v.evidence.losing(&reports, now);
                let heard = losing || reports.fresh_loss.is_some() || v.evidence.heard_loss(now);
                (peer.connected() && !v.paused && v.profile == Main && heard).then_some((
                    peer.generation,
                    trial,
                    losing,
                ))
            })
            .collect();
        // Quem cai junto volta junto: aqui as tentativas também contam.
        let all_losing = heard.len() >= 2 && heard.iter().all(|&(_, _, losing)| losing);
        for (id, peer) in peers.iter_mut() {
            let connected = peer.connected();
            let Some(v) = &mut peer.video else { continue };
            if !connected || !v.sync_binding() || v.queue.is_closed() {
                v.lab.cancel("transport");
                let full = v.full_in_window;
                v.pause_video();
                v.grant = [0; 2];
                *peer.reports.lock().unwrap_or_else(|e| e.into_inner()) = Reports::default();
                if let Some(m) = &v.metrics {
                    let reason = if !connected {
                        "disconnected"
                    } else if v.queue.is_closed() {
                        "closed"
                    } else {
                        "capacity"
                    };
                    copies.push(m.sample(
                        v,
                        CopyWindow {
                            generation: peer.generation,
                            reason,
                            main_block: Some(reason),
                            queue: (v.queue.capacity(), v.queue.max_capacity(), full),
                            ..Default::default()
                        },
                        now,
                        false,
                    ));
                }
                continue;
            }
            v.sync_light_generation(
                self.light_generation.load(Ordering::Acquire),
                self.idle_generation.load(Ordering::Acquire),
            );
            v.light_unavailable = !can_light;
            let selected =
                routes.get(id).filter(|(g, _)| *g == peer.generation).map(|&(_, relay)| relay);
            v.select(selected);
            if v.fhd.is_some() {
                v.lab.configured = limits.configured;
                #[cfg(any(test, feature = "capacity-probe"))]
                v.lab.observe_offer(main_offer, now);
                if v.lab.controls_rtp() {
                    *peer.reports.lock().unwrap_or_else(|e| e.into_inner()) = Reports::default();
                    let rate = v.lab.active_rate();
                    if v.live.is_some() && rate > 0 {
                        // O RTCP residual pertence ao Light interrompido.
                        signals.insert(peer.generation, (None, None, None, false, false, false));
                        room.push(fhd_lab::Live::candidate(id, peer.generation, rate));
                    }
                    continue;
                }
            }
            v.expire_loan(now);
            let expired = v.expire_switch(now);
            let full = std::mem::take(&mut v.full_in_window);
            let active = (!v.paused && v.reserved > 0).then_some(v.profile);
            if active == Some(Light) {
                active_light_kbps = active_light_kbps.max(v.reserved);
            }
            let mut reports = peer.reports.lock().unwrap_or_else(|e| e.into_inner());
            if v.paused {
                *reports = Reports::default();
            }
            let offer = |at| match v.profile {
                Main => main_offer,
                Light if generation == self.light_generation.load(Ordering::Acquire) => {
                    light_offer(at)
                }
                Light => 0,
            };
            // A perda de uma tentativa de 1080p é do próprio espectador.
            v.evidence.set_shared_loss(
                heard.iter().any(|&(g, trial, losing)| losing && !trial && g != peer.generation),
            );
            v.evidence.set_burst(reports.fresh_loss.is_some_and(|(_, at)| {
                self.main_offer.lock().unwrap().burst(at, limits.configured)
            }));
            let (estimate, loss) = v.evidence.consume(&mut reports, now, full, offer);
            if all_losing {
                v.evidence.share_losses(now);
            }
            v.evidence.ceiling_now(now, limits.configured);
            let hold = reports.last_high_loss.is_some_and(|at| now - at < FEEDBACK_TTL);
            let backoff = reports.backoff.take().and_then(|(rate, at)| {
                (estimate.is_some() && (v.profile == Main || offer(at) > 0)).then_some(rate)
            });
            let main_for = if active == Some(Main) {
                now.saturating_duration_since(*v.main_since.get_or_insert(now))
            } else {
                Duration::ZERO
            };
            // Já reprovado e à espera do leve, o tempo no principal não prova nada.
            if !v.prefer_light {
                v.evidence.main_held(main_for);
            }
            let suspect = v.evidence.suspect();
            if active == Some(Light) && !suspect {
                let since = *v.light_since.get_or_insert(now);
                v.evidence.light_held(now.saturating_duration_since(since));
            } else {
                v.light_since = None;
            }
            if suspect {
                v.negative_until = Some(now + Duration::from_secs(30));
            }
            if !v.paused && v.evidence.light_failed() {
                v.retry.failed(now, Light);
                v.prefer_light = true;
                v.pause_video();
                v.evidence.promotion_failed(now);
            } else if v.profile == Main && v.evidence.spared_by_shared_loss() {
                log::info!(
                    "espectador {}: 1080p mantido; fila cheia com perda, mas outra cópia perdeu junto",
                    peer.generation,
                );
            } else if v.profile == Main && v.evidence.failed() {
                if !v.prefer_light {
                    log::info!(
                        "espectador {}: 1080p falhou por {}; REMB={} kbps, oferta={main_offer} kbps",
                        peer.generation,
                        v.evidence.describe_failure(now),
                        reports.estimate_kbps.map_or("?".into(), |kbps| kbps.to_string()),
                    );
                    v.evidence.main_failed(now, main_for, limits.configured);
                }
                v.prefer_light = true;
                if !v.can_request(Light) && active.is_some() {
                    v.retry.failed(now, Main);
                    v.pause_video();
                }
            } else if active.is_some() && v.evidence.recovered(now) {
                v.retry.recovered();
            }
            if expired && v.profile == Main {
                v.prefer_light = false;
                // A janela da troca expirada conta para a pressão coletiva,
                // mas a próxima tentativa individual começa na janela seguinte.
                v.evidence.clear_samples(Main);
                v.main_since = Some(now);
            }
            let ready = v.retry.ready(now);
            let light_ok = v.supports(Light) && ready;
            if v.live.is_some() && v.router.streams[0].is_none() {
                self.request_keyframe(Main);
            }
            let main_ok = v.supports(Main) && !v.incompatible && ready;
            // A bancada B inicia e retorna por Light. A aceitação WebCodecs
            // não concede vaga Main, promoção ou sondagem de RTP.
            #[cfg(test)]
            let main_ok = {
                // Enquanto B ocupa banda, descobrir o SPS antes de reservar
                // outra cópia Main. Uma concessão especulativa poderia expulsar
                // os dados mesmo se o novo receptor só puder receber Light.
                let discovering = v.fhd.is_none()
                    && v.router.streams[0].is_none()
                    && self.data_kbps.load(Ordering::Relaxed) > 0;
                if discovering {
                    self.request_keyframe(Main);
                }
                main_ok && (v.fhd.is_none() || v.live.is_some()) && !discovering
            };
            let direct = selected == Some(false);
            let prefer_light = light_ok
                && (can_light || !main_ok)
                && (v.live.as_ref().is_some_and(|live| live.economy)
                    || match v.profile {
                        Light => {
                            // A suspeita revoga até a promoção que já aguardava
                            // um IDR e não precisava disputar banda.
                            suspect
                                || !v.evidence.can_promote(now)
                                    && (v.prefer_light || v.pending.is_none())
                        }
                        Main => v.prefer_light,
                    });
            let trial = v.main_trial_until.is_some_and(|end| now < end);
            if v.profile == Main && !trial {
                v.spare_trial = false;
            }
            signals.insert(
                peer.generation,
                (estimate, loss, backoff, hold, full, suspect || trial || prefer_light),
            );
            room.push(rtc_priority::Candidate {
                main_block: if !ready {
                    Some("health")
                } else if !main_ok {
                    Some("capacity")
                } else {
                    None
                },
                probe_block: None,
                id: id.clone(),
                generation: peer.generation,
                fixed_main_kbps: 0,
                direct,
                main: main_ok,
                known_main: v.router.streams[0].is_some(),
                light: if !light_ok {
                    Some(false)
                } else if !can_light {
                    None
                } else {
                    v.router.streams[1].map(|_| true)
                },
                active,
                // A primeira suspeita isola o sinal; só a falha persistente
                // retira uma cópia já admitida da divisão.
                protected: v.protected && !v.evidence.failed(),
                stable: v.evidence.stable(now),
                prefer_light,
                negative: suspect || v.negative_until.is_some_and(|end| now < end),
                target: None,
                proof: 0,
            });
        }
        // A audiência é observada separadamente. Combinar pressão de suspeitos
        // somente se não restar uma cópia saudável do mesmo grupo.
        for profile in [Main, Light] {
            let members = room.iter().filter(|c| c.active == Some(profile));
            // A perda da tentativa continua valendo para o próprio espectador.
            // Não cortar o encoder de quem já estava no principal.
            let established =
                |c: &rtc_priority::Candidate| !peers[&c.id].video.as_ref().unwrap().spare_trial;
            let isolate = profile == Main && members.clone().any(established);
            let members = members.filter(|c| !isolate || established(c));
            // Uma cópia saudável por qualquer rota prova que a perda dos outros é
            // só deles. O controle continua vindo dos diretos, se houver.
            let everyone = members.clone();
            let direct = profile == Main && members.clone().any(|c| c.direct);
            let members = members.filter(|c| !direct || c.direct);
            let clean = everyone.clone().any(|c| {
                let (_, loss, backoff, hold, _, suspect) = signals[&c.generation];
                // Quem fica fora do controle só serve de prova com relatório recente:
                // um relay em silêncio pode estar caindo.
                let heard = !direct
                    || c.direct
                    || peers[&c.id].video.as_ref().unwrap().evidence.heard_loss(now);
                heard
                    && !suspect
                    && !hold
                    && loss.unwrap_or_default() < crate::bitrate::HOLD_LOSS
                    && backoff.is_none_or(|k| k >= main_target)
            });
            let feedback = &mut profiles[profile.index()];
            let mut blocked = 0;
            let mut count = 0;
            for c in members {
                let (_, loss, backoff, hold, full, suspect) = signals[&c.generation];
                count += 1;
                blocked += u32::from(full);
                if !clean || !suspect && !hold && backoff.is_none_or(|k| k >= main_target) {
                    merge_report(feedback, backoff, loss.unwrap_or_default(), hold);
                }
            }
            if count > 0 && blocked == count {
                feedback.sender_drops = 0.025;
            }
            // Se a última cópia acabou de sair para o leve, respeitar o
            // repouso da perda anterior sem tratá-la como nova entrega.
            if count == 0 && profile == Main {
                feedback.hold_increase = room.iter().any(|c| {
                    let v = peers[&c.id].video.as_ref().unwrap();
                    v.pending.is_some_and(|(p, _)| p == Light) && signals[&c.generation].3
                });
            }
        }
        let source = std::mem::take(&mut *self.source_pressure.lock().unwrap());
        for (feedback, drops) in profiles.iter_mut().zip(source) {
            feedback.sender_drops = feedback.sender_drops.max(drops);
        }
        let high = profiles[0];
        let pressure = high.sender_drops > 0.0
            || high.hold_increase
            || high.loss >= crate::bitrate::HOLD_LOSS
            || high.backoff_kbps.is_some_and(|k| k < main_target);
        let mut probe = self.probe.lock().unwrap_or_else(|e| e.into_inner());
        let previous_owner = probe.owner();
        let cut = peers.values().any(|p| p.video.as_ref().is_some_and(|v| v.lab.controls_rtp()));
        let pressure = pressure || self.data_kbps.load(Ordering::Relaxed) > 0 || cut;
        let retiring = if self.adaptive_delivery { self.retiring_data(&peers) } else { 0 };
        // A leitura do encoder antecede a trava da sala. Para preservar uma
        // entrega existente, usar o custo que suas cópias realmente reservaram.
        if active_light_kbps > 0 {
            limits.light_rate = active_light_kbps;
        }
        // O crédito só reduz o saldo coletivo. Não é parte do teto de
        // codificação Main e continua reservado enquanto o escritor sai.
        let return_kbps: u32 =
            peers.values().filter_map(|p| p.video.as_ref()).map(|v| v.lab.return_kbps).sum();
        #[cfg(any(test, feature = "capacity-probe"))]
        let reserved_probe = self.probe_kbps.load(Ordering::Acquire);
        #[cfg(any(test, feature = "capacity-probe"))]
        let pressure = pressure || reserved_probe > 0;
        #[cfg(any(test, feature = "capacity-probe"))]
        let return_kbps = return_kbps + (reserved_probe - self.retiring_probe(&peers));
        let mut planning = limits;
        planning.common = planning
            .common
            .min(UPLOAD_BUDGET_KBPS.saturating_sub(retiring))
            .saturating_sub(return_kbps);
        probe.light_down = !can_light;
        let mut plan = probe.decide(now, &mut room, planning, retiring, pressure, |id, share| {
            can_light && peers[id].video.as_ref().unwrap().evidence.qualified(now, share)
        });
        let spare_trial = if can_light && !pressure && retiring == 0 && plan.ceilings[1] > 0 {
            plan.retry_with_spare(&mut room, planning, self.charged_kbps(&peers), |id| {
                let v = peers[id].video.as_ref().unwrap();
                let ready = v.prefer_light
                    && !v.live.as_ref().is_some_and(|live| live.economy)
                    && v.evidence.can_retry_with_spare(now);
                (v.charged_kbps(), ready)
            })
        } else {
            None
        };
        #[cfg(test)]
        let plan = if self.fhd_viewer.is_some() {
            self.check_fhd_plan(&mut peers, &room, plan)
        } else {
            plan
        };
        let mut ceilings = plan.ceilings;
        let discover = plan.discovery && (!can_light || probe.discover(now));
        // Manter o encoder de contingência acordado, sem criar uma cópia Light.
        let standby = self.adaptive_delivery && cut;
        let light_demand = standby || discover || room.iter().any(|c| c.target == Some(Light));
        let mut wants_light = can_light && light_demand;
        let direct = room.iter().any(|c| c.direct && c.target == Some(Main));
        let mut requests = [room.iter().any(|c| c.main && !c.known_main), can_light && discover];
        // Sem disputa com Light ou dados, a cópia atual cabe até o corte mesmo
        // quando nenhuma rota direta foi confirmada. A nova só entra se couber.
        let keep_relays =
            (direct || ceilings[1] == 0) && self.data_kbps.load(Ordering::Relaxed) == 0;
        let fits = self.charged_kbps(&peers) <= self.rtp_budget(&peers, limits.common);
        // Liberar primeiro. Uma reserva antiga só sobrevive se couber durante
        // a troca; escritas que já começaram continuam cobradas por VideoWrite.
        for c in &room {
            let peer = peers.get_mut(&c.id).unwrap();
            let v = peer.video.as_mut().unwrap();
            if v.lab.controls_rtp() {
                continue;
            }
            if v.profile == Light {
                v.spare_trial = spare_trial == Some(c.generation);
            }
            // O planejador pode retirar a promoção antes da fila ou enquanto
            // o IDR aguarda o escritor. Não reutilizar a prova dessa tentativa.
            if v.profile == Light
                && v.pending.is_some_and(|(p, _)| p == Main)
                && c.target != Some(Main)
            {
                v.prefer_light = true;
                if v.evidence.suspect() {
                    // Ainda entregamos o leve: preservar a sequência de perdas
                    // e fila cheia caso a pressão continue no próximo ciclo.
                    v.evidence.defer_trial(now);
                } else {
                    v.evidence.promotion_failed(now);
                }
            }
            if v.queued_promotion.is_some_and(|p| p.required != c.proof || !can_light || !c.direct)
            {
                v.invalidate();
            }
            v.committed = 0;
            v.grant = [0; 2];
            v.proof = c.proof;
            // A qualificação encerra o empréstimo no planejador, mas o prazo
            // original acompanha a promoção até a escrita do IDR.
            if c.proof == 0 {
                v.loan_until = plan.loan.filter(|(g, _)| *g == c.generation).map(|(_, end)| end);
            }
            let Some(target) = c.target.filter(|&p| v.can_request(p)) else {
                v.pause_video();
                continue;
            };
            let ceiling = ceilings[target.index()];
            // Uma queda imediata do orçamento pode impedir até a drenagem.
            // Não deixar duas reservas antigas bloquearem os novos IDRs.
            if !fits && (v.draining_main.is_some() || v.profile == target && v.reserved > ceiling) {
                v.invalidate();
            }
            v.grant[target.index()] = ceiling;
            let keeps_copy = target == Main
                && if c.direct { v.protected } else { keep_relays && v.profile == Main };
            if keeps_copy {
                // Manter a cópia antiga até o encoder confirmar o corte.
                v.grant[0] = ceiling.max(v.reserved);
            }
            if target != v.profile
                && !v.paused
                && v.can_request(v.profile)
                && (v.profile == Light || v.reserved <= ceiling)
            {
                if v.profile == Light {
                    wants_light = true;
                    if ceilings[1] == 0 {
                        ceilings[1] = v.reserved.max(limits.light_rate).clamp(
                            crate::bitrate::LIGHT_START_KBPS,
                            crate::bitrate::LIGHT_CEILING_KBPS,
                        );
                    }
                    v.grant[1] = ceilings[1];
                } else {
                    v.grant[0] = v.reserved;
                }
            } else if target != v.profile && v.reserved > 0 {
                v.invalidate();
            }
            if v.profile == target && v.reserved > ceiling && !v.protected && !keeps_copy {
                v.invalidate();
            }
            if target == Main && !direct && v.selected == Some(true) {
                profiles[0].relayed = true;
            }
            if target == Light && v.selected == Some(true) {
                profiles[1].relayed = true;
            }
        }
        room.sort_by_key(|c| (c.target != Some(Main), !c.protected, c.generation));
        let probing = plan.loan.is_some()
            || self.metrics.is_some()
                && room.iter().any(|c| {
                    c.proof > 0 && peers[&c.id].video.as_ref().unwrap().loan_until.is_some()
                });
        for c in &room {
            if let Some(target) = c.target
                && !peers[&c.id].video.as_ref().unwrap().lab.controls_rtp()
            {
                let v = peers[&c.id].video.as_ref().unwrap();
                let mut rate = plan.ceilings[target.index()];
                if target == Main {
                    // A escrita de outra geração ou uma redução em andamento pode
                    // permitir apenas o quadro atual. A fila reconta o saldo real.
                    let others = self.charged_kbps(&peers) - v.charged_kbps();
                    let budget = limits.common.min(UPLOAD_BUDGET_KBPS);
                    let budget = self.rtp_budget(&peers, budget);
                    let available = budget.saturating_sub(others);
                    if rate > available {
                        // Sem compromisso novo: a autorização só se efetiva
                        // no IDR se a taxa real couber após as escritas em voo.
                        rate = 0;
                    }
                }
                let committed = self.commit_video(&mut peers, &c.id, c.generation, target, rate);
                let peer = peers.get_mut(&c.id).unwrap();
                let v = peer.video.as_mut().unwrap();
                if committed {
                    if v.paused {
                        *peer.reports.lock().unwrap_or_else(|e| e.into_inner()) =
                            Reports::default();
                        v.main_since = (target == Main).then_some(now);
                    }
                    v.resume_video(target);
                    v.pending_relay = !c.direct;
                    v.promotion_ceiling = ceilings[0];
                    if target == v.profile {
                        v.pending = None;
                    } else if v.pending.is_none_or(|(p, _)| p != target) {
                        v.pending = Some((target, now + Duration::from_secs(5)));
                    }
                    requests[target.index()] |= v.request_recovery(target, now);
                } else {
                    v.pause_video();
                }
            }
            let v = peers[&c.id].video.as_ref().unwrap();
            let delivered = v.delivered(&self.light_generation);
            if let Some((profile, extra)) = delivered {
                audience.push((c.generation, profile.index(), v.selected));
                if extra {
                    parallel_light.push(c.generation);
                }
            }
            if c.fixed_main_kbps > 0 {
                // A reserva limita o controlador antes mesmo da primeira escrita completa.
                profiles[Main.index()].viewers += 1;
            } else if let Some((profile, _)) = delivered
                && (profile == Light || c.target == Some(Main) && (!direct || c.direct))
            {
                profiles[profile.index()].viewers += 1;
            }
            if let Some(m) = &v.metrics {
                let (estimate, loss, _, _, full, _) = signals[&c.generation];
                let main_block = c.main_block;
                let reason = if v.lab.controls_rtp() {
                    "data"
                } else if v.paused {
                    if !can_light
                        && (c.target == Some(Light)
                            || previous_owner == Some(c.generation)
                                && c.probe_block == Some("discovery"))
                    {
                        "encoder"
                    } else if c.target.is_some() {
                        "budget"
                    } else {
                        main_block.unwrap_or("budget")
                    }
                } else if v.queued_promotion.is_some() {
                    "queued_idr"
                } else if v.pending.is_some() || v.needs_keyframe || v.reserved == 0 {
                    "wait_idr"
                } else {
                    "active"
                };
                copies.push(m.sample(
                    v,
                    CopyWindow {
                        generation: c.generation,
                        main_block,
                        probe_block: c.probe_block,
                        reason,
                        target: c.target.map(VideoProfile::index),
                        ceiling_kbps: c.target.map_or(0, |p| plan.ceilings[p.index()]),
                        loan_kbps: if probe.owner() == Some(c.generation) {
                            probe.loan_kbps()
                        } else {
                            0
                        },
                        relay: v.selected,
                        loss,
                        estimate,
                        queue: (v.queue.capacity(), v.queue.max_capacity(), full),
                        ..Default::default()
                    },
                    now,
                    probing,
                ));
            }
        }
        for p in [Main, Light] {
            if requests[p.index()] {
                self.request_keyframe(p);
            }
        }
        // A última geração pode ter saído com uma escrita ainda em voo.
        let charged_kbps = self.charged_kbps(&peers);
        QualityFeedback {
            profiles,
            ceilings,
            wants_light,
            light_demand,
            copies,
            audience,
            parallel_light,
            charged_kbps,
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Peer>> {
        self.peers.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_current(&self, viewer: &str, generation: u64) -> bool {
        self.lock().get(viewer).is_some_and(|p| p.generation == generation)
    }

    fn signal(&self, viewer: &str, generation: u64, data: Value) {
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(viewer).filter(|p| p.generation == generation) else {
            return;
        };
        // set_local_description já pode produzir candidatos. Se chegarem
        // antes da nova oferta, o player pode associá-los ao peer antigo.
        if let Some(queue) = &mut peer.ice_before_offer
            && data.get("candidate").is_some()
        {
            queue.push(data);
            return;
        }
        let send = |data: Value| {
            let _ = self.outgoing.send(json!({ "type": "signal", "to": viewer, "data": data }));
        };
        send(data);
        if let Some(queue) = peer.ice_before_offer.take() {
            for candidate in queue {
                send(candidate);
            }
        }
    }

    async fn ice_servers(&self) -> Vec<RTCIceServer> {
        #[cfg(test)]
        if self.gate.probe.get().is_some() {
            return if self.remote_lab { default_stun() } else { Vec::new() };
        }
        // Travada durante a consulta: quem chega junto espera a mesma resposta.
        let mut cache = self.ice.lock().await;
        if let Some(servers) = cache.get(Instant::now()) {
            return servers;
        }
        let (server, room) = (self.server.clone(), self.room_id.clone());
        let token = self.room_token.clone();
        let fetched = tokio::task::spawn_blocking(move || server.ice_servers(&room, &token)).await;
        let servers = match fetched {
            Ok(Ok(list)) => ice_or_default(list),
            other => {
                log::warn!("sem lista de servidores ICE: {other:?}");
                default_stun()
            }
        };
        cache.put(Instant::now(), servers.clone());
        servers
    }
}

#[derive(Default)]
struct VideoClock(Option<u64>);

impl VideoClock {
    fn advance(&mut self, time: Duration) -> u64 {
        let ticks = (time.as_micros() * 9 / 100) as u64;
        let advance = self.0.map_or(0, |last| ticks.saturating_sub(last));
        self.0 = Some(self.0.map_or(ticks, |last| last.max(ticks)));
        advance
    }

    async fn align(&mut self, track: &TrackLocalStaticSample, time: Duration) {
        // A amostra vazia avança o relógio sem emitir RTP nem trocar a trilha.
        let advance = self.advance(time);
        if advance > 0 {
            let _ = send(track, Bytes::new(), video_span(advance)).await;
        }
    }
}

/// Duração que o empacotador converte exatamente em `ticks` de 90 kHz (ele trunca).
fn video_span(ticks: u64) -> Duration {
    Duration::from_secs_f64((ticks.min(u64::from(u32::MAX / 2)) as f64 + 0.5) / 90_000.0)
}

fn media_track(codec: RTCRtpCodecCapability, id: &str) -> Arc<TrackLocalStaticSample> {
    Arc::new(TrackLocalStaticSample::new(codec, id.to_owned(), "keep".to_owned()))
}

fn merge_report(feedback: &mut Feedback, backoff: Option<u32>, loss: f32, hold: bool) {
    if let Some(kbps) = backoff {
        feedback.backoff_kbps =
            Some(feedback.backoff_kbps.map_or(kbps, |current| current.min(kbps)));
    }
    feedback.loss = feedback.loss.max(loss);
    feedback.hold_increase |= hold;
}

// Um escritor serial por geração. A guarda não retém a trava durante o I/O.
struct VideoWrite<'a> {
    host: &'a Host,
    id: &'a str,
    generation: u64,
    rate: u32,
}

impl Drop for VideoWrite<'_> {
    fn drop(&mut self) {
        let mut peers = self.host.lock();
        self.host.writing_kbps.fetch_sub(self.rate, Ordering::Relaxed);
        if let Some(peer) = peers.get_mut(self.id).filter(|p| p.generation == self.generation)
            && let Some(video) = &mut peer.video
        {
            video.in_flight = 0;
        }
    }
}

async fn write_video(
    track: Arc<TrackLocalStaticSample>,
    mut queue: mpsc::Receiver<OutboundVideo>,
    current_epoch: Arc<AtomicU64>,
    light_generation: Arc<AtomicU64>,
    peer_id: (std::sync::Weak<Host>, String, u64),
    metrics: Option<Arc<CopyMetrics>>,
) {
    let mut clock = VideoClock::default();
    #[cfg(test)]
    let mut anchor = quality_test::VideoAnchor::default();
    let mut needs_keyframe = true;
    while let Some(frame) = queue.recv().await {
        if frame.epoch != current_epoch.load(Ordering::Relaxed) {
            continue;
        }
        if !frame_is_current(&frame, &light_generation) {
            needs_keyframe = true;
            continue;
        }
        if needs_keyframe && !frame.keyframe {
            continue;
        }
        clock.align(&track, frame.time).await;
        let Some(host) = peer_id.0.upgrade() else { break };
        let pc = host
            .lock()
            .get(&peer_id.1)
            .filter(|p| p.generation == peer_id.2)
            .and_then(|p| p.pc.clone());
        let Some(pc) = pc else { break };
        let pair = pc.dtls_transport().ice_transport().get_selected_candidate_pair().await;
        let (writing, unpaused) = {
            let mut peers = host.lock();
            let used = host.charged_kbps(&peers);
            let budget = host.common_kbps.load(Ordering::Relaxed);
            let budget = host.rtp_budget(&peers, budget);
            let Some(peer) = peers.get_mut(&peer_id.1).filter(|p| p.generation == peer_id.2) else {
                break;
            };
            let connected = peer.connected();
            let Some(video) = &mut peer.video else { break };
            video.select(pair.as_ref().and_then(|pair| through_relay(pair, &peer.relays)));
            if frame.epoch != current_epoch.load(Ordering::Acquire) {
                needs_keyframe = true;
                continue;
            }
            let queued = video.queued_promotion.filter(|p| p.time == frame.time);
            let reservation = if queued.is_some() {
                video.committed
            } else if let Some((until, rate)) = video.draining_main
                && frame.light_generation.is_none()
                && (video.chain_since..=until).contains(&frame.time)
            {
                video.reserved.max(rate)
            } else {
                video.reserved
            };
            if !connected
                || video.paused
                || (frame.light_generation.is_some()
                    && video.loan_until.is_some_and(|end| host.video_now() >= end))
                || used > budget
                || frame.bitrate_kbps == 0
                || !frame_is_current(&frame, &light_generation)
                || !video.bound()
                || frame.bitrate_kbps > reservation
                || (video.selected.unwrap_or(true) && frame.bitrate_kbps > RELAY_CEILING_KBPS)
            {
                if let Some(promotion) = queued {
                    video.record_probe_end(promotion.loan_until, host.video_now());
                    video.pause_video();
                }
                needs_keyframe = true;
                if frame.time >= video.chain_since {
                    video.lose_chain();
                }
                continue;
            }
            if let Some(promotion) = queued {
                let mut reports = peer.reports.lock().unwrap_or_else(|e| e.into_inner());
                let now = host.video_now();
                if !frame.keyframe
                    || promotion.loan_until.is_some_and(|end| now >= end)
                    || frame.light_generation.is_some()
                    || video.proof != promotion.required
                    || video
                        .pending
                        .is_none_or(|(p, until)| p != VideoProfile::Main || now >= until)
                    || promotion.light_generation != light_generation.load(Ordering::Acquire)
                    || !video.can_request(VideoProfile::Light)
                    || !video.can_request(VideoProfile::Main)
                    || frame.bitrate_kbps > video.grant[0]
                    || !video.proof_valid(now, &reports)
                {
                    let failure = promotion
                        .loan_until
                        .into_iter()
                        .chain(video.pending.map(|(_, deadline)| deadline))
                        .fold(now, Instant::min);
                    video.record_probe_end(promotion.loan_until, now);
                    video.loan_until = None;
                    video.pause_video();
                    video.prefer_light = true;
                    video.evidence.promotion_failed(failure);
                    video.negative_until = Some(failure + Duration::from_secs(30));
                    needs_keyframe = true;
                    continue;
                }
                video.finish_switch(VideoProfile::Main, frame.time, now);
                video.protected = true;
                video.committed = 0;
                video.reserved = frame.bitrate_kbps;
                *reports = Reports::default();
                if promotion.missed_main {
                    video.needs_keyframe = true;
                    host.request_keyframe(VideoProfile::Main);
                }
                if let Some(m) = &video.metrics {
                    if promotion.loan_until.is_some() {
                        m.writes.lock().unwrap().outcome = Some("promoted");
                    }
                    m.switches.fetch_add(1, Ordering::Relaxed);
                }
            }
            #[cfg(test)]
            if let Some(probe) = host.gate.probe.get() {
                probe.check(video, frame.light_generation);
            }
            debug_assert_eq!(video.in_flight, 0);
            video.last_started = Some(frame.time);
            if video.draining_main.is_some_and(|(until, _)| frame.time >= until) {
                video.draining_main = None;
            }
            video.in_flight = frame.bitrate_kbps;
            host.writing_kbps.fetch_add(video.in_flight, Ordering::Relaxed);
            // A API também retorna sucesso com a trilha inativa. Só um IDR
            // leve escrito com o vínculo ativo pode habilitar a transição.
            let check_light =
                host.adaptive_delivery && frame.light_generation.is_some() && frame.keyframe;
            let unpaused = (metrics.is_some() || check_light)
                .then(|| video.binding.lock().unwrap().paused.clone())
                .flatten()
                .filter(|paused| !paused());
            (
                VideoWrite {
                    host: &host,
                    id: &peer_id.1,
                    generation: peer_id.2,
                    rate: video.in_flight,
                },
                unpaused,
            )
        };
        let size = frame.data.len();
        let write = send(&track, frame.data, Duration::ZERO);
        #[cfg(test)]
        let write = anchor.observe(&host, peer_id.2, frame.time, write);
        needs_keyframe = !write.await;
        let accepted = !needs_keyframe && unpaused.is_some_and(|paused| !paused());
        let record_light = host.adaptive_delivery && frame.keyframe && accepted;
        #[cfg(test)]
        if record_light && frame.light_generation.is_some() {
            fhd_lab::route_trace(peer_id.2, None, None, "light-key", Some(size), "written");
        }
        #[cfg(test)]
        let record_light = record_light || host.fhd_viewer.is_some();
        if record_light
            && !needs_keyframe
            && frame.light_generation.is_some()
            && let Some(v) = host
                .lock()
                .get_mut(&peer_id.1)
                .filter(|p| p.generation == peer_id.2)
                .and_then(|p| p.video.as_mut())
        {
            v.lab.light_epoch = Some(frame.epoch);
            #[cfg(test)]
            if host.remote_lab {
                // A API aceitou a amostra; só o receptor confirma a entrega.
                v.lab.light_accepted += 1;
            }
        }
        drop(writing);
        if let Some(m) = &metrics {
            if needs_keyframe {
                m.failures.fetch_add(1, Ordering::Relaxed);
            } else if accepted {
                m.writes.lock().unwrap().api_accepted(
                    usize::from(frame.light_generation.is_some()),
                    size,
                    frame.bitrate_kbps,
                    host.video_now(),
                );
            }
        }
        if (needs_keyframe || frame.starts_main_trial)
            && let Some(host) = peer_id.0.upgrade()
        {
            let mut peers = host.lock();
            if let Some(peer) = peers.get_mut(&peer_id.1).filter(|p| p.generation == peer_id.2)
                && let Some(video) = &mut peer.video
                && frame.epoch == video.epoch.load(Ordering::Relaxed)
                && frame.time >= video.chain_since
            {
                if needs_keyframe {
                    video.lose_chain();
                    if video.can_request(video.profile)
                        && video.request_recovery(video.profile, Instant::now())
                    {
                        host.request_keyframe(video.profile);
                    }
                } else if video.profile == VideoProfile::Main && video.awaiting_main_trial {
                    video.awaiting_main_trial = false;
                    video.main_trial_until = Some(Instant::now() + Duration::from_secs(5));
                }
            }
        }
    }
}

fn frame_is_current(frame: &OutboundVideo, light_generation: &AtomicU64) -> bool {
    frame
        .light_generation
        .is_none_or(|generation| generation == light_generation.load(Ordering::Acquire))
}

async fn send(track: &TrackLocalStaticSample, data: Bytes, duration: Duration) -> bool {
    if let Err(error) = write_media(track, data, duration).await {
        log::debug!("mídia não enviada: {error}");
        return false;
    }
    true
}

async fn write_media(
    track: &TrackLocalStaticSample,
    data: Bytes,
    duration: Duration,
) -> webrtc::error::Result<()> {
    let sample = Sample { data, duration, ..Default::default() };
    let sent_at = HeaderExtension::AbsSendTime(AbsSendTimeExtension::new(SystemTime::now()));
    track.write_sample_with_extensions(&sample, &[sent_at]).await
}

fn default_stun() -> Vec<RTCIceServer> {
    vec![RTCIceServer {
        urls: vec!["stun:stun.cloudflare.com:3478".to_owned()],
        ..Default::default()
    }]
}

/// A lista do servidor, ou o STUN padrão quando nada nela serve.
fn ice_or_default(list: Vec<IceServer>) -> Vec<RTCIceServer> {
    let usable = usable_ice_servers(list);
    if usable.is_empty() { default_stun() } else { usable }
}

/// A pilha ICE usada aqui fala STUN e TURN sobre UDP. Espectadores em redes fechadas
/// ainda usam TURN por TCP do lado deles.
fn usable_ice_servers(list: Vec<IceServer>) -> Vec<RTCIceServer> {
    list.into_iter()
        .filter_map(|server| {
            let username = server.username.unwrap_or_default();
            let credential = server.credential.unwrap_or_default();
            let has_login = !username.is_empty() && !credential.is_empty();
            let urls: Vec<String> = server
                .urls
                .into_iter()
                .filter(|url| {
                    let allowed = if url.starts_with("stun:") {
                        true
                    } else {
                        has_login
                            && url.starts_with("turn:")
                            && !url.contains("transport=tcp")
                            && !url.contains(":53?")
                            && !url.ends_with(":53")
                    };
                    // Um endereço que a pilha ICE não entende faria a conexão toda falhar.
                    allowed && webrtc::ice::url::Url::parse_url(url).is_ok()
                })
                .collect();
            (!urls.is_empty()).then_some(RTCIceServer { urls, username, credential })
        })
        .collect()
}

/// O Keep usa um único transporte BUNDLE. Não escolher entre credenciais
/// de transportes diferentes.
fn answer_ufrag(sdp: &str) -> Option<&str> {
    let mut fragments = sdp.lines().filter_map(|line| line.strip_prefix("a=ice-ufrag:"));
    fragments.next().filter(|first| {
        (4..=256).contains(&first.len())
            && first.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
            && fragments.all(|other| other == *first)
    })
}

/// Clientes legados podem omitir o fragmento. Quando presente, cada
/// identificação explícita deve corresponder à resposta desta tentativa.
fn matches_ice_generation(line: &str, username: Option<&str>, expected: Option<&str>) -> bool {
    if username.is_some() && username != expected {
        return false;
    }
    let mut extensions = line.split_ascii_whitespace().skip(8);
    while let Some(key) = extensions.next() {
        let value = extensions.next();
        if key.eq_ignore_ascii_case("ufrag") && (value.is_none() || value != expected) {
            return false;
        }
    }
    true
}

/// O terceiro campo de um candidato é o protocolo.
fn is_udp(candidate: &str) -> bool {
    candidate.split_whitespace().nth(2).is_none_or(|protocol| protocol.eq_ignore_ascii_case("udp"))
}

async fn add_candidate(pc: &RTCPeerConnection, candidate: RTCIceCandidateInit) {
    // Um candidato vazio apenas marca o fim da lista.
    if candidate.candidate.is_empty() {
        return;
    }
    if let Err(error) = pc.add_ice_candidate(candidate).await {
        log::debug!("candidato ignorado: {error}");
    }
}

fn close_later(pc: Option<Arc<RTCPeerConnection>>) {
    if let Some(pc) = pc {
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), pc.close()).await;
        });
    }
}

enum FeedbackTarget {
    Viewer(std::sync::Weak<Host>, String, u64),
    WhipVideo(u32, Arc<AtomicBool>),
    WhipAudio(u32),
}

impl FeedbackTarget {
    fn whip(is_video: bool, keyframe: &Arc<AtomicBool>, ssrc: u32) -> Option<Self> {
        // As duas trilhas da publicação compartilham a estimativa de perda.
        Some(if is_video { Self::WhipVideo(ssrc, keyframe.clone()) } else { Self::WhipAudio(ssrc) })
    }

    fn request(&self) {
        match self {
            Self::WhipAudio(_) => {}
            Self::WhipVideo(_, wanted) => wanted.store(true, Ordering::Release),
            Self::Viewer(host, id, generation) => {
                let Some(host) = host.upgrade() else { return };
                let peers = host.lock();
                if let Some(peer) = peers.get(id).filter(|peer| peer.generation == *generation)
                    && let Some(video) = &peer.video
                    && video.active(&host.light_generation)
                {
                    host.request_keyframe(video.profile);
                }
            }
        }
    }
}

/// Lê o RTCP de um envio até a conexão fechar.
async fn read_feedback(
    sender: Arc<RTCRtpSender>,
    reports: Arc<Mutex<Reports>>,
    target: Option<FeedbackTarget>,
    metrics: Option<Arc<CopyMetrics>>,
) {
    while let Ok((packets, _)) = sender.read_rtcp().await {
        handle_feedback(&packets, &reports, target.as_ref(), metrics.as_deref());
    }
}

fn handle_feedback(
    packets: &[Box<dyn webrtc::rtcp::packet::Packet + Send + Sync>],
    reports: &Mutex<Reports>,
    target: Option<&FeedbackTarget>,
    metrics: Option<&CopyMetrics>,
) {
    let Some(target) = target else { return };
    // Um RTCP composto chega inteiro a cada leitor citado. Na publicação WHIP
    // só a trilha correspondente pode consumir o contador de sua SSRC.
    let own = match target {
        FeedbackTarget::WhipAudio(ssrc) | FeedbackTarget::WhipVideo(ssrc, _) => Some(*ssrc),
        FeedbackTarget::Viewer(..) => None,
    };
    let accepts = |ssrc| own.is_none_or(|id| id == ssrc);
    if let Some(m) = metrics {
        m.rtcp.fetch_add(packets.len() as u64, Ordering::Relaxed);
    }
    for packet in packets {
        let packet = packet.as_any();
        let pli =
            packet.downcast_ref::<PictureLossIndication>().is_some_and(|p| accepts(p.media_ssrc));
        let fir = packet
            .downcast_ref::<FullIntraRequest>()
            .is_some_and(|p| own.is_none() || p.fir.iter().any(|entry| accepts(entry.ssrc)));
        if pli || fir {
            target.request();
        }
        let mut reports = reports.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(target, FeedbackTarget::WhipVideo(..)) {
            reports.whip_requests.pli += u32::from(pli);
            reports.whip_requests.fir += u32::from(fir);
        }
        use webrtc::rtcp::transport_feedbacks::transport_layer_nack::TransportLayerNack;
        if matches!(target, FeedbackTarget::Viewer(..))
            && packet.downcast_ref::<TransportLayerNack>().is_some_and(|n| !n.nacks.is_empty())
        {
            reports.last_nack = Some(Instant::now());
        } else if let Some(remb) = packet.downcast_ref::<ReceiverEstimatedMaximumBitrate>() {
            reports.estimate((remb.bitrate / 1000.0) as u32);
        } else if let Some(report) = packet.downcast_ref::<ReceiverReport>() {
            let blocks = report.reports.iter().filter(|r| accepts(r.ssrc));
            let Some(worst) = blocks.clone().map(|r| r.fraction_lost).max() else { continue };
            for r in blocks {
                let lost = reports.count_lost(r.ssrc, r.total_lost, r.last_sequence_number);
                // Nem toda VPS emite PLI por fragmento perdido. O contador também
                // detecta perdas pequenas demais para aparecerem em fraction_lost.
                if lost && matches!(target, FeedbackTarget::WhipVideo(..)) {
                    reports.whip_requests.loss += 1;
                    log::debug!(target: "keep::video_diagnostics", "VPS pedido_idr=perda_rtcp");
                    target.request();
                }
            }
            let loss = f32::from(worst) / 256.0;
            reports.record_loss(loss, Instant::now());
        }
    }
}

fn opus_capability() -> RTCRtpCodecCapability {
    RTCRtpCodecCapability {
        mime_type: MIME_TYPE_OPUS.to_owned(),
        clock_rate: 48_000,
        channels: 2,
        sdp_fmtp_line: OPUS_FMTP.to_owned(),
        rtcp_feedback: Vec::new(),
    }
}

fn h264_capability_for(fmtp: &str) -> RTCRtpCodecCapability {
    let feedback = |typ: &str, parameter: &str| RTCPFeedback {
        typ: typ.to_owned(),
        parameter: parameter.to_owned(),
    };
    RTCRtpCodecCapability {
        mime_type: MIME_TYPE_H264.to_owned(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: fmtp.to_owned(),
        // `nack` e `nack pli` são acrescentados por `configure_nack`.
        rtcp_feedback: vec![feedback("goog-remb", ""), feedback("ccm", "fir")],
    }
}

#[path = "rtc_h264.rs"]
mod rtc_h264;
#[path = "rtc_priority.rs"]
mod rtc_priority;
#[path = "rtc_whip.rs"]
mod rtc_whip;

#[cfg(test)]
#[path = "rtc_browser_test.rs"]
mod browser_test;
#[path = "rtc_fhd_lab.rs"]
mod fhd_lab;
#[cfg(test)]
#[path = "rtc_quality_test.rs"]
mod quality_test;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_offer_recognizes_a_burst_above_the_ceiling() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // 60 quadros por segundo; `kbps` é a taxa de cada segundo.
        let offer = |rates: &[u64]| {
            let mut offer = MainOffer::default();
            for (s, kbps) in rates.iter().enumerate() {
                for i in 0..60 {
                    let time = at(s as u64 * 1_000 + i * 1_000 / 60);
                    offer.record(time, (kbps * 1_000 / 8 / 60) as usize);
                }
            }
            offer
        };
        // Live de 22/12: cena calma e depois 20 Mbps com teto de 11.
        let calm_then_action = offer(&[6_900, 6_700, 20_400, 6_000, 6_000]);
        assert!(!calm_then_action.burst(at(1_990), 11_000));
        assert!(calm_then_action.burst(at(2_990), 11_000));
        assert!(calm_then_action.burst(at(3_900), 11_000), "relatório do segundo seguinte");
        assert!(!calm_then_action.burst(at(4_990), 11_000), "o pico já passou");
        // No teto, com a folga normal do encoder, não é pico.
        assert!(!offer(&[11_000, 12_800, 11_000]).burst(at(2_990), 11_000));
        // Em 4K, 20 Mbps cabem no teto.
        assert!(!offer(&[20_400, 20_400]).burst(at(1_990), 22_000));
        assert!(!MainOffer::default().burst(at(0), 11_000));
    }

    #[test]
    fn an_answer_without_a_relay_is_reused_only_briefly() {
        let server =
            |url: &str| vec![RTCIceServer { urls: vec![url.to_owned()], ..Default::default() }];
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut cache = IceCache::default();
        assert!(cache.get(start).is_none());

        cache.put(start, server("stun:stun.example:3478"));
        // Quem entra logo em seguida não espera outra consulta.
        assert!(cache.get(after(9)).is_some());
        assert!(cache.get(after(10)).is_none());

        cache.put(start, server("turn:relay.example:3478"));
        assert!(cache.get(after(29 * 60)).is_some());
        assert!(cache.get(after(30 * 60)).is_none());
    }
    use webrtc::ice_transport::ice_candidate::RTCIceCandidate;

    type Route = (RTCIceCandidatePair, HashSet<SocketAddr>);

    #[tokio::test]
    async fn offers_h264_and_stereo_opus_with_bandwidth_feedback() {
        let (tx, rx) = mpsc::unbounded_channel();
        let server = Server::new("http://127.0.0.1:9").unwrap();
        let host = Host::new(server, "room01".into(), String::new(), tx, Arc::default()).unwrap();
        let sdp = quality_test::local_offer(&host, rx).await;
        assert!(sdp.contains("profile-level-id=42e01f"));
        assert!(sdp.contains("sprop-stereo=1"));
        assert!(sdp.contains("goog-remb"));
        assert!(sdp.contains("abs-send-time"));
        assert!(sdp.contains("nack pli"));
        assert!(!sdp.contains("transport-cc"));
        assert_eq!(sdp.matches("a=sendonly").count(), 2);
        assert_eq!(sdp.matches("a=msid:keep ").count(), 2);
        host.close().await;
        assert_eq!(host.connected(), 0);
    }

    #[test]
    fn profile_summary_parallel_light_needs_two_active_streams_in_the_same_generation() {
        use VideoProfile::{Light, Main};
        let (queue, _rx) = mpsc::channel(1);
        let mut v = PeerVideo::new(queue);
        let generation = AtomicU64::new(4);
        let sdp = format!(
            "m=video 9 UDP/TLS/RTP/SAVPF 102\na=mid:v\na=rtpmap:102 H264/90000\na=fmtp:102 {H264_FMTP}\n"
        );
        v.binding.lock().unwrap().caps = Some(ReceiverCaps::new(&sdp, &sdp, 102).unwrap());
        v.binding.lock().unwrap().paused = Some(Arc::new(|| false));
        v.profile = Light;
        v.router.streams[1] =
            Some(Stream { format: (960, 540, 30), sps: [0x42, 0xc0, 31], generation: Some(4) });
        v.lab.return_kbps = 2000;
        assert_eq!(v.data_delivery(&generation), None);
        v.reserved = 1500;
        v.needs_keyframe = false;
        v.lab.light_epoch = Some(v.epoch.load(Ordering::Acquire));
        assert_eq!(v.data_delivery(&generation), Some((Light, false)));
        v.lab.key_sent = true;
        assert_eq!(v.data_delivery(&generation), Some((Main, true)));
        generation.store(5, Ordering::Release);
        assert_eq!(v.data_delivery(&generation), Some((Main, false)));
        generation.store(4, Ordering::Release);
        v.binding.lock().unwrap().paused = Some(Arc::new(|| true));
        assert_eq!(v.data_delivery(&generation), Some((Main, false)));
        v.binding.lock().unwrap().paused = Some(Arc::new(|| false));
        v.epoch.fetch_add(1, Ordering::AcqRel);
        assert_eq!(v.data_delivery(&generation), Some((Main, false)));
        v.lab.light_epoch = Some(v.epoch.load(Ordering::Acquire));
        assert_eq!(v.data_delivery(&generation), Some((Main, true)));
        v.pause_video();
        assert_eq!(v.data_delivery(&generation), Some((Main, false)));
    }

    #[test]
    fn a_blocked_video_receiver_does_not_hold_up_the_other_receiver() {
        let (slow, mut slow_rx) = mpsc::channel(1);
        let (fast, mut fast_rx) = mpsc::channel(2);
        let mut slow = PeerVideo::new(slow);
        let mut fast = PeerVideo::new(fast);
        let frame = |ms, keyframe| OutboundVideo {
            data: Bytes::from_static(b"video"),
            time: Duration::from_millis(ms),
            keyframe,
            epoch: 0,
            starts_main_trial: false,
            light_generation: None,
            bitrate_kbps: 0,
        };
        assert!(slow.enqueue(&frame(1, true)));
        assert!(fast.enqueue(&frame(1, true)));
        use VideoProfile::{Light, Main};
        let now = Instant::now();
        fast_rx.try_recv().unwrap();
        for ms in 2..=121 {
            slow.full_in_window = false;
            assert!(!slow.enqueue(&frame(ms, false)));
            assert!(slow.full_in_window);
            assert!(!slow.request_recovery(Main, now));
            assert!(fast.enqueue(&frame(ms, false)));
            assert_eq!(fast_rx.try_recv().unwrap().time, Duration::from_millis(ms));
        }
        assert_eq!(slow_rx.try_recv().unwrap().time, Duration::from_millis(1));
        assert!(slow.request_recovery(Main, now));
        assert!(!slow.request_recovery(Main, now + Duration::from_millis(499)));
        let later = now + Duration::from_millis(500);
        assert!(slow.request_recovery(Main, later));
        assert!(slow.enqueue(&frame(122, true)));
        slow_rx.try_recv().unwrap();
        assert!(!slow.request_recovery(Main, later + Duration::from_secs(1)));
        slow.pending = Some((Light, later + Duration::from_secs(5)));
        assert_eq!(slow.route(Light, &frame(120, true), later), VideoRoute::Recover);
        assert!(slow.request_recovery(Light, later));
        assert!(slow.enqueue(&frame(123, false)));
        slow_rx.try_recv().unwrap();
        slow.reset_transport();
        assert!(slow.request_recovery(Main, later));
        assert!(!slow.request_recovery(Light, later));
    }

    #[test]
    fn a_quality_switch_waits_for_a_newer_keyframe_that_fits_the_queue() {
        let (queue, mut receiver) = mpsc::channel(1);
        let mut video = PeerVideo::new(queue);
        let now = Instant::now();
        let frame = |ms, keyframe| OutboundVideo {
            data: Bytes::from_static(b"video"),
            time: Duration::from_millis(ms),
            keyframe,
            epoch: 0,
            starts_main_trial: false,
            light_generation: None,
            bitrate_kbps: 0,
        };
        use VideoProfile::{Light, Main};
        assert_eq!(video.route(Main, &frame(17, true), now), VideoRoute::Sent);
        video.pending = Some((Light, now + Duration::from_secs(5)));
        assert_eq!(video.route(Light, &frame(33, false), now), VideoRoute::Ignored);
        assert_eq!(video.route(Light, &frame(50, true), now), VideoRoute::Recover);
        assert_eq!(video.profile, Main);
        assert_eq!(receiver.try_recv().unwrap().time, Duration::from_millis(17));
        assert_eq!(video.route(Light, &frame(10, true), now), VideoRoute::Recover);
        assert_eq!(video.route(Main, &frame(33, false), now), VideoRoute::Sent);
        assert_eq!(receiver.try_recv().unwrap().time, Duration::from_millis(33));
        assert_eq!(video.route(Light, &frame(50, true), now), VideoRoute::Switched);
        assert_eq!(video.route(Main, &frame(67, true), now), VideoRoute::Ignored);
        assert_eq!(receiver.try_recv().unwrap().time, Duration::from_millis(50));
        assert_eq!(video.route(Light, &frame(83, false), now), VideoRoute::Sent);
        receiver.try_recv().unwrap();

        video.pending = Some((Main, now + Duration::from_secs(5)));
        video.pending_relay = true;
        let mut main = frame(100, true);
        main.bitrate_kbps = RELAY_CEILING_KBPS + 1_000;
        assert_eq!(video.route(Main, &main, now), VideoRoute::Recover);
        assert_eq!(video.profile, Light);
        main.bitrate_kbps = RELAY_CEILING_KBPS;
        assert_eq!(video.route(Main, &main, now), VideoRoute::Switched);
    }

    #[test]
    fn a_quality_switch_expires_without_stalling() {
        use VideoProfile::{Light, Main};
        let (queue, mut receiver) = mpsc::channel(1);
        let mut video = PeerVideo::new(queue);
        let start = Instant::now();
        let deadline = start + Duration::from_secs(5);
        video.pending = Some((Light, deadline));
        video.evidence.observe(start, None, None, true, 8000);
        video.full_in_window = true;
        for ms in (0..=5000).step_by(20) {
            let time = Duration::from_millis(ms);
            let now = start + time;
            let mut frame = OutboundVideo {
                data: Bytes::new(),
                time,
                keyframe: ms == 0,
                epoch: 0,
                starts_main_trial: false,
                light_generation: None,
                bitrate_kbps: 0,
            };
            assert_eq!(video.route(Main, &frame, now), VideoRoute::Sent);
            assert_eq!(receiver.try_recv().unwrap().time, time);
            if ms > 0 {
                frame.time -= Duration::from_millis(10);
                frame.keyframe = true;
                let expected =
                    if now < deadline { VideoRoute::Recover } else { VideoRoute::Ignored };
                assert_eq!(video.route(Light, &frame, now), expected);
            }
            assert_eq!(video.profile, Main);
            assert_eq!(video.pending, (now < deadline).then_some((Light, deadline)));
        }
        assert!(!video.evidence.suspect());
        assert!(video.full_in_window);
    }

    #[test]
    fn an_old_attempt_never_removes_the_one_that_replaced_it() {
        let (outgoing, _incoming) = mpsc::unbounded_channel();
        let server = Server::new("http://localhost:1").unwrap();
        let host =
            Host::new(server, "room01".into(), String::new(), outgoing, Arc::default()).unwrap();
        let peer = |generation| Peer {
            generation,
            pc: None,
            feedback: Vec::new(),
            video: None,
            audio: None,
            audio_track: None,
            pending: Vec::new(),
            ice_before_offer: Some(Vec::new()),
            viewer_ufrag: None,
            answered: false,
            reports: Arc::default(),
            relays: HashSet::new(),
        };
        // Duas threads largam juntas: uma desiste da tentativa 1, a outra a substitui.
        const ROUNDS: usize = 500_000;
        let start = std::sync::Barrier::new(2);
        let done = std::sync::Barrier::new(2);
        let lost = std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..ROUNDS {
                    start.wait();
                    host.remove_if("viewer", 1);
                    done.wait();
                }
            });
            let mut lost = 0;
            for _ in 0..ROUNDS {
                host.lock().insert("viewer".into(), peer(1));
                start.wait();
                host.lock().insert("viewer".into(), peer(2));
                done.wait();
                lost += usize::from(!host.is_current("viewer", 2));
            }
            lost
        });
        assert_eq!(lost, 0, "a conexão nova foi removida {lost} vezes");
    }

    #[test]
    fn a_rejected_video_section_does_not_enable_the_media_queue() {
        assert!(answer_accepts_video("m=video 9 UDP/TLS/RTP/SAVPF 102\r\na=recvonly\r\n"));
        assert!(!answer_accepts_video("m=video 0 UDP/TLS/RTP/SAVPF 102\r\na=recvonly\r\n"));
        assert!(!answer_accepts_video("m=video 9 UDP/TLS/RTP/SAVPF 102\r\na=sendonly\r\n"));
        assert!(!answer_accepts_video("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=recvonly\r\n"));
    }

    /// Um par em uso, com o tipo de cada lado; o remoto fica em 203.0.113.9:5000.
    fn route(local: RTCIceCandidateType, remote: RTCIceCandidateType) -> Route {
        let local = RTCIceCandidate { typ: local, ..Default::default() };
        let remote = RTCIceCandidate {
            typ: remote,
            address: "203.0.113.9".to_owned(),
            port: 5000,
            ..Default::default()
        };
        (RTCIceCandidatePair::new(local, remote), HashSet::new())
    }

    const HOST: RTCIceCandidateType = RTCIceCandidateType::Host;
    const SRFLX: RTCIceCandidateType = RTCIceCandidateType::Srflx;
    const PRFLX: RTCIceCandidateType = RTCIceCandidateType::Prflx;
    const RELAY: RTCIceCandidateType = RTCIceCandidateType::Relay;

    #[test]
    fn prflx_unannounced_is_unknown() {
        let (pair, announced) = route(HOST, PRFLX);
        let selected = through_relay(&pair, &announced);
        assert_eq!(selected, None);
    }
    #[test]
    fn direct_routes_are_not_relayed() {
        assert!(!any_through_relay(&[]));
        for (local, remote) in [(HOST, HOST), (HOST, SRFLX), (SRFLX, PRFLX), (HOST, PRFLX)] {
            assert!(!any_through_relay(&[route(local, remote)]), "{local} {remote}");
        }
    }

    #[test]
    fn a_relay_on_either_side_counts() {
        assert!(any_through_relay(&[route(RELAY, SRFLX)]), "relay local");
        assert!(any_through_relay(&[route(HOST, RELAY)]), "relay remoto");
        assert!(any_through_relay(&[route(RELAY, RELAY)]));
    }

    #[test]
    fn an_offered_relay_counts_only_when_it_is_the_one_in_use() {
        let (pair, mut announced) = route(HOST, PRFLX);
        announced.insert("203.0.113.9:6000".parse().unwrap());
        assert_eq!(through_relay(&pair, &announced), None);
        announced.insert("203.0.113.9:5000".parse().unwrap());
        assert_eq!(through_relay(&pair, &announced), Some(true));
        // Um par direto no mesmo endereço não vira relay.
        let (direct, _) = route(HOST, SRFLX);
        assert_eq!(through_relay(&direct, &announced), Some(false));
    }

    #[test]
    fn one_relayed_viewer_among_many_counts_until_it_leaves_or_changes_route() {
        let mut routes = vec![route(HOST, SRFLX), route(HOST, RELAY), route(HOST, HOST)];
        assert!(any_through_relay(&routes), "espectadores mistos");
        let relayed = routes.remove(1);
        assert!(!any_through_relay(&routes), "o último pelo relay saiu");
        routes.push(relayed);
        assert!(any_through_relay(&routes), "voltou");
        routes[2] = route(HOST, SRFLX);
        assert!(!any_through_relay(&routes), "mudou para a rota direta");
        routes[0] = route(RELAY, HOST);
        assert!(any_through_relay(&routes), "mudou para o relay");
    }

    #[test]
    fn reads_relay_addresses_from_candidate_lines() {
        let line = "candidate:3 1 udp 41885439 104.30.1.9 50000 typ relay raddr 0.0.0.0 rport 0";
        let expected = Some("104.30.1.9:50000".parse().unwrap());
        assert_eq!(relay_address(line), expected);
        assert_eq!(relay_address(&format!("a={line}")), expected);
        assert_eq!(relay_address(&line.replace("relay", "srflx")), None);
        assert_eq!(relay_address(&line.replace("104.30.1.9", "abc.local")), None);
        for other in ["", "a=ice-ufrag:abc", "a=x 1 udp 1 1.2.3.4 5 typ relay"] {
            assert_eq!(relay_address(other), None, "{other}");
        }
    }

    #[test]
    fn ignores_tcp_candidates_but_not_the_end_marker() {
        assert!(is_udp("candidate:0 1 UDP 2122252543 a.local 61401 typ host"));
        assert!(!is_udp("candidate:3 1 TCP 2105524479 a.local 9 typ host tcptype active"));
        assert!(is_udp(""));
    }

    #[test]
    fn video_spans_convert_back_to_exact_ticks() {
        for ticks in (1..20_000).chain([90_000, 1_350_007, 90_000 * 3600]) {
            let converted = (video_span(ticks).as_secs_f64() * 90_000.0) as u32;
            assert_eq!(u64::from(converted), ticks);
        }
    }

    #[test]
    fn video_clock_keeps_capture_gaps_without_rewinding_on_late_frames() {
        let mut clock = VideoClock::default();
        assert_eq!(clock.advance(Duration::from_micros(16_667)), 0);
        assert_eq!(clock.advance(Duration::from_micros(50_000)), 3_000);
        assert_eq!(clock.advance(Duration::from_micros(33_333)), 0);
        assert_eq!(clock.advance(Duration::from_micros(66_667)), 1_500);
    }

    #[test]
    fn fhd_light_nack_marks_only_the_viewers_current_video_feedback() {
        use webrtc::rtcp::transport_feedbacks::transport_layer_nack::{
            NackPair, TransportLayerNack,
        };
        let reports = Mutex::new(Reports::default());
        let keyframe = Arc::new(AtomicBool::new(false));
        let whip = FeedbackTarget::whip(true, &keyframe, 0);
        let target = FeedbackTarget::Viewer(std::sync::Weak::new(), "test".into(), 1);
        let nack =
            || Box::new(TransportLayerNack { nacks: vec![NackPair::new(1)], ..Default::default() });
        let began = Instant::now();
        handle_feedback(&[nack()], &reports, None, None);
        handle_feedback(&[nack()], &reports, whip.as_ref(), None);
        handle_feedback(&[Box::new(TransportLayerNack::default())], &reports, Some(&target), None);
        assert!(reports.lock().unwrap().last_nack.is_none());
        handle_feedback(&[nack()], &reports, Some(&target), None);
        assert!(reports.lock().unwrap().last_nack.is_some_and(|at| at >= began));
        assert!(!keyframe.load(Ordering::Acquire));
    }

    #[test]
    fn whip_uses_the_worst_track_loss_but_only_video_can_request_a_keyframe() {
        use webrtc::rtcp::reception_report::ReceptionReport;

        let reports = Mutex::new(Reports::default());
        let keyframe = Arc::new(AtomicBool::new(false));
        let audio = FeedbackTarget::whip(false, &keyframe, 0);
        let video = FeedbackTarget::whip(true, &keyframe, 0);
        let loss = |fraction_lost| {
            Box::new(ReceiverReport {
                reports: vec![ReceptionReport { fraction_lost, ..Default::default() }],
                ..Default::default()
            })
        };
        let pli = || Box::new(PictureLossIndication::default());
        let feedback = || reports.lock().unwrap().whip_feedback(Instant::now());

        // No P2P, a trilha de áudio não participa da adaptação de vídeo.
        let metrics = CopyMetrics::default();
        handle_feedback(&[loss(128), pli()], &reports, None, Some(&metrics));
        assert_eq!(metrics.rtcp.load(Ordering::Relaxed), 0);
        assert_eq!(feedback().loss, 0.0);

        handle_feedback(&[loss(64), pli()], &reports, audio.as_ref(), None);
        assert!(!keyframe.load(Ordering::Acquire));
        handle_feedback(&[loss(16)], &reports, video.as_ref(), None);
        assert_eq!(feedback().loss, 0.25);

        handle_feedback(&[loss(96), pli()], &reports, video.as_ref(), None);
        assert!(keyframe.load(Ordering::Acquire));
        handle_feedback(&[loss(32)], &reports, audio.as_ref(), None);
        assert_eq!(feedback().loss, 0.375);
    }

    #[test]
    fn receiver_reports_count_new_losses_per_ssrc() {
        let mut r = Reports::default();
        r.count_lost(1, 50, 1_000);
        r.count_lost(2, 0xFF_FFF0, 10);
        assert_eq!(r.take_lost_packets(), None, "a primeira leitura só marca a base");
        r.count_lost(1, 62, 1_100);
        // O contador de 24 bits dá a volta.
        r.count_lost(2, 0x00_0005, 20);
        assert_eq!(r.take_lost_packets(), Some(12 + 21));
        assert_eq!(r.take_lost_packets(), None, "sem RR novo, sem medição");
        // Duplicatas fazem o contador cair: não é perda.
        r.count_lost(1, 60, 1_200);
        assert_eq!(r.take_lost_packets(), Some(0));
        r.count_lost(1, 70, 1_300);
        assert_eq!(r.take_lost_packets(), Some(10));
        // O reenvio por NACK que chega no mesmo ciclo desconta a perda.
        r.count_lost(1, 82, 1_400);
        r.count_lost(1, 71, 1_450);
        assert_eq!(r.take_lost_packets(), Some(1));
        // Sequência que volta é outro fluxo: só refaz a base.
        r.count_lost(1, 5, 10);
        assert_eq!(r.take_lost_packets(), None);
        r.count_lost(1, 8, 20);
        assert_eq!(r.take_lost_packets(), Some(3));
        // SSRCs além do limite são ignoradas.
        for ssrc in 3..20 {
            r.count_lost(ssrc, 0, 0);
            r.count_lost(ssrc, 1, 1);
        }
        assert_eq!(r.loss_counters.len(), MAX_LOSS_COUNTERS);
        assert_eq!(r.take_lost_packets(), Some((MAX_LOSS_COUNTERS - 2) as u32));
    }

    #[test]
    fn whip_consumes_each_congestion_signal_once_and_expires_the_hold() {
        let now = Instant::now();
        let mut reports = Reports::default();
        reports.estimate_at(8_000, now);
        reports.estimate_at(5_000, now);
        reports.record_loss(0.25, now);
        reports.record_loss(0.01, now);
        let first = reports.whip_feedback(now);
        assert_eq!(first.viewers, 1);
        assert!(!first.relayed);
        assert_eq!(first.backoff_kbps, Some(5_000));
        assert_eq!(first.loss, 0.25);
        let next = reports.whip_feedback(now + Duration::from_secs(1));
        assert_eq!(next.backoff_kbps, None);
        assert_eq!(next.loss, 0.0);
        assert!(next.hold_increase);

        reports.estimate_at(3_000, now + Duration::from_secs(2));
        reports.record_loss(0.20, now + Duration::from_secs(2));
        let expired = reports.whip_feedback(now + Duration::from_secs(3) + FEEDBACK_TTL);
        assert_eq!(expired.backoff_kbps, None);
        assert_eq!(expired.loss, 0.0);
        assert!(!expired.hold_increase);
    }

    #[test]
    fn only_a_falling_estimate_signals_congestion() {
        let mut reports = Reports::default();
        for kbps in [137, 147, 400, 390] {
            reports.estimate(kbps);
        }
        assert_eq!(reports.backoff, None);
        reports.estimate(300);
        reports.estimate(320);
        assert_eq!(reports.backoff.map(|(kbps, _)| kbps), Some(300));
    }

    #[test]
    fn ice_urls_the_stack_cannot_parse_are_dropped_and_an_empty_list_falls_back() {
        let servers = usable_ice_servers(vec![IceServer {
            urls: vec!["stun:".into(), "stun:a:porta".into(), "stun:b:3478".into()],
            username: None,
            credential: None,
        }]);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].urls, ["stun:b:3478"]);

        // Nada que sirva: o padrão, em vez de uma configuração sem servidores.
        let useless = vec![IceServer {
            urls: vec!["turn:a:3478?transport=tcp".into()],
            username: Some("u".into()),
            credential: Some("c".into()),
        }];
        assert_eq!(ice_or_default(useless)[0].urls, default_stun()[0].urls);
        assert_eq!(ice_or_default(Vec::new())[0].urls, default_stun()[0].urls);
    }

    #[test]
    fn only_an_answer_is_accepted_as_the_reply() {
        let mut description = RTCSessionDescription::default();
        description.sdp_type = RTCSdpType::Answer;
        assert!(is_answer(&description));
        for other in [RTCSdpType::Offer, RTCSdpType::Pranswer, RTCSdpType::Rollback] {
            description.sdp_type = other;
            assert!(!is_answer(&description), "{other:?}");
        }
    }

    #[tokio::test]
    async fn dropping_a_peer_stops_its_feedback_tasks() {
        let task = tokio::spawn(std::future::pending::<()>());
        let probe = task.abort_handle();
        let peer = Peer {
            generation: 1,
            pc: None,
            feedback: vec![task],
            video: None,
            audio: None,
            audio_track: None,
            pending: Vec::new(),
            ice_before_offer: Some(Vec::new()),
            viewer_ufrag: None,
            answered: false,
            reports: Arc::default(),
            relays: HashSet::new(),
        };
        assert!(!probe.is_finished());
        drop(peer);
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(probe.is_finished(), "a tarefa continuou depois de largar o peer");
    }

    #[test]
    fn keeps_only_udp_relays_with_credentials() {
        let servers = usable_ice_servers(vec![
            IceServer { urls: vec!["stun:a:3478".into()], username: None, credential: None },
            IceServer {
                urls: vec![
                    "turn:a:3478?transport=udp".into(),
                    "turn:a:3478?transport=tcp".into(),
                    "turns:a:5349?transport=tcp".into(),
                    "turn:a:53?transport=udp".into(),
                ],
                username: Some("u".into()),
                credential: Some("c".into()),
            },
            IceServer { urls: vec!["turn:b".into()], username: None, credential: None },
        ]);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[1].urls, ["turn:a:3478?transport=udp"]);
    }
}
