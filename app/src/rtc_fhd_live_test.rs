//! Duas pontas WebRTC de loopback, com o host da sala normal e sem sinalizador externo.
use super::*;
use VideoProfile::{Light, Main};
use tokio::time::{sleep, timeout};
use webrtc::data_channel::{RTCDataChannel, data_channel_message::DataChannelMessage};

#[path = "rtc_fhd_retire_test.rs"]
mod retire_test;

fn expects_pause() -> bool {
    std::env::var("KEEP_TEST_V1").as_deref() != Ok("1")
}

const FIRST: &str = "primeiro";
const SECOND: &str = "segundo";
const TIMEOUT: Duration = Duration::from_secs(12);

#[tokio::test]
async fn fhd_live_the_offer_precedes_its_candidates_even_if_gathering_wins_the_race() {
    let (host, mut signals) = room().await;
    // Sem ceder a execução para as tarefas de conexão, reproduzir a ordem
    // dos callbacks quando uma oferta pendente é substituída.
    host.offer_to(FIRST.into());
    let old = host.lock()[FIRST].generation;
    host.signal(FIRST, old, json!({"candidate":"discard"}));
    host.offer_to(FIRST.into());
    let current = host.lock()[FIRST].generation;
    host.signal(FIRST, current, json!({"candidate":"one"}));
    host.signal(FIRST, old, json!({"sdp":"stale"}));
    host.signal(FIRST, old, json!({"candidate":"stale"}));
    host.signal(FIRST, current, json!({"candidate":"two"}));
    assert!(signals.try_recv().is_err());
    host.signal(FIRST, current, json!({"sdp":"offer"}));
    host.signal(FIRST, current, json!({"candidate":"three"}));
    assert_eq!(signals.try_recv().unwrap()["data"]["sdp"], "offer");
    for expected in ["one", "two", "three"] {
        assert_eq!(signals.try_recv().unwrap()["data"]["candidate"], expected);
    }
    assert!(signals.try_recv().is_err());
    host.close().await;
}

async fn room() -> (Arc<Host>, mpsc::UnboundedReceiver<Value>) {
    let (tx, signals) = mpsc::unbounded_channel();
    let mut host = browser_test::local_host(tx, Arc::default(), OfferCase::R3).await.unwrap();
    Arc::get_mut(&mut host).unwrap().enable_adaptive_delivery();
    (host, signals)
}

fn light(host: &Host, ms: u64) {
    let mut frame = idr(ms, 84);
    frame.light_generation = Some(host.light_generation.load(Ordering::Acquire));
    frame.bitrate_kbps = 2000;
    host.send_video(Light, frame);
}

fn light_delta(host: &Host, ms: u64) {
    let mut frame = idr(ms, 85);
    frame.light_generation = Some(host.light_generation.load(Ordering::Acquire));
    frame.bitrate_kbps = 2000;
    frame.keyframe = false;
    frame.data = vec![0, 0, 1, 0x41, 0xb8, 85];
    host.send_video(Light, frame);
}

fn delta(host: &Host, ms: u64, kbps: u32) {
    let mut frame = main_idr(ms, kbps);
    frame.keyframe = false;
    frame.data = vec![0, 0, 1, 0x41, 0xb8, 86];
    host.send_video(Main, frame);
}

fn status(round: &Value, direct: bool, preference: &str, full: bool) -> Value {
    json!({"type":"route_status","round":round,"direct":direct,"preference":preference,"full":full})
}

struct Viewer {
    pc: RTCPeerConnection,
    rtp: VideoPackets,
    control: Arc<RTCDataChannel>,
    messages: mpsc::Receiver<DataChannelMessage>,
}

impl Viewer {
    async fn connect(
        host: &Arc<Host>,
        signals: &mut mpsc::UnboundedReceiver<Value>,
        name: &str,
        high: bool,
    ) -> Self {
        Self::connect_with_ice(host, signals, name, high, false).await
    }

    async fn connect_with_ice(
        host: &Arc<Host>,
        signals: &mut mpsc::UnboundedReceiver<Value>,
        name: &str,
        high: bool,
        withhold: bool,
    ) -> Self {
        let (tx, messages) = mpsc::channel(64);
        let (dc, mut control) = mpsc::channel(1);
        let (pc, rtp) = connect_with_channels(host, signals, name, high, withhold, |pc| {
            if withhold {
                pc.on_ice_candidate(Box::new(|_| Box::pin(async {})));
            }
            pc.on_data_channel(Box::new(move |channel| {
                let tx = tx.clone();
                channel.on_message(Box::new(move |msg| {
                    let _ = tx.try_send(msg);
                    Box::pin(async {})
                }));
                if channel.ordered() {
                    dc.try_send(channel).unwrap();
                }
                Box::pin(async {})
            }));
        })
        .await;
        assert!(host.lock()[name].video.as_ref().unwrap().fhd.is_some(), "canais ausentes");
        if !high {
            reject_main_sps(host, name);
        }
        let control = control.recv().await.unwrap();
        assert_eq!(control.label(), "keep-fhd-control-v1");
        Self { pc, rtp, control, messages }
    }

    async fn send(&self, message: Value) {
        self.control.send_text(message.to_string()).await.unwrap();
    }

    async fn text(&mut self) -> Value {
        let msg = self.messages.recv().await.unwrap();
        assert!(msg.is_string, "recebi vídeo enquanto aguardava uma mensagem de controle");
        serde_json::from_slice(&msg.data).unwrap()
    }

    async fn answer_check(&mut self, direct: bool, preference: &str, full: bool) {
        let check = self.text().await;
        assert_eq!(check["type"], "route_check");
        assert!(
            check
                .as_object()
                .unwrap()
                .keys()
                .all(|k| matches!(k.as_str(), "type" | "round" | "proof" | "ext"))
        );
        assert_eq!(check["ext"]["pause"] == 1, expects_pause());
        assert!(check["round"].as_u64().is_some_and(|n| n > 0 && n < (1 << 53)));
        self.send(status(&check["round"], direct, preference, full)).await;
    }

    async fn hello(&mut self) -> Value {
        loop {
            let hello = self.text().await;
            if hello["type"] == "route_check" {
                self.send(status(&hello["round"], true, "auto", true)).await;
                continue;
            }
            assert_eq!(hello["type"], "hello");
            assert_eq!(hello["codec"], "avc1.42c02a");
            assert_eq!(hello["version"], 1);
            assert_eq!(hello["format"], "annex-b");
            assert_eq!(hello["maxMessage"], 16384);
            assert_eq!(hello["maxFrame"], 2097152);
            return hello;
        }
    }

    async fn ready(&mut self) -> Value {
        let mut hello = self.hello().await;
        hello["type"] = json!("ready");
        self.send(hello.clone()).await;
        hello["epoch"].clone()
    }

    async fn stop(&mut self) -> Value {
        // Uma verificação de rota pode chegar antes do stop. Usar um único prazo
        // menor que a validade da rota (1,5 s) para não aceitar um stop por expiração.
        timeout(Duration::from_millis(750), async {
            loop {
                let msg = self.text().await;
                if msg["type"] == "route_check" {
                    continue;
                }
                assert_eq!(msg["type"], "stop");
                return msg;
            }
        })
        .await
        .expect("a cópia deveria encerrar antes de a rota expirar")
    }

    async fn packet(&mut self) -> Bytes {
        loop {
            let msg = self.messages.recv().await.unwrap();
            if !msg.is_string {
                return msg.data;
            }
            let check: Value = serde_json::from_slice(&msg.data).unwrap();
            assert_eq!(check["type"], "route_check");
            self.send(status(&check["round"], true, "auto", true)).await;
        }
    }

    async fn present_key(&mut self, ms: u64) {
        let packet = self.packet().await;
        assert_eq!(packet[1], 1);
        let epoch = u32::from_be_bytes(packet[2..6].try_into().unwrap());
        let seq = u32::from_be_bytes(packet[6..10].try_into().unwrap());
        let pts = u64::from_be_bytes(packet[10..18].try_into().unwrap());
        assert_eq!(pts, ms * 1000);
        self.send(json!({"type":"presented","epoch":epoch,"seq":seq,"ptsUs":pts})).await;
    }
}

