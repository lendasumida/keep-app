use super::quality_test::OfferCase;
use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{
    bitrate::{Controller, FrameRate, LIGHT_START_KBPS},
    config::{MonitorCapture, Resolution},
    session::{DropMeter, LightRecovery, VIDEO_QUEUE, video_sink},
    video::{
        pipeline::{LightControl, VideoPipeline, VideoSettings, VideoStatus},
        sources::SourceId,
    },
};

type Socket = WebSocketStream<TcpStream>;
const VIEWER: &str = "viewer";
const LIMIT: Duration = Duration::from_secs(360);
const MAX_KBPS: u32 = 20_000;

#[path = "rtc_fhd_delivery.rs"]
mod delivery;

#[test]
#[ignore = "uma origem sintética e um encoder H.264 de hardware local"]
fn fhd_native_source_hardware() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::sync_channel(32);
    let source = SourceId::FhdPattern;
    let pipeline = VideoPipeline::start_verified(
        VideoSettings {
            resolution: Resolution::P1080,
            fps: 60,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        },
        source,
        None,
        MAX_KBPS,
        MAX_KBPS,
        move |frame| {
            let sps = frame.keyframe.then(|| h264::active_sps(&frame.data, 1920, 1080));
            tx.try_send((frame.encoder_format, frame.time.as_micros(), sps, frame.data.len()))
                .is_ok()
        },
    )?;
    let mut pts = Vec::new();
    let mut bytes = 0;
    let mut active = None;
    let deadline = Instant::now() + Duration::from_secs(8);
    while pts.len() < 61 {
        let (format, time, sps, size) =
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        let status = pipeline.control.status();
        assert_eq!(status.synthetic_input, Some((source, 1920, 1080)));
        assert!(status.hardware && !status.encoder.is_empty());
        let format = format.unwrap();
        assert_eq!((format.width, format.height, format.fps), (1920, 1080, 60));
        if let Some(sps) = sps {
            active = Some(sps.expect("IDR sem SPS ativo para 1920×1080"));
        }
        assert!(active.is_some());
        assert!(pts.last().is_none_or(|&previous| time > previous));
        if !pts.is_empty() {
            bytes += size;
        }
        pts.push(time);
    }
    let status = pipeline.control.status();
    let elapsed = (pts[60] - pts[0]) as f64 / 1e6;
    eprintln!(
        "entrada={:?} encoder={} saída={}×{}p{} alvo={} kbps SPS={:02x?} PTS µs={}..{} \
         61 quadros, {:.2} FPS, {:.2} kbps por PTS",
        status.synthetic_input,
        status.encoder,
        status.width,
        status.height,
        status.fps,
        status.bitrate_kbps,
        active.unwrap(),
        pts[0],
        pts[60],
        60.0 / elapsed,
        bytes as f64 * 0.008 / elapsed
    );
    Ok(())
}

#[derive(Default)]
pub(super) struct PacketProbe {
    compatible: AtomicBool,
    sent: AtomicU64,
    incompatible: AtomicU64,
}
impl PacketProbe {
    pub(super) fn record(&self, pt: u8) {
        self.sent.fetch_add(1, Ordering::Relaxed);
        if pt != VIDEO_PAYLOAD_TYPE || !self.compatible.load(Ordering::Acquire) {
            self.incompatible.fetch_add(1, Ordering::Relaxed);
        }
    }
    // Um único escritor de vídeo, imediatamente antes de empacotar a amostra.
    pub(super) fn check(&self, v: &PeerVideo, generation: Option<u64>) {
        let profile = if generation.is_some() { VideoProfile::Light } else { VideoProfile::Main };
        let b = v.binding.lock().unwrap();
        let valid = b.codec.as_ref().is_some_and(|c| c.payload_type == VIDEO_PAYLOAD_TYPE)
            && b.caps.as_ref().is_some_and(|caps| v.router.compatible(profile, caps))
            && v.router.streams[profile.index()].is_some_and(|s| s.generation == generation);
        self.compatible.store(valid, Ordering::Release);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "TestPattern local; verifica oferta e encerramento sem responder"]
async fn browser_smoke_stop() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let client = tokio::spawn(async move {
        let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
        req.headers_mut().insert("origin", format!("http://{addr}").parse().unwrap());
        let (mut socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let mut offered = false;
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let msg: Value = serde_json::from_str(&text).unwrap();
            if msg["type"] == "offer" {
                offered = msg["sdp"]["type"] == "offer";
            } else if offered && msg["type"] == "state" {
                assert!(msg["profile"].is_null() && msg["answer"].is_null());
                assert!(msg["packets"] == 0 && msg["reason"] == "aguardando resposta");
                assert_eq!(msg["requestedFps"], 60);
                socket.send(Message::text(r#"{"type":"stop","reason":"complete"}"#)).await.unwrap();
                return true;
            }
        }
        false
    });
    let socket = accept(listener).await.unwrap();
    let ok = run(socket, OfferCase::R3, 60, Duration::from_secs(15)).await;
    assert!(ok && client.await.unwrap());
}

#[tokio::test]
async fn browser_origin_and_single_session() {
    check_session(Lab::Browser).await;
}

#[tokio::test]
async fn b1_decode_origin_and_single_session() {
    check_session(Lab::Decode).await;
}

#[tokio::test]
async fn fhd_sync_origin_and_single_session() {
    check_session(Lab::Delivery).await;
}

async fn check_session(lab: Lab) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(accept_lab(listener, lab));
    let browser = matches!(lab, Lab::Browser);
    let delivery = matches!(lab, Lab::Delivery);
    for (path, allowed) in [
        ("/", true),
        ("/keep-browser.mjs", browser),
        ("/keep-receiver.mjs", browser),
        ("/keep-fhd-metrics.mjs", browser || delivery),
        ("/keep-delivery.mjs", browser || delivery),
        ("/keep-fhd-delivery.mjs", delivery),
        ("/keep-fhd-channel.mjs", delivery),
        ("/keep-fhd-sync.mjs", delivery),
        ("/keep-fhd-dual.mjs", delivery),
        ("/keep-fhd-playout.mjs", delivery),
        ("/keep-fhd-playout.test.mjs", false),
        ("/keep-fhd-worklet.mjs", delivery),
        ("/keep-fhd-decoder.mjs", !browser),
        ("/keep-fhd-decoder.test.mjs", false),
        ("/keep-fhd-metrics.test.mjs", false),
        ("/keep-receiver.test.mjs", false),
        ("/other", false),
    ] {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut data = Vec::new();
        stream.read_to_end(&mut data).await.unwrap();
        assert_eq!(data.starts_with(b"HTTP/1.1 200 OK"), allowed);
        if path == "/" {
            let page = String::from_utf8(data).unwrap();
            assert_eq!(page.contains("keep-fhd-decoder.mjs"), matches!(lab, Lab::Decode));
            assert_eq!(page.contains("id=\"start\""), delivery);
            assert_eq!(page.contains("keep-fhd-delivery.mjs"), delivery);
        }
    }
    for valid in [false, true] {
        let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
        let origin =
            if valid { format!("http://{addr}") } else { "https://invalid.example".into() };
        req.headers_mut().insert("origin", origin.parse().unwrap());
        let result = tokio_tungstenite::connect_async(req).await;
        assert_eq!(result.is_ok(), valid);
    }
    assert!(server.await.unwrap().is_ok());
    assert!(TcpStream::connect(addr).await.is_err());
}

#[derive(Clone, Copy)]
enum Lab {
    Browser,
    Decode,
    Delivery,
}

const B1_FRAMES: usize = 180;
const B1_MAX_BYTES: usize = 2 * 1024 * 1024;

fn b1_packet(epoch: u8, seq: u16, pts: u64, key: bool, bytes: &[u8]) -> Result<Message> {
    anyhow::ensure!((1..=B1_MAX_BYTES).contains(&bytes.len()) && pts < 1 << 53);
    let mut packet = Vec::with_capacity(12 + bytes.len());
    packet.extend([epoch, u8::from(key)]);
    packet.extend(seq.to_be_bytes());
    packet.extend(pts.to_be_bytes());
    packet.extend_from_slice(bytes);
    Ok(Message::binary(packet))
}

#[test]
fn b1_binary_preserves_annex_b_and_limits_the_payload() {
    let data = [0, 0, 0, 1, 0x65, 0xaa];
    let packet = b1_packet(1, 179, 0x0102030405, true, &data).unwrap().into_data();
    assert_eq!(&packet[..12], &[1, 1, 0, 179, 0, 0, 0, 1, 2, 3, 4, 5]);
    assert_eq!(&packet[12..], data);
    let big = vec![0; 2 * 1024 * 1024 + 1];
    assert!(b1_packet(1, 0, 1, true, &big[1..]).is_ok());
    assert!(b1_packet(1, 0, 1, true, &big).is_err());
    assert!(b1_packet(1, 0, 1, true, &[]).is_err());
}

#[derive(Default)]
struct B1 {
    stage: &'static str,
    hardware: bool,
    sps: String,
    width: u64,
    height: u64,
    decoded: usize,
    restart: bool,
    pts_matched: bool,
    last_pts: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum B1Reply {
    Ready { epoch: u8 },
    Result { epoch: u8, frames: Vec<[u64; 5]> },
    Error { stage: String },
}

impl B1 {
    async fn run(&mut self) -> Result<()> {
        use tokio::sync::oneshot;
        self.stage = "transfer";
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        eprintln!("Bancada local: porta {}", listener.local_addr()?.port());
        let mut socket = accept_lab(listener, Lab::Decode).await?;
        self.stage = "source";
        let (tx, mut rx) = mpsc::channel(64);
        let (ready, started) = oneshot::channel();
        let (stop, shutdown) = oneshot::channel::<()>();
        let (done, stopped) = oneshot::channel();
        // O start e o Drop (join no driver) não devem bloquear o prazo da rodada.
        std::thread::spawn(move || {
            let Ok(pipeline) = VideoPipeline::start_verified(
                VideoSettings {
                    resolution: Resolution::P1080,
                    fps: 60,
                    monitor_capture: MonitorCapture::Standard,
                    stretch: false,
                    force_software: false,
                },
                SourceId::FhdPattern,
                None,
                MAX_KBPS,
                MAX_KBPS,
                move |frame| frame.data.len() <= B1_MAX_BYTES && tx.try_send(frame).is_ok(),
            ) else {
                return;
            };
            let _ = ready.send(pipeline.control.clone());
            let _ = shutdown.blocking_recv();
            drop(pipeline);
            let _ = done.send(());
        });
        let control = started.await?;
        let result = self
            .transfer(&mut socket, &mut rx, || control.status(), &control.keyframe_wanted)
            .await;
        drop(stop);
        stopped.await?;
        result?;
        self.stage = "transfer";
        socket.close(None).await?;
        self.stage = "done";
        Ok(())
    }

