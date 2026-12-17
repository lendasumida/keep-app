//! Tráfego sintético; ambos os lados limitados a loopback IPv4.
use super::*;
use VideoProfile::{Light, Main};
use webrtc::data_channel::{RTCDataChannel, data_channel_message::DataChannelMessage};

#[path = "rtc_fhd_mixed_test.rs"]
mod mixed;

const ID: &str = "lab";
struct Round {
    host: Arc<Host>,
    pc: RTCPeerConnection,
    rtp: VideoPackets,
    control: Arc<RTCDataChannel>,
    video: Arc<RTCDataChannel>,
    messages: mpsc::Receiver<DataChannelMessage>,
    first: u32,
    signals: mpsc::UnboundedReceiver<Value>,
}

async fn local_room(t7: bool) -> (Arc<Host>, mpsc::UnboundedReceiver<Value>) {
    let (tx, signals) = mpsc::unbounded_channel();
    let mut host = browser_test::local_host(tx, Arc::default(), OfferCase::R3).await.unwrap();
    let config = Arc::get_mut(&mut host).unwrap();
    // Também restringe os receptores a loopback. Só ID recebe canais.
    config.fhd_viewer = Some(ID.into());
    config.t7 = t7;
    config.gate.video.store(true, Ordering::Release);
    (host, signals)
}

fn light(host: &Host, ms: u64, key: bool) {
    let mut frame = idr(ms, 84);
    frame.light_generation = Some(0);
    frame.bitrate_kbps = 2000;
    if !key {
        frame.data = vec![0, 0, 1, 0x41, 0xb8, 85];
        frame.keyframe = false;
    }
    host.send_video(Light, frame);
}

fn big(host: &Host) {
    let mut key = main_idr(200, 12000);
    key.data.resize(20000, 0x55);
    host.send_video(Main, key);
}

fn delta(host: &Host, ms: u64) {
    let mut frame = main_idr(ms, 12000);
    frame.keyframe = false;
    frame.data = vec![0, 0, 1, 0x41, 0xb8, 86];
    host.send_video(Main, frame);
}

#[tokio::test]
async fn fhd_switch_review_resident_keeps_main_on_grant_cut() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (other, mut healthy) =
            join_with_ice(&r.host, &mut r.signals, "healthy", true, false).await;
        r.host.send_video(Main, main_idr(150, 12000));
        r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        r.host.send_video(Main, main_idr(180, 12000));
        let first = healthy.recv().await.unwrap().header.timestamp;
        let ready = r.prepare().await;
        r.reply(ready).await;
        while r.charge() != 24000 {
            tokio::task::yield_now().await;
        }
        r.host.gate.data_hold.store(true, Ordering::Release);
        r.host.send_video(Main, main_idr(200, 12000));
        r.host.gate.data_entered.notified().await;
        assert!(!r.messages.recv().await.unwrap().is_string);
        healthy.recv().await.unwrap();
        let a = r.audio().await;
        r.host.gate.data_buffer.store(262144, Ordering::Release);
        let mut limits = limits_for(12000);
        limits.common = 20000;
        let q = r.host.quality_feedback(12000, 12000, true, limits).await;
        assert_eq!(q.ceilings[0], 12000);
        assert_eq!(r.charge(), 24000);
        r.host.send_video(Main, main_idr(240, 12000));
        assert!(
            r.host.lock()["healthy"].video.as_ref().unwrap().active(&r.host.light_generation),
            "o corte da concessão invalidou o Main com a escrita ainda retida"
        );
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 5400);
        r.host.gate.data_release.notify_one();
        while r.status()["mode"] != "Rtp" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["residual"], true);
        assert_eq!(r.charge(), 26000);
        light(&r.host, 300, true);
        assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
        assert_eq!(r.audio().await.wrapping_sub(a), 960);
        r.host.quality_feedback(12000, 12000, true, limits).await;
        r.host.send_video(Main, main_idr(340, 12000));
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 14400);
        assert_eq!(r.charge(), 26000);
        // Mesmo com 32 Mbit/s concedidos, os resíduos não autorizam elevar
        // a soma física a 18 + 12 + 2 + 20 Mbit/s.
        let release_other = hold_retiring_copy(&r.host);
        let q = r.host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
        assert_eq!(q.ceilings[0], 18000);
        r.host.send_video(Main, main_idr(360, 18000));
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 16200);
        assert_eq!(r.charge(), 50000);
        r.host.send_video(Main, main_idr(380, 20000));
        assert!(r.charge() <= 50000);
        assert!(tokio::time::timeout(Duration::from_millis(50), healthy.recv()).await.is_err());
        release_other();
        r.host.gate.data_buffer.store(0, Ordering::Release);
        while r.status()["residual"] == true {
            tokio::task::yield_now().await;
        }
        r.host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
        r.host.send_video(Main, main_idr(400, 20000));
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 19800);
        assert_eq!(r.charge(), 22000);
        other.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_residual_light_cannot_spend_main_ramp() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (pc, mut healthy) =
            connect_before_feedback(&r.host, &mut r.signals, "healthy", true, false).await;
        r.host.send_video(Main, main_idr(120, 14000));
        let q = r.host.quality_feedback(14000, 14000, true, limits_for(16000)).await;
        assert_eq!(q.ceilings, [16000, 2000]);
        r.host.send_video(Main, main_idr(150, 14000));
        let first = healthy.recv().await.unwrap().header.timestamp;
        let ready = r.prepare().await;
        r.reply(ready.clone()).await;
        while r.status()["mode"] == "Preparing" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.charge(), 30000);
        let host = r.host.clone();
        let release_other = hold_retiring_copy(&host);
        r.host.gate.data_buffer.store(262144, Ordering::Release);
        r.reply(json!({"type":"reject","epoch":ready["epoch"]})).await;
        while r.status()["mode"] != "Rtp" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["residual"], true);
        light(&r.host, 170, true);
        r.host.send_video(Main, main_idr(200, 15000));
        assert!(r.host.lock()["healthy"].video.as_ref().unwrap().active(&r.host.light_generation));
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 4500);
        assert_eq!(r.charge(), 49000);
        assert!(r.host.lock()[ID].video.as_ref().unwrap().paused);
        let a = r.audio().await;
        let q = r.host.quality_feedback(15000, 15000, true, limits_for(20000)).await;
        assert_eq!(q.ceilings[0], 16000);
        r.host.send_video(Main, main_idr(250, 16000));
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 9000);
        assert_eq!(r.charge(), 50000);
        assert_eq!(r.audio().await.wrapping_sub(a), 960);
        release_other();
        r.host.gate.data_buffer.store(0, Ordering::Release);
        while r.status()["residual"] == true {
            tokio::task::yield_now().await;
        }
        let q = r.host.quality_feedback(16000, 16000, true, limits_for(20000)).await;
        assert_eq!(q.ceilings, [20000, 2000]);
        light(&r.host, 280, false);
        light(&r.host, 300, true);
        assert_eq!(r.rtp.recv().await.unwrap().header.timestamp.wrapping_sub(r.first), 18000);
        pc.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_review_loopback_port_change_cancels_epoch() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        r.data().await;
        let pc = r.host.lock()[ID].pc.clone().unwrap();
        let mut pair =
            pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        let observe = |pair: &RTCIceCandidatePair| {
            let mut peers = r.host.lock();
            let v = peers.get_mut(ID).unwrap().video.as_mut().unwrap();
            v.lab.observe_pair(pair);
            v.select(through_relay(pair, &HashSet::new()));
        };
        observe(&pair);
        assert_eq!(r.status()["mode"], "Data");
        r.host.gate.data_hold.store(true, Ordering::Release);
        big(&r.host);
        r.host.gate.data_entered.notified().await;
        assert_eq!(r.messages.recv().await.unwrap().data.len(), 16384);
        pair.remote.port = if pair.remote.port == 1234 { 1235 } else { 1234 };
        assert!(fhd_lab::loopback(&pair));
        observe(&pair);
        assert_eq!(r.status()["mode"], "Returning");
        r.host.gate.data_release.notify_one();
        assert!(r.messages.recv().await.unwrap().is_string);
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        light(&r.host, 300, true);
        assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_review_overflow_does_not_restart_pressure_clock() {
    blocked_writer(false).await
}

