use super::*;
use crate::session::vps_video_queue;
use tokio::time::{sleep, timeout};

#[test]
fn whip_asks_for_repair_on_new_video_loss_even_without_a_pli() {
    use webrtc::rtcp::reception_report::ReceptionReport;

    let wanted = Arc::new(AtomicBool::new(false));
    let reports = Mutex::new(Reports::default());
    let report = |video, sequence, total_lost| {
        let rr = ReceiverReport {
            reports: vec![ReceptionReport {
                ssrc: if video { 1 } else { 2 },
                last_sequence_number: sequence,
                total_lost,
                ..Default::default()
            }],
            ..Default::default()
        };
        let target = FeedbackTarget::whip(video, &wanted);
        handle_feedback(&[Box::new(rr)], &reports, target.as_ref(), None);
        wanted.swap(false, Ordering::AcqRel)
    };
    assert!(!report(true, 100, 5));
    assert!(!report(false, 100, 0));
    assert!(!report(false, 200, 2));
    assert!(report(true, 1_100, 6), "mesmo quando a fração arredonda para zero");
    assert!(!report(true, 1_100, 6));
    assert!(!report(true, 1_200, 6));
    assert!(!report(true, 1_300, 5));
    assert!(!report(true, 10, 42), "reinício do contador");
}

#[tokio::test]
async fn whip_does_not_count_an_unbound_write_as_a_delivered_idr() {
    let wanted = Arc::new(AtomicBool::new(false));
    let (_, mut media) = WhipMedia::prepare(wanted.clone()).unwrap();
    let (tx, rx) = mpsc::channel(1);
    media.publish(rx, mpsc::channel(1).1, None, Arc::default());
    tx.send(main_idr(0, 15_000)).await.unwrap();
    drop(tx);
    for task in media.tasks.0.drain(..) {
        timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
    }
    assert!(wanted.load(Ordering::Acquire), "nenhum pacote saiu, ainda falta um IDR");
}

