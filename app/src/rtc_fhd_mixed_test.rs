//! Mesmo Host e uma entrada por perfil. Transporte real em loopback; Annex B
//! estrutural, silêncio Opus e PTS sintéticos. Não mede decodificação nem FPS real.
use super::*;
use crate::bitrate::{Controller, FrameRate};

const TIMEOUT: Duration = Duration::from_secs(20);

fn warmed_controller() -> Controller {
    let mut controller = Controller::new(12000);
    for _ in 0..15 {
        controller.update(Default::default());
    }
    controller
}

fn active(host: &Host, id: &str, profile: VideoProfile, kbps: u32) {
    let peers = host.lock();
    let v = peers[id].video.as_ref().unwrap();
    assert!(v.active(&host.light_generation), "{id}");
    assert_eq!((v.profile, v.reserved), (profile, kbps));
    let stream = v.router.streams[profile.index()].unwrap();
    assert_eq!(stream.format, if profile == Main { (1920, 1080, 60) } else { (960, 540, 30) });
    assert!(host.charged_kbps(&peers) <= 32000);
}

async fn opus(rx: &mut VideoPackets) -> u32 {
    let (p, _) = rx.audio.recv().await.unwrap();
    assert_eq!(p.header.payload_type, 111);
    assert_eq!(&p.payload[..], &[0xf8, 0xff, 0xfe]);
    p.header.timestamp
}

async fn pulse(host: &Host, rx: &mut VideoPackets) -> u32 {
    assert!(host.send_audio(vec![0xf8, 0xff, 0xfe], FRAME_DURATION).await);
    opus(rx).await
}