async fn wait_for(mut observed: impl FnMut() -> bool) {
    while !observed() {
        sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn fhd_live_hidden_keeps_real_backoff() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        host.send_video(Main, main_idr(0, 12000));
        assert!(host.quality_feedback(12000, 12000, true, limits_for(15000)).await.wants_light);
        light(&host, 100);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        let epoch = loop {
            let mut msg = viewer.text().await;
            if msg["type"] == "hello" {
                msg["type"] = json!("ready");
                viewer.send(msg.clone()).await;
                break msg["epoch"].clone();
            }
            assert_eq!(msg["ext"]["pause"] == 1, expects_pause());
            let mut reply = status(&msg["round"], true, "auto", true);
            reply["ext"] = json!({"pause":1,"future":47});
            viewer.send(reply).await;
        };
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 15000).await;
        let pause = json!({"type":"reject","epoch":epoch,"reason":"hidden"});
        viewer.send(pause.clone()).await;
        viewer.send(pause).await;
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        let accepted = host.lock()[FIRST].video.as_ref().unwrap().lab.snapshot(Instant::now())["reason"] == "hidden";
        assert_eq!(accepted, expects_pause());
        let resumed = Instant::now();
        light(&host, 400);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        // A conexão só pode voltar depois de nova prova. Ocultar não cria
        // os cinco segundos de recuo usados na primeira falha de entrega.
        let limit = if expects_pause() { 2900 } else { 8000 };
        let next = timeout(Duration::from_millis(limit), async {
            loop {
                let msg = viewer.text().await;
                match msg["type"].as_str().unwrap() {
                    "route_check" => {
                        let mut reply = status(&msg["round"], true, "auto", true);
                        reply["ext"] = msg["ext"].clone();
                        viewer.send(reply).await;
                    }
                    "stop" => assert_eq!(msg["epoch"], epoch),
                    "hello" => break msg["epoch"].clone(),
                    _ => panic!("controle inesperado"),
                }
            }
        })
        .await
        .unwrap();
        assert_ne!(epoch, next);
        if !expects_pause() {
            assert!(resumed.elapsed() >= Duration::from_millis(4500));
        }
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_checks_continue_under_data_load() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let mut hello = offer_at(&host, &mut viewer, 15000).await;
        // A preparação e a escrita bloqueada ultrapassam juntas uma autorização.
        let waiting = timeout(Duration::from_millis(800), viewer.text()).await.unwrap();
        assert_eq!(waiting["type"], "route_check");
        viewer.send(status(&waiting["round"], true, "auto", true)).await;
        let epoch = hello["epoch"].clone();
        hello["type"] = json!("ready");
        viewer.send(hello).await;
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 15000).await;
        host.gate.data_hold.store(true, Ordering::Release);
        let mut key = main_idr(200, 12000);
        key.data.resize(20000, 0x55);
        host.send_video(Main, key);
        host.gate.data_entered.notified().await;
        assert_eq!(viewer.packet().await.len(), 16384);
        let mut previous = waiting["round"].as_u64();
        for _ in 0..3 {
            let check = timeout(Duration::from_millis(800), viewer.text()).await.unwrap();
            assert_eq!(check["type"], "route_check");
            let current = check["round"].as_u64().unwrap();
            if let Some(n) = previous {
                assert_eq!(current, n + 1);
            }
            viewer.send(status(&check["round"], true, "auto", true)).await;
            previous = Some(current);
        }
        viewer.send(json!({"type":"reject","epoch":epoch})).await;
        host.gate.data_release.notify_one();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_stale_reply_never_authorizes() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        let pair =
            sender.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        let now = Instant::now();
        let mut other = pair.clone();
        other.remote.port = other.remote.port.saturating_sub(1);
        for (generation, ms, switched) in [(2, 100, false), (1, 1500, false), (1, 100, true)] {
            let mut live = fhd_lab::Live::new(1);
            let round = live.check(Some(&pair), now).unwrap();
            if switched {
                live.observe(Some(&other));
                live.observe(Some(&pair));
            }
            let at = now + Duration::from_millis(ms);
            live.reply(generation, &status(&json!(round), true, "auto", true), at);
            assert!(!live.allowed(1, &pair, at));
        }
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_lease_binds_round_time_pair_generation_and_preference() {
    use webrtc::ice_transport::ice_protocol::RTCIceProtocol;
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        let pair =
            sender.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let good = status(&json!(1), true, "auto", true);
        let mut route = fhd_lab::Live::new(1);
        assert_eq!(route.check(Some(&pair), now), Some(1));
        assert!(!route.allowed(1, &pair, now));
        route.reply(1, &good, at(1499));
        assert!(route.allowed(1, &pair, at(1499)));
        assert!(!route.allowed(1, &pair, at(1500)));
        assert!(!route.allowed(2, &pair, at(1499)));
        let mut other = pair.clone();
        other.local.port = other.local.port.saturating_sub(1);
        assert!(!route.allowed(1, &other, at(1499)));
        let mut route = fhd_lab::Live::new(1);
        route.check(Some(&pair), now);
        route.reply(1, &good, now);
        route.check(Some(&pair), at(500));
        route.reply(1, &good, at(501));
        assert!(!route.allowed(1, &pair, at(1500)), "a duplicata renovou a prova");
        for bad in [
            status(&json!(1), false, "auto", true),
            status(&json!(1), true, "light", true),
            status(&json!(1), true, "auto", false),
            status(&json!(1), true, "unknown", true),
            status(&json!(2), true, "auto", true),
            status(&json!("1"), true, "auto", true),
            json!({"type":"route_status","round":1,"direct":1,"preference":"auto","full":true}),
            json!({"type":"route_status","round":1,"direct":true,"preference":"auto","full":"yes"}),
        ] {
            let mut route = fhd_lab::Live::new(1);
            route.check(Some(&pair), now);
            route.reply(1, &bad, now);
            assert!(!route.allowed(1, &pair, now));
        }
        for (generation, delay) in [(2, 0), (1, 1500)] {
            let mut route = fhd_lab::Live::new(1);
            route.check(Some(&pair), now);
            route.reply(generation, &good, at(delay));
            assert!(!route.allowed(1, &pair, at(delay)));
        }
        let mut route = fhd_lab::Live::new(1);
        route.check(Some(&pair), now);
        route.check(Some(&other), at(500));
        route.reply(1, &good, at(501));
        assert!(!route.allowed(1, &other, at(501)));
        assert!(!route.allowed(1, &pair, at(501)));
        for local in [true, false] {
            for variant in 0..5 {
                let mut changed = pair.clone();
                let end = if local { &mut changed.local } else { &mut changed.remote };
                match variant {
                    0 => end.typ = RTCIceCandidateType::Relay,
                    1 => end.typ = RTCIceCandidateType::Prflx,
                    2 => end.protocol = RTCIceProtocol::Tcp,
                    3 => end.port = 0,
                    _ => end.typ = RTCIceCandidateType::Srflx,
                }
                let mut route = fhd_lab::Live::new(1);
                route.check(Some(&changed), now);
                route.reply(1, &good, now);
                assert_eq!(route.allowed(1, &changed, now), variant == 4);
            }
        }
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_economy_without_direct_route_is_per_viewer() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, true).await;
        let (pc, mut native) =
            connect_before_feedback(&host, &mut signals, SECOND, true, false).await;
        host.send_video(Main, main_idr(0, 12000));
        host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        host.send_video(Main, main_idr(100, 12000));
        assert_eq!(next_marker(&mut viewer.rtp).await, 81);
        assert_eq!(next_marker(&mut native).await, 81);
        viewer.answer_check(true, "auto", false).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert_eq!(q.profiles[0].viewers, 2);
        assert!(!q.wants_light);
        viewer.answer_check(false, "light", false).await;
        wait_for(|| host.lock()[FIRST].video.as_ref().unwrap().live.as_ref().unwrap().economy)
            .await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert!(q.wants_light);
        light(&host, 200);
        host.send_video(Main, main_idr(250, 12000));
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        assert_eq!(next_marker(&mut native).await, 81);
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 0);
        let q = host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert_eq!(q.charged_kbps, 14000);
        assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (1, 1));
        pc.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_no_spare_does_not_displace_a_healthy_native_copy() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let (pc, mut native) =
            connect_before_feedback(&host, &mut signals, SECOND, true, false).await;
        host.send_video(Main, main_idr(0, 8000));
        host.quality_feedback(8000, 8000, true, limits_for(17000)).await;
        light(&host, 100);
        host.send_video(Main, main_idr(100, 8000));
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        assert_eq!(next_marker(&mut native).await, 81);
        for _ in 0..3 {
            viewer.answer_check(true, "auto", true).await;
        }
        assert!(!host.start_fhd(FIRST).await);
        host.send_video(Main, main_idr(200, 17000));
        light(&host, 200);
        assert_eq!(next_marker(&mut native).await, 81);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        assert_eq!(host.charged_kbps(&host.lock()), 19000);
        pc.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_loopback_requires_bilateral_proof_and_keeps_native_rtp() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let (pc, mut native) =
            connect_before_feedback(&host, &mut signals, FIRST, true, false).await;
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        let pair =
            sender.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        assert!(!host.lock()[FIRST].permits_data(&pair), "sem resposta");
        host.send_video(Main, main_idr(0, 12000));
        let q = host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert!(!q.wants_light);
        host.send_video(Main, main_idr(100, 12000));
        assert_eq!(next_marker(&mut native).await, 81);
        assert!(host.lock()[FIRST].video.as_ref().unwrap().active(&host.light_generation));
        pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

async fn start(host: &Arc<Host>, viewer: &mut Viewer) -> Value {
    start_at(host, viewer, 15000).await
}

async fn offer_at(host: &Arc<Host>, viewer: &mut Viewer, configured: u32) -> Value {
    host.send_video(Main, main_idr(0, 12000));
    let q = host.quality_feedback(12000, 12000, true, limits_for(configured)).await;
    assert!(q.wants_light);
    light(host, 100);
    assert_eq!(next_marker(&mut viewer.rtp).await, 84);
    viewer.hello().await
}

async fn start_at(host: &Arc<Host>, viewer: &mut Viewer, configured: u32) -> Value {
    let mut answer = offer_at(host, viewer, configured).await;
    answer["type"] = json!("ready");
    viewer.send(answer.clone()).await;
    wait_for(|| host.data_kbps.load(Ordering::Relaxed) == configured).await;
    answer["epoch"].clone()
}