    async fn transfer(
        &mut self,
        socket: &mut Socket,
        rx: &mut mpsc::Receiver<VideoFrame>,
        status: impl Fn() -> VideoStatus,
        request: &AtomicBool,
    ) -> Result<()> {
        for (epoch, count) in [(1, B1_FRAMES), (2, 1)] {
            if epoch == 2 {
                // A primeira série já foi drenada e conferida. Não reutilizar
                // um IDR enfileirado enquanto a página terminava o primeiro lote.
                while rx.try_recv().is_ok() {}
                request.store(true, Ordering::Release);
            }
            let mut sent = Vec::with_capacity(count);
            while sent.len() < count {
                self.stage = if epoch == 1 { "source" } else { "restart" };
                let frame = tokio::select! {
                    reply = self.reply(socket) => {
                        reply?;
                        anyhow::bail!("controle fora de fase")
                    }
                    frame = rx.recv() => frame.ok_or_else(|| anyhow::anyhow!("sem saída"))?,
                };
                let current = status();
                self.hardware = current.hardware;
                anyhow::ensure!(self.hardware && !current.encoder.is_empty());
                anyhow::ensure!(
                    current.synthetic_input == Some((SourceId::FhdPattern, 1920, 1080))
                );
                anyhow::ensure!(epoch == 2 || current.dropped_frames == 0);
                anyhow::ensure!(
                    frame.light_generation.is_none()
                        && frame
                            .encoder_format
                            .is_some_and(|f| (f.width, f.height, f.fps) == (1920, 1080, 60))
                );
                if sent.is_empty() && !frame.keyframe {
                    continue;
                }
                if frame.keyframe {
                    let Some([p, c, l]) = h264::active_sps(&frame.data, 1920, 1080) else {
                        anyhow::bail!("IDR sem SPS ativo");
                    };
                    let sps = format!("{p:02x}{c:02x}{l:02x}");
                    anyhow::ensure!(self.sps.is_empty() || self.sps == sps);
                    self.sps = sps;
                } else {
                    anyhow::ensure!(
                        !h264::is_keyframe(&frame.data)
                            && h264::nal_types(&frame.data).any(|t| t == 1)
                    );
                }
                let pts = u64::try_from(frame.time.as_micros())?;
                anyhow::ensure!(sent.last().copied().or(self.last_pts).is_none_or(|p| pts > p));
                if sent.is_empty() {
                    self.configure(socket, epoch).await?;
                }
                self.stage = "transfer";
                let packet = b1_packet(epoch, sent.len() as u16, pts, frame.keyframe, &frame.data)?;
                socket.send(packet).await?;
                sent.push(pts);
            }
            self.finish(socket, epoch, &sent).await?;
        }
        Ok(())
    }

    async fn reply(&mut self, socket: &mut Socket) -> Result<B1Reply> {
        let Some(Ok(Message::Text(text))) = socket.next().await else {
            anyhow::bail!("sessão interrompida ou mensagem inválida");
        };
        let reply = serde_json::from_str(&text)?;
        if let B1Reply::Error { stage } = &reply {
            self.stage = match stage.as_str() {
                "api" => "api",
                "support" => "support",
                "configure" => "configure",
                "decode" => "decode",
                "flush" => "flush",
                _ => "transfer",
            };
            anyhow::bail!("falha no receptor");
        }
        Ok(reply)
    }

    async fn configure(&mut self, socket: &mut Socket, epoch: u8) -> Result<()> {
        let config = json!({"type":"configure","epoch":epoch,"codec":format!("avc1.{}", self.sps)});
        self.stage = "transfer";
        socket.send(Message::text(config.to_string())).await?;
        self.stage = "support";
        anyhow::ensure!(
            matches!(self.reply(socket).await?, B1Reply::Ready { epoch: e } if e == epoch)
        );
        Ok(())
    }