#[tokio::test]
async fn fhd_mixed_late_limited_viewer_and_departure_keep_main() {
    tokio::time::timeout(TIMEOUT, async {
        let (mut host, mut signals) = local_room(false).await;
        Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
        let (a, mut healthy) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
        let start = Instant::now();
        cycle(&host, 12000, &host.selected_routes().await, start);
        let mut controller = warmed_controller();
        let mut fps = FrameRate::default();
        let mut limited = None;
        let mut first = None;
        let mut audio = None;
        let mut low_audio = None;
        // Segundos de PTS: movimento sozinho, entrada, três de baixa demanda,
        // volta do movimento e saída. REMB baixo só no receptor limitado.
        for s in 0..7 {
            if s == 1 {
                let peer = connect_before_feedback(&host, &mut signals, "b", false, false).await;
                reject_main_sps(&host, "b");
                limited = Some(peer);
            } else if s == 6 {
                host.remove("b");
                limited.take().unwrap().0.close().await.unwrap();
            }
            let quiet = (2..=4).contains(&s);
            let end = start + Duration::from_secs(s + 1);
            for i in 0..60 {
                let ms = s * 1000 + i * 1000 / 60;
                // A oferta Light usa tempo de captura, não o PTS da AU.
                *host.gate.clock.lock().unwrap() = Some(start + Duration::from_millis(ms));
                let mut frame = main_idr(ms, 12000);
                if i != 0 {
                    frame.keyframe = false;
                    frame.data = vec![0, 0, 1, 0x41, 0xb8, 81];
                }
                frame.data.resize(if quiet { 64 } else { 12000 }, 81);
                host.send_video(Main, frame);
                let p = healthy.recv().await.unwrap();
                assert_eq!(p.payload.last(), Some(&81));
                let (ssrc, ts) = *first.get_or_insert((p.header.ssrc, p.header.timestamp));
                assert_eq!(p.header.ssrc, ssrc);
                assert_eq!(p.header.timestamp.wrapping_sub(ts), ms as u32 * 90);
                if let Some((_, low)) = &mut limited {
                    if s == 1 && i == 0 {
                        let q =
                            cycle(&host, 12000, &host.selected_routes().await, host.video_now());
                        assert!(q.wants_light);
                        assert!(!host.lock()["b"].video.as_ref().unwrap().can_request(Main));
                    }
                    if i % 2 == 0 {
                        light(&host, ms, i == 0);
                        assert_eq!(next_marker(low).await, if i == 0 { 84 } else { 85 });
                    }
                }
                // 50 intervalos de áudio para cada 60 PTS de vídeo.
                if i % 6 != 5 {
                    let n = (s * 50 + i - i / 6) as u32;
                    let ts = pulse(&host, &mut healthy).await;
                    assert_eq!(ts.wrapping_sub(*audio.get_or_insert(ts)), n * 960);
                    if let Some((_, low)) = &mut limited {
                        let ts = opus(low).await;
                        assert_eq!(ts.wrapping_sub(*low_audio.get_or_insert(ts)), (n - 50) * 960);
                    }
                }
            }
            if limited.is_some() {
                active(&host, "b", Light, 2000);
                host.lock()["b"]
                    .reports
                    .lock()
                    .unwrap()
                    .estimate_at(if quiet { 50 } else { 2000 }, end);
            }
            let sent = host.take_media().bytes[0];
            let (target, offer) =
                browser_test::feedback_inputs(12000, 12000, sent, Duration::from_secs(1));
            assert_eq!(offer, if quiet { 30 } else { 5760 });
            let q = host.feedback_for_routes(
                target,
                offer,
                true,
                &host.selected_routes().await,
                limits_for(12000),
                end,
            );
            assert_eq!((q.ceilings[0], q.profiles[0].viewers), (12000, 1));
            controller.set_upload_ceiling(q.ceilings[0]);
            let target = controller.update(q.profiles[0]);
            assert_eq!((target, fps.limit(target, 1920, 1080, 60)), (12000, 0));
            active(&host, "a", Main, 12000);
            assert_eq!(
                host.charged_kbps(&host.lock()),
                if limited.is_some() { 14000 } else { 12000 }
            );
        }
        a.close().await.unwrap();
        host.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_mixed_loss_isolated_until_common_pressure() {
    tokio::time::timeout(TIMEOUT, async {
        let (host, mut signals) = local_room(false).await;
        let (a, mut healthy) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
        let (b, mut other) = connect_before_feedback(&host, &mut signals, "b", true, false).await;
        let feedback = || host.quality_feedback(12000, 12000, true, limits_for(12000));
        feedback().await;
        host.send_video(Main, main_idr(100, 12000));
        let first = healthy.recv().await.unwrap().header.timestamp;
        let before = other.recv().await.unwrap().header;
        let audio = pulse(&host, &mut healthy).await;
        let low_audio = opus(&mut other).await;
        let mut controller = warmed_controller();
        // Quatro janelas com perda: o principal de b só cai na última.
        for ms in [120, 125, 130, 140] {
            host.lock()["b"].reports.lock().unwrap().record_loss(0.30, Instant::now());
            let q = feedback().await;
            assert_eq!(q.profiles[0].loss, 0.0);
            controller.set_upload_ceiling(q.ceilings[0]);
            assert_eq!(controller.update(q.profiles[0]), 12000);
            delta(&host, ms);
            assert_eq!(
                healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first),
                (ms - 100) as u32 * 90
            );
            if ms < 140 {
                assert_eq!(next_marker(&mut other).await, 86);
            }
        }
        light(&host, 150, false);
        light(&host, 160, true);
        assert_eq!(next_marker(&mut other).await, 84);
        active(&host, "a", Main, 12000);
        active(&host, "b", Light, 2000);
        assert_eq!(pulse(&host, &mut healthy).await.wrapping_sub(audio), 960);
        assert_eq!(opus(&mut other).await.wrapping_sub(low_audio), 960);
        // Controle T84: antecipa a carência e injeta 15 relatórios saudáveis.
        report_recovery(&host, "b", 12000, None).await;
        delta(&host, 180);
        assert_eq!(next_marker(&mut healthy).await, 86);
        host.send_video(Main, main_idr(200, 12000));
        assert_eq!(next_marker(&mut healthy).await, 81);
        let resumed = other.recv().await.unwrap();
        assert_eq!(resumed.payload.last(), Some(&81));
        assert_eq!(resumed.header.ssrc, before.ssrc);
        assert_eq!(resumed.header.timestamp.wrapping_sub(before.timestamp), 9000);
        for id in ["a", "b"] {
            active(&host, id, Main, 12000);
            host.lock()[id].reports.lock().unwrap().record_loss(0.30, Instant::now());
        }
        let q = feedback().await;
        assert_eq!(q.profiles[0].loss, 0.30);
        controller.set_upload_ceiling(q.ceilings[0]);
        let cut = controller.update(q.profiles[0]);
        assert_eq!(cut, 10200);
        host.send_video(Main, main_idr(220, cut));
        for (id, rx) in [("a", &mut healthy), ("b", &mut other)] {
            assert_eq!(next_marker(rx).await, 81);
            active(&host, id, Main, cut);
        }
        assert_eq!(pulse(&host, &mut healthy).await.wrapping_sub(audio), 1920);
        assert_eq!(opus(&mut other).await.wrapping_sub(low_audio), 1920);
        host.close().await;
        a.close().await.unwrap();
        b.close().await.unwrap();
    })
    .await
    .unwrap();
}

async fn announce_simulated_turn(host: &Host, id: &str) {
    let pc = host.lock()[id].pc.clone().unwrap();
    let pair = pc.dtls_transport().ice_transport().get_selected_candidate_pair().await.unwrap();
    assert_eq!(pair.remote.typ, RTCIceCandidateType::Prflx);
    // Simular anúncio TURN correspondente inclusive para write_video.
    let addr = SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), pair.remote.port);
    host.lock().get_mut(id).unwrap().relays.insert(addr);
}