#[tokio::test]
async fn fhd_live_switch_encoder_sends_the_proven_key_and_its_delta_at_the_new_ceiling() {
    timeout(TIMEOUT, switch_to_720((30, 3000), 3000, 3000, 3000, true)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_switch_encoder_uses_the_encoded_rate_even_if_the_target_fell_during_probe() {
    timeout(TIMEOUT, switch_to_720((30, 3000), 2000, 3000, 3000, true)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_switch_encoder_does_not_relabel_an_expensive_key_to_fit_a_smaller_grant() {
    timeout(TIMEOUT, switch_to_720((30, 3000), 2000, 2000, 3000, false)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_switch_encoder_admits_the_key_and_delta_at_reduced_cadence() {
    timeout(TIMEOUT, switch_to_720((60, 3000), 2000, 2000, 1500, true)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_switch_encoder_rejects_the_reduced_proof_below_the_floor() {
    timeout(TIMEOUT, switch_to_720((60, 2000), 2000, 2000, 1000, false)).await.unwrap();
}

async fn switch_to_720(
    opening: (u32, u32),
    target: u32,
    available: u32,
    expected_kbps: u32,
    deliver: bool,
) {
    let (host, mut signals) = room().await;
    let (pc, mut rtp) = connect_before_feedback(&host, &mut signals, FIRST, true, false).await;
    host.quality_feedback(6000, 6000, true, limits_for(6000)).await;
    host.send_video(Main, main_idr(50, 6000));
    assert_eq!(next_marker(&mut rtp).await, 81);
    let [key, delta, late, next] =
        crate::video::pipeline::format_switch_frames(opening, (30, 30), target);
    for frame in [&key, &delta] {
        let encoded = frame.encoder_format.unwrap();
        assert_eq!((encoded.width, encoded.height, encoded.fps), (1280, 720, 30));
        assert_eq!(encoded.bitrate_kbps, expected_kbps, "formato do lote da prova");
        assert_eq!(frame.bitrate_kbps, expected_kbps, "taxa cobrada pelo RTP");
    }
    let limits = PolicyLimits { common: available, ..limits_for(3000) };
    host.quality_feedback(target, target, true, limits).await;
    host.send_video(Main, key);
    let queued = || host.lock()[FIRST].video.as_ref().unwrap().last_queued;
    if deliver {
        assert_eq!(queued(), Some(Duration::from_millis(100)), "IDR da prova recusado");
        assert_eq!(host.lock()[FIRST].video.as_ref().unwrap().reserved, expected_kbps);
        assert_eq!(next_marker(&mut rtp).await, 0x3c);
        host.send_video(Main, delta);
        assert_eq!(next_marker(&mut rtp).await, 0x2a);
    } else {
        assert_eq!(queued(), Some(Duration::from_millis(50)));
        assert!(host.lock()[FIRST].video.as_ref().unwrap().needs_keyframe);
        host.send_video(Main, delta);
        assert_eq!(queued(), Some(Duration::from_millis(50)));
    }
    // O atrasado leva a taxa da prova: passa se ela cabe e é recusado se não cabe.
    let before = queued();
    host.send_video(Main, late);
    if deliver {
        assert_eq!(queued(), Some(Duration::from_millis(140)), "quadro atrasado recusado");
        assert_eq!(next_marker(&mut rtp).await, 0x3c);
    } else {
        assert_eq!(queued(), before);
    }
    host.send_video(Main, next);
    assert_eq!(next_marker(&mut rtp).await, 0x3c);
    assert_eq!(host.lock()[FIRST].video.as_ref().unwrap().reserved, 2000);
    pc.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn fhd_live_switch_encoder_reaches_every_viewer_when_the_room_share_drops() {
    for (count, share) in [(8, 4000), (9, 3555)] {
        timeout(TIMEOUT, switch_in_room(count, share)).await.unwrap();
    }
}

async fn switch_in_room(count: usize, share: u32) {
    let (host, mut signals) = room().await;
    let mut viewers = Vec::new();
    for i in 0..count {
        viewers
            .push(connect_before_feedback(&host, &mut signals, &i.to_string(), true, false).await);
    }
    // O controle de FPS mantém 30 durante a recuperação, mesmo após passar de 3.200.
    let mut cadence = crate::bitrate::FrameRate::default();
    for _ in 0..5 {
        cadence.limit(1500, 1920, 1080, 60);
    }
    let limit = cadence.limit(4079, 1920, 1080, 60);
    assert_eq!(limit, 30);
    let mut old = main_idr(50, 4079);
    old.encoder_format.as_mut().unwrap().fps = limit;
    host.send_video(Main, old);
    let mut routes = host.selected_routes().await;
    for (_, relay) in routes.values_mut() {
        *relay = true;
    }
    let q = host.feedback_for_routes(4079, 4079, true, &routes, limits_for(8000), Instant::now());
    assert_eq!(q.ceilings[0], share);
    let [key, ..] = crate::video::pipeline::format_switch_frames((60, 4000), (limit, limit), share);
    host.send_video(Main, key);
    {
        // Como nos testes de prioridade, simular TURN na política e na fila,
        // restaurando o par local antes de passar a vez ao escritor RTP.
        let mut peers = host.lock();
        let mut queued = 0;
        for peer in peers.values_mut() {
            let v = peer.video.as_mut().unwrap();
            if v.last_queued == Some(Duration::from_millis(100)) {
                queued += 1;
            }
            v.selected = Some(false);
        }
        assert_eq!(queued, count);
        assert!(host.charged_kbps(&peers) <= 32000);
    }
    for (pc, mut rtp) in viewers {
        assert_eq!(next_marker(&mut rtp).await, 0x3c);
        pc.close().await.unwrap();
    }
    host.close().await;
}

#[tokio::test]
async fn fhd_live_review_fixed_data_reservation_limits_native_ramp() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        start_at(&host, &mut viewer, 20000).await;
        host.send_video(Main, main_idr(200, 12000));
        viewer.present_key(200).await;
        host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        let (pc, mut rtp) = connect_before_feedback(&host, &mut signals, SECOND, true, false).await;
        host.send_video(Main, main_idr(250, 12000));
        viewer.present_key(250).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert_eq!((q.ceilings[0], q.charged_kbps), (12000, 32000));
        host.send_video(Main, main_idr(300, 12000));
        viewer.present_key(300).await;
        assert_eq!(next_marker(&mut rtp).await, 81);
        let q = host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
        assert_eq!(q.profiles[0].viewers, 2);
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 20000);
        assert_eq!(q.ceilings[0], 12000);
        let mut controller = crate::bitrate::Controller::new(20000);
        controller.set_upload_ceiling(q.ceilings[0]);
        let target = (0..40).fold(0, |_, _| controller.update(q.profiles[0]));
        host.send_video(Main, main_idr(350, target));
        viewer.present_key(350).await;
        assert_eq!(next_marker(&mut rtp).await, 81);
        assert_eq!(host.charged_kbps(&host.lock()), 32000);
        pc.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_review_new_native_preserves_existing_light() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        start_at(&host, &mut viewer, 16000).await;
        let (low, mut rtp) =
            connect_before_feedback(&host, &mut signals, SECOND, false, false).await;
        reject_main_sps(&host, SECOND);
        host.send_video(Main, main_idr(200, 16000));
        viewer.present_key(200).await;
        host.quality_feedback(16000, 16000, true, limits_for(16000)).await;
        light(&host, 250);
        assert_eq!(next_marker(&mut rtp).await, 84);
        let (newcomer, _) = connect_before_feedback(&host, &mut signals, "novo", true, false).await;
        host.send_video(Main, main_idr(300, 16000));
        viewer.present_key(300).await;
        // Deixar só o piso de 1.500 também não sustenta o Light atual.
        for (ms, cap) in [(350, 16000), (400, 14500)] {
            let q = host.quality_feedback(16000, 16000, true, limits_for(cap)).await;
            assert_eq!(q.profiles[1].viewers, 1, "Light já admitido");
            assert_eq!(q.ceilings, [cap, 2000]);
            assert_eq!(host.lock()["novo"].video.as_ref().unwrap().grant[0], 0);
            assert!(q.charged_kbps <= 32000);
            light(&host, ms);
            assert_eq!(next_marker(&mut rtp).await, 84);
        }
        host.send_video(Main, main_idr(450, 16000));
        viewer.present_key(450).await;
        newcomer.close().await.unwrap();
        low.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_crossed_last_writer_removal_keeps_light_with_no_spare() {
    timeout(TIMEOUT, last_writer_draining(16000, false)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_crossed_residual_keeps_light_when_only_the_floor_would_fit() {
    timeout(TIMEOUT, last_writer_draining(14500, true)).await.unwrap();
}

async fn last_writer_draining(cap: u32, residual: bool) {
    let (host, mut signals) = room().await;
    let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
    let epoch = start_at(&host, &mut viewer, 16000).await;
    let (low, mut rtp) = connect_before_feedback(&host, &mut signals, SECOND, false, false).await;
    reject_main_sps(&host, SECOND);
    host.send_video(Main, main_idr(200, 16000));
    viewer.present_key(200).await;
    host.quality_feedback(16000, 16000, true, limits_for(16000)).await;
    light(&host, 250);
    assert_eq!(next_marker(&mut rtp).await, 84);
    let (newcomer, mut native) =
        connect_before_feedback(&host, &mut signals, "novo", true, false).await;
    // O novo par já conhece o SPS compatível antes da decisão. A última cópia
    // sai com uma escrita presa ou com saldo residual após o retorno ao RTP.
    if residual {
        host.send_video(Main, main_idr(300, 16000));
        viewer.present_key(300).await;
        host.gate.data_buffer.store(262144, Ordering::Release);
        viewer.send(json!({"type":"reject","epoch":epoch})).await;
        wait_for(|| !host.lock()[FIRST].video.as_ref().unwrap().lab.cut).await;
    } else {
        host.gate.data_hold.store(true, Ordering::Release);
        let mut key = main_idr(300, 16000);
        key.data.resize(20000, 0x55);
        host.send_video(Main, key);
        host.gate.data_entered.notified().await;
        assert_eq!(viewer.packet().await.len(), 16384);
        host.remove(FIRST);
    }
    assert_eq!(host.retiring_data(&host.lock()), 16000);
    let release_other = hold_retiring_copy(&host);
    let q = host.quality_feedback(16000, 16000, true, limits_for(cap)).await;
    assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (0, 1));
    assert_eq!(q.ceilings[1], 2000);
    assert_eq!(q.audience, vec![(2, Light.index(), Some(false))]);
    assert_eq!(host.lock()["novo"].video.as_ref().unwrap().grant[0], 0);
    assert!(q.charged_kbps <= 50000);
    // Um IDR mascararia a interrupção da cadeia do leve.
    light_delta(&host, 350);
    assert_eq!(next_marker(&mut rtp).await, 85);
    if residual {
        host.gate.data_buffer.store(0, Ordering::Release);
    } else {
        // Cabem exatamente 34.000 em retirada + 2.000 + 14.000, sem cobrar duas vezes.
        let q = host.quality_feedback(14000, 14000, true, limits_for(14000)).await;
        assert_eq!(q.charged_kbps, 50000);
        host.send_video(Main, main_idr(400, 14000));
        assert_eq!(next_marker(&mut native).await, 81);
        host.gate.data_release.notify_one();
    }
    release_other();
    wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
    let q = host.quality_feedback(cap, cap, true, limits_for(cap)).await;
    assert_eq!(q.ceilings, [cap, 2000]);
    assert!(q.charged_kbps <= 32000);
    host.send_video(Main, main_idr(450, cap));
    assert_eq!(next_marker(&mut native).await, 81);
    light_delta(&host, 500);
    assert_eq!(next_marker(&mut rtp).await, 85);
    newcomer.close().await.unwrap();
    low.close().await.unwrap();
    viewer.pc.close().await.unwrap();
    host.close().await;
}

async fn overlap_ready(host: &Arc<Host>, viewer: &mut Viewer) -> u32 {
    overlap_rate(host, viewer, 20000).await
}

async fn overlap_rate(host: &Arc<Host>, viewer: &mut Viewer, rate: u32) -> u32 {
    host.send_video(Main, main_idr(0, 12000));
    assert!(host.quality_feedback(12000, 12000, true, limits_for(rate)).await.wants_light);
    light(host, 100);
    assert_eq!(next_marker(&mut viewer.rtp).await, 84);
    let ready = overlap_offer(viewer).await;
    viewer.send(ready.clone()).await;
    wait_for(|| host.data_kbps.load(Ordering::Relaxed) == rate).await;
    ready["epoch"].as_u64().unwrap() as u32
}

async fn overlap_offer(viewer: &mut Viewer) -> Value {
    loop {
        let mut msg = viewer.text().await;
        if msg["type"] == "hello" {
            msg["type"] = json!("ready");
            return msg;
        }
        if msg["type"] == "stop" {
            continue;
        }
        assert_eq!(msg["ext"]["prepare"], 1);
        let mut reply = status(&msg["round"], true, "auto", true);
        reply["ext"] = json!({"prepare":1});
        viewer.send(reply).await;
    }
}

#[tokio::test]
async fn fhd_switch_overlap_last_slot_is_atomic_and_budget_is_not_a_fault() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut a = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let mut b = Viewer::connect(&host, &mut signals, SECOND, false).await;
        host.send_video(Main, main_idr(0, 12000));
        let mut limits = limits_for(20000);
        limits.common = 24000;
        host.quality_feedback(12000, 12000, true, limits).await;
        light(&host, 100);
        assert_eq!(next_marker(&mut a.rtp).await, 84);
        assert_eq!(next_marker(&mut b.rtp).await, 84);
        let (r1, r2) = tokio::join!(overlap_offer(&mut a), overlap_offer(&mut b));
        tokio::join!(a.send(r1), b.send(r2));
        let budget = |id: &str| {
            host.lock()[id].video.as_ref().unwrap().lab.snapshot(Instant::now())["reason"]
                == "budget"
        };
        wait_for(|| budget(FIRST) || budget(SECOND)).await;
        assert_ne!(budget(FIRST), budget(SECOND));
        assert_eq!(host.charged_kbps(&host.lock()), 24000);
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 20000);
        limits.common = 44000;
        host.quality_feedback(12000, 12000, true, limits).await;
        let loser = if budget(FIRST) { &mut a } else { &mut b };
        let ready = timeout(Duration::from_millis(1300), overlap_offer(loser)).await.unwrap();
        loser.send(ready).await;
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 40000).await;
        assert_eq!(host.charged_kbps(&host.lock()), 44000);
        a.pc.close().await.unwrap();
        b.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_overlap_protects_light_after_a_negative_sample() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        overlap_ready(&host, &mut viewer).await;
        let check = viewer.text().await;
        let mut reply = status(&check["round"], true, "auto", true);
        reply["ext"] = json!({"prepare":1,"capacity":1});
        reply["sample"] = json!({"ms":500,"video":124000,"data":0,"audioLoss":1});
        viewer.send(reply).await;
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        light_delta(&host, 233);
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_overlap_keeps_encoder_cap_separate_from_light_credit() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        overlap_rate(&host, &mut viewer, 15000).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
        assert_eq!((q.charged_kbps, q.ceilings[0]), (17000, 15000));
        host.send_video(Main, main_idr(200, 12000));
        viewer.present_key(200).await;
        wait_for(|| host.lock()[FIRST].video.as_ref().unwrap().lab.cut).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
        assert_eq!((q.charged_kbps, q.ceilings[0]), (17000, 15000));
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_overlap_rejects_stale_first_ack() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = overlap_ready(&host, &mut viewer).await;
        let start = Instant::now();
        *host.gate.clock.lock().unwrap() = Some(start);
        host.send_video(Main, main_idr(200, 12000));
        assert_eq!(viewer.packet().await[1], 1);
        *host.gate.clock.lock().unwrap() = Some(start + Duration::from_millis(251));
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        // A pausa de envio precede o esvaziamento do SCTP. O delta do
        // leve deve prosseguir sem aguardar essa liberação.
        let stop = viewer.stop().await;
        assert_eq!(stop["epoch"], epoch);
        assert_eq!(stop["reason"], "lag");
        assert!(!host.lock()[FIRST].video.as_ref().unwrap().lab.cut);
        light_delta(&host, 233);
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_overlap_reject_wakes_a_blocked_writer() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = overlap_ready(&host, &mut viewer).await;
        host.gate.data_hold.store(true, Ordering::Release);
        host.send_video(Main, main_idr(200, 12000));
        host.gate.data_entered.notified().await;
        viewer.send(json!({"type":"reject","epoch":epoch-1})).await;
        sleep(Duration::from_millis(15)).await;
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 20000);
        viewer.send(json!({"type":"reject","epoch":epoch})).await;
        timeout(
            Duration::from_millis(175),
            wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0),
        )
        .await
        .unwrap();
        host.gate.data_release.notify_one();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_no_cut_before_presented() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = overlap_ready(&host, &mut viewer).await;
        let state = || {
            let peers = host.lock();
            let v = peers[FIRST].video.as_ref().unwrap();
            (v.paused, v.lab.cut, host.charged_kbps(&peers))
        };
        assert_eq!(state(), (false, false, 22000));
        light_delta(&host, 134);
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        host.send_video(Main, main_idr(200, 12000));
        let key = viewer.packet().await;
        assert_eq!(key[1], 1);
        viewer.send(json!({"type":"prepared","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":200000})).await;
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":201000})).await;
        viewer.send(json!({"type":"fallback","epoch":epoch-1})).await;
        sleep(Duration::from_millis(25)).await;
        assert_eq!(state(), (false, false, 22000));
        light_delta(&host, 234);
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        wait_for(|| state().0).await;
        assert_eq!(state(), (true, true, 22000));
        host.gate.data_buffer.store(1000, Ordering::Release);
        viewer.send(json!({"type":"fallback","epoch":epoch})).await;
        wait_for(|| !state().1).await;
        assert_eq!(state(), (false, false, 22000));
        light(&host, 300);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        host.gate.data_buffer.store(0, Ordering::Release);
        wait_for(|| state().2 == 2000).await;
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_prepare_without_a_key_keeps_rtp_on_downgrade() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = overlap_ready(&host, &mut viewer).await;
        viewer.send(json!({"type":"prepared","epoch":epoch,"seq":0,"ptsUs":0})).await;
        viewer.answer_check(true, "auto", true).await;
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        assert!(!host.lock()[FIRST].video.as_ref().unwrap().paused);
        light_delta(&host, 134);
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_startup_limits_the_initial_burst_until_the_first_presentation() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start(&host, &mut viewer).await;
        host.send_video(Main, main_idr(200, 12000));
        assert_eq!(viewer.packet().await[1], 1);
        host.gate.data_buffer.store(140000, Ordering::Release);
        delta(&host, 217, 12000);
        assert!(
            timeout(Duration::from_millis(55), viewer.packet()).await.is_err(),
            "a primeira rajada já ocupa a fila e a entrega ainda não foi confirmada"
        );
        // O mesmo volume em voo é normal depois de o player começar a desenhar.
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        let packet = timeout(Duration::from_millis(150), viewer.packet()).await.unwrap();
        assert_eq!(packet[1], 0);
        assert_eq!(u64::from_be_bytes(packet[10..18].try_into().unwrap()), 217000);
        host.gate.data_buffer.store(0, Ordering::Release);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_aborts_a_backlogged_retry_without_waiting_for_two_late_rounds() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start(&host, &mut viewer).await;
        viewer.send(json!({"type":"reject","epoch":epoch})).await;
        assert_eq!(viewer.stop().await["epoch"], epoch);
        wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
        light(&host, 200);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        let retry = viewer.ready().await;
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) != 0).await;
        let start = Instant::now();
        let clock = |ms| *host.gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
        host.gate.data_buffer.store(130000, Ordering::Release);
        for i in 0..4 {
            clock(16 * i);
            host.send_video(Main, main_idr(300 + 16 * i, 12000));
            assert_eq!(viewer.packet().await[1], 1);
        }
        clock(200);
        host.send_video(Main, main_idr(500, 12000));
        let stop = viewer.stop().await;
        assert_eq!(stop, json!({"type":"stop","epoch":retry,"reason":"lag"}));
        host.gate.data_buffer.store(0, Ordering::Release);
        wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_returns_to_light_while_still_charging_an_undrained_writer() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start_at(&host, &mut viewer, 16000).await;
        host.send_video(Main, main_idr(200, 16000));
        viewer.packet().await;
        host.gate.data_buffer.store(262144, Ordering::Release);
        viewer.send(json!({"type":"reject","epoch":epoch})).await;
        assert_eq!(viewer.stop().await["epoch"], epoch);
        timeout(
            Duration::from_millis(150),
            wait_for(|| !host.lock()[FIRST].video.as_ref().unwrap().lab.cut),
        )
        .await
        .expect("o RTP não precisa aguardar o prazo de drenagem quando cabe no orçamento");
        light(&host, 300);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        assert_eq!(host.retiring_data(&host.lock()), 16000);
        assert_eq!(host.charged_kbps(&host.lock()), 18000);
        assert!(!host.start_fhd(FIRST).await);
        host.gate.data_buffer.store(0, Ordering::Release);
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        assert_eq!(host.charged_kbps(&host.lock()), 2000);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_draining_keeps_turn_main_and_light_through_the_last_release() {
    timeout(TIMEOUT, indirect_during_drain(Some(true), 1)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_draining_keeps_unknown_route_within_the_same_ceiling() {
    timeout(TIMEOUT, indirect_during_drain(None, 1)).await.unwrap();
}

#[tokio::test]
async fn fhd_live_draining_releasing_the_reservation_keeps_light_with_four_indirects() {
    timeout(TIMEOUT, indirect_during_drain(Some(true), 4)).await.unwrap();
}

// Simular a rota dos demais na política e na fila. O escritor confere o par local real.
fn select_others(host: &Host, route: Option<bool>) {
    for (id, peer) in host.lock().iter_mut() {
        if id != FIRST {
            peer.video.as_mut().unwrap().selected = route;
        }
    }
}

async fn indirect_during_drain(route: Option<bool>, count: u32) {
    let (host, mut signals) = room().await;
    let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
    let epoch = start_at(&host, &mut viewer, 16000).await;
    let mut others = Vec::new();
    for i in 0..count {
        others
            .push(connect_before_feedback(&host, &mut signals, &i.to_string(), true, false).await);
    }
    host.send_video(Main, main_idr(200, 12000));
    viewer.present_key(200).await;
    host.gate.data_buffer.store(262144, Ordering::Release);
    viewer.send(json!({"type":"reject","epoch":epoch})).await;
    wait_for(|| !host.lock()[FIRST].video.as_ref().unwrap().lab.cut).await;
    let mut routes = host.selected_routes().await;
    routes.retain(|id, (_, relay)| {
        if id == FIRST {
            return true;
        }
        *relay = true;
        route.is_some()
    });
    let now = Instant::now();
    let opening = if count == 1 { crate::bitrate::RELAY_CEILING_KBPS } else { 3500 };
    assert_eq!(cycle(&host, opening, &routes, now).ceilings, [opening, 2000]);
    host.send_video(Main, main_idr(300, opening));
    select_others(&host, Some(false));
    for (_, rtp) in &mut others {
        assert_eq!(next_marker(rtp).await, 81);
    }
    light(&host, 350);
    assert_eq!(next_marker(&mut viewer.rtp).await, 84);
    assert_eq!(host.charged_kbps(&host.lock()), 18000 + count * opening);

    let release_other = hold_retiring_copy(&host);
    for (s, retiring, release) in [(1, 34000, None), (2, 0, Some(release_other))] {
        if let Some(release) = release {
            release();
            host.gate.data_buffer.store(0, Ordering::Release);
            wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        }
        assert_eq!(host.retiring_data(&host.lock()), retiring);
        select_others(&host, route);
        let q = cycle(&host, 16000, &routes, now + Duration::from_secs(s));
        let main = if count == 4 && retiring == 0 { 7500 } else { opening };
        assert_eq!(q.ceilings, [main, 2000]);
        assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (count, 1));
        assert_eq!(host.lock()["0"].video.as_ref().unwrap().grant[0], main);
        let charge = retiring + count * main + 2000;
        assert_eq!(q.charged_kbps, charge);
        // Só deltas: uma nova chave esconderia uma interrupção da cadeia.
        delta(&host, 350 + 50 * s, main);
        select_others(&host, Some(false));
        light_delta(&host, 350 + 50 * s);
        for (_, rtp) in &mut others {
            assert_eq!(next_marker(rtp).await, 86);
        }
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        assert_eq!(host.charged_kbps(&host.lock()), charge);
    }
    for (pc, _) in others {
        pc.close().await.unwrap();
    }
    viewer.pc.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn fhd_live_draining_cheaper_promotion_shares_the_same_idr_in_both_orders() {
    for earlier in [true, false] {
        timeout(TIMEOUT, cheaper_promotion(earlier)).await.unwrap();
    }
}

async fn cheaper_promotion(earlier: bool) {
    let (host, mut signals) = room().await;
    let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
    let epoch = start_at(&host, &mut viewer, 16000).await;
    let mut names = ["a", "b", "c", "d", "leve1", "leve2", "leve3", "promover"];
    if earlier {
        names.reverse();
    }
    let mut others = Vec::new();
    for id in names {
        let high = !id.starts_with("leve");
        let (pc, rtp) = connect_before_feedback(&host, &mut signals, id, high, false).await;
        if !high {
            reject_main_sps(&host, id);
        }
        others.push((id, high, pc, rtp));
    }
    host.send_video(Main, main_idr(200, 12000));
    viewer.present_key(200).await;
    light(&host, 250);
    host.gate.data_buffer.store(262144, Ordering::Release);
    viewer.send(json!({"type":"reject","epoch":epoch})).await;
    wait_for(|| !host.lock()[FIRST].video.as_ref().unwrap().lab.cut).await;
    let mut routes = host.selected_routes().await;
    for (id, (_, relay)) in &mut routes {
        *relay = id != FIRST;
    }
    // Um candidato compatível começa no leve. Antes da promoção:
    // 34.000 em retirada, quatro principais de 1.500 e cinco leves de 2.000.
    let release_other = hold_retiring_copy(&host);
    host.lock().get_mut("promover").unwrap().video.as_mut().unwrap().prefer_light = true;
    let now = Instant::now();
    assert_eq!(cycle(&host, 1500, &routes, now).ceilings, [1500, 2000]);
    host.send_video(Main, main_idr(300, 1500));
    light(&host, 350);
    select_others(&host, Some(false));
    for (id, high, _, rtp) in &mut others {
        let marker = if *high && *id != "promover" { 81 } else { 84 };
        assert_eq!(next_marker(rtp).await, marker);
    }
    assert_eq!(next_marker(&mut viewer.rtp).await, 84);
    assert_eq!(host.charged_kbps(&host.lock()), 50000);

    select_others(&host, Some(true));
    for s in 1..=15 {
        let at = now + Duration::from_secs(s);
        offer_light_window(&host, at);
        host.lock()["promover"].reports.lock().unwrap().record_loss(0.0, at);
        let q = cycle(&host, 16000, &routes, at);
        assert_eq!(q.ceilings, [if s == 15 { 1600 } else { 1500 }, 2000]);
        assert_eq!(q.charged_kbps, 50000);
    }
    // A substituição só libera 400 quando o IDR entra na fila. Esse mesmo
    // IDR precisa chegar aos quatro principais, mesmo se forem mais antigos.
    host.send_video(Main, main_idr(400, 1600));
    assert_eq!(host.charged_kbps(&host.lock()), 50000);
    select_others(&host, Some(false));
    for (_, high, _, rtp) in &mut others {
        if *high {
            assert_eq!(next_marker(rtp).await, 81);
        }
    }
    select_others(&host, Some(true));
    delta(&host, 450, 1600);
    light_delta(&host, 450);
    select_others(&host, Some(false));
    assert_eq!(host.charged_kbps(&host.lock()), 50000);
    assert_eq!(next_marker(&mut viewer.rtp).await, 85);
    for (_, high, pc, mut rtp) in others {
        assert_eq!(next_marker(&mut rtp).await, if high { 86 } else { 85 });
        pc.close().await.unwrap();
    }
    release_other();
    host.gate.data_buffer.store(0, Ordering::Release);
    wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
    viewer.pc.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn fhd_live_review_ramp_preserves_light_until_departure() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        start_at(&host, &mut viewer, 16000).await;
        let (low, mut rtp) =
            connect_before_feedback(&host, &mut signals, SECOND, false, false).await;
        reject_main_sps(&host, SECOND);
        let (pc, mut native) =
            connect_before_feedback(&host, &mut signals, "novo", true, false).await;
        host.send_video(Main, main_idr(200, 12000));
        viewer.present_key(200).await;
        host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        light(&host, 250);
        assert_eq!(next_marker(&mut rtp).await, 84);
        host.send_video(Main, main_idr(300, 12000));
        viewer.present_key(300).await;
        assert_eq!(next_marker(&mut native).await, 81);
        let q = host.quality_feedback(12000, 12000, true, limits_for(16000)).await;
        assert_eq!(q.ceilings, [14000, 2000]);
        assert_eq!(q.charged_kbps, 32000);
        host.send_video(Main, main_idr(350, 14000));
        viewer.present_key(350).await;
        assert_eq!(next_marker(&mut native).await, 81);
        light(&host, 400);
        assert_eq!(next_marker(&mut rtp).await, 84);
        // A concessão do recém-chegado só cabe depois que o encoder
        // confirmar a queda de 14.000 para 7.000. Light não paga essa espera.
        let (joining, mut extra) =
            connect_before_feedback(&host, &mut signals, "quarto", true, false).await;
        host.send_video(Main, main_idr(450, 14000));
        viewer.present_key(450).await;
        assert_eq!(next_marker(&mut native).await, 81);
        let q = host.quality_feedback(14000, 14000, true, limits_for(7000)).await;
        assert_eq!(q.ceilings, [7000, 2000]);
        assert_eq!(q.profiles[1].viewers, 1, "Light durante a redução");
        assert_eq!(q.charged_kbps, 32000);
        light(&host, 500);
        assert_eq!(next_marker(&mut rtp).await, 84);
        host.send_video(Main, main_idr(550, 7000));
        viewer.present_key(550).await;
        assert_eq!(next_marker(&mut native).await, 81);
        assert_eq!(next_marker(&mut extra).await, 81);
        assert_eq!(host.charged_kbps(&host.lock()), 32000);
        host.remove("quarto");
        joining.close().await.unwrap();
        host.remove(SECOND);
        let q = host.quality_feedback(7000, 7000, true, limits_for(16000)).await;
        assert_eq!(q.ceilings[0], 16000);
        assert_eq!(q.charged_kbps, 32000);
        host.send_video(Main, main_idr(600, 16000));
        viewer.present_key(600).await;
        assert_eq!(next_marker(&mut native).await, 81);
        pc.close().await.unwrap();
        low.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_review_hello_reprices_before_rtp_cut() {
    for frame_during_offer in [false, true] {
        timeout(TIMEOUT, async {
            let (host, mut signals) = room().await;
            let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
            let mut answer = offer_at(&host, &mut viewer, 12000).await;
            let epoch = answer["epoch"].as_u64().unwrap() as u32;
            host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
            if frame_during_offer {
                host.send_video(Main, main_idr(150, 16000));
            }
            answer["type"] = json!("ready");
            viewer.send(answer).await;
            wait_for(|| {
                host.data_kbps.load(Ordering::Relaxed) > 0
                    || host.lock()[FIRST]
                        .video
                        .as_ref()
                        .unwrap()
                        .fhd
                        .as_ref()
                        .unwrap()
                        .rejected(epoch)
            })
            .await;
            assert_eq!(host.charged_kbps(&host.lock()), 20000);
            host.send_video(Main, main_idr(200, 20000));
            viewer.present_key(200).await;
            viewer.pc.close().await.unwrap();
            host.close().await;
        })
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn fhd_live_review_hello_growth_without_spare_keeps_both_rtp_copies() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let (pc, mut rtp) = connect_before_feedback(&host, &mut signals, SECOND, true, false).await;
        let mut answer = offer_at(&host, &mut viewer, 12000).await;
        host.send_video(Main, main_idr(150, 12000));
        assert_eq!(next_marker(&mut rtp).await, 81);
        let initial = host.lock()[FIRST].video.as_ref().unwrap().epoch.load(Ordering::Acquire);
        host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
        answer["type"] = json!("ready");
        let epoch = answer["epoch"].clone();
        viewer.send(answer).await;
        wait_for(|| {
            host.data_kbps.load(Ordering::Relaxed) > 0
                || host.lock()[FIRST].video.as_ref().unwrap().lab.snapshot(host.video_now())["mode"]
                    == "Rtp"
        })
        .await;
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 0);
        assert_eq!(
            host.lock()[FIRST].video.as_ref().unwrap().epoch.load(Ordering::Acquire),
            initial
        );
        assert_eq!(viewer.stop().await["epoch"], epoch);
        host.send_video(Main, main_idr(200, 20000));
        light(&host, 250);
        assert_eq!(next_marker(&mut rtp).await, 81);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        assert_eq!(host.charged_kbps(&host.lock()), 22000);
        pc.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

// A API cria SCTP ao receber a seção de aplicação. O receptor legado só
// negocia as duas mídias e devolve a seção recusada no mesmo índice/MID.
fn reject_application(offer: &mut RTCSessionDescription) -> String {
    let (media, app) = offer.sdp.split_once("m=application ").unwrap();
    assert!(!app.contains("\nm="));
    let (port, protocol) = app.lines().next().unwrap().split_once(' ').unwrap();
    assert!(port != "0");
    let mid = app.lines().find_map(|line| line.strip_prefix("a=mid:")).unwrap();
    let rejected = format!("m=application 0 {protocol}\r\na=mid:{mid}\r\na=inactive\r\n");
    let bundle = media.lines().find(|line| line.starts_with("a=group:BUNDLE ")).unwrap();
    let av = bundle.split_ascii_whitespace().filter(|&id| id != mid).collect::<Vec<_>>().join(" ");
    offer.sdp = media.replacen(bundle, &av, 1);
    rejected
}

#[tokio::test]
async fn fhd_live_review_rejected_application_keeps_h264_and_opus() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let (pc, mut rtp) =
            connect_receiver(&host, &mut signals, FIRST, true, false, |_| {}, reject_application)
                .await;
        assert!(!pc.local_description().await.unwrap().sdp.contains("m=application "));
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        let answer = sender.remote_description().await.unwrap();
        assert!(answer.sdp.lines().any(|line| line.starts_with("m=application 0 ")), "SCTP aceito");
        host.send_video(Main, main_idr(0, 12000));
        host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        host.send_video(Main, main_idr(100, 12000));
        let packet = rtp.recv().await.unwrap();
        assert_eq!(packet.header.payload_type, VIDEO_PAYLOAD_TYPE);
        assert_eq!(packet.payload.last(), Some(&81));
        assert!(host.send_audio(vec![0xf8, 0xff, 0xfe], FRAME_DURATION).await);
        assert_eq!(rtp.audio.recv().await.unwrap().0.header.payload_type, 111);
        assert!(!host.start_fhd(FIRST).await);
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 0);
        pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_auto_main_feedback_stop_and_retry_over_real_channels() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start(&host, &mut viewer).await;
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        let pair =
            sender.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        {
            let mut peers = host.lock();
            let peer = peers.get_mut(FIRST).unwrap();
            peer.relays.insert(SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), 1));
            assert!(peer.permits_data(&pair), "relay coletado, não selecionado");
            peer.generation += 1;
            assert!(!peer.permits_data(&pair));
            peer.generation -= 1;
        }
        host.send_video(Main, main_idr(200, 12000));
        let key = viewer.packet().await;
        assert_eq!(&key[0..2], &[1, 1]);
        assert_eq!(&key[10..18], &200000u64.to_be_bytes());
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        assert_eq!(q.charged_kbps, 15000);
        assert_eq!(q.ceilings[0], 15000);
        assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (1, 0));
        assert!(q.wants_light && q.light_demand);
        assert_eq!(q.audience, vec![(1, Main.index(), Some(false))]);
        assert_eq!(host.audience_status(&q.audience), (1, true));
        let q = host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
        let mut controller = crate::bitrate::Controller::new(20000);
        controller.set_upload_ceiling(q.ceilings[0]);
        assert_eq!((0..40).fold(0, |_, _| controller.update(q.profiles[0])), 15000);
        assert!(host.send_audio(vec![0xf8, 0xff, 0xfe], FRAME_DURATION).await);
        viewer.rtp.audio.recv().await.unwrap();
        viewer.answer_check(false, "light", false).await;
        assert_eq!(viewer.stop().await["epoch"], epoch);
        wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
        light(&host, 300);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        let retry = Instant::now();
        let next = viewer.ready().await;
        assert!(retry.elapsed() >= Duration::from_secs(4));
        assert!(next.as_u64() > epoch.as_u64());
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 20000).await;
        host.send_video(Main, main_idr(400, 15000));
        assert_eq!(&viewer.packet().await[10..18], &400000u64.to_be_bytes());
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_crossed_audience_requires_a_whole_key_but_not_its_ack() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        start(&host, &mut viewer).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        assert_eq!((q.profiles[0].viewers, q.charged_kbps), (1, 15000));
        assert!(q.audience.is_empty(), "a reserva ainda não entregou imagem");
        assert_eq!(host.audience_status(&[]), (1, true));
        host.gate.data_hold.store(true, Ordering::Release);
        let mut key = main_idr(200, 12000);
        key.data.resize(20000, 0x55);
        host.send_video(Main, key);
        host.gate.data_entered.notified().await;
        assert_eq!(viewer.packet().await.len(), 16384);
        let q = host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        assert_eq!((q.profiles[0].viewers, q.charged_kbps), (1, 15000));
        assert!(q.audience.is_empty(), "IDR parcial");
        assert_eq!(host.audience_status(&[]), (1, true));
        host.gate.data_release.notify_one();
        let last = viewer.packet().await;
        assert_eq!(&last[18..20], &1u16.to_be_bytes());
        let q = host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        assert_eq!(q.audience, vec![(1, Main.index(), Some(false))]);
        assert_eq!(host.audience_status(&q.audience), (1, true));
        assert_eq!((q.profiles[0].viewers, q.charged_kbps), (1, 15000));
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_partial_key_survives_delta_overflow_and_restarts_with_idr() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let (native, mut rtp) =
            connect_before_feedback(&host, &mut signals, SECOND, true, false).await;
        let epoch = start(&host, &mut viewer).await;
        host.gate.data_hold.store(true, Ordering::Release);
        let mut key = main_idr(200, 12000);
        key.data.resize(20000, 0x55);
        host.send_video(Main, key);
        host.gate.data_entered.notified().await;
        assert_eq!(viewer.packet().await.len(), 16384);
        assert!(rtp.recv().await.is_some());
        host.keyframes[0].store(false, Ordering::Release);
        for ms in [217, 234, 251] {
            delta(&host, ms, 12000);
            assert_eq!(next_marker(&mut rtp).await, 86);
        }
        assert!(host.keyframes[0].load(Ordering::Acquire));
        host.send_video(Main, main_idr(300, 12000));
        host.gate.data_release.notify_one();
        let last = viewer.packet().await;
        assert_eq!(&last[10..18], &200000u64.to_be_bytes(), "IDR interrompido");
        assert_eq!(&last[18..20], &1u16.to_be_bytes());
        let next = viewer.packet().await;
        assert_eq!(next[1], 1);
        assert_eq!(&next[10..18], &300000u64.to_be_bytes());
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":300000})).await;
        let q = host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        assert_eq!(q.charged_kbps, 30000);
        assert_eq!(q.profiles[0].viewers, 2);
        assert_eq!(q.ceilings[0], 15000);
        assert_eq!(host.audience_status(&q.audience), (2, true));
        host.gate.data_hold.store(true, Ordering::Release);
        let mut key = main_idr(400, 15000);
        key.data.resize(20000, 0x55);
        host.send_video(Main, key);
        host.gate.data_entered.notified().await;
        assert_eq!(viewer.packet().await.len(), 16384);
        host.remove(FIRST);
        assert_eq!(host.charged_kbps(&host.lock()), 30000);
        let release_other = hold_retiring_copy(&host);
        let q = host.quality_feedback(15000, 15000, true, limits_for(20000)).await;
        assert_eq!(q.ceilings[0], 17000);
        host.send_video(Main, main_idr(500, 17000));
        assert_eq!(host.charged_kbps(&host.lock()), 50000);
        assert!(host.lock()[SECOND].video.as_ref().unwrap().active(&host.light_generation));
        release_other();
        host.gate.data_release.notify_one();
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        native.close().await.unwrap();
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_negative_proof_before_ready_preserves_light() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        host.send_video(Main, main_idr(0, 12000));
        host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        light(&host, 100);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        let mut hello = viewer.hello().await;
        viewer.answer_check(true, "auto", false).await;
        hello["type"] = json!("ready");
        viewer.send(hello.clone()).await;
        assert_eq!(viewer.stop().await["epoch"], hello["epoch"]);
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 0);
        host.send_video(Main, main_idr(200, 12000));
        light(&host, 250);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_route_and_lag_still_abort_resident_key_and_charge_drain() {
    for lag in [false, true] {
        timeout(TIMEOUT, async {
            let (host, mut signals) = room().await;
            let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
            let epoch = start(&host, &mut viewer).await;
            let check = viewer.text().await;
            assert_eq!(check["type"], "route_check");
            let t = Instant::now();
            let clock = |ms| *host.gate.clock.lock().unwrap() = Some(t + Duration::from_millis(ms));
            clock(0);
            host.gate.data_hold.store(true, Ordering::Release);
            let mut key = main_idr(200, 12000);
            key.data.resize(20000, 0x55);
            host.send_video(Main, key);
            host.gate.data_entered.notified().await;
            assert_eq!(viewer.packet().await.len(), 16384);
            for ms in [217, 234, 251] {
                delta(&host, ms, 12000);
            }
            if lag {
                for ms in [251, 502] {
                    clock(ms);
                    host.send_video(Main, main_idr(300 + ms, 12000));
                }
            } else {
                viewer.send(status(&check["round"], false, "auto", true)).await;
            }
            wait_for(|| host.retiring_data(&host.lock()) == 15000).await;
            host.gate.data_buffer.store(262144, Ordering::Release);
            host.gate.data_release.notify_one();
            let stop = viewer.stop().await;
            assert_eq!(stop["epoch"], epoch);
            if lag {
                assert_eq!(stop["reason"], "lag");
            }
            wait_for(|| host.charged_kbps(&host.lock()) == 17000).await;
            light(&host, 900);
            assert_eq!(next_marker(&mut viewer.rtp).await, 84);
            host.gate.data_buffer.store(0, Ordering::Release);
            wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
            viewer.pc.close().await.unwrap();
            host.close().await;
        })
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn fhd_live_four_data_copies_share_the_full_upload_budget() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewers = Vec::new();
        for id in ["a", "b", "c", "d"] {
            viewers.push(Viewer::connect(&host, &mut signals, id, false).await);
        }
        let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(12500) };
        host.send_video(Main, main_idr(0, 12500));
        host.quality_feedback(12500, 12500, true, limits).await;
        light(&host, 100);
        for viewer in &mut viewers {
            assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        }
        // A última troca substitui o próprio leve, sem tomar banda de outra cópia.
        let [a, b, c, d] = &mut viewers[..] else { unreachable!() };
        let (epoch, _, _, _) = tokio::join!(a.ready(), b.ready(), c.ready(), d.ready());
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 50000).await;
        host.send_video(Main, main_idr(200, 12500));
        for viewer in &mut viewers {
            viewer.present_key(200).await;
        }
        let q = host.quality_feedback(12500, 12500, true, limits).await;
        assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (4, 0));
        assert_eq!((q.ceilings[0], q.charged_kbps), (12500, 50000));
        // Sem espaço para o RTP, aguardar a saída dos dados. A drenagem
        // libera só a reserva deste espectador.
        host.gate.data_buffer.store(262144, Ordering::Release);
        viewers[0].send(json!({"type":"reject","epoch":epoch})).await;
        assert_eq!(viewers[0].stop().await["epoch"], epoch);
        assert!(host.lock()["a"].video.as_ref().unwrap().lab.cut);
        assert_eq!(host.charged_kbps(&host.lock()), 50000);
        host.gate.data_buffer.store(0, Ordering::Release);
        wait_for(|| !host.lock()["a"].video.as_ref().unwrap().lab.cut).await;
        light(&host, 300);
        assert_eq!(next_marker(&mut viewers[0].rtp).await, 84);
        assert_eq!(host.charged_kbps(&host.lock()), 39500);
        for viewer in viewers {
            viewer.pc.close().await.unwrap();
        }
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_two_data_copies_budget_cut_keeps_earlier_viewer_and_recovers_rtp() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut a = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let mut b = Viewer::connect(&host, &mut signals, SECOND, false).await;
        host.send_video(Main, main_idr(0, 12000));
        host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        light(&host, 100);
        assert_eq!(next_marker(&mut a.rtp).await, 84);
        assert_eq!(next_marker(&mut b.rtp).await, 84);
        let (first, second) = tokio::join!(a.ready(), b.ready());
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 30000).await;
        host.send_video(Main, main_idr(200, 12000));
        assert_eq!(a.packet().await[1], 1);
        assert_eq!(b.packet().await[1], 1);
        a.send(json!({"type":"presented","epoch": first, "seq":0,"ptsUs":200000})).await;
        // Deixar uma verificação periódica da rota na fila de B antes do corte.
        wait_for(|| !b.messages.is_empty()).await;
        let mut limits = limits_for(15000);
        let q = host.quality_feedback(12000, 12000, true, limits).await;
        assert_eq!((q.profiles[0].viewers, q.charged_kbps, q.ceilings[0]), (2, 30000, 15000));
        assert_eq!(host.audience_status(&q.audience), (2, true));
        limits.common = 20000;
        let q = host.quality_feedback(12000, 12000, true, limits).await;
        assert_eq!((q.profiles[0].viewers, q.ceilings[0]), (1, 15000));
        assert!(q.charged_kbps <= 32000);
        assert_eq!(b.stop().await["epoch"], second);
        assert_eq!(
            host.lock()[SECOND].video.as_ref().unwrap().lab.snapshot(Instant::now())["reason"],
            "budget"
        );
        wait_for(|| host.charged_kbps(&host.lock()) == 17000).await;
        light(&host, 300);
        assert_eq!(next_marker(&mut b.rtp).await, 84);
        host.send_video(Main, main_idr(350, 15000));
        assert_eq!(a.packet().await[1], 1);
        let q = host.quality_feedback(15000, 15000, true, limits).await;
        assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (1, 1));
        assert_eq!(q.charged_kbps, 17000);
        a.pc.close().await.unwrap();
        b.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_route_replies_do_not_replace_presentation_or_revive_old_epoch() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start(&host, &mut viewer).await;
        host.send_video(Main, main_idr(200, 12000));
        assert_eq!(viewer.packet().await[1], 1);
        loop {
            let msg = viewer.text().await;
            if msg["type"] == "stop" {
                assert_eq!(msg["reason"], "stall");
                assert_eq!(msg["epoch"], epoch);
                break;
            }
            assert_eq!(msg["type"], "route_check");
            viewer.send(status(&msg["round"], true, "auto", true)).await;
            viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200001})).await;
        }
        wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
        viewer.send(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        host.send_video(Main, main_idr(300, 12000));
        light(&host, 400);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 0);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_reject_revokes_permission_while_a_fragment_is_resident() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start(&host, &mut viewer).await;
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        let pair =
            sender.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        host.gate.data_hold.store(true, Ordering::Release);
        let mut key = main_idr(200, 12000);
        key.data.resize(20000, 0x55);
        host.send_video(Main, key);
        host.gate.data_entered.notified().await;
        assert_eq!(viewer.packet().await.len(), 16384);
        viewer.send(json!({"type":"reject","epoch":epoch})).await;
        wait_for(|| {
            host.lock()[FIRST]
                .video
                .as_ref()
                .unwrap()
                .fhd
                .as_ref()
                .unwrap()
                .rejected(epoch.as_u64().unwrap() as u32)
        })
        .await;
        assert!(!host.lock()[FIRST].permits_data(&pair));
        assert_eq!(host.charged_kbps(&host.lock()), 15000);
        host.gate.data_release.notify_one();
        assert_eq!(viewer.stop().await["epoch"], epoch);
        wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
        light(&host, 350);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_paused_rtp_binding_is_not_a_delivered_light_idr() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let sender = host.lock()[FIRST].pc.clone().unwrap();
        host.send_video(Main, main_idr(0, 12000));
        host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        pause_bindings(&sender, &viewer.pc).await;
        light(&host, 100);
        for _ in 0..4 {
            viewer.answer_check(true, "auto", true).await;
        }
        assert_eq!(viewer.rtp.count(), 0);
        assert!(host.lock()[FIRST].video.as_ref().unwrap().lab.light_epoch.is_none());
        assert!(!host.start_fhd(FIRST).await);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_changed_source_updates_sps_while_rtp_is_cut() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = start(&host, &mut viewer).await;
        host.send_video(Main, main_idr(200, 12000));
        assert_eq!(viewer.packet().await[1], 1);
        host.send_video(Main, idr(300, 81));
        assert_eq!(viewer.stop().await["epoch"], epoch);
        wait_for(|| host.charged_kbps(&host.lock()) == 2000).await;
        {
            let peers = host.lock();
            let v = peers[FIRST].video.as_ref().unwrap();
            assert_eq!(v.router.streams[0].unwrap().format, (960, 540, 30));
            assert!(v.can_request(Main) && !v.incompatible);
        }
        light(&host, 350);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_live_only_recovers_after_matching_late_announcement() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect_with_ice(&host, &mut signals, FIRST, false, true).await;
        let pc = host.lock()[FIRST].pc.clone().unwrap();
        let dtls = pc.dtls_transport();
        let ice = dtls.ice_transport();
        let selected = ice.get_selected_candidate_pair().await.unwrap();
        assert_eq!(selected.remote.typ, RTCIceCandidateType::Prflx);
        host.send_video(Main, main_idr(0, 12000));
        host.quality_feedback(12000, 12000, true, limits_for(15000)).await;
        light(&host, 100);
        assert_eq!(next_marker(&mut viewer.rtp).await, 84);
        for _ in 0..3 {
            viewer.answer_check(true, "auto", true).await;
        }
        assert_eq!(host.data_kbps.load(Ordering::Relaxed), 0);
        let answer = viewer.pc.local_description().await.unwrap();
        let line = answer.sdp.lines().find_map(|s| s.strip_prefix("a=candidate:")).unwrap();
        let current = answer.sdp.lines().find_map(|s| s.strip_prefix("a=ice-ufrag:")).unwrap();
        // Mesma porta após uma reconexão não basta. Tanto o JSON quanto a linha
        // do candidato podem identificar explicitamente a tentativa antiga.
        for old in [
            json!({"candidate":format!("candidate:{line}"),"usernameFragment":"old1"}),
            json!({"candidate":format!("candidate:{line} ufrag old1"),"usernameFragment":current}),
        ] {
            host.handle_signal(FIRST, json!({"candidate":old})).await;
            let check = viewer.text().await;
            assert_eq!(check["type"], "route_check");
            assert!(check.get("proof").is_none(), "a tentativa antiga não deve liberar prova");
            viewer.send(status(&check["round"], true, "auto", true)).await;
            let pair = ice.get_selected_candidate_pair().await.unwrap();
            assert_eq!(pair.remote.typ, RTCIceCandidateType::Prflx);
        }
        // Alguns clientes legados não enviam o fragmento.
        host.handle_signal(FIRST, json!({"candidate":{"candidate":format!("candidate:{line}")}}))
            .await;
        let hello = timeout(Duration::from_secs(4), viewer.hello()).await;
        let after = ice.get_selected_candidate_pair().await.unwrap();
        assert_eq!(after.remote.typ, RTCIceCandidateType::Host);
        assert_eq!(after.remote.port, selected.remote.port);
        assert!(hello.is_ok(), "rota direta comprovada deve habilitar a oferta");
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_stale_candidates_before_and_after_answer_do_not_mark_relay() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        host.offer_to(FIRST.to_owned());
        let offer = loop {
            let msg = signals.recv().await.unwrap();
            if let Some(sdp) = msg["data"].get("sdp") {
                break serde_json::from_value(sdp.clone()).unwrap();
            }
        };
        let mut media = MediaEngine::default();
        media.register_default_codecs().unwrap();
        let pc = APIBuilder::new()
            .with_media_engine(media)
            .with_setting_engine(browser_test::local_settings())
            .build()
            .new_peer_connection(RTCConfiguration::default())
            .await
            .unwrap();
        pc.set_remote_description(offer).await.unwrap();
        let mut answer = pc.create_answer(None).await.unwrap();
        let current =
            answer.sdp.lines().find_map(|s| s.strip_prefix("a=ice-ufrag:")).unwrap().to_owned();
        let relay = |port| {
            format!(
                "candidate:1 1 udp 123456 127.0.0.1 {port} typ relay raddr 127.0.0.1 rport 31999"
            )
        };
        let send =
            |port, id: &str| json!({"candidate":{"candidate":relay(port),"usernameFragment":id}});
        host.handle_signal(FIRST, send(31001, "old1")).await;
        host.handle_signal(FIRST, send(31002, &current)).await;
        answer.sdp.push_str(&format!("a={} ufrag old1\r\n", relay(31003)));
        host.handle_signal(FIRST, json!({"sdp":answer})).await;
        host.handle_signal(FIRST, send(31004, "old1")).await;
        host.handle_signal(
            FIRST,
            json!({"candidate":{"candidate":format!("{} ufrag {current}",relay(31005))}}),
        )
        .await;
        let saved = host.lock()[FIRST].relays.clone();
        pc.close().await.unwrap();
        host.close().await;
        assert_eq!(
            saved,
            [31002, 31005]
                .into_iter()
                .map(|p| SocketAddr::from(([127, 0, 0, 1], p)))
                .collect::<std::collections::HashSet<_>>()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_proof_changes_per_round_and_keeps_endpoints_private() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let first = viewer.text().await;
        let second = viewer.text().await;
        for msg in [&first, &second] {
            assert_eq!(msg["type"], "route_check");
            let proof = msg["proof"].as_str().expect("prova da rota no modo adaptativo");
            assert_eq!(proof.len(), 64);
            assert!(proof.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
            assert_eq!(msg.as_object().unwrap().len(), 3 + usize::from(expects_pause()));
            assert_eq!(msg["ext"]["pause"] == 1, expects_pause());
            assert!(msg.to_string().len() <= 512);
        }
        assert_ne!(first["proof"], second["proof"]);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_probe_reducing_budget_cancels_b_before_displacing_a() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut a = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let mut b = Viewer::connect(&host, &mut signals, SECOND, false).await;
        overlap_ready(&host, &mut a).await;
        assert_eq!(next_marker(&mut b.rtp).await, 84);
        let (residual, cancelled) = host.hold_probe_for_test(SECOND, 13000);
        assert_eq!(host.charged_kbps(&host.lock()), 37000);
        let mut limits = limits_for(20000);
        limits.common = 30000;
        host.quality_feedback(12000, 12000, true, limits).await;
        timeout(Duration::from_millis(100), cancelled.notified()).await.unwrap();
        {
            let peers = host.lock();
            assert_eq!(host.retiring_probe(&peers), 13000);
            assert_eq!(host.charged_kbps(&peers), 37000);
            assert_eq!(host.rtp_budget(&peers, 30000), 43000);
            assert_eq!(host.rtp_budget(&peers, 50000), 50000);
            assert_eq!(host.data_kbps.load(Ordering::Acquire), 20000);
            assert!(
                peers[FIRST].video.as_ref().unwrap().lab.snapshot(Instant::now())["reason"]
                    .is_null()
            );
        }
        light_delta(&host, 233);
        assert_eq!(next_marker(&mut b.rtp).await, 85);
        drop(residual);
        assert_eq!(host.charged_kbps(&host.lock()), 24000);
        a.pc.close().await.unwrap();
        b.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_overlap_blocked_media_reports_delivery_lag_and_never_queues_after_stop() {
    timeout(TIMEOUT, async {
        let (host, mut signals) = room().await;
        let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
        let epoch = overlap_ready(&host, &mut viewer).await;
        host.gate.data_hold.store(true, Ordering::Release);
        host.send_video(Main, main_idr(200, 12000));
        host.gate.data_entered.notified().await;
        let stop = viewer.stop().await;
        assert_eq!(stop["epoch"], epoch);
        assert_eq!(stop["reason"], "lag");
        host.gate.data_release.notify_one();
        wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
        light_delta(&host, 350);
        assert_eq!(next_marker(&mut viewer.rtp).await, 85);
        assert!(!host.lock()[FIRST].video.as_ref().unwrap().lab.cut);
        viewer.pc.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_live_legacy_writer_releases_unsent_data_on_revocation() {
    for cause in ["economy", "route", "stop", "reject", "disconnected", "switched"] {
        timeout(TIMEOUT, async {
            let (host, mut signals) = room().await;
            let mut viewer = Viewer::connect(&host, &mut signals, FIRST, false).await;
            let epoch = start(&host, &mut viewer).await;
            let check = viewer.text().await;
            assert_eq!(check["type"], "route_check");
            host.gate.data_pre_hold.store(true, Ordering::Release);
            host.send_video(Main, main_idr(200, 12000));
            host.gate.data_entered.notified().await;
            if matches!(cause, "disconnected" | "switched") {
                let sender = host.lock()[FIRST].pc.clone().unwrap();
                let mut pair = sender
                    .dtls_transport()
                    .ice_transport()
                    .get_selected_candidate_pair()
                    .await
                    .unwrap();
                pair.remote.port = pair.remote.port.saturating_sub(1);
                let seen = (cause == "switched").then_some(&pair);
                host.lock()
                    .get_mut(FIRST)
                    .unwrap()
                    .video
                    .as_mut()
                    .unwrap()
                    .check_delivery_route(seen, Instant::now())
                    .unwrap();
            } else if matches!(cause, "stop" | "reject") {
                viewer.send(json!({"type":cause, "epoch":epoch.as_u64().unwrap()+1})).await;
                sleep(Duration::from_millis(10)).await;
                assert!(host.lock()[FIRST].video.as_ref().unwrap().lab.cut);
                viewer.send(json!({"type":cause, "epoch":epoch})).await;
            } else {
                let economy = cause == "economy";
                viewer
                    .send(status(
                        &check["round"],
                        economy,
                        if economy { "light" } else { "auto" },
                        !economy,
                    ))
                    .await;
            }
            let stop = timeout(Duration::from_millis(175), viewer.stop())
                .await
                .expect("o cancelamento deve acordar a escrita antes do prazo de 250 ms");
            assert_eq!(stop["epoch"], epoch);
            host.gate.data_release.notify_one();
            wait_for(|| host.data_kbps.load(Ordering::Relaxed) == 0).await;
            light(&host, 300);
            assert_eq!(next_marker(&mut viewer.rtp).await, 84);
            assert!(viewer.messages.try_recv().is_err());
            viewer.pc.close().await.unwrap();
            host.close().await;
        })
        .await
        .unwrap();
    }
}