    async fn finish(&mut self, socket: &mut Socket, epoch: u8, sent: &[u64]) -> Result<()> {
        self.stage = "transfer";
        socket.send(Message::text(json!({"type":"flush","epoch":epoch}).to_string())).await?;
        self.stage = "flush";
        let B1Reply::Result { epoch: e, frames } = self.reply(socket).await? else {
            anyhow::bail!("resposta inesperada");
        };
        anyhow::ensure!(e == epoch);
        self.verify(epoch, sent, &frames)
    }

    // Só o emissor conhece a lista de PTS esperada. A página envia as cinco
    // medidas de cada callback, inclusive o recorte visível (não o padding).
    fn verify(&mut self, epoch: u8, sent: &[u64], frames: &[[u64; 5]]) -> Result<()> {
        self.stage = if epoch == 1 { "decode" } else { "restart" };
        let count = match (epoch, self.last_pts, self.restart) {
            (1, None, false) => {
                self.decoded = frames.len();
                B1_FRAMES
            }
            (2, Some(_), false) => 1,
            _ => anyhow::bail!("geração inválida"),
        };
        self.pts_matched = sent.len() == count
            && frames.len() == count
            && self.last_pts.is_none_or(|last| sent[0] > last)
            && sent.windows(2).all(|p| p[0] < p[1])
            && sent.iter().zip(frames).all(|(pts, frame)| *pts == frame[0]);
        for &[_, width, height, display_width, display_height] in frames {
            self.width = width;
            self.height = height;
            anyhow::ensure!(
                (width, height, display_width, display_height) == (1920, 1080, 1920, 1080)
            );
        }
        anyhow::ensure!(self.pts_matched);
        self.last_pts = sent.last().copied();
        self.restart = epoch == 2;
        Ok(())
    }
}

#[tokio::test]
#[ignore = "B1: uma sessão Chromium local autorizada; encoder H.264 de hardware"]
async fn fhd_decoder_local() {
    let start = Instant::now();
    let mut b = B1::default();
    let ok = matches!(tokio::time::timeout(Duration::from_secs(90), b.run()).await, Ok(Ok(())));
    let report = json!({
        "width":b.width, "height":b.height, "decoded":b.decoded, "restart":b.restart,
        "ptsMatched":b.pts_matched, "hardware":b.hardware, "elapsedMs":start.elapsed().as_millis(),
        "errors":u8::from(!ok), "sps":if b.sps.is_empty() { "000000" } else { &b.sps }, "stage":b.stage
    });
    eprintln!("B1: {report}");
    assert!(ok, "B1 interrompida ou evidência inválida");
}

// Estrutura Annex B sintética, sem decodificar nem iniciar um encoder.
#[tokio::test]
async fn b1_protocol_requests_fresh_idr_after_180_then_skips_orphans() {
    let (mut server, mut client) = b1_sockets().await;
    let (tx, mut rx) = mpsc::channel(8);
    let request = AtomicBool::new(false);
    let status = || VideoStatus {
        synthetic_input: Some((SourceId::FhdPattern, 1920, 1080)),
        hardware: true,
        encoder: "simulação".into(),
        ..Default::default()
    };
    let source = async {
        for ms in 1..=183 {
            if ms == 182 {
                while !request.load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
            }
            let mut frame = quality_test::idr(ms, ms as u8);
            let format = frame.encoder_format.as_mut().unwrap();
            (format.width, format.height, format.fps) = (1920, 1080, 60);
            frame.keyframe = matches!(ms, 1 | 183);
            if frame.keyframe {
                frame.data[3..30].copy_from_slice(&[
                    103, 66, 192, 42, 149, 160, 30, 0, 137, 249, 112, 22, 160, 32, 32, 40, 0, 0,
                    31, 64, 0, 14, 166, 0, 120, 225, 85,
                ]);
            } else {
                frame.data = vec![0, 0, 1, 0x41, 0x80];
            }
            tx.send(frame).await.unwrap();
        }
    };
    let peer = async {
        for (epoch, count) in [(1, 180), (2, 1)] {
            let config = client.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&config).unwrap(),
                json!({"type":"configure","epoch":epoch,"codec":"avc1.42c02a"})
            );
            client
                .send(Message::text(json!({"type":"ready","epoch":epoch}).to_string()))
                .await
                .unwrap();
            let mut frames = Vec::new();
            for seq in 0..count {
                let Message::Binary(data) = client.next().await.unwrap().unwrap() else { panic!() };
                assert_eq!(&data[..4], &[epoch, u8::from(seq == 0), 0, seq]);
                let pts = u64::from_be_bytes(data[4..12].try_into().unwrap());
                assert_eq!(pts, if epoch == 1 { (seq as u64 + 1) * 1000 } else { 183000 });
                frames.push([pts, 1920, 1080, 1920, 1080]);
            }
            let flush = client.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&flush).unwrap(),
                json!({"type":"flush","epoch":epoch})
            );
            assert_eq!(request.load(Ordering::Acquire), epoch == 2);
            let result = json!({"type":"result","epoch":epoch,"frames":frames});
            client.send(Message::text(result.to_string())).await.unwrap();
        }
    };
    let mut b = B1::default();
    let round = async {
        let run = async { b.transfer(&mut server, &mut rx, status, &request).await.unwrap() };
        tokio::join!(run, source, peer);
    };
    tokio::time::timeout(Duration::from_secs(8), round).await.unwrap();
    assert!(b.hardware && b.pts_matched && b.restart && b.decoded == 180);
}

#[tokio::test]
async fn b1_reports_missing_api_separately_from_unsupported_codec() {
    for stage in ["api", "support"] {
        let (mut server, mut client) = b1_sockets().await;
        client
            .send(Message::text(json!({"type":"error","stage":stage}).to_string()))
            .await
            .unwrap();
        let mut b = B1::default();
        assert!(b.configure(&mut server, 1).await.is_err());
        assert_eq!(b.stage, stage);
    }
}

