//! Protocolo v1 compartilhado. A oferta de dados nunca autoriza um formato RTP.
use super::*;
use anyhow::ensure;
use webrtc::data_channel::{
    RTCDataChannel, data_channel_init::RTCDataChannelInit, data_channel_state::RTCDataChannelState,
};

// Only the local loopback bench enables this trace. No candidate IDs or payloads.
#[cfg(test)]
pub(super) fn route_trace(
    generation: u64,
    epoch: Option<u32>,
    round: Option<u64>,
    event: &str,
    queue_bytes: Option<usize>,
    outcome: &str,
) {
    use std::sync::OnceLock;
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    if std::env::var("KEEP_TEST_TRACE").as_deref() != Ok("1") {
        return;
    }
    let ms = ORIGIN.get_or_init(Instant::now).elapsed().as_micros() as f64 / 1000.0;
    eprintln!(
        "EDGE-ROUTE {}",
        json!({"side":"host","generation":generation,"epoch":epoch,"round":round,
        "event":event,"localMs":ms,"queueBytes":queue_bytes,"outcome":outcome})
    );
}

// Verificar o relógio também ao acordar. Um futuro de escrita pronto no
// mesmo ciclo em que vence a autorização não pode enfileirar o fragmento.
async fn before_deadline<T>(
    until: Instant,
    send: impl std::future::Future<Output = T>,
) -> Option<T> {
    let mut send = std::pin::pin!(send);
    let guarded = std::future::poll_fn(|cx| {
        if Instant::now() >= until {
            std::task::Poll::Ready(None)
        } else {
            send.as_mut().poll(cx).map(Some)
        }
    });
    tokio::time::timeout_at(until.into(), guarded).await.ok().flatten()
}

const HEADER: usize = 26;
const FRAME: usize = 2 * 1024 * 1024;
const MESSAGE: usize = 16 * 1024;

#[path = "rtc_fhd_capacity.rs"]
mod capacity;
#[path = "rtc_fhd_live.rs"]
mod live;
#[cfg(any(test, feature = "capacity-probe"))]
#[path = "rtc_fhd_probe.rs"]
mod probe;
#[cfg(test)]
#[path = "rtc_fhd_route.rs"]
mod route;
#[path = "rtc_fhd_switch.rs"]
mod switch;
pub(super) use live::Live;
#[cfg(test)]
pub(super) use route::{LEASE as ROUTE_LEASE, Route};
pub(super) use switch::Switch;
#[cfg(test)]
pub(super) use switch::loopback;

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Closed,
    Offered,
    Ready,
}

#[derive(Clone, Copy)]
struct Sent {
    seq: u32,
    pts_us: u64,
    at: Instant,
    delay_round: u32,
}

struct Presented {
    last: Sent,
    first_received: Instant,
    received: Instant,
    max_gap: Duration,
    max_age: Duration,
    max_wait: Duration,
    expired_pending: Option<Duration>,
}

#[derive(Default)]
struct Session {
    epoch: Option<u32>,
    phase: Phase,
    offer: Value,
    limit: usize,
    next: Option<u32>,
    last_pts: Option<u64>,
    need_idr: bool,
    sent: VecDeque<Sent>,
    timely: Option<(u32, Instant)>,
    // Progresso mais recente e pior espera da rodada ainda não consumida.
    presented: Option<Presented>,
    // Último fragmento que send() confirmou nesta época.
    committed: Option<u32>,
    // Diagnóstico apenas. Não retira vídeo nativo nem renova progresso.
    prepared: Option<u32>,
}

pub(super) struct Channels {
    pc: std::sync::Weak<RTCPeerConnection>,
    control: Arc<RTCDataChannel>,
    video: Arc<RTCDataChannel>,
    #[cfg(any(test, feature = "capacity-probe"))]
    probe: tokio::sync::OnceCell<Arc<RTCDataChannel>>,
    #[cfg(any(test, feature = "capacity-probe"))]
    probe_id: AtomicU32,
    session: Mutex<Session>,
    negotiated_limit: std::sync::OnceLock<usize>,
}

impl Session {
    // A idade da AU inclui a ida e a volta pela rede. Na T9 uma confirmação
    // válida em dia também comprova movimento enquanto outra AU está em voo.
    fn progress_wait(&self, au: Sent, now: Instant) -> Duration {
        let since = match self.timely {
            Some((round, at)) if round == au.delay_round => au.at.max(at),
            _ => au.at,
        };
        now.saturating_duration_since(since)
    }