#[tokio::test]
async fn fhd_remote_real_backpressure_still_returns_after_two_delays() {
    blocked_writer(true).await
}

async fn blocked_writer(remote: bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let gate = r.host.gate.clone();
        let (_, tick) = r.data_clock(remote).await;
        gate.data_buffer.store(262144, Ordering::Release);
        for ms in (0..=600).step_by(20) {
            tick(ms);
            r.host.send_video(Main, main_idr(200 + ms, 12000));
            if ms == 0 {
                while r.status()["buffered"] != 262144 {
                    tokio::task::yield_now().await;
                }
            }
        }
        gate.data_buffer.store(0, Ordering::Release);
        let msg = r.messages.recv().await.unwrap();
        assert_eq!(r.status()["delays"], 2);
        assert_eq!(r.status()["queueDelays"], 2);
        assert!(msg.is_string);
        assert_eq!(r.status()["reason"], "lag");
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        r.audio().await;
        r.close().await;
    })
    .await
    .unwrap();
}

async fn capture_during_last_write(r: &mut Round) -> (Value, impl Fn(u64) + use<>) {
    let start = Instant::now();
    let gate = r.host.gate.clone();
    let tick = move |ms| *gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
    tick(0);
    let epoch = r.data().await;
    r.host.gate.data_hold.store(true, Ordering::Release);
    r.host.send_video(Main, main_idr(200, 12000));
    r.host.gate.data_entered.notified().await;
    assert!(!r.messages.recv().await.unwrap().is_string);
    tick(251);
    r.host.send_video(Main, main_idr(451, 12000));
    assert_eq!(r.status()["delays"], 1);
    (epoch, tick)
}