#[tokio::test]
async fn b1_rejects_stale_ack_error_binary_oversize_and_disconnect() {
    for reply in [
        Message::text(r#"{"type":"ready","epoch":2}"#),
        Message::text(r#"{"type":"error","stage":"support"}"#),
        Message::binary(vec![0]),
        Message::text(" ".repeat(65536) + r#"{"type":"ready","epoch":1}"#),
        Message::Close(None),
    ] {
        let (mut server, mut client) = b1_sockets().await;
        client.send(reply).await.unwrap();
        assert!(B1::default().configure(&mut server, 1).await.is_err());
    }
}

async fn b1_sockets() -> (Socket, Socket) {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert("origin", format!("http://{addr}").parse().unwrap());
    let client = async {
        let tcp = TcpStream::connect(addr).await.unwrap();
        tokio_tungstenite::client_async(req, tcp).await.unwrap().0
    };
    let (server, client) = tokio::join!(accept_lab(listener, Lab::Decode), client);
    (server.unwrap(), client)
}

#[tokio::test]
async fn b1_only_credits_outputs_after_matching_flush() {
    let (mut server, mut client) = b1_sockets().await;
    let sent: Vec<_> = (0..180).collect();
    let frames: Vec<_> = sent.iter().map(|&pts| [pts, 1920, 1080, 1920, 1080]).collect();
    for message in [
        json!({"type":"result","epoch":2,"frames":frames}),
        json!({"type":"result","epoch":1,"frames":frames,"errors":1}),
        json!({"type":"error","stage":"decode"}),
        json!({"type":"result","epoch":1,"frames":frames}),
    ] {
        client.send(Message::text(message.to_string())).await.unwrap();
        let mut b = B1::default();
        let ok = message["epoch"] == 1 && message.get("errors").is_none();
        assert_eq!(b.finish(&mut server, 1, &sent).await.is_ok(), ok);
        assert_eq!(b.pts_matched, ok);
        let flush = client.next().await.unwrap().unwrap().into_text().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&flush).unwrap(),
            json!({"type":"flush","epoch":1})
        );
    }
}

#[test]
fn b1_requires_every_output_and_a_distinct_restart() {
    let sent: Vec<_> = (10..190).collect();
    let frames: Vec<_> = sent.iter().map(|&pts| [pts, 1920, 1080, 1920, 1080]).collect();
    let mut b = B1::default();
    assert!(b.verify(2, &[190], &[[190, 1920, 1080, 1920, 1080]]).is_err());
    for (column, value) in [(0, 80), (1, 1280), (2, 1078), (3, 1280), (4, 1078)] {
        let mut wrong = frames.clone();
        wrong[71][column] = value;
        assert!(B1::default().verify(1, &sent, &wrong).is_err());
    }
    assert!(B1::default().verify(1, &sent, &frames[..179]).is_err());
    assert!(B1::default().verify(1, &sent[..179], &frames[..179]).is_err());
    let mut repeated = sent.clone();
    repeated[71] = 80;
    let mut duplicate = frames.clone();
    duplicate[71][0] = 80;
    assert!(B1::default().verify(1, &repeated, &duplicate).is_err());
    b.verify(1, &sent, &frames).unwrap();
    assert_eq!(b.decoded, 180);
    assert!(b.pts_matched && !b.restart);
    assert!(b.verify(2, &[189], &frames[179..]).is_err());
    assert!(b.verify(2, &[200], &frames[179..]).is_err());
    assert!(b.verify(2, &[200], &[[200, 1920, 1078, 1920, 1080]]).is_err());
    b.verify(2, &[200], &[[200, 1920, 1080, 1920, 1080]]).unwrap();
    assert!(b.restart && b.pts_matched && b.decoded == 180);
}

async fn accept(listener: TcpListener) -> Result<Socket> {
    accept_lab(listener, Lab::Browser).await
}

async fn accept_lab(listener: TcpListener, lab: Lab) -> Result<Socket> {
    loop {
        let (stream, peer) = listener.accept().await?;
        if peer.ip().is_loopback()
            && let Ok(Ok(Some(socket))) =
                tokio::time::timeout(Duration::from_secs(3), serve(stream, lab)).await
        {
            return Ok(socket);
        }
    }
}

async fn serve(stream: TcpStream, lab: Lab) -> Result<Option<Socket>> {
    serve_at(stream, lab, None).await
}

async fn serve_at(mut stream: TcpStream, lab: Lab, domain: Option<&str>) -> Result<Option<Socket>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::{
        handshake::{
            machine::TryParse,
            server::{Request, create_response, write_response},
        },
        protocol::{Role, WebSocketConfig},
    };
    let mut buf = [0; 16384];
    let mut size = 0;
    let req = loop {
        let n = stream.read(&mut buf[size..]).await?;
        anyhow::ensure!(n > 0);
        size += n;
        if let Some((len, req)) = Request::try_parse(&buf[..size])? {
            anyhow::ensure!(len == size);
            break req;
        }
    };
    let addr = stream.local_addr()?;
    let headers = req.headers();
    let local = addr.to_string();
    let name = domain.unwrap_or(&local);
    let origin = if domain.is_some() {
        anyhow::ensure!(
            req.method() == "GET"
                && headers.get_all("x-forwarded-proto").iter().count() == 1
                && headers["x-forwarded-proto"] == "https"
        );
        format!("https://{name}")
    } else {
        format!("http://{addr}")
    };
    anyhow::ensure!(headers.get_all("host").iter().count() == 1 && headers["host"] == name);
    anyhow::ensure!(headers.get_all("origin").iter().all(|h| h == origin.as_str()));
    anyhow::ensure!(
        domain.is_some()
            || headers.get("sec-fetch-site").is_none_or(|h| h == "none" || h == "same-origin")
    );
    let (mime, body) = match req.uri().to_string().as_str() {
        "/ws" => {
            anyhow::ensure!(headers.get_all("origin").iter().count() == 1);
            let mut response = Vec::new();
            write_response(&mut response, &create_response(&req)?)?;
            stream.write_all(&response).await?;
            let config = WebSocketConfig::default()
                .max_message_size(Some(65536))
                .max_frame_size(Some(65536));
            return Ok(Some(Socket::from_raw_socket(stream, Role::Server, Some(config)).await));
        }
        "/" if domain.is_some() => {
            ("text/html", include_str!("../../scripts/keep-fhd-remote.html"))
        }
        "/keep-fhd-remote.mjs" if domain.is_some() => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-remote.mjs"))
        }
        "/keep-fhd-remote.css" if domain.is_some() => {
            ("text/css", include_str!("../../scripts/keep-fhd-remote.css"))
        }
        "/" if matches!(lab, Lab::Decode) => {
            ("text/html", include_str!("../../scripts/keep-fhd-lab.html"))
        }
        "/keep-fhd-decoder.mjs" if matches!(lab, Lab::Decode | Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-decoder.mjs"))
        }
        _ if matches!(lab, Lab::Decode) => return Ok(None),
        "/" if matches!(lab, Lab::Delivery) => {
            ("text/html", include_str!("../../scripts/keep-fhd-delivery.html"))
        }
        "/keep-fhd-delivery.mjs" if matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-delivery.mjs"))
        }
        "/keep-fhd-sync.mjs" if matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-sync.mjs"))
        }
        "/keep-fhd-dual.mjs" if matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-dual.mjs"))
        }
        "/keep-fhd-playout.mjs" if matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-playout.mjs"))
        }
        "/keep-fhd-channel.mjs" if matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-channel.mjs"))
        }
        "/keep-fhd-worklet.mjs" if matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-worklet.mjs"))
        }
        "/keep-fhd-worklet.mjs?retry=1" if domain.is_some() && matches!(lab, Lab::Delivery) => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-worklet.mjs"))
        }
        "/keep-browser.mjs" | "/keep-receiver.mjs" if matches!(lab, Lab::Delivery) => {
            return Ok(None);
        }
        "/" => ("text/html", include_str!("../../scripts/keep-browser.html")),
        "/keep-browser.mjs" => ("text/javascript", include_str!("../../scripts/keep-browser.mjs")),
        "/keep-receiver.mjs" => {
            ("text/javascript", include_str!("../../scripts/keep-receiver.mjs"))
        }
        "/keep-fhd-metrics.mjs" => {
            ("text/javascript", include_str!("../../scripts/keep-fhd-metrics.mjs"))
        }
        "/keep-delivery.mjs" => {
            ("text/javascript", include_str!("../../scripts/keep-delivery.mjs"))
        }
        _ => return Ok(None),
    };
    let socket = if domain.is_some() { format!("wss://{name}") } else { format!("ws://{addr}") };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src {socket}; frame-ancestors 'none'; media-src 'self' blob:; base-uri 'none'\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    Ok(None)
}