async fn negotiate(sender: &RTCPeerConnection, receiver: &RTCPeerConnection) -> Result<()> {
    let offer = sender.create_offer(None).await?;
    let mut gathered = sender.gathering_complete_promise().await;
    sender.set_local_description(offer).await?;
    gathered.recv().await;
    receiver.set_remote_description(sender.local_description().await.unwrap()).await?;
    let answer = receiver.create_answer(None).await?;
    let mut gathered = receiver.gathering_complete_promise().await;
    receiver.set_local_description(answer).await?;
    gathered.recv().await;
    sender.set_remote_description(receiver.local_description().await.unwrap()).await?;
    while sender.connection_state() != RTCPeerConnectionState::Connected
        || receiver.connection_state() != RTCPeerConnectionState::Connected
    {
        sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}

// Duas pontas WebRTC locais, sem sala, captura ou sinalização externa.
struct LocalWhip {
    media: WhipMedia,
    sender: RTCPeerConnection,
    receiver: RTCPeerConnection,
    gate: Arc<Gate>,
    received: mpsc::UnboundedReceiver<Packet>,
}

impl LocalWhip {
    async fn start(wanted: Arc<AtomicBool>, rx: mpsc::Receiver<VideoFrame>) -> Result<Self> {
        let (_, mut media) = WhipMedia::prepare(wanted)?;
        let (engine, registry) = media_engine(&h264_capability_for(H264_FMTP))?;
        let (registry, gate) = install(registry);
        gate.video.store(true, Ordering::Release);
        gate.marker_only.store(true, Ordering::Release);
        let api = APIBuilder::new()
            .with_media_engine(engine)
            .with_interceptor_registry(registry)
            .with_setting_engine(browser_test::local_settings())
            .build();
        let sender = api.new_peer_connection(Default::default()).await?;
        let receiver = api.new_peer_connection(Default::default()).await?;
        let (packets, received) = mpsc::unbounded_channel();
        receiver.on_track(Box::new(move |track, _, _| {
            let packets = packets.clone();
            Box::pin(async move {
                while let Ok((packet, _)) = track.read_rtp().await {
                    if packets.send(packet).is_err() {
                        break;
                    }
                }
            })
        }));
        media.attach(&sender).await?;
        negotiate(&sender, &receiver).await?;
        media.publish(rx, mpsc::channel(1).1, None, Arc::default());
        Ok(Self { media, sender, receiver, gate, received })
    }

    async fn close(self) -> Result<()> {
        drop(self.media);
        self.sender.close().await?;
        self.receiver.close().await?;
        Ok(())
    }
}

fn delta(i: u64) -> VideoFrame {
    let mut frame = main_idr(i * 1_000 / 60, 15_000);
    frame.keyframe = false;
    frame.data = vec![0, 0, 1, 0x41, (i % 127 + 1) as u8];
    frame
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whip_does_not_leave_a_whole_idr_gap_after_a_failed_packet() {
    timeout(Duration::from_secs(10), async {
        let (mut enqueue, rx) = vps_video_queue(Arc::default());
        let mut session = LocalWhip::start(Arc::default(), rx).await?;
        assert!(enqueue(main_idr(0, 15_000)));
        let last = loop {
            let packet = session.received.recv().await.unwrap();
            if packet.header.marker {
                break packet.header.sequence_number;
            }
        };
        // Falha no primeiro pacote do IDR. Os pacotes nem tentados não
        // devem aparecer como perdas nem provocar uma onda de NACKs.
        session.gate.fail.store(true, Ordering::Release);
        let mut broken = main_idr(16, 15_000);
        broken.data.resize(60_000, 0x55);
        assert!(enqueue(broken));
        timeout(Duration::from_millis(750), async {
            while !session.media.keyframe.swap(false, Ordering::AcqRel) {
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("sem pedido após erro de escrita");
        session.gate.fail.store(false, Ordering::Release);
        assert!(enqueue(delta(2)));
        assert!(enqueue(invalid_main_idr(50, 15_000)));
        assert!(enqueue(delta(4)));
        assert!(enqueue(main_idr(83, 15_000)));
        let next = session.received.recv().await.unwrap();
        assert_eq!(next.payload[0] & 31, 24, "retomar apenas em SPS/PPS e IDR válidos");
        assert_eq!(next.header.sequence_number.wrapping_sub(last), 2);
        session.close().await
    })
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whip_finishes_a_slow_idr_and_refreshes_even_without_new_frames() {
    timeout(Duration::from_secs(12), async {
        let (mut enqueue, rx) = vps_video_queue(Arc::default());
        let mut session = LocalWhip::start(Arc::default(), rx).await?;
        let LocalWhip { media, gate, received, .. } = &mut session;
        gate.armed.store(true, Ordering::Release);
        let mut idr = main_idr(0, 15_000);
        idr.data.resize(180_000, 0x55);
        assert!(enqueue(idr));
        let start = received.recv().await.unwrap();
        assert_eq!(start.payload[0] & 31, 24, "SPS/PPS antes da imagem");
        gate.entered.notified().await;
        // Em 150 ms a 60 fps chegam nove quadros que dependem desse IDR.
        for i in 1..=9 {
            assert!(enqueue(delta(i)), "perdeu o quadro {i} enquanto o IDR saía");
        }
        // Bloquear só o último fragmento. O prazo da renovação deve começar depois dele.
        sleep(Duration::from_millis(250)).await;
        let released = Instant::now();
        gate.release.notify_one();
        let mut sequence = start.header.sequence_number;
        let mut bytes = 0;
        let tail = loop {
            let packet = received.recv().await.unwrap();
            sequence = sequence.wrapping_add(1);
            assert_eq!(packet.header.sequence_number, sequence);
            assert_eq!(packet.header.timestamp, start.header.timestamp);
            assert_eq!(packet.payload[0] & 31, 28);
            bytes += packet.payload.len() - 2;
            if packet.header.marker {
                assert_ne!(packet.payload[1] & 0x40, 0);
                break packet;
            }
        };
        assert_eq!(bytes, 180_000 - 39);
        // abs-send-time é a única extensão negociada. Tem 18 bits fracionários
        // e dá a volta a cada 64 s. A marca é anterior ao bloqueio no interceptor.
        let stamp = |p: &Packet| {
            let data = &p.header.extensions[0].payload;
            u32::from_be_bytes([0, data[0], data[1], data[2]])
        };
        let ticks = stamp(&tail).wrapping_sub(stamp(&start)) & 0xFF_FFFF;
        let elapsed_ms = f64::from(ticks) * 1_000.0 / 262_144.0;
        eprintln!("IDR de 180 kB no loopback: {elapsed_ms:.1} ms entre o primeiro e o último RTP");
        assert!(elapsed_ms >= 20.0, "todos os fragmentos saíram de uma vez");
        for i in 1..=9 {
            let next = received.recv().await.unwrap();
            assert_eq!(
                next.header.timestamp.wrapping_sub(start.header.timestamp),
                i * 1_000 / 60 * 90
            );
            assert_eq!(next.payload[..], [0x41, i as u8 + 1]);
        }
        timeout(Duration::from_secs(2), async {
            while !media.keyframe.load(Ordering::Acquire) {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a tela parou e não houve pedido após 1 s");
        assert!(released.elapsed() >= Duration::from_secs(1), "ainda não passou 1 s do fim do IDR");
        session.close().await
    })
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "bancada de cadência com relógio real, executar isoladamente"]
async fn whip_15mbps_60fps() {
    timeout(Duration::from_secs(20), async {
        let (mut enqueue, rx) = vps_video_queue(Arc::default());
        let mut session = LocalWhip::start(Arc::default(), rx).await?;
        let start = tokio::time::Instant::now();
        let mut peak = 0;
        let mut refused = 0;
        let mut sent = 0;
        let mut last = None::<u16>;
        let mut fragments = 0;
        let mut observe = |p: Packet| {
            if let Some(seq) = last {
                assert_eq!(p.header.sequence_number, seq.wrapping_add(1), "lacuna RTP");
            }
            last = Some(p.header.sequence_number);
            fragments += 1;
            u64::from(p.header.marker)
        };
        // Por segundo, 400 kB de IDR + 59 x 25 kB de diferenças = 15 Mbit.
        const N: u64 = 360;
        for i in 0..N {
            tokio::time::sleep_until(start + Duration::from_micros(i * 1_000_000 / 60)).await;
            let mut frame = if i % 60 == 0 { main_idr(i * 1_000 / 60, 15_000) } else { delta(i) };
            frame.data.resize(if frame.keyframe { 400_000 } else { 25_000 }, 0x55);
            if !enqueue(frame) {
                refused += 1;
            }
            while let Ok(p) = session.received.try_recv() {
                sent += observe(p);
            }
            peak = peak.max(i + 1 - sent);
        }
        while sent < N - refused {
            let Some(p) = session.received.recv().await else { break };
            sent += observe(p);
        }
        eprintln!(
            "VPS 15 Mbps/60 fps: {sent}/{N} marcadores em {:?}, {fragments} pacotes, pico de {peak} pendentes, {refused} recusas",
            start.elapsed()
        );
        session.close().await?;
        assert_eq!(refused, 0);
        assert_eq!(sent, N);
        Ok::<_, anyhow::Error>(())
    }).await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "usa o encoder de hardware com padrão sintético Full HD no Windows"]
async fn whip_hardware_round_trip() {
    use crate::{
        config::Resolution,
        video::{
            pipeline::{VideoPipeline, VideoSettings},
            sources::SourceId,
        },
    };
    use webrtc::rtp::{codecs::h264::H264Packet, packetizer::Depacketizer};

    timeout(Duration::from_secs(20), async {
        let (sink, rx) = vps_video_queue(Arc::default());
        let video = VideoPipeline::start(
            VideoSettings {
                resolution: Resolution::P1080,
                fps: 60,
                monitor_capture: Default::default(),
                stretch: false,
                force_software: false,
            },
            SourceId::FhdPattern,
            15_000,
            sink,
        )?;
        let mut session = LocalWhip::start(video.control.keyframe_wanted.clone(), rx).await?;
        let mut depacketizer = H264Packet::default();
        let mut data = Vec::new();
        let mut keys = Vec::new();
        let mut count = 0;
        let mut last = None::<u16>;
        let mut image = Vec::new();
        let start = Instant::now();
        while count < 300 {
            let packet = session.received.recv().await.unwrap();
            if let Some(seq) = last {
                assert_eq!(packet.header.sequence_number, seq.wrapping_add(1));
            }
            last = Some(packet.header.sequence_number);
            image.extend_from_slice(&depacketizer.depacketize(&packet.payload)?);
            if packet.header.marker {
                if h264::is_keyframe(&image) {
                    assert!(h264::active_sps(&image, 1920, 1080).is_some());
                    keys.push(count);
                }
                data.append(&mut image);
                count += 1;
                if count == 35 {
                    // Simular o pedido explícito do MediaMTX antes da renovação periódica.
                    let pli =
                        PictureLossIndication { sender_ssrc: 1, media_ssrc: packet.header.ssrc };
                    session.receiver.write_rtcp(&[Box::new(pli)]).await?;
                }
            }
        }
        let status = video.control.status();
        eprintln!(
            "VPS {}: {count} quadros em {:?}, IDR em {keys:?}, descartes={}",
            status.encoder,
            start.elapsed(),
            status.dropped_frames
        );
        drop(video);
        session.close().await?;
        assert!(status.hardware && status.failure.is_none());
        assert_eq!(status.dropped_frames, 0);
        assert_eq!(keys[0], 0);
        assert!((35..50).contains(&keys[1]), "o PLI não antecipou o próximo IDR");
        assert!(keys.len() >= 5);
        if let Some(path) = std::env::var_os("KEEP_TEST_WHIP_H264") {
            std::fs::write(path, data)?;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .unwrap()
    .unwrap();
}