    fn begin(&mut self, epoch: u32, codec: &str, limit: usize) -> Result<String> {
        ensure!(self.epoch.is_none_or(|old| epoch > old));
        ensure!(
            codec.strip_prefix("avc1.").is_some_and(|s| s.len() == 6
                && s.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
        );
        let offer = json!({"type":"hello","version":1,"format":"annex-b","codec":codec,
            "epoch":epoch,"maxMessage":limit,"maxFrame":FRAME});
        let text = offer.to_string();
        ensure!((text.len()..=MESSAGE).contains(&limit));
        *self = Self {
            epoch: Some(epoch),
            phase: Phase::Offered,
            offer,
            limit,
            next: Some(0),
            ..Default::default()
        };
        Ok(text)
    }

    #[cfg(test)]
    fn receive(&mut self, text: &[u8], now: Instant) {
        if let Ok(reply) = serde_json::from_slice::<Value>(text) {
            self.message(reply, text.len(), now);
        }
    }

    fn message(&mut self, reply: Value, size: usize, now: Instant) {
        if size > 512.min(self.limit) {
            return;
        }
        let Some(epoch) = self.epoch else { return };
        if reply["epoch"] != epoch {
            return;
        }
        match reply["type"].as_str() {
            Some("reject" | "stop") => self.phase = Phase::Closed,
            Some("need_idr") if self.ready(epoch) => self.need_idr = true,
            Some("prepared") if self.ready(epoch) && self.prepared.is_none() => {
                self.prepared = self
                    .sent
                    .iter()
                    .find(|au| reply["seq"] == au.seq && reply["ptsUs"] == au.pts_us)
                    .map(|au| au.seq);
            }
            Some("presented") if self.ready(epoch) => {
                if let Some(index) = self
                    .sent
                    .iter()
                    .position(|au| reply["seq"] == au.seq && reply["ptsUs"] == au.pts_us)
                {
                    let last = self.sent[index];
                    let mut max_age = now.saturating_duration_since(last.at);
                    let mut max_wait = self.progress_wait(last, now);
                    // Um desenho pode pular AUs. Verificar a mais antiga da
                    // mesma rodada antes de drenar ou renovar a referência.
                    let mut expired_pending = self
                        .sent
                        .iter()
                        .take(index)
                        .find(|au| au.delay_round == last.delay_round)
                        .filter(|au| self.progress_wait(**au, now) > switch::LAG)
                        .map(|au| now.saturating_duration_since(au.at));
                    if max_age <= switch::LAG {
                        self.timely = Some((last.delay_round, now));
                    }
                    let mut first_received = now;
                    let mut max_gap = Duration::ZERO;
                    if let Some(previous) = &self.presented {
                        first_received = previous.first_received;
                        max_gap =
                            previous.max_gap.max(now.saturating_duration_since(previous.received));
                        // O progresso atravessa as rodadas, o atraso não.
                        if previous.last.delay_round == last.delay_round {
                            max_age = max_age.max(previous.max_age);
                            max_wait = max_wait.max(previous.max_wait);
                            expired_pending = expired_pending.max(previous.expired_pending);
                        }
                    }
                    self.presented = Some(Presented {
                        last,
                        first_received,
                        received: now,
                        max_gap,
                        max_age,
                        max_wait,
                        expired_pending,
                    });
                    self.sent.drain(..=index);
                }
            }
            Some("ready") if self.phase == Phase::Offered => {
                let Some(limit) =
                    reply["maxMessage"].as_u64().and_then(|n| usize::try_from(n).ok())
                else {
                    return;
                };
                let mut expected = self.offer.clone();
                expected["type"] = json!("ready");
                expected["maxMessage"] = json!(limit);
                if (size..=self.limit).contains(&limit) && reply == expected {
                    self.limit = limit;
                    self.phase = Phase::Ready;
                }
            }
            _ => {}
        }
    }

    fn ready(&self, epoch: u32) -> bool {
        self.phase == Phase::Ready && self.epoch == Some(epoch)
    }

    fn admit<'a>(&mut self, au: Au<'a>) -> Result<impl ExactSizeIterator<Item = Bytes> + use<'a>> {
        ensure!(self.ready(au.epoch));
        if self.next != Some(au.seq) || self.last_pts.is_some_and(|pts| pts >= au.pts_us) {
            self.phase = Phase::Closed;
            anyhow::bail!("sequência ou relógio reiniciado")
        }
        ensure!(au.seq != 0 || au.key);
        let packets = fragment(au, self.limit)?;
        self.next = au.seq.checked_add(1);
        self.last_pts = Some(au.pts_us);
        Ok(packets)
    }
}