pub(super) fn local_settings() -> webrtc::api::setting_engine::SettingEngine {
    let mut settings = webrtc::api::setting_engine::SettingEngine::default();
    settings.set_include_loopback_candidate(true);
    settings.set_ip_filter(Box::new(|ip| {
        ip.is_ipv4()
            && (ip.is_loopback()
                || (std::env::var_os("KEEP_EXPERIMENTO_LAN").is_some()
                    && matches!(ip, std::net::IpAddr::V4(v) if v.is_private())))
    }));
    settings.set_ice_multicast_dns_mode(webrtc::ice::mdns::MulticastDnsMode::Disabled);
    settings
}

pub(super) async fn local_host(
    tx: mpsc::UnboundedSender<Value>,
    key: Arc<AtomicBool>,
    case: OfferCase,
) -> Result<Arc<Host>> {
    let host = Host::build(
        Server::new("http://localhost:9")?,
        String::new(),
        String::new(),
        tx,
        key,
        case.fmtp(),
        APIBuilder::new().with_setting_engine(local_settings()),
    )?;
    host.gate.probe.get_or_init(Default::default);
    host.ice.lock().await.put(Instant::now(), Vec::new());
    Ok(host)
}

#[tokio::test]
async fn fhd_channel_only_for_selected_lab_viewer_before_offer() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut host = local_host(tx, Arc::default(), OfferCase::R3).await.unwrap();
    Arc::get_mut(&mut host).unwrap().fhd_viewer = Some(VIEWER.into());
    for name in ["control", VIEWER] {
        host.offer_to(name.into());
        let offer = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let message = rx.recv().await.unwrap();
                if message["to"] == name && message["data"]["sdp"].is_object() {
                    break message["data"]["sdp"]["sdp"].as_str().unwrap().to_owned();
                }
            }
        })
        .await
        .unwrap();
        assert!(offer.contains("m=audio ") && offer.contains("m=video "));
        assert_eq!(offer.contains("m=application "), name == VIEWER);
        assert_eq!(host.lock()[name].video.as_ref().unwrap().fhd.is_some(), name == VIEWER);
    }
    host.close().await;
}

#[tokio::test]
async fn fhd_channel_rust_peers_control_and_binary_over_loopback() {
    tokio::time::timeout(Duration::from_secs(12), data_round(false)).await.unwrap().unwrap();
}

#[tokio::test]
async fn fhd_sync_ice_confirmation_before_remote_release() {
    tokio::time::timeout(Duration::from_secs(12), data_round(true)).await.unwrap().unwrap();
}

async fn data_round(trickle: bool) -> Result<()> {
    use webrtc::data_channel::{RTCDataChannel, data_channel_message::DataChannelMessage};
    let (tx, mut signals) = mpsc::unbounded_channel();
    let mut host = local_host(tx, Arc::default(), OfferCase::R3).await?;
    Arc::get_mut(&mut host).unwrap().fhd_viewer = Some(VIEWER.into());
    let mut settings = local_settings();
    settings.set_sctp_max_message_size_can_receive(512);
    let mut media = MediaEngine::default();
    media.register_default_codecs()?;
    let pc = APIBuilder::new()
        .with_setting_engine(settings)
        .with_media_engine(media)
        .build()
        .new_peer_connection(RTCConfiguration::default())
        .await?;
    let (tx, mut channels) = mpsc::channel(2);
    let (messages, mut rx) = mpsc::channel(8);
    pc.on_data_channel(Box::new(move |dc| {
        let messages = messages.clone();
        let label = dc.label().to_owned();
        dc.on_message(Box::new(move |msg: DataChannelMessage| {
            let _ = messages.try_send((label.clone(), msg));
            Box::pin(async {})
        }));
        let _ = tx.try_send(dc);
        Box::pin(async {})
    }));
    host.offer_to(VIEWER.into());
    let mut candidate = None;
    let mut offer = None;
    while candidate.is_none() || offer.is_none() {
        let msg = signals.recv().await.unwrap();
        if let Some(sdp) = msg["data"].get("sdp") {
            offer = Some(serde_json::from_value(sdp.clone())?);
        } else if let Some(ice) = msg["data"].get("candidate") {
            candidate = Some(serde_json::from_value::<RTCIceCandidateInit>(ice.clone())?);
        }
    }
    let candidate = candidate.unwrap();
    assert!(
        candidate
            .candidate
            .split_whitespace()
            .nth(4)
            .is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback()))
    );
    pc.set_remote_description(offer.unwrap()).await?;
    let mut gathered = pc.gathering_complete_promise().await;
    let answer = pc.create_answer(None).await?;
    pc.set_local_description(answer.clone()).await?;
    gathered.recv().await;
    let local = pc.local_description().await.unwrap();
    if trickle {
        host.handle_signal(VIEWER, json!({"sdp":answer})).await;
        let line = local.sdp.lines().find_map(|l| l.strip_prefix("a=candidate:")).unwrap();
        let ice =
            RTCIceCandidateInit { candidate: format!("candidate:{line}"), ..Default::default() };
        delivery::apply_local(&host, ice).await?;
    } else {
        host.handle_signal(VIEWER, json!({"sdp":local})).await;
    }
    pc.add_ice_candidate(candidate).await?;
    let mut pair = HashMap::<String, Arc<RTCDataChannel>>::new();
    for _ in 0..2 {
        let dc = channels.recv().await.unwrap();
        assert!(dc.max_packet_lifetime().is_none());
        pair.insert(dc.label().into(), dc);
    }
    let control = &pair["keep-fhd-control-v1"];
    if trickle {
        assert!(delivery::confirmed_pair(&host).await?);
    }
    let video = &pair["keep-fhd-video-v1"];
    assert!(control.ordered() && control.max_retransmits().is_none());
    assert!(!video.ordered() && video.max_retransmits() == Some(0));
    let lab = host.lock()[VIEWER].video.as_ref().unwrap().fhd.clone().unwrap();
    lab.hello(7, "avc1.42c02a").await?;
    let (label, msg) = rx.recv().await.unwrap();
    assert!(label == control.label() && msg.is_string);
    let mut hello: Value = serde_json::from_slice(&msg.data)?;
    assert_eq!(
        hello,
        json!({"type":"hello","version":1,"epoch":7,"codec":"avc1.42c02a",
        "format":"annex-b","maxMessage":512,"maxFrame":2097152})
    );
    assert!(lab.send(fhd_lab::sample(0)).await.is_err());
    assert!(tokio::time::timeout(Duration::from_millis(50), rx.recv()).await.is_err());
    hello["type"] = json!("ready");
    control.send_text(hello.to_string()).await?;
    while !lab.ready(7) {
        tokio::task::yield_now().await;
    }
    let bytes = vec![0xa5; 487];
    lab.send(fhd_lab::Au { bytes: &bytes, ..fhd_lab::sample(0) }).await?;
    let mut packets = Vec::new();
    for _ in 0..2 {
        let (label, msg) = rx.recv().await.unwrap();
        assert!(label == video.label() && !msg.is_string);
        packets.push(msg.data);
    }
    packets.sort_by_key(|p| p[19]);
    assert_eq!((packets[0].len(), packets[1].len()), (512, 27));
    assert_eq!([&packets[0][26..], &packets[1][26..]].concat(), bytes);
    control.send_text(r#"{"type":"need_idr","epoch":7}"#).await?;
    while !lab.take_idr(7) {
        tokio::task::yield_now().await;
    }
    assert!(!lab.take_idr(7));
    lab.hello(8, "avc1.42c02a").await?;
    let (_, msg) = rx.recv().await.unwrap();
    let mut reply: Value = serde_json::from_slice(&msg.data)?;
    reply["type"] = json!("reject");
    control.send_text(reply.to_string()).await?;
    while !lab.rejected(8) {
        tokio::task::yield_now().await;
    }
    assert!(lab.send(fhd_lab::Au { epoch: 8, ..fhd_lab::sample(0) }).await.is_err());
    assert!(tokio::time::timeout(Duration::from_millis(50), rx.recv()).await.is_err());
    pc.close().await?;
    host.close().await;
    Ok(())
}