#[tokio::test]
async fn fhd_remote_dropped_deltas_before_first_idr_are_not_a_blocked_writer() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (_, tick) = r.data_clock(true).await;
        // O portão do encoder pode espaçar dois pedidos de IDR por 500 ms.
        for ms in (0..500).step_by(17) {
            tick(ms);
            delta(&r.host, 200 + ms);
        }
        let status = r.status();
        assert_eq!(status["sent"], 0);
        assert_eq!(status["peakQueue"], 0);
        assert_eq!(status["delays"], 0, "não havia trabalho aguardando escrita");
        tick(500);
        r.host.send_video(Main, main_idr(700, 12000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        tick(2000);
        assert!(r.messages.recv().await.unwrap().is_string);
        assert_eq!(r.status()["reason"], "stall");
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_remote_two_ack_bursts_keep_moving_without_forcing_an_idr() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = r.data_clock(true).await;
        for i in 0..2 {
            let base = i * 400;
            tick(base);
            r.host.send_video(Main, main_idr(200 + base, 12000));
            assert!(!r.messages.recv().await.unwrap().is_string);
            tick(base + 17);
            delta(&r.host, 217 + base);
            assert!(!r.messages.recv().await.unwrap().is_string);
            tick(base + 91);
            r.ack(&epoch, i * 3, 200 + base).await;
            tick(base + 100);
            delta(&r.host, 300 + base);
            assert!(!r.messages.recv().await.unwrap().is_string);
            // Duas AUs em voo; a mais velha tem 253 ms, mas houve confirmação
            // há 179 ms. A primeira resposta é velha; a outra já está em dia.
            tick(base + 270);
            r.reply(json!({"type":"presented","epoch":epoch,"seq":i*3+1,
                "ptsUs":(217+base)*1000}))
                .await;
            r.reply(json!({"type":"presented","epoch":epoch,"seq":i*3+2,
                "ptsUs":(300+base)*1000}))
                .await;
            while r.status()["presentedSeq"] != i * 3 + 2 && r.status()["delays"] == 0 {
                tokio::task::yield_now().await;
            }
            assert_eq!(r.status()["delays"], 0, "pico de retorno não é pausa do vídeo");
        }
        delta(&r.host, 900);
        assert!(!r.messages.recv().await.unwrap().is_string);
        let status = r.status();
        assert_eq!(status["mode"], "Data");
        assert_eq!(status["peakAckAgeMs"], 253);
        assert_eq!(status["ackAgeMs"], 170);
        assert_eq!(status["drops"], 0);
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_remote_old_or_invalid_acks_cannot_keep_motion_alive() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = r.data_clock(true).await;
        r.host.send_video(Main, main_idr(200, 12000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        for t in [17, 34, 51] {
            tick(t);
            delta(&r.host, 200 + t);
            assert!(!r.messages.recv().await.unwrap().is_string);
        }
        tick(91);
        r.ack(&epoch, 0, 200).await;
        tick(270);
        r.ack(&epoch, 1, 217).await;
        // O ACK de 253 ms não pode reiniciar o relógio, nem um PTS incorreto.
        tick(280);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":2,"ptsUs":235000})).await;
        tick(341);
        assert!(tokio::time::timeout(Duration::from_millis(40), r.messages.recv()).await.is_err());
        assert_eq!(r.status()["delays"], 0);
        tick(342);
        while r.status()["delays"] == 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["pendingDelays"], 1);
        assert_eq!(r.status()["peakPendingMs"], 308);
        assert_eq!(r.status()["presentedSeq"], 1);
        // Outra cadeia: uma AU cuja confirmação demora demais, sem fila.
        r.host.send_video(Main, main_idr(600, 12000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        tick(593);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":4,"ptsUs":600000})).await;
        let stop = r.messages.recv().await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&stop.data).unwrap(),
            json!({"type":"stop","epoch":epoch,"reason":"lag"})
        );
        let status = r.status();
        assert_eq!(status["reason"], "lag");
        assert_eq!(status["delays"], 2);
        assert_eq!(status["ackDelays"], 1);
        assert_eq!(status["queueDelays"], 0);
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_batched_acks_keep_worst_delay_and_latest_progress() {
    batched_acks(false).await
}

#[tokio::test]
async fn fhd_remote_batched_acks_cannot_hide_a_real_pause() {
    batched_acks(true).await
}

#[tokio::test]
async fn fhd_remote_ack_skipping_a_frame_keeps_the_expired_wait() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (r, _) = held_acks(true, [(1, 251), (2, 252)]).await;
        assert_eq!(r.status()["presentedSeq"], 2);
        assert_eq!(r.status()["delays"], 1);
        assert_eq!(r.status()["pendingDelays"], 1);
        assert_eq!(r.status()["peakPendingMs"], 251);
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_remote_stall_uses_actual_gaps_in_the_batch() {
    tokio::time::timeout(Duration::from_secs(10), async {
        for (first, last, stalled) in [(1999, 2001, false), (2000, 2001, true), (20, 2020, true)] {
            let (r, _) = held_acks(true, [(0, first), (1, last)]).await;
            assert_eq!(r.status()["reason"] == "stall", stalled);
            if !stalled {
                assert_eq!(r.status()["mode"], "Data");
                assert_eq!(r.status()["delays"], 1);
            }
            r.close().await;
        }
    })
    .await
    .unwrap();
}

async fn held_acks(remote: bool, acks: [(u64, u64); 2]) -> (Round, impl Fn(u64) + use<>) {
    let mut r = Round::new().await;
    let gate = r.host.gate.clone();
    let (epoch, tick) = r.data_clock(remote).await;
    let channels = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
    r.host.send_video(Main, main_idr(200, 12000));
    assert!(!r.messages.recv().await.unwrap().is_string);
    let last = acks[1].0;
    for i in 1..=last {
        tick(i * 17);
        gate.data_hold.store(i == last, Ordering::Release);
        delta(&r.host, 200 + i * 17);
        if i == last {
            gate.data_entered.notified().await;
        }
        assert!(!r.messages.recv().await.unwrap().is_string);
    }
    for (seq, at) in acks {
        tick(at);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":seq,"ptsUs":(200+seq*17)*1000}))
            .await;
        // Uma sentinela por chegada, sem soltar o escritor entre os ACKs.
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !channels.take_idr(epoch.as_u64().unwrap() as u32) {
            tokio::task::yield_now().await;
        }
    }
    gate.data_release.notify_one();
    while r.status()["presentedSeq"] != last && r.status()["mode"] == "Data" {
        tokio::task::yield_now().await;
    }
    (r, tick)
}

async fn batched_acks(remote: bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mut r, tick) = held_acks(remote, [(0, 251), (1, 252)]).await;
        assert_eq!(r.status()["ackAgeMs"], 235);
        assert_eq!(r.status()["delays"], 1);
        delta(&r.host, 460);
        r.host.send_video(Main, main_idr(480, 12000));
        let key = r.messages.recv().await.unwrap();
        assert_eq!(&key.data[10..18], 480000u64.to_be_bytes());
        tick(2251);
        assert!(tokio::time::timeout(Duration::from_millis(50), r.messages.recv()).await.is_err());
        assert_eq!(r.status()["mode"], "Data");
        tick(2252);
        assert!(r.messages.recv().await.unwrap().is_string);
        assert_eq!(r.status()["reason"], "stall");
        assert_eq!(r.status()["delays"], 1);
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_remote_idr_request_between_fragments_keeps_the_resident_key() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = r.data_clock(true).await;
        let channels = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
        r.host.gate.data_hold.store(true, Ordering::Release);
        big(&r.host);
        r.host.gate.data_entered.notified().await;
        let first = r.messages.recv().await.unwrap();
        assert_eq!(first.data.len(), 16384);
        tick(10);
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        r.host.gate.data_release.notify_one();
        while channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["recoveries"], 0, "a chave em escrita já atende ao pedido");
        let second = r.messages.recv().await.unwrap();
        assert_eq!(&first.data[0..18], &second.data[0..18]);
        assert_eq!(&second.data[18..20], 1u16.to_be_bytes());
        tick(20);
        delta(&r.host, 220);
        let next = r.messages.recv().await.unwrap();
        assert_eq!(next.data[1], 0);
        assert_eq!(&next.data[10..18], 220000u64.to_be_bytes());
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_remote_idr_request_when_the_resident_key_can_have_expired() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = r.data_clock(true).await;
        let channels = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
        r.host.gate.data_hold.store(true, Ordering::Release);
        big(&r.host);
        r.host.gate.data_entered.notified().await;
        let first = r.messages.recv().await.unwrap();
        assert_eq!(first.data.len(), 16384);
        tick(100);
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        tick(120);
        r.host.gate.data_release.notify_one();
        while channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["recoveries"], 1, "a remontagem pode ter vencido");
        assert_eq!(r.status()["delays"], 0);
        delta(&r.host, 330);
        r.host.send_video(Main, main_idr(350, 12000));
        let key = r.messages.recv().await.unwrap();
        assert_eq!(key.data[1], 1);
        assert_eq!(&key.data[10..18], 350000u64.to_be_bytes());
        assert_eq!(&key.data[18..20], 0u16.to_be_bytes());
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_remote_capture_lag_keeps_the_queued_key_when_idr_is_pending() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = r.data_clock(true).await;
        let channels = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
        r.host.gate.data_hold.store(true, Ordering::Release);
        r.host.send_video(Main, main_idr(200, 12000));
        r.host.gate.data_entered.notified().await;
        assert!(!r.messages.recv().await.unwrap().is_string);
        tick(201);
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        tick(251);
        r.host.send_video(Main, main_idr(451, 12000));
        assert_eq!(r.status()["queueDelays"], 1);
        r.host.gate.data_release.notify_one();
        while channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["recoveries"], 1, "o pedido apagou a chave capturada");
        let key = r.messages.recv().await.unwrap();
        assert_eq!(&key.data[10..18], 451000u64.to_be_bytes());
        tick(261);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":451000})).await;
        while r.status()["presentedSeq"] != 1 {
            tokio::task::yield_now().await;
        }
        tick(502);
        delta(&r.host, 710);
        assert!(!r.messages.recv().await.unwrap().is_string);
        assert_eq!(r.status()["delays"], 1);
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_remote_late_ack_and_idr_request_share_one_recovery() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = r.data_clock(true).await;
        let channels = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
        assert_eq!(r.status()["recoveries"], 0);
        r.host.gate.data_hold.store(true, Ordering::Release);
        r.host.send_video(Main, main_idr(200, 12000));
        r.host.gate.data_entered.notified().await;
        assert!(!r.messages.recv().await.unwrap().is_string);
        tick(251);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !channels.idr_pending() {
            tokio::task::yield_now().await;
        }
        r.host.gate.data_release.notify_one();
        while channels.idr_pending() || r.status()["delays"] == 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["ackDelays"], 1);
        assert_eq!(r.status()["recoveries"], 1, "o mesmo episódio pediu dois IDRs");
        r.host.send_video(Main, main_idr(470, 12000));
        let key = r.messages.recv().await.unwrap();
        assert_eq!(&key.data[10..18], 470000u64.to_be_bytes());
        tick(502);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":470000})).await;
        assert!(r.messages.recv().await.unwrap().is_string);
        assert_eq!(r.status()["reason"], "lag");
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_switch_same_delay_ack_then_independent_lag_or_stall() {
    for another_lag in [true, false] {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut r = Round::new().await;
            let (epoch, tick) = capture_during_last_write(&mut r).await;
            tick(260);
            r.reply(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
            // Sentinela no controle ordenado: o ACK já chegou antes da liberação.
            r.reply(json!({"type":"need_idr","epoch":epoch})).await;
            let lab = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
            while !lab.take_idr(epoch.as_u64().unwrap() as u32) {
                tokio::task::yield_now().await;
            }
            r.host.gate.data_release.notify_one();
            while r.status()["presentedSeq"] != 0 && r.status()["mode"] == "Data" {
                tokio::task::yield_now().await;
            }
            assert_eq!(r.status()["delays"], 1, "o ACK repetiu o atraso da captura");
            assert_eq!(r.status()["ackAgeMs"], 260);
            assert_eq!(r.status()["mode"], "Data");
            let key = r.messages.recv().await.unwrap();
            assert!(!key.is_string);
            assert_eq!(&key.data[10..18], 451000u64.to_be_bytes());
            if another_lag {
                // IDR capturado no instante da recuperação, em outra cadeia.
                tick(502);
                r.reply(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":451000})).await;
            } else {
                tick(2259);
                assert!(
                    tokio::time::timeout(Duration::from_millis(50), r.messages.recv())
                        .await
                        .is_err()
                );
                assert_eq!(r.status()["mode"], "Data");
                tick(2260);
            }
            assert!(r.messages.recv().await.unwrap().is_string);
            assert_eq!(r.status()["reason"], if another_lag { "lag" } else { "stall" });
            assert_eq!(r.status()["delays"], if another_lag { 2 } else { 1 });
            while r.charge() != 2000 {
                tokio::task::yield_now().await;
            }
            light(&r.host, 700, true);
            assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
            r.close().await;
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn fhd_switch_same_delay_unacked_write_does_not_poison_new_idr() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (epoch, tick) = capture_during_last_write(&mut r).await;
        r.host.gate.data_release.notify_one();
        assert!(!r.messages.recv().await.unwrap().is_string);
        // O controle pode chegar depois de o escritor reexaminar os dois envios.
        tick(260);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":451000})).await;
        while r.status()["presentedSeq"] != 1 && r.status()["mode"] == "Data" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["delays"], 1, "a fila de ACKs repetiu o atraso da escrita");
        assert_eq!(r.status()["ackAgeMs"], 9);
        delta(&r.host, 470);
        assert!(!r.messages.recv().await.unwrap().is_string);
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_review_early_ack_during_last_write() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let start = Instant::now();
        let gate = r.host.gate.clone();
        let tick = |ms| *gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
        tick(0);
        let epoch = r.data().await;
        tick(150);
        gate.data_hold.store(true, Ordering::Release);
        r.host.send_video(Main, main_idr(200, 12000));
        gate.data_entered.notified().await;
        assert!(!r.messages.recv().await.unwrap().is_string);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        // O controle é ordenado. Consumir a sentinela antes de soltar o escritor.
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        let lab = r.host.lock()[ID].video.as_ref().unwrap().fhd.clone().unwrap();
        while !lab.take_idr(epoch.as_u64().unwrap() as u32) {
            tokio::task::yield_now().await;
        }
        // A confirmação chegou aos 150 ms. Ao voltar a rodar, o escritor
        // já cruzou 2 s desde o corte, mas não desde o ACK.
        tick(2000);
        gate.data_release.notify_one();
        tokio::time::timeout(Duration::from_millis(500), async {
            while r.status()["presentedSeq"] != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("ACK da AU já entregue foi descartado");
        assert_eq!(r.status()["ackAgeMs"], 0);
        assert!(tokio::time::timeout(Duration::from_millis(50), r.messages.recv()).await.is_err());
        assert_eq!(r.status()["mode"], "Data");
        tick(2150);
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_switch_residual_buffer_is_additive_until_drain() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let epoch = r.data().await;
        r.host.send_video(Main, main_idr(200, 12000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        r.host.gate.data_buffer.store(262144, Ordering::Release);
        r.reply(json!({"type":"reject","epoch":epoch})).await;
        assert!(r.messages.recv().await.unwrap().is_string);
        tokio::time::timeout(Duration::from_secs(1), async {
            while r.status()["mode"] != "Rtp" {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        light(&r.host, 300, true);
        assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
        assert_eq!(r.charge(), 14000);
        assert!(!r.host.start_fhd(ID).await);
        r.host.gate.data_buffer.store(0, Ordering::Release);
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_switch_motion_lag_discards_entire_chain_not_just_oldest() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let start = Instant::now();
        let gate = r.host.gate.clone();
        let tick = |ms| *gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
        tick(0);
        let epoch = r.data().await;
        for i in 0..2 {
            r.host.send_video(Main, main_idr(200 + i * 100, 12000));
            delta(&r.host, 220 + i * 100);
            for _ in 0..2 {
                assert!(!r.messages.recv().await.unwrap().is_string);
            }
            tick(251 * (i + 1));
            while r.status()["delays"] != i + 1 {
                tokio::task::yield_now().await;
            }
            if i == 0 {
                r.reply(json!({"type":"presented","epoch":epoch,"seq":1,"ptsUs":220000})).await;
                delta(&r.host, 250);
                assert!(
                    tokio::time::timeout(Duration::from_millis(40), r.messages.recv())
                        .await
                        .is_err()
                );
                assert!(r.status()["presentedSeq"].is_null());
            }
        }
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.status()["reason"], "lag");
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_switch_queue_overflow_and_receiver_loss_require_new_idr() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let epoch = r.data().await;
        assert!(r.status().get("recoveries").is_none(), "diagnóstico exclusivo da T9");
        r.host.gate.data_hold.store(true, Ordering::Release);
        big(&r.host);
        r.host.gate.data_entered.notified().await;
        assert_eq!(r.messages.recv().await.unwrap().data.len(), 16384);
        for ms in 201..211 {
            delta(&r.host, ms);
        }
        assert_eq!(r.status()["peakQueue"], 2);
        r.host.gate.data_release.notify_one();
        r.host.send_video(Main, main_idr(300, 12000));
        let key = r.messages.recv().await.unwrap();
        assert_eq!(&key.data[10..18], 300000u64.to_be_bytes());
        r.host.keyframes[0].store(false, Ordering::Release);
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !r.host.keyframes[0].load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        delta(&r.host, 310);
        r.host.send_video(Main, main_idr(320, 12000));
        delta(&r.host, 330);
        for (ms, key) in [(320u64, 1), (330, 0)] {
            let msg = r.messages.recv().await.unwrap();
            assert_eq!(msg.data[1], key);
            assert_eq!(&msg.data[10..18], (ms * 1000).to_be_bytes());
        }
        r.close().await;
    })
    .await
    .unwrap()
}

#[test]
fn fhd_switch_only_loopback_host_pair() {
    use RTCIceCandidateType::{Host, Prflx, Relay, Srflx};
    use webrtc::ice_transport::ice_candidate::RTCIceCandidate;
    let candidate = |addr: &str, typ| RTCIceCandidate {
        address: addr.into(),
        port: 1234,
        typ,
        ..Default::default()
    };
    let local = || candidate("127.0.0.1", Host);
    assert!(fhd_lab::loopback(&RTCIceCandidatePair::new(local(), local())));
    for (addr, typ) in [
        ("::1", Host),
        ("192.0.2.1", Host),
        ("127.0.0.1", Relay),
        ("127.0.0.1", Prflx),
        ("127.0.0.1", Srflx),
    ] {
        assert!(!fhd_lab::loopback(&RTCIceCandidatePair::new(local(), candidate(addr, typ))));
        assert!(!fhd_lab::loopback(&RTCIceCandidatePair::new(candidate(addr, typ), local())));
    }
}

#[tokio::test]
async fn fhd_switch_revalidate_between_fragments_and_keep_resident_charge_after_remove() {
    for remove in [false, true] {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut r = Round::new().await;
            r.data().await;
            r.host.gate.data_hold.store(true, Ordering::Release);
            big(&r.host);
            r.host.gate.data_entered.notified().await;
            let part = r.messages.recv().await.unwrap();
            assert!(!part.is_string && part.data.len() == 16384);
            if remove {
                r.host.remove(ID);
                tokio::task::yield_now().await;
            } else {
                let mut limits = limits_for(12000);
                limits.common = 1000;
                r.host.feedback_for_routes(
                    12000,
                    12000,
                    true,
                    &HashMap::new(),
                    limits,
                    Instant::now(),
                );
                r.audio().await;
                light(&r.host, 300, true);
            }
            assert_eq!(r.charge(), 12000);
            r.host.gate.data_release.notify_one();
            while r.charge() != 0 {
                tokio::task::yield_now().await;
            }
            if !remove {
                assert!(r.messages.recv().await.unwrap().is_string);
                light(&r.host, 400, true);
                r.audio().await;
                assert!(
                    tokio::time::timeout(Duration::from_millis(50), r.rtp.recv()).await.is_err()
                );
                assert_eq!(r.charge(), 0);
            }
            r.close().await;
        })
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn fhd_switch_hysteresis_fresh_idr_then_second_delay_returns() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let start = Instant::now();
        let gate = r.host.gate.clone();
        let tick = |ms| *gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
        tick(0);
        let epoch = r.data().await;
        let buffer = |n| r.host.gate.data_buffer.store(n, Ordering::Release);
        buffer(262144);
        big(&r.host);
        assert!(tokio::time::timeout(Duration::from_millis(40), r.messages.recv()).await.is_err());
        buffer(65536);
        assert!(tokio::time::timeout(Duration::from_millis(40), r.messages.recv()).await.is_err());
        buffer(65535);
        for _ in 0..2 {
            assert!(!r.messages.recv().await.unwrap().is_string);
        }
        r.reply(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":200000})).await;
        while r.status()["presentedSeq"] != 0 {
            tokio::task::yield_now().await;
        }
        for i in 0..2 {
            r.host.keyframes[0].store(false, Ordering::Release);
            buffer(262144);
            r.host.send_video(Main, main_idr(300 + i * 200, 12000));
            tick(251 * (i + 1));
            if i == 0 {
                while !r.host.keyframes[0].load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
                assert_eq!(r.charge(), 12000);
                buffer(0);
                r.host.send_video(Main, main_idr(400, 12000));
                let msg = r.messages.recv().await.unwrap();
                assert!(!msg.is_string);
                assert_eq!(&msg.data[10..18], 400000u64.to_be_bytes());
            }
        }
        buffer(0);
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        light(&r.host, 600, true);
        assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_sync_receiver_starts_ice_and_only_bilateral_proof_allows_data() {
    tokio::time::timeout(Duration::from_secs(12), async {
        let mut r = Round::connect(true, true).await;
        let pair =
            r.pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        let pc = r.host.lock()[ID].pc.clone().unwrap();
        let selected =
            pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        assert!(fhd_lab::loopback(&pair));
        assert_eq!(selected.remote.typ, RTCIceCandidateType::Prflx);
        assert_eq!(through_relay(&selected, &HashSet::new()), None);
        assert!(
            pair.local.port != 0
                && pair.remote.port != 0
                && pair.remote.port == selected.local.port
                && pair.local.port == selected.remote.port
        );
        assert!(!r.host.start_fhd(ID).await);
        assert!(r.messages.try_recv().is_err());
        let proof = r.proof(&pair).await;
        assert!(!r.host.start_fhd(ID).await);
        assert!(r.host.t7_reply(ID, &proof).await);
        {
            let mut peers = r.host.lock();
            let peer = peers.get_mut(ID).unwrap();
            assert!(peer.permits_data(&selected));
            peer.generation += 1;
            assert!(!peer.permits_data(&selected));
            peer.generation -= 1;
            let address =
                SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), selected.remote.port);
            peer.relays.insert(address);
            assert!(!peer.permits_data(&selected));
            peer.relays.clear();
            let mut other = selected.clone();
            other.remote.stats_id.push('x');
            assert!(!peer.permits_data(&other));
        }
        let epoch = r.data().await;
        r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert_eq!(r.host.lock()[ID].video.as_ref().unwrap().selected, None);
        let frame = main_idr(180, 12000);
        let bytes = frame.data.clone();
        r.host.send_video(Main, frame);
        let complete = r.messages.recv().await.unwrap();
        assert!(!complete.is_string && complete.data[26..] == bytes);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":180000})).await;
        while r.status()["presentedSeq"] != 0 {
            tokio::task::yield_now().await;
        }
        r.host.gate.data_hold.store(true, Ordering::Release);
        big(&r.host);
        r.host.gate.data_entered.notified().await;
        let first = r.messages.recv().await.unwrap();
        assert!(!first.is_string && first.data.len() == 16384);
        let renewed = r.proof(&pair).await;
        assert!(r.host.t7_reply(ID, &renewed).await);
        let mut changed = r.proof(&pair).await;
        changed["receiverPort"] = json!(if pair.local.port == 1234 { 1235 } else { 1234 });
        assert!(!r.host.t7_reply(ID, &changed).await);
        assert_eq!(r.status()["mode"], "Returning");
        r.host.gate.data_release.notify_one();
        assert!(r.messages.recv().await.unwrap().is_string);
        assert!(!r.host.t7_reply(ID, &proof).await);
        assert!(!r.host.start_fhd(ID).await);
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_sync_host_pair_still_requires_proof_and_t6_does_not_issue_it() {
    tokio::time::timeout(Duration::from_secs(12), async {
        let r = Round::new().await;
        assert!(r.host.t7_check(ID, 1, None).await.is_err());
        assert!(!r.host.t7_reply(ID, &json!({})).await);
        r.close().await;
        let mut r = Round::connect(true, false).await;
        let pair =
            r.pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        assert!(!r.host.start_fhd(ID).await);
        let proof = r.proof(&pair).await;
        assert!(r.host.t7_reply(ID, &proof).await);
        r.data().await;
        r.host.send_video(Main, main_idr(200, 12000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        assert!(r.messages.recv().await.unwrap().is_string);
        assert!(r.host.t7_check(ID, pair.remote.port, None).await.is_err());
        assert!(!r.host.start_fhd(ID).await);
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_remote_final_requires_current_pair_without_pending_check() {
    let r = Round::connect(true, true).await;
    let pair = r.pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
    let proof = r.proof(&pair).await;
    assert!(!r.host.t7_current(ID).await);
    assert!(r.host.t7_reply(ID, &proof).await);
    assert!(r.host.t7_current(ID).await);
    let next = r.proof(&pair).await;
    assert!(!r.host.t7_current(ID).await);
    assert!(r.host.t7_reply(ID, &next).await);
    r.host.lock().get_mut(ID).unwrap().video.as_mut().unwrap().revoke_t7();
    assert!(!r.host.t7_current(ID).await);
    r.close().await;
}

#[tokio::test]
async fn fhd_sync_null_receiver_port_cannot_authorize() {
    reject_null_receiver_port(false).await;
}

#[tokio::test]
async fn fhd_sync_null_receiver_port_revokes_on_renewal() {
    reject_null_receiver_port(true).await;
}

async fn reject_null_receiver_port(renew: bool) {
    tokio::time::timeout(Duration::from_secs(12), async {
        let r = Round::connect(true, true).await;
        let pair =
            r.pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        let pc = r.host.lock()[ID].pc.clone().unwrap();
        let selected =
            pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
        assert_eq!(selected.remote.typ, RTCIceCandidateType::Prflx);
        if renew {
            let proof = r.proof(&pair).await;
            assert!(r.host.t7_reply(ID, &proof).await);
            assert!(r.host.lock()[ID].permits_data(&selected));
        }
        let proof = r.proof(&pair).await;
        let mut incomplete = proof.clone();
        incomplete["receiverPort"] = Value::Null;
        assert!(!r.host.t7_reply(ID, &incomplete).await);
        assert!(!r.host.lock()[ID].permits_data(&selected));
        assert!(!r.host.t7_reply(ID, &proof).await);
        assert!(!r.host.start_fhd(ID).await);
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_sync_bad_proof_cannot_authorize_or_revive_the_pair() {
    tokio::time::timeout(Duration::from_secs(20), async {
        for key in ["round", "peerGeneration", "hostPort", "receiverPort"] {
            let r = Round::connect(true, false).await;
            let pair =
                r.pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
            let proof = r.proof(&pair).await;
            let mut bad = proof.clone();
            bad[key] = json!(0);
            assert!(!r.host.t7_reply(ID, &bad).await);
            assert!(!r.host.t7_reply(ID, &proof).await);
            assert!(!r.host.start_fhd(ID).await);
            r.close().await;
        }
    })
    .await
    .unwrap()
}

impl Round {
    // Somente a política do relógio da T9. Transporte e ICE em loopback.
    async fn data_clock(&mut self, remote: bool) -> (Value, impl Fn(u64) + use<>) {
        let start = Instant::now();
        let gate = self.host.gate.clone();
        let tick = move |ms| *gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
        tick(0);
        let epoch = self.data().await;
        if remote {
            self.host.lock().get_mut(ID).unwrap().video.as_mut().unwrap().lab.remote_timing = true;
        }
        (epoch, tick)
    }

    async fn ack(&self, epoch: &Value, seq: u64, ms: u64) {
        self.reply(json!({"type":"presented","epoch":epoch,"seq":seq,"ptsUs":ms*1000})).await;
        while self.status()["presentedSeq"] != seq && self.status()["delays"] == 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(self.status()["delays"], 0);
        assert_eq!(self.status()["presentedSeq"], seq);
    }

    async fn proof(&self, pair: &RTCIceCandidatePair) -> Value {
        let (_, check) = self.host.t7_check(ID, pair.remote.port, None).await.unwrap();
        let mut proof = check.unwrap();
        proof["type"] = json!("proof");
        proof["hostPort"] = json!(pair.remote.port);
        proof["receiverPort"] = json!(pair.local.port);
        proof
    }

    async fn new() -> Self {
        Self::connect(false, false).await
    }

    async fn connect(t7: bool, omit: bool) -> Self {
        let (host, mut signals) = local_room(t7).await;
        let (dc, mut channels) = mpsc::channel(2);
        let (tx, messages) = mpsc::channel(32);
        let (pc, mut rtp) = connect_with_channels(&host, &mut signals, ID, false, omit, |pc| {
            pc.on_data_channel(Box::new(move |channel| {
                let tx = tx.clone();
                channel.on_message(Box::new(move |msg| {
                    tx.try_send(msg).unwrap();
                    Box::pin(async {})
                }));
                dc.try_send(channel).unwrap();
                Box::pin(async {})
            }));
        })
        .await;
        let a = channels.recv().await.unwrap();
        let b = channels.recv().await.unwrap();
        let (control, video) = if a.ordered() { (a, b) } else { (b, a) };
        reject_main_sps(&host, ID);
        host.send_video(Main, main_idr(0, 12000));
        let q = host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        {
            let peers = host.lock();
            let v = peers[ID].video.as_ref().unwrap();
            assert!(v.bound());
            assert_eq!(v.selected, (!omit).then_some(false));
            assert!(!v.can_request(Main));
            assert!(q.wants_light);
        }
        light(&host, 100, true);
        assert!(host.lock()[ID].video.as_ref().unwrap().active(&host.light_generation));
        let first = rtp.recv().await.unwrap();
        assert_eq!(first.payload.last(), Some(&84));
        {
            let peers = host.lock();
            let v = peers[ID].video.as_ref().unwrap();
            assert!(!v.can_request(Main));
            assert!(v.active(&host.light_generation));
            assert_eq!(v.selected, (!omit).then_some(false));
        }
        Self { host, pc, rtp, control, video, messages, first: first.header.timestamp, signals }
    }

    async fn audio(&mut self) -> u32 {
        assert!(self.host.send_audio(vec![0xf8, 0xff, 0xfe], FRAME_DURATION).await);
        self.rtp.audio.recv().await.unwrap().0.header.timestamp
    }

    async fn prepare(&mut self) -> Value {
        if !self.host.start_fhd(ID).await {
            let status = self.status();
            let peers = self.host.lock();
            let v = peers[ID].video.as_ref().unwrap();
            panic!(
                "preparo recusado {status}; ativo={}, rota={:?}, época={:?}/{}, main={}, pendente={:?}",
                v.active(&self.host.light_generation),
                v.selected,
                v.lab.light_epoch,
                v.epoch.load(Ordering::Relaxed),
                v.router.streams[0].is_some(),
                v.pending
            );
        }
        let msg = self.messages.recv().await.unwrap();
        assert!(msg.is_string);
        let mut hello: Value = serde_json::from_slice(&msg.data).unwrap();
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["codec"], "avc1.42c02a");
        hello["type"] = json!("ready");
        hello
    }

    async fn reply(&self, msg: Value) {
        self.control.send_text(msg.to_string()).await.unwrap();
    }

    fn status(&self) -> Value {
        self.host.lock()[ID].video.as_ref().unwrap().lab.snapshot(self.host.video_now())
    }

    async fn data(&mut self) -> Value {
        let ready = self.prepare().await;
        self.reply(ready.clone()).await;
        while self.charge() != 12000 {
            tokio::task::yield_now().await;
        }
        ready["epoch"].clone()
    }

    fn charge(&self) -> u32 {
        self.host.charged_kbps(&self.host.lock())
    }

    async fn close(self) {
        self.pc.close().await.unwrap();
        self.host.close().await;
    }
}

#[tokio::test]
async fn fhd_switch_tracks_real_ack_and_reserves_ramp_before_admission() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let start = Instant::now();
        let gate = r.host.gate.clone();
        let tick = |ms| *gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
        tick(0);
        r.host.quality_feedback(12000, 12000, true, limits_for(20000)).await;
        let ready = r.prepare().await;
        r.reply(ready.clone()).await;
        while r.status()["mode"] == "Preparing" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.charge(), 20000);
        assert!(r.status()["presentedSeq"].is_null());
        tick(150);
        r.host.send_video(Main, main_idr(200, 20000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        r.reply(json!({"type":"presented","epoch":ready["epoch"],"seq":0,"ptsUs":200000})).await;
        while r.status()["presentedSeq"] != 0 {
            tokio::task::yield_now().await;
        }
        tick(2000);
        r.reply(json!({"type":"presented","epoch":ready["epoch"],"seq":0,"ptsUs":200000})).await;
        r.audio().await;
        assert_eq!(r.status()["mode"], "Data");
        tick(2150);
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_switch_cancel_late_reply_and_timeout_without_progress() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let start = Instant::now();
        *r.host.gate.clock.lock().unwrap() = Some(start);
        let old = r.prepare().await;
        r.host.feedback_for_routes(12000, 12000, true, &HashMap::new(), limits_for(12000), start);
        r.reply(old.clone()).await;
        let stop = r.messages.recv().await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&stop.data).unwrap()["type"], "stop");
        while r.status()["mode"] != "Rtp" {
            tokio::task::yield_now().await;
        }
        r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        light(&r.host, 200, true);
        r.rtp.recv().await.unwrap();
        let new = r.prepare().await;
        assert_ne!(old["epoch"], new["epoch"]);
        r.reply(old).await;
        r.host.send_video(Main, main_idr(220, 12000));
        assert!(tokio::time::timeout(Duration::from_millis(50), r.messages.recv()).await.is_err());
        r.reply(new).await;
        while r.charge() != 12000 {
            tokio::task::yield_now().await;
        }
        let mut broken = main_idr(300, 12000);
        broken.data.truncate(30);
        r.host.send_video(Main, broken);
        let stop = r.messages.recv().await.unwrap();
        assert!(stop.is_string);
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        r.host.send_video(Main, main_idr(400, 12000));
        light(&r.host, 500, true);
        r.rtp.recv().await.unwrap();
        let epoch = r.data().await;
        r.host.send_video(Main, main_idr(600, 12000));
        assert!(!r.messages.recv().await.unwrap().is_string);
        r.reply(json!({"type":"presented","epoch":epoch,"seq":0,"ptsUs":123})).await;
        *r.host.gate.clock.lock().unwrap() = Some(start + Duration::from_secs(2));
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        light(&r.host, 700, true);
        assert_eq!(r.rtp.recv().await.unwrap().header.timestamp.wrapping_sub(r.first), 54000);
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_switch_drains_light_no_main_rtp_reject_before_first_presentation() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let ready = r.prepare().await;
        let a = r.audio().await;
        r.host.gate.armed.store(true, Ordering::Release);
        light(&r.host, 200, true);
        r.host.gate.entered.notified().await;
        r.reply(ready.clone()).await;
        r.host.send_video(Main, main_idr(250, 12000));
        assert!(tokio::time::timeout(Duration::from_millis(60), r.messages.recv()).await.is_err());
        assert_eq!(r.charge(), 2000);
        assert_eq!(r.audio().await.wrapping_sub(a), 960);
        r.host.gate.release.notify_one();
        assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
        while r.charge() != 12000 {
            tokio::task::yield_now().await;
        }
        light(&r.host, 300, true);
        let key = main_idr(400, 12000);
        let expected = key.data.clone();
        r.host.send_video(Main, key);
        let msg = r.messages.recv().await.unwrap();
        assert!(!msg.is_string);
        assert_eq!(&msg.data[26..], expected);
        assert_eq!(r.audio().await.wrapping_sub(a), 1920);
        r.reply(json!({"type":"reject","epoch":ready["epoch"]})).await;
        while r.charge() != 2000 {
            tokio::task::yield_now().await;
        }
        light(&r.host, 450, false);
        light(&r.host, 500, true);
        let after = r.rtp.recv().await.unwrap();
        assert_eq!(after.payload.last(), Some(&84));
        assert_eq!(after.header.timestamp.wrapping_sub(r.first), 36000);
        assert_eq!(r.audio().await.wrapping_sub(a), 2880);
        r.close().await;
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn fhd_switch_no_spare_keeps_healthy_and_light() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut r = Round::new().await;
        let (other, mut healthy) =
            join_with_ice(&r.host, &mut r.signals, "healthy", true, false).await;
        r.host.send_video(Main, main_idr(150, 12000));
        let mut limits = limits_for(12000);
        limits.common = 20000;
        r.host.quality_feedback(12000, 12000, true, limits).await;
        r.host.send_video(Main, main_idr(200, 12000));
        healthy.recv().await.unwrap();
        assert_eq!(r.charge(), 14000);
        assert!(!r.host.start_fhd(ID).await);
        light(&r.host, 250, true);
        assert_eq!(r.rtp.recv().await.unwrap().payload.last(), Some(&84));
        assert_eq!(
            r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await.ceilings[0],
            12000
        );
        let ready = r.prepare().await;
        r.reply(ready).await;
        while r.charge() != 24000 {
            tokio::task::yield_now().await;
        }
        r.host.lock()[ID].reports.lock().unwrap().estimate(1);
        let q = r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
        assert_eq!((q.ceilings[0], q.profiles[0].viewers), (12000, 1));
        r.host.send_video(Main, main_idr(300, 12000));
        assert_eq!(healthy.recv().await.unwrap().payload.last(), Some(&81));
        assert!(!r.messages.recv().await.unwrap().is_string);
        assert_eq!(r.charge(), 24000);
        other.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap()
}