impl Channels {
    pub(super) async fn create(
        pc: &Arc<RTCPeerConnection>,
        host: std::sync::Weak<Host>,
        viewer: &str,
        generation: u64,
    ) -> Result<Arc<Self>> {
        let control = pc.create_data_channel("keep-fhd-control-v1", None).await?;
        let video = pc
            .create_data_channel(
                "keep-fhd-video-v1",
                Some(RTCDataChannelInit {
                    ordered: Some(false),
                    max_retransmits: Some(0),
                    ..Default::default()
                }),
            )
            .await?;
        let pair = Arc::new(Self {
            pc: Arc::downgrade(pc),
            control,
            video,
            #[cfg(any(test, feature = "capacity-probe"))]
            probe: Default::default(),
            #[cfg(any(test, feature = "capacity-probe"))]
            probe_id: Default::default(),
            session: Mutex::default(),
            negotiated_limit: std::sync::OnceLock::new(),
        });
        let weak = Arc::downgrade(&pair);
        let id = viewer.to_owned();
        pair.control.on_message(Box::new(move |msg| {
            if msg.is_string
                && msg.data.len() <= 512
                && let Ok(reply) = serde_json::from_slice::<Value>(&msg.data)
                && let Some(pair) = weak.upgrade()
                && let Some(host) = host.upgrade()
            {
                // A prova é da conexão, inclusive antes do hello e após stop.
                // Não adquirir peers enquanto se detém o mutex da sessão.
                if msg.data.len() > pair.control_limit() {
                    return Box::pin(async {});
                }
                #[cfg(any(test, feature = "capacity-probe"))]
                if reply["type"] == "probe_result" {
                    host.on_probe_result(&id, generation, &pair, &reply);
                    return Box::pin(async {});
                }
                if reply["type"] == "route_status" {
                    #[cfg(test)]
                    route_trace(
                        generation,
                        None,
                        reply["round"].as_u64(),
                        "reply",
                        None,
                        "received",
                    );
                    host.route_status(&id, generation, &reply);
                } else if reply["type"] == "fallback" {
                    host.on_fhd_fallback(&id, generation, &pair, &reply);
                } else if reply["type"] == "pause"
                    || matches!(reply["type"].as_str(), Some("reject" | "stop"))
                {
                    host.on_fhd_pause(&id, generation, &pair, reply, msg.data.len());
                } else {
                    let now = host.video_now();
                    pair.session.lock().unwrap().message(reply, msg.data.len(), now);
                }
            }
            Box::pin(async {})
        }));
        Ok(pair)
    }

    fn open(&self) -> bool {
        self.control.ready_state() == RTCDataChannelState::Open
            && self.video.ready_state() == RTCDataChannelState::Open
    }

    fn control_limit(&self) -> usize {
        self.negotiated_limit.get().copied().unwrap_or(0).min(512)
    }

    async fn message_limit(&self) -> Result<usize> {
        if let Some(&limit) = self.negotiated_limit.get() {
            return Ok(limit);
        }
        let pc = self.pc.upgrade().ok_or_else(|| anyhow::anyhow!("peer encerrado"))?;
        let local = pc.local_description().await.ok_or_else(|| anyhow::anyhow!("sem oferta"))?;
        let remote =
            pc.remote_description().await.ok_or_else(|| anyhow::anyhow!("sem resposta"))?;
        let limit = advertised(&local.sdp)?.min(advertised(&remote.sdp)?);
        Ok(*self.negotiated_limit.get_or_init(|| limit))
    }

    pub(super) async fn hello(&self, epoch: u32, codec: &str) -> Result<()> {
        ensure!(self.open());
        let limit = self.message_limit().await?;
        let text = self.session.lock().unwrap().begin(epoch, codec, limit)?;
        ensure!(text.len() <= self.control_limit());
        self.control.send_text(text).await?;
        Ok(())
    }

    pub(super) fn ready(&self, epoch: u32) -> bool {
        self.open() && self.session.lock().unwrap().ready(epoch)
    }

    pub(super) fn rejected(&self, epoch: u32) -> bool {
        let session = self.session.lock().unwrap();
        session.epoch == Some(epoch) && session.phase == Phase::Closed
    }

    #[cfg(test)]
    pub(super) fn take_idr(&self, epoch: u32) -> bool {
        let mut session = self.session.lock().unwrap();
        session.ready(epoch) && std::mem::take(&mut session.need_idr)
    }