#[tokio::test]
async fn browser_local_only() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    assert!(listener.local_addr().unwrap().ip().is_loopback());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = local_host(tx, Arc::default(), OfferCase::R3).await.unwrap();
    let ice_servers = host.ice_servers().await;
    assert!(ice_servers.is_empty());
    host.offer_to("viewer".into());
    let local = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(msg) = rx.recv().await {
            if let Some(line) = msg["data"]["candidate"]["candidate"].as_str() {
                return line.split_whitespace().nth(4).is_some_and(|s| {
                    s.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
                });
            }
        }
        false
    })
    .await;
    host.close().await;
    assert!(local.unwrap_or(false), "sem candidato local isolado");
}

fn stop_reason(reason: &Value) -> &'static str {
    match reason.as_str() {
        Some("manual") => "encerrado",
        Some("complete") => "coleta concluída",
        Some("no-image") => "sem imagem",
        Some("timeout") => "limite de tempo",
        Some("pagehide") => "página fechada",
        Some("transport") => "falha de transporte",
        Some("signal") => "falha de sinalização",
        Some("probe") => "falha de negociação ou estatísticas",
        Some("playback") => "falha de reprodução",
        _ => "motivo inválido",
    }
}

#[test]
fn browser_stop_rejects_failures() {
    assert_eq!(stop_reason(&json!("manual")), "encerrado");
    assert_eq!(stop_reason(&json!("complete")), "coleta concluída");
    assert_eq!(stop_reason(&json!("timeout")), "limite de tempo");
    for reason in ["pagehide", "transport", "signal", "probe", "playback", "private"] {
        let result = stop_reason(&json!(reason));
        assert_ne!(result, "encerrado");
        assert!(!result.contains("private"));
    }
    assert_ne!(stop_reason(&Value::Null), "encerrado");
}

pub(super) fn feedback_inputs(
    target: u32,
    encoder: u32,
    sent: u64,
    elapsed: Duration,
) -> (u32, u32) {
    let kbps = sent.saturating_mul(8) / elapsed.as_millis().max(1) as u64;
    (target.max(encoder), kbps.min(u64::from(target)) as u32)
}

#[test]
fn browser_feedback_uses_previous_target() {
    let second = Duration::from_secs(1);
    let mut controller = Controller::new(MAX_KBPS);
    let applied = controller.update(Feedback::default());
    let target =
        controller.update(Feedback { backoff_kbps: Some(applied - 100), ..Default::default() });
    assert!(target < applied);
    assert_eq!(controller.adjustment(applied), None);
    assert_eq!(
        feedback_inputs(target, applied, u64::from(applied) * 125, second),
        (applied, target)
    );
    assert_eq!(feedback_inputs(8300, 8000, 1_100_000, second), (8300, 8300));
    assert_eq!(feedback_inputs(7700, 8100, 1_100_000, second), (8100, 7700));
    assert_eq!(feedback_inputs(8300, 8000, 300_000, second * 2), (8300, 1200));
    assert_eq!(feedback_inputs(8300, 8000, u64::MAX, Duration::ZERO), (8300, 8300));
}

#[test]
fn browser_accepts_higher_sps_and_rejects_unknown_level() {
    use VideoProfile::{Light, Main};
    let section = |fmtp: &str| {
        format!("m=video 9 RTP/AVP 102\na=mid:v\na=rtpmap:102 H264/90000\na=fmtp:102 {fmtp}\n")
    };
    let offer = section(OfferCase::Level42.fmtp());
    let answer = section(&H264_FMTP.replace("42e01f", "42e028"));
    let caps = ReceiverCaps::new(&offer, &answer, 102).unwrap();
    assert!(caps.accepts([66, 192, 40], 1920, 1080, 30));
    let mut router = Router::default();
    router.streams[Main.index()] =
        Some(Stream { format: (1920, 1080, 30), sps: [66, 192, 42], generation: None });
    router.streams[Light.index()] =
        Some(Stream { format: (960, 540, 30), sps: [66, 192, 31], generation: Some(1) });
    assert!(router.compatible(Main, &caps));
    assert_eq!(router.eligible_profile(&caps, false, 8000, true), Some(Main));
    router.streams[Main.index()].as_mut().unwrap().sps[2] = 43;
    assert!(!router.compatible(Main, &caps));
    assert_eq!(router.eligible_profile(&caps, false, 8000, false), None);
    assert_eq!(router.eligible_profile(&caps, false, 8000, true), Some(Light));
}

#[tokio::test]
async fn priority_review_source_saturation() {
    let (tx, _) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    let count = Arc::new(AtomicU64::default());
    let (tx, _rx) = mpsc::channel(VIDEO_QUEUE);
    let mut send = video_sink(tx, count.clone(), None);
    for i in 0..=VIDEO_QUEUE {
        assert_eq!(send(quality_test::idr(i as u64 * 20, 81)), i < VIDEO_QUEUE);
    }
    let mut meter = DropMeter::default();
    let limits =
        PolicyLimits { configured: 15000, common: 32000, light_rate: 1500, min_main_for_fps: 2000 };
    let mut controller = Controller::new(15000);
    meter.publish(&host, 5, count.swap(0, Ordering::Relaxed), 3);
    let q = host.quality_feedback(4000, 4000, true, limits).await;
    assert_eq!((q.profiles[0].sender_drops, q.profiles[1].sender_drops), (0.2, 0.1));
    assert_eq!(controller.update(q.profiles[0]), 3680);
    meter.publish(&host, 5, 0, 0);
    let q = host.quality_feedback(4000, 4000, true, limits).await;
    assert_eq!(q.profiles[0].sender_drops, 0.);
    assert!(controller.update(q.profiles[0]) > 3680);
}

struct Bench {
    requested_fps: u32,
    host: Arc<Host>,
    pipeline: VideoPipeline,
    light: Arc<LightControl>,
    light_frames: Arc<AtomicU64>,
    full_drops: [Arc<AtomicU64>; 2],
}

impl Bench {
    async fn start(case: OfferCase, fps: u32) -> Result<(Self, mpsc::UnboundedReceiver<Value>)> {
        Self::start_mode(case, fps, false).await
    }

    async fn start_mode(
        case: OfferCase,
        fps: u32,
        data: bool,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Value>)> {
        Self::start_lab(case, fps, data, false).await
    }