#[tokio::test]
async fn fhd_mixed_single_copy_ceiling_uncertain_and_simulated_turn() {
    tokio::time::timeout(TIMEOUT, async {
        // Uma cópia 4.2 por sala: o orçamento de 32.000 comporta a demanda
        // integral de 20.000, como confirma o controle direto.
        let turn = crate::bitrate::RELAY_CEILING_KBPS;
        for (route, ceiling) in [(Some(false), 20000), (None, turn), (Some(true), turn)] {
            let (host, mut signals) = local_room(true).await;
            let omit = route != Some(false);
            let (pc, mut rx) = connect_before_feedback(&host, &mut signals, "a", true, omit).await;
            if route == Some(true) {
                announce_simulated_turn(&host, "a").await;
            }
            let q = host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
            assert_eq!(q.ceilings[0], ceiling);
            assert_eq!(host.charged_kbps(&host.lock()), ceiling);
            if omit {
                let mut excess = main_idr(100, turn + 1);
                *excess.data.last_mut().unwrap() = 82;
                host.send_video(Main, excess);
                let peers = host.lock();
                let v = peers["a"].video.as_ref().unwrap();
                assert_eq!(v.selected, route);
                assert!(v.can_request(Main));
                assert_eq!(v.queue.capacity(), v.queue.max_capacity());
                // A concessão continua cobrada, sem ativar o IDR excedente.
                assert_eq!((v.reserved, v.charged_kbps()), (0, turn));
                assert_eq!(host.charged_kbps(&peers), turn);
            }
            host.send_video(Main, main_idr(200, ceiling));
            assert_eq!(next_marker(&mut rx).await, 81);
            active(&host, "a", Main, ceiling);
            {
                let peers = host.lock();
                let v = peers["a"].video.as_ref().unwrap();
                assert_eq!(v.selected, route);
                assert_eq!(v.charged_kbps(), ceiling);
                assert_eq!(host.charged_kbps(&peers), ceiling);
            }
            pc.close().await.unwrap();
            host.close().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_mixed_uncertain_then_five_simulated_turn_fill_room() {
    tokio::time::timeout(TIMEOUT, async {
        let (host, mut signals) = local_room(true).await;
        let mut viewers = Vec::new();
        for id in ["a", "b", "c", "d", "e"] {
            // Sem candidato remoto na resposta: o Host observa Prflx real.
            let (pc, rx) = connect_before_feedback(&host, &mut signals, id, true, true).await;
            viewers.push((id, pc, rx));
        }
        assert!(host.selected_routes().await.is_empty());
        for relay in [false, true] {
            if relay {
                for (id, _, _) in &viewers {
                    announce_simulated_turn(&host, id).await;
                }
            }
            let q = host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
            assert_eq!(q.ceilings[0], 6400);
            let ms = if relay { 200 } else { 100 };
            host.send_video(Main, main_idr(ms, 6400));
            assert!(host.send_audio(vec![0xf8, 0xff, 0xfe], FRAME_DURATION).await);
            for (id, _, rx) in &mut viewers {
                assert_eq!(next_marker(rx).await, 81);
                opus(rx).await;
                active(&host, id, Main, 6400);
                let peers = host.lock();
                let v = peers[*id].video.as_ref().unwrap();
                assert_eq!(v.selected, relay.then_some(true));
                assert_eq!(v.charged_kbps(), 6400);
            }
            assert_eq!(host.charged_kbps(&host.lock()), 32000);
        }
        host.close().await;
        for (_, pc, _) in viewers {
            pc.close().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_dual_feedback_before_first_idr_does_not_evict_data() {
    tokio::time::timeout(TIMEOUT, async {
        let mut r = Round::new().await;
        *r.host.gate.clock.lock().unwrap() = Some(Instant::now());
        r.host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
        let ready = r.prepare().await;
        r.reply(ready).await;
        while r.status()["mode"] == "Preparing" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.charge(), 20000);
        let (pc, mut rx) =
            connect_before_feedback(&r.host, &mut r.signals, "b", false, false).await;
        reject_main_sps(&r.host, "b");
        let q = r.host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
        assert_eq!(r.status()["reason"], Value::Null);
        assert_eq!(q.ceilings[0], 0);
        r.host.send_video(Main, main_idr(200, 20000));
        let q = r.host.quality_feedback(20000, 20000, true, limits_for(20000)).await;
        assert!(q.wants_light);
        light(&r.host, 230, true);
        assert_eq!(next_marker(&mut rx).await, 84);
        assert_eq!(r.status()["mode"], "Data");
        assert_eq!(r.charge(), 22000);
        pc.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_mixed_data_with_late_light_then_route_unknown() {
    tokio::time::timeout(TIMEOUT, async {
        let mut r = Round::new().await;
        *r.host.gate.clock.lock().unwrap() = Some(Instant::now());
        let epoch = r.data().await;
        let before = r.rtp.count();
        let a = r.audio().await;
        let mut controller = warmed_controller();
        let mut fps = FrameRate::default();
        let mut low = None;
        for (seq, ms) in [200, 217, 233, 250].into_iter().enumerate() {
            if seq == 1 {
                low =
                    Some(connect_before_feedback(&r.host, &mut r.signals, "b", false, false).await);
                reject_main_sps(&r.host, "b");
            }
            if seq < 2 {
                r.host.send_video(Main, main_idr(ms, 12000));
            } else {
                delta(&r.host, ms);
            }
            let msg = r.messages.recv().await.unwrap();
            assert!(!msg.is_string);
            assert_eq!(&msg.data[6..10], (seq as u32).to_be_bytes());
            assert_eq!(&msg.data[10..18], (ms * 1000).to_be_bytes());
            r.reply(json!({"type":"presented", "epoch":epoch,"seq":seq,"ptsUs":ms*1000})).await;
            while r.status()["presentedSeq"] != seq {
                tokio::task::yield_now().await;
            }
            let q = r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
            assert_eq!(q.wants_light, low.is_some());
            assert_eq!(q.profiles[0].viewers, 0);
            assert_eq!(q.ceilings[0], 0);
            // Como na bancada: sem Main RTP, vale o teto configurado.
            controller.set_upload_ceiling(12000);
            let target = controller.update(q.profiles[0]);
            assert_eq!((target, fps.limit(target, 1920, 1080, 60)), (12000, 0));
            assert_eq!(r.audio().await.wrapping_sub(a), (seq as u32 + 1) * 960);
            if let Some((_, rx)) = &mut low {
                opus(rx).await;
                if seq % 2 == 1 {
                    light(&r.host, ms, seq == 1);
                    assert_eq!(next_marker(rx).await, if seq == 1 { 84 } else { 85 });
                }
                active(&r.host, "b", Light, 2000);
            }
            assert_eq!(r.rtp.count(), before);
            assert_eq!(r.status()["kbps"], 12000);
            assert_eq!(r.charge(), if low.is_some() { 14000 } else { 12000 });
        }
        // A ausência de rota é injetada na decisão. O transporte continua local.
        r.host.gate.data_buffer.store(262144, Ordering::Release);
        let mut routes = r.host.selected_routes().await;
        routes.remove(ID).unwrap();
        cycle(&r.host, 12000, &routes, r.host.video_now());
        assert_eq!(r.status()["reason"], "route");
        assert!(r.messages.recv().await.unwrap().is_string);
        while r.status()["mode"] != "Rtp" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.charge(), 16000);
        r.host.gate.data_buffer.store(0, Ordering::Release);
        while r.status()["residual"] == true {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.charge(), 4000);
        let (pc, mut rx) = low.unwrap();
        light(&r.host, 290, false);
        assert_eq!(next_marker(&mut rx).await, 85);
        light(&r.host, 330, true);
        assert_eq!(next_marker(&mut rx).await, 84);
        assert_eq!(next_marker(&mut r.rtp).await, 84);
        assert_eq!(r.audio().await.wrapping_sub(a), 4800);
        opus(&mut rx).await;
        pc.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

async fn alongside_main(r: &mut Round) -> (RTCPeerConnection, VideoPackets, Value) {
    let (pc, mut rx) = connect_before_feedback(&r.host, &mut r.signals, "a", true, false).await;
    r.host.send_video(Main, main_idr(120, 12000));
    r.host.quality_feedback(12000, 12000, true, limits_for(12000)).await;
    r.host.send_video(Main, main_idr(150, 12000));
    assert_eq!(next_marker(&mut rx).await, 81);
    active(&r.host, "a", Main, 12000);
    assert_eq!(r.charge(), 14000);
    let ready = r.prepare().await;
    r.reply(ready.clone()).await;
    while r.status()["mode"] == "Preparing" {
        tokio::task::yield_now().await;
    }
    assert_eq!(r.status()["mode"], "Data");
    assert_eq!(r.charge(), 24000);
    (pc, rx, ready["epoch"].clone())
}

#[tokio::test]
async fn fhd_mixed_data_loss_and_video_channel_close_keep_opus_and_main() {
    tokio::time::timeout(TIMEOUT, async {
        let mut r = Round::new().await;
        // Não deixar o prazo de inatividade mascarar uma falha de fechamento.
        *r.host.gate.clock.lock().unwrap() = Some(Instant::now());
        let (pc, mut healthy, epoch) = alongside_main(&mut r).await;
        let a = r.audio().await;
        let b = opus(&mut healthy).await;
        let before = r.rtp.count();
        big(&r.host);
        let first = healthy.recv().await.unwrap().header.timestamp;
        // Filtrar um fragmento na aplicação, após o transporte SCTP real.
        // A remontagem JS e seus prazos são exercitados nos controles Node.
        let mut kept = None;
        let mut lost = false;
        for _ in 0..2 {
            let msg = r.messages.recv().await.unwrap();
            assert!(!msg.is_string);
            assert_eq!(&msg.data[6..10], 0u32.to_be_bytes());
            assert_eq!(&msg.data[20..22], 2u16.to_be_bytes());
            match u16::from_be_bytes(msg.data[18..20].try_into().unwrap()) {
                0 => kept = Some(msg),
                1 => lost = true,
                _ => panic!("índice inválido"),
            }
        }
        assert!(lost);
        assert_eq!(kept.unwrap().data.len(), 16384);
        delta(&r.host, 210);
        assert_eq!(next_marker(&mut healthy).await, 86);
        let orphan = r.messages.recv().await.unwrap();
        assert_eq!(orphan.data[1], 0);
        assert_eq!(&orphan.data[6..10], 1u32.to_be_bytes());
        // Simular o pedido do receptor para a cadeia incompleta, sem ACK.
        r.host.keyframes[0].store(false, Ordering::Release);
        r.reply(json!({"type":"need_idr","epoch":epoch})).await;
        while !r.host.keyframes[0].load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        delta(&r.host, 220);
        assert_eq!(next_marker(&mut healthy).await, 86);
        assert_eq!(r.audio().await.wrapping_sub(a), 960);
        assert_eq!(opus(&mut healthy).await.wrapping_sub(b), 960);
        let key = main_idr(240, 12000);
        let expected = key.data.clone();
        r.host.send_video(Main, key);
        assert_eq!(next_marker(&mut healthy).await, 81);
        let msg = r.messages.recv().await.unwrap();
        assert_eq!(msg.data[1], 1);
        assert_eq!(&msg.data[6..10], 2u32.to_be_bytes());
        assert_eq!(&msg.data[10..18], 240000u64.to_be_bytes());
        assert_eq!(&msg.data[26..], expected);
        assert!(r.status()["presentedSeq"].is_null());
        assert_eq!(r.rtp.count(), before);
        assert_eq!(r.charge(), 24000);
        r.video.close().await.unwrap();
        while r.status()["mode"] != "Rtp" {
            tokio::task::yield_now().await;
        }
        assert_eq!(r.pc.connection_state(), RTCPeerConnectionState::Connected);
        {
            // O reset SCTP pode preceder a baixa de buffered_amount. O retorno
            // Light não libera os 12 Mbit/s residentes antes da drenagem.
            let peers = r.host.lock();
            let lab = peers[ID].video.as_ref().unwrap().lab.snapshot(r.host.video_now());
            let expected = if lab["residual"] == true { 26000 } else { 14000 };
            assert_eq!(r.host.charged_kbps(&peers), expected);
        }
        light(&r.host, 260, false);
        delta(&r.host, 280);
        light(&r.host, 300, true);
        let low = r.rtp.recv().await.unwrap();
        assert_eq!(low.payload.last(), Some(&84));
        assert_eq!(low.header.timestamp.wrapping_sub(r.first), 18000);
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 7200);
        active(&r.host, ID, Light, 2000);
        active(&r.host, "a", Main, 12000);
        assert!(!r.host.start_fhd(ID).await);
        assert_eq!(r.audio().await.wrapping_sub(a), 1920);
        assert_eq!(opus(&mut healthy).await.wrapping_sub(b), 1920);
        r.host.remove(ID);
        while r.charge() != 12000 {
            tokio::task::yield_now().await;
        }
        pc.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_mixed_disconnect_keeps_resident_charge_and_other_writer() {
    tokio::time::timeout(TIMEOUT, async {
        let mut r = Round::new().await;
        let (pc, mut healthy, _) = alongside_main(&mut r).await;
        let audio = pulse(&r.host, &mut healthy).await;
        r.host.gate.data_hold.store(true, Ordering::Release);
        big(&r.host);
        r.host.gate.data_entered.notified().await;
        assert_eq!(r.messages.recv().await.unwrap().data.len(), 16384);
        let first = healthy.recv().await.unwrap().header.timestamp;
        r.host.remove(ID);
        assert_eq!(r.charge(), 24000);
        delta(&r.host, 220);
        assert_eq!(next_marker(&mut healthy).await, 86);
        assert_eq!(pulse(&r.host, &mut healthy).await.wrapping_sub(audio), 960);
        assert_eq!(r.charge(), 24000);
        r.host.gate.data_release.notify_one();
        while r.charge() != 12000 {
            tokio::task::yield_now().await;
        }
        delta(&r.host, 240);
        assert_eq!(healthy.recv().await.unwrap().header.timestamp.wrapping_sub(first), 3600);
        active(&r.host, "a", Main, 12000);
        assert_eq!(pulse(&r.host, &mut healthy).await.wrapping_sub(audio), 1920);
        pc.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_mixed_small_deficit_refuses_data_without_borrowing() {
    tokio::time::timeout(TIMEOUT, async {
        let mut r = Round::new().await;
        let (pc, mut rx) = connect_before_feedback(&r.host, &mut r.signals, "a", true, false).await;
        r.host.send_video(Main, main_idr(150, 17000));
        let q = r.host.quality_feedback(17000, 17000, true, limits_for(17000)).await;
        assert_eq!(q.ceilings, [17000, 2000]);
        for ms in [200, 300] {
            r.host.send_video(Main, main_idr(ms, 17000));
            light(&r.host, ms, true);
            assert_eq!(next_marker(&mut r.rtp).await, 84);
            assert_eq!(next_marker(&mut rx).await, 81);
            r.audio().await;
            opus(&mut rx).await;
            active(&r.host, "a", Main, 17000);
            active(&r.host, ID, Light, 2000);
            // Mesmo substituindo o Light, faltam exatamente 2.000 para 2 × 17.000.
            assert_eq!(r.charge(), 19000);
            assert!(!r.host.start_fhd(ID).await);
            assert_eq!(r.host.probe.lock().unwrap().owner(), None);
            assert!(r.messages.try_recv().is_err());
        }
        pc.close().await.unwrap();
        r.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fhd_mixed_full_room_refuses_data_without_borrowing() {
    tokio::time::timeout(TIMEOUT, async {
        let mut r = Round::new().await;
        let mut viewers = Vec::new();
        for id in ["a", "b"] {
            let (pc, rx) = connect_before_feedback(&r.host, &mut r.signals, id, true, false).await;
            viewers.push((id, pc, rx));
        }
        r.host.send_video(Main, main_idr(150, 15000));
        let q = r.host.quality_feedback(15000, 15000, true, limits_for(15000)).await;
        assert_eq!(q.ceilings, [15000, 2000]);
        for ms in [200, 300] {
            r.host.send_video(Main, main_idr(ms, 15000));
            light(&r.host, ms, true);
            assert_eq!(next_marker(&mut r.rtp).await, 84);
            r.audio().await;
            for (id, _, rx) in &mut viewers {
                assert_eq!(next_marker(rx).await, 81);
                opus(rx).await;
                active(&r.host, id, Main, 15000);
            }
            active(&r.host, ID, Light, 2000);
            assert_eq!(r.charge(), 32000);
            assert!(!r.host.start_fhd(ID).await);
            assert_eq!(r.host.probe.lock().unwrap().owner(), None);
            assert!(r.messages.try_recv().is_err());
        }
        for (_, pc, _) in viewers {
            pc.close().await.unwrap();
        }
        r.close().await;
    })
    .await
    .unwrap();
}