    // Sincronizar o ensaio de loopback sem consumir o pedido do escritor.
    #[cfg(test)]
    pub(super) fn idr_pending(&self) -> bool {
        self.session.lock().unwrap().need_idr
    }

    // Um único escritor. A admissão aqui só verifica o protocolo de dados.
    #[cfg(test)]
    pub(super) async fn send(&self, au: Au<'_>) -> Result<()> {
        let packets = self.session.lock().unwrap().admit(au)?;
        for packet in packets {
            ensure!(self.ready(au.epoch));
            ensure!(self.video.send(&packet).await? == packet.len());
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Au<'a> {
    pub epoch: u32,
    pub seq: u32,
    pub pts_us: u64,
    pub key: bool,
    pub bytes: &'a [u8],
}

fn fragment(au: Au<'_>, limit: usize) -> Result<impl ExactSizeIterator<Item = Bytes>> {
    let total = au.bytes.len();
    ensure!((1..=FRAME).contains(&total) && au.pts_us < (1 << 53));
    let size = ceiling(limit)? - HEADER;
    let count = u16::try_from(total.div_ceil(size))?;
    Ok(au.bytes.chunks(size).enumerate().map(move |(index, chunk)| {
        let mut packet = Vec::with_capacity(HEADER + chunk.len());
        packet.extend([1, u8::from(au.key)]);
        packet.extend(au.epoch.to_be_bytes());
        packet.extend(au.seq.to_be_bytes());
        packet.extend(au.pts_us.to_be_bytes());
        packet.extend((index as u16).to_be_bytes());
        packet.extend(count.to_be_bytes());
        packet.extend((total as u32).to_be_bytes());
        packet.extend_from_slice(chunk);
        packet.into()
    }))
}

fn ceiling(limit: usize) -> Result<usize> {
    ensure!(limit == 0 || (HEADER + 1..=u32::MAX as usize).contains(&limit));
    Ok(if limit == 0 { MESSAGE } else { limit.min(MESSAGE) })
}

// O transporte público da crate não expõe o máximo efetivo de envio. Ler as
// duas descrições aplicadas, sem modificá-las. RFC 8841: ausente = 64 KiB.
fn advertised(sdp: &str) -> Result<usize> {
    let mut app = false;
    let mut found = false;
    let mut value = None;
    for line in sdp.lines() {
        if line.starts_with("m=") {
            app = line.starts_with("m=application ");
            if app {
                ensure!(
                    !found && line.split_ascii_whitespace().nth(1).is_some_and(|port| port != "0")
                );
                found = true;
            }
        } else if app && line.starts_with("a=max-message-size") {
            let raw = line
                .strip_prefix("a=max-message-size:")
                .ok_or_else(|| anyhow::anyhow!("atributo SCTP"))?;
            ensure!(value.is_none() && raw.bytes().all(|b| b.is_ascii_digit()));
            value = Some(raw.parse::<u32>()? as usize);
        }
    }
    ensure!(found);
    ceiling(value.unwrap_or(65536))
}

#[cfg(test)]
pub(super) fn sample(seq: u32) -> Au<'static> {
    Au { epoch: 7, seq, pts_us: 100 + u64::from(seq), key: seq == 0, bytes: &[0xaa, 0xbb, 0xcc] }
}

#[test]
fn fhd_channel_requires_exact_acceptance_and_a_new_epoch_after_restart() {
    let ready = json!({"type":"ready","version":1,"epoch":7,"format":"annex-b",
        "codec":"avc1.42c02a","maxMessage":256,"maxFrame":2097152});
    for (field, value) in [
        ("version", json!(2)),
        ("format", json!("avcc")),
        ("codec", json!("avc1.42e01f")),
        ("type", json!("reject")),
        ("maxMessage", json!(513)),
        ("maxMessage", json!(26)),
        ("maxFrame", json!(2097153)),
        ("epoch", json!(6)),
    ] {
        let mut state = Session::default();
        state.begin(7, "avc1.42c02a", 512).unwrap();
        let mut wrong = ready.clone();
        wrong[field] = value;
        state.receive(wrong.to_string().as_bytes(), Instant::now());
        assert!(!state.ready(7));
        if field == "type" {
            state.receive(ready.to_string().as_bytes(), Instant::now());
            assert!(!state.ready(7));
        }
    }
    let mut state = Session::default();
    state.begin(7, "avc1.42c02a", 512).unwrap();
    assert!(state.admit(sample(0)).is_err());
    state.receive(ready.to_string().as_bytes(), Instant::now());
    assert!(state.ready(7));
    let bytes = [0; 231];
    let packets = state.admit(Au { bytes: &bytes, ..sample(0) }).unwrap();
    assert_eq!(packets.map(|p| p.len()).collect::<Vec<_>>(), [256, 27]);
    assert!(state.admit(sample(0)).is_err());
    assert!(!state.ready(7));
    assert!(state.begin(7, "avc1.42c02a", 512).is_err());
    state.begin(8, "avc1.42c02a", 512).unwrap();
    state.receive(ready.to_string().as_bytes(), Instant::now());
    assert!(!state.ready(8));
}

#[test]
fn fhd_channel_bad_au_cannot_advance_sequence_or_wrap() {
    let ready = json!({"type":"ready","version":1,"epoch":7,"format":"annex-b",
        "codec":"avc1.42c02a","maxMessage":512,"maxFrame":2097152});
    let mut state = Session::default();
    assert!(state.begin(7, "avc1.42c02a", 48).is_err());
    state.begin(7, "avc1.42c02a", 512).unwrap();
    state.receive(ready.to_string().as_bytes(), Instant::now());
    let key = sample(0);
    for bad in [
        Au { epoch: 6, ..key },
        Au { bytes: &[], ..key },
        Au { key: false, ..key },
        Au { pts_us: 1 << 53, ..key },
    ] {
        assert!(state.admit(bad).is_err());
    }
    assert!(state.admit(key).is_ok());
    state.next = Some(u32::MAX);
    assert!(state.admit(sample(u32::MAX)).is_ok());
    assert!(state.admit(key).is_err());
    assert!(!state.ready(7));
}

#[test]
fn fhd_channel_cross_language_vector() {
    let au = Au { epoch: 0x01020304, seq: 0x05060708, pts_us: 0x0001020304050607, ..sample(0) };
    let parts: Vec<_> = fragment(au, 28).unwrap().collect();
    assert_eq!(parts.len(), 2);
    assert_eq!(
        &parts[0][..],
        &[1, 1, 1, 2, 3, 4, 5, 6, 7, 8, 0, 1, 2, 3, 4, 5, 6, 7, 0, 0, 0, 2, 0, 0, 0, 3, 0xaa, 0xbb]
    );
    assert_eq!(
        &parts[1][..],
        &[1, 1, 1, 2, 3, 4, 5, 6, 7, 8, 0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 0, 2, 0, 0, 0, 3, 0xcc]
    );
}

#[test]
fn fhd_channel_sctp_limits_and_numeric_bounds() {
    let app = "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n";
    for (attr, expected) in [
        ("", 16384),
        ("a=max-message-size:0", 16384),
        ("a=max-message-size:512", 512),
        ("a=max-message-size:32768", 16384),
    ] {
        assert_eq!(
            advertised(&format!("m=audio 9\na=max-message-size:4\n{app}{attr}")).unwrap(),
            expected
        );
    }
    for attr in ["26", "-1", "4294967296", "12.2", "300\na=max-message-size:512"] {
        assert!(advertised(&format!("{app}a=max-message-size:{attr}")).is_err());
    }
    assert!(advertised("m=video 9").is_err());
    let big = vec![0; 2097153];
    let au = sample(0);
    for (bytes, limit) in
        [(&big[..], 16384), (&big[..0], 16384), (&big[..65536], 27), (&big[..1], 26)]
    {
        assert!(fragment(Au { bytes, ..au }, limit).is_err());
    }
    assert!(fragment(Au { pts_us: 1 << 53, ..au }, 512).is_err());
    let parts = fragment(Au { bytes: &big[1..], ..au }, 65536).unwrap();
    assert_eq!(parts.len(), 129);
    assert_eq!(parts.map(|p| p.len()).max(), Some(16384));
}

#[cfg(test)]
#[tokio::test]
async fn fhd_expired_authorization_never_polls_a_waiting_or_ready_send() {
    let polled = AtomicBool::new(false);
    let result = before_deadline(Instant::now(), async {
        polled.store(true, Ordering::SeqCst);
    })
    .await;
    assert!(result.is_none() && !polled.load(Ordering::SeqCst));
    let pending = before_deadline(Instant::now() + Duration::from_millis(10), async {
        tokio::time::sleep(Duration::from_millis(25)).await;
        polled.store(true, Ordering::SeqCst);
    })
    .await;
    assert!(pending.is_none() && !polled.load(Ordering::SeqCst));
    assert_eq!(
        before_deadline(Instant::now() + Duration::from_millis(100), async { 42 }).await,
        Some(42)
    );
}