    async fn start_lab(
        case: OfferCase,
        fps: u32,
        data: bool,
        remote: bool,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Value>)> {
        let light = Arc::new(LightControl { pattern_paced: remote, ..LightControl::default() });
        let light_frames = Arc::<AtomicU64>::default();
        let full_drops: [Arc<AtomicU64>; 2] = Default::default();
        let (main_tx, main_rx) = mpsc::channel(VIDEO_QUEUE);
        let (light_tx, light_rx) = mpsc::channel(VIDEO_QUEUE);
        let low_sink = {
            let count = light_frames.clone();
            let mut send = video_sink(light_tx, full_drops[1].clone(), None);
            move |frame| {
                count.fetch_add(1, Ordering::Relaxed);
                send(frame)
            }
        };
        let pipeline = VideoPipeline::start_with_light(
            VideoSettings {
                resolution: Resolution::P1080,
                fps,
                monitor_capture: MonitorCapture::Standard,
                stretch: false,
                force_software: false,
            },
            if data { SourceId::FhdPattern } else { SourceId::TestPattern },
            None,
            Controller::new(MAX_KBPS).update(Default::default()),
            MAX_KBPS,
            video_sink(main_tx, full_drops[0].clone(), None),
            light.clone(),
            low_sink,
        )?;
        let (tx, signals) = mpsc::unbounded_channel();
        let key = pipeline.control.keyframe_wanted.clone();
        let mut host = if remote {
            anyhow::ensure!(data);
            let mut settings = webrtc::api::setting_engine::SettingEngine::default();
            settings.set_network_types(vec![webrtc::ice::network_type::NetworkType::Udp4]);
            // O coletor STUN usa socket próprio. Não anunciar nem formar pares host.
            settings.set_ip_filter(Box::new(|_| false));
            settings.set_ice_multicast_dns_mode(webrtc::ice::mdns::MulticastDnsMode::Disabled);
            let mut host = Host::build(
                Server::new("http://localhost:9")?,
                String::new(),
                String::new(),
                tx,
                key,
                case.fmtp(),
                APIBuilder::new().with_setting_engine(settings),
            )?;
            host.gate.probe.get_or_init(Default::default);
            Arc::get_mut(&mut host).unwrap().remote_lab = true;
            host
        } else {
            local_host(tx, key, case).await?
        };
        if data {
            Arc::get_mut(&mut host).unwrap().fhd_viewer = Some(VIEWER.into());
            Arc::get_mut(&mut host).unwrap().t7 = true;
        }
        Arc::get_mut(&mut host).unwrap().set_light_control(&light);
        for (profile, mut rx) in [(VideoProfile::Main, main_rx), (VideoProfile::Light, light_rx)] {
            let host = Arc::downgrade(&host);
            tokio::spawn(async move {
                while let Some(frame) = rx.recv().await {
                    let Some(host) = host.upgrade() else { break };
                    host.send_video(profile, frame);
                }
            });
        }
        host.offer_to(VIEWER.into());
        Ok((Self { requested_fps: fps, host, pipeline, light, light_frames, full_drops }, signals))
    }

    fn state(&self) -> Result<Value> {
        self.viewer_state(VIEWER)
    }

    fn viewer_state(&self, viewer: &str) -> Result<Value> {
        let input = self.pipeline.control.status().synthetic_input;
        let peers = self.host.lock();
        let peer = peers.get(viewer).ok_or_else(|| anyhow::anyhow!("transporte"))?;
        let video = peer.video.as_ref();
        let active = video.filter(|v| peer.connected() && v.active(&self.host.light_generation));
        let stream = active.and_then(|v| v.router.streams[v.profile.index()]);
        let binding = video.map(|v| v.binding.lock().unwrap());
        let main = video.and_then(|v| v.router.streams[VideoProfile::Main.index()]);
        let main_compatible = main.and_then(|_| {
            let caps = binding.as_ref()?.caps.as_ref()?;
            Some(video?.router.compatible(VideoProfile::Main, caps))
        });
        let pt = binding.as_ref().and_then(|b| b.codec.as_ref()).map(|c| c.payload_type);
        let answer = binding.as_ref().and_then(|b| b.negotiation.as_ref()).and_then(|(_, sdp)| {
            ReceiverCaps::answer_summary(sdp, pt.unwrap_or(VIDEO_PAYLOAD_TYPE))
        });
        let reason = if !peer.answered {
            "aguardando resposta"
        } else if video.is_none() {
            "vídeo rejeitado"
        } else if !peer.connected() {
            "aguardando transporte"
        } else if binding.as_ref().is_none_or(|b| b.caps.is_none()) {
            "sem vínculo compatível"
        } else if video.is_some_and(|v| v.incompatible)
            && self.light.unavailable.load(Ordering::Acquire)
        {
            "leve indisponível"
        } else if video.is_some_and(|v| v.incompatible) {
            "principal incompatível"
        } else if active.is_none() {
            "aguardando IDR ou reserva"
        } else if active.is_some_and(|v| v.profile == VideoProfile::Light) {
            "leve por rota ou rede"
        } else {
            "principal ativo"
        };
        let probe = self.host.gate.probe.get().unwrap();
        Ok(json!({
            "lab":video.filter(|v|v.fhd.is_some()).map(|v|v.lab.snapshot(self.host.video_now())),
            "peerGeneration":peer.generation,"chargedKbps":self.host.charged_kbps(&peers),
            "retiringDataKbps":self.host.retiring_data(&peers),
            "commonKbps":self.host.common_kbps.load(Ordering::Relaxed),
            "type":"state","reason":reason,"answer":answer,"boundPt":pt,
            "source":input.map(|(id,_,_)|format!("{id:?}")),
            "sourceWidth":input.map(|(_,w,_)|w),"sourceHeight":input.map(|(_,_,h)|h),
            "requestedFps":self.requested_fps,"mainCompatible":main_compatible,
            "mainSps":main.map(|s|s.sps),"mainFormat":main.map(|s|s.format),
            "profile":active.map(|v|format!("{:?}",v.profile)),
            "generation":stream.map(|s|s.generation.unwrap_or(peer.generation)),
            "format":stream.map(|s|s.format),"sps":stream.map(|s|s.sps),
            "packets":probe.sent.load(Ordering::Relaxed),
            "incompatible":probe.incompatible.load(Ordering::Relaxed),
        }))
    }

    async fn feedback(&self) -> Result<()> {
        let control = &self.pipeline.control;
        let mut main = Controller::new(MAX_KBPS);
        let mut low = Controller::new(LIGHT_START_KBPS);
        let mut recovery = LightRecovery::default();
        let mut rate = FrameRate::default();
        let mut demand = None;
        let mut last = Instant::now();
        let initial = control.status();
        let mut bytes = initial.enqueued_bytes;
        let mut encoded = initial.frames;
        let mut meter = DropMeter::default();
        self.full_drops[0].store(0, Ordering::Relaxed);
        let mut main_target = control.bitrate_kbps.load(Ordering::Relaxed);
        let mut try_data = self.host.fhd_viewer.is_some();
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            second.tick().await;
            let status = control.status();
            anyhow::ensure!(status.failure.is_none());
            let now = Instant::now();
            let frames = self.light_frames.load(Ordering::Relaxed);
            recovery.watch(&self.light, now, frames);
            let available = !self.light.unavailable.load(Ordering::Acquire);
            let (target, offer) = feedback_inputs(
                main_target,
                status.bitrate_kbps,
                status.enqueued_bytes.saturating_sub(bytes),
                now - last,
            );
            last = now;
            bytes = status.enqueued_bytes;
            let [main_full, light_full] =
                self.full_drops.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
            meter.publish(&self.host, status.frames.saturating_sub(encoded), main_full, light_full);
            encoded = status.frames;
            let (_, active) = control.quality();
            let q = self
                .host
                .quality_feedback(
                    target,
                    offer,
                    available,
                    PolicyLimits {
                        configured: active.max_bitrate_kbps,
                        common: UPLOAD_BUDGET_KBPS,
                        light_rate: self.host.light_rate(),
                        min_main_for_fps: rate.probe_floor(status.width, status.height, active.fps),
                    },
                )
                .await;
            recovery.update(&self.light, now, q.light_demand, frames);
            if try_data && self.host.start_fhd(VIEWER).await {
                try_data = false;
            }
            main.set_max_kbps(active.max_bitrate_kbps);
            main.set_upload_ceiling(if q.ceilings[0] == 0 {
                active.max_bitrate_kbps
            } else {
                q.ceilings[0]
            });
            // O controlador pode mudar o alvo sem pedir ajuste ao encoder.
            main_target = main.update(q.profiles[0]);
            let current = control.bitrate_kbps.load(Ordering::Relaxed);
            if let Some(value) = main.adjustment(current) {
                control.bitrate_kbps.store(value, Ordering::Relaxed);
            }
            control.fps_limit.store(
                rate.limit(main_target, status.width, status.height, active.fps),
                Ordering::Relaxed,
            );
            if !available || self.light.unavailable.load(Ordering::Acquire) {
                demand = None;
            } else if q.wants_light {
                demand = Some(now);
            }
            let light_ceiling = q.ceilings[1].max(LIGHT_START_KBPS);
            let light_target = if demand.is_some_and(|at| now - at < Duration::from_secs(30))
                && !self.light.unavailable.load(Ordering::Relaxed)
            {
                low.set_max_kbps(light_ceiling);
                low.set_upload_ceiling(light_ceiling);
                if self.light.bitrate_kbps.load(Ordering::Relaxed) == 0 {
                    light_ceiling.min(LIGHT_START_KBPS)
                } else {
                    low.update(q.profiles[1]).max(LIGHT_START_KBPS)
                }
            } else {
                low = Controller::new(LIGHT_START_KBPS);
                0
            };
            self.light.bitrate_kbps.store(light_target, Ordering::Relaxed);
        }
    }

    async fn drive(
        &self,
        socket: &mut Socket,
        mut signals: mpsc::UnboundedReceiver<Value>,
    ) -> Result<&'static str> {
        let feedback = self.feedback();
        tokio::pin!(feedback);
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.tick().await;
        let mut audio = tokio::time::interval(FRAME_DURATION);
        audio.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let start = Instant::now();
        let mut answered = None;
        let mut offered = false;
        loop {
            tokio::select! {
                _=audio.tick()=>{
                    // Opus de silêncio, 20 ms.
                    self.host.send_audio(vec![0xf8,0xff,0xfe],FRAME_DURATION).await;
                }
                _ = &mut feedback => return Ok("falha do encoder"),
                _ = tick.tick() => {
                    let now=Instant::now();
                    if answered.is_none() && start.elapsed()>Duration::from_secs(20){return Ok("sem resposta");}
                    if answered.is_some_and(|at|now-at>Duration::from_secs(20)) && self.host.connected()==0{return Ok("falha de transporte");}
                    socket.send(Message::text(self.state()?.to_string())).await?;
                }
                Some(msg)=signals.recv()=>{
                    let data=&msg["data"];
                    let event=if data["sdp"].is_object(){
                        offered=true;
                        json!({"type":"offer","sdp":data["sdp"]})
                    }else{
                        json!({"type":"candidate","candidate":data["candidate"]})
                    };
                    socket.send(Message::text(event.to_string())).await?;
                }
                incoming=socket.next()=>{
                    let Some(Ok(Message::Text(text)))=incoming else {return Ok("sinalização interrompida")};
                    let msg:Value=serde_json::from_str(&text)?;
                    match msg["type"].as_str(){
                        Some("stop")=>return Ok(stop_reason(&msg["reason"])),
                        Some("report")=>{ eprintln!("RELATORIO {}", msg); }
                        Some("answer") if offered && answered.is_none() && msg["sdp"]["type"]=="answer"=>{
                            let Some(sdp)=msg["sdp"]["sdp"].as_str() else {return Ok("resposta inválida")};
                            if sdp.lines().any(|l|l.trim().to_ascii_lowercase().starts_with("a=candidate:")){
                                return Ok("resposta com candidatos embutidos");
                            }
                            self.host.handle_signal(VIEWER,json!({"sdp":msg["sdp"]})).await;
                            if !self.host.lock().get(VIEWER).is_some_and(|p|p.answered){return Ok("resposta recusada");}
                            answered=Some(Instant::now());
                        }
                        Some("candidate")=>{
                            let line=msg["candidate"]["candidate"].as_str().unwrap_or_default();
                            if line.split_ascii_whitespace().nth(4).is_some_and(|a| a=="127.0.0.1" || (std::env::var_os("KEEP_EXPERIMENTO_LAN").is_some() && a.parse::<std::net::Ipv4Addr>().is_ok_and(|v| v.is_private()))) && is_udp(line) {
                                self.host.handle_signal(VIEWER,json!({"candidate":msg["candidate"]})).await;
                            }
                        }
                        _=>return Ok("sinal inválido"),
                    }
                }
            }
        }
    }
}

async fn run(mut socket: Socket, case: OfferCase, fps: u32, limit: Duration) -> bool {
    let start = Instant::now();
    let reason = if let Ok((bench, signals)) = Bench::start(case, fps).await {
        let result = tokio::time::timeout(
            limit.saturating_sub(start.elapsed()),
            bench.drive(&mut socket, signals),
        )
        .await;
        bench.host.close().await;
        match result {
            Ok(Ok(reason)) => reason,
            Ok(Err(_)) => "falha de transporte ou sinalização",
            Err(_) => "limite de tempo",
        }
    } else {
        "falha ao iniciar pipeline ou Host"
    };
    eprintln!("Bancada: {reason}");
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ =
            socket.send(Message::text(json!({"type":"stop","reason":reason}).to_string())).await;
        let _ = socket.close(None).await;
    })
    .await;
    matches!(reason, "encerrado" | "coleta concluída")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "abrir em Chromium local; uma sessão sintética"]
async fn browser_local_offer() {
    let case = match std::env::var("KEEP_BROWSER_CASE").as_deref() {
        Ok("r3") => OfferCase::R3,
        Ok("level42") => OfferCase::Level42,
        _ => panic!("KEEP_BROWSER_CASE=r3|level42"),
    };
    let fps = match std::env::var("KEEP_BROWSER_FPS").as_deref() {
        Ok("60") => 60,
        Ok("30") => 30,
        _ => panic!("KEEP_BROWSER_FPS=60|30"),
    };
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    eprintln!("Bancada local: porta {}", listener.local_addr().unwrap().port());
    let Ok(Ok(socket)) = tokio::time::timeout(LIMIT, accept(listener)).await else {
        panic!("sem sessão local")
    };
    assert!(run(socket, case, fps, LIMIT).await, "consulte o motivo da interrupção");
}
