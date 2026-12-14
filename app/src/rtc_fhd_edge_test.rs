//! Bancada opcional. KEEP_WEB_TEST aponta para o checkout do player com as dependências instaladas.
//! KEEP_SAMPLE_MS=60000 pede três janelas de um minuto e verifica a cadência após cada transição.
//! KEEP_TEST_LOAD=1 completa os quadros com NAL de preenchimento para transmitir 12 e 2 Mbps.
use super::*;
use VideoProfile::{Light, Main};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
use tokio::time::{MissedTickBehavior, interval, timeout};
use webrtc::stats::StatsReportType;

fn payload(mut frame: Vec<u8>, bytes: usize) -> Vec<u8> {
    if std::env::var("KEEP_TEST_LOAD").as_deref() == Ok("1") && frame.len() + 6 <= bytes {
        frame.extend_from_slice(&[0, 0, 0, 1, 12]);
        frame.resize(bytes - 1, 0xff);
        frame.push(0x80);
    }
    frame
}

async fn route_details(host: &Host, name: &str) {
    let Some(pc) = host.lock().get(name).and_then(|peer| peer.pc.clone()) else { return };
    let Some(pair) = pc.dtls_transport().ice_transport().get_selected_candidate_pair().await else {
        return;
    };
    let mut mdns = 0;
    let mut same_port = 0;
    for row in pc.get_stats().await.reports.values() {
        if let StatsReportType::RemoteCandidate(c) = row
            && c.ip.ends_with(".local")
        {
            mdns += 1;
            same_port += usize::from(c.port == pair.remote.port);
        }
    }
    eprintln!(
        "EDGE-ICE {name} {:?}/{:?} mdns={mdns} same_port={same_port}",
        pair.local.typ, pair.remote.typ
    );
    if let Some(video) = host.lock().get(name).and_then(|peer| peer.video.as_ref()) {
        eprintln!("EDGE-VIDEO {name} {}", video.lab.snapshot(Instant::now()));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "requer Edge, Node e KEEP_WEB_TEST com Playwright"]
async fn edge_adaptive_two_viewers() {
    let mut node = Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/keep-edge-route.cjs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut wire = node.stdin.take().unwrap();
    let pipe = node.stdout.take().unwrap();
    let (tx, mut replies) = mpsc::unbounded_channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(std::result::Result::ok) {
            if let Ok(message) = serde_json::from_str(&line)
                && tx.send(message).is_err()
            {
                break;
            }
        }
    });
    let boot = timeout(Duration::from_secs(30), replies.recv()).await.unwrap().unwrap();
    assert_eq!(boot["boot"], true, "falha no Edge {:?}", boot["failure"]);
    let big = payload(STANDARD.decode(boot["big"].as_str().unwrap()).unwrap(), 25000);
    let small = payload(STANDARD.decode(boot["small"].as_str().unwrap()).unwrap(), 8333);
    eprintln!("EDGE-LOAD bytes por quadro {} / {}", big.len(), small.len());
    assert!(h264::active_sps(&big, 1920, 1080).is_some());
    assert!(h264::active_sps(&small, 960, 540).is_some());

    let (tx, mut signals) = mpsc::unbounded_channel();
    let mut host = Host::new(
        Server::new("http://localhost:9").unwrap(),
        String::new(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    Arc::get_mut(&mut host).unwrap().enable_adaptive_delivery();
    host.gate.probe.get_or_init(Default::default);
    let stun = std::env::var("KEEP_TEST_STUN").as_deref() == Ok("1");
    host.ice.lock().await.put(Instant::now(), if stun { default_stun() } else { Vec::new() });
    host.offer_to("A".into());
    host.offer_to("B".into());
    let mut tick = interval(Duration::from_nanos(16_666_667));
    let mut audio = interval(FRAME_DURATION);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    audio.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut frames = 0u64;
    let mut samples = vec![];
    let end = tokio::time::sleep(Duration::from_secs(550));
    tokio::pin!(end);
    let success = loop {
        tokio::select! {
            _ = &mut end => break false,
            Some(signal) = signals.recv() => {
                writeln!(wire, "{signal}").unwrap();
            }
            reply = replies.recv() => {
                let Some(message) = reply else { break false };
                if let Some(name) = message["name"].as_str() {
                    host.handle_signal(name, message["data"].clone()).await;
                } else if message["done"] == true {
                    break true;
                } else {
                    // Somente contadores, dimensões e tipos ICE. Nenhum endereço ou SDP.
                    eprintln!("EDGE {message}");
                    if message.get("status").is_some() {
                        for name in ["A", "B"] {
                            route_details(&host, name).await;
                        }
                    }
                    if message.get("failure").is_some() { break false; }
                    if message.get("results").is_some() { samples.push(message); }
                }
            }
            _ = audio.tick(), if frames > 0 => {
                // Silêncio Opus de 20 ms.
                host.send_audio(vec![0xf8, 0xff, 0xfe], FRAME_DURATION).await;
            }
            _ = tick.tick() => {
                if frames == 0 {
                    if host.connected() != 2 { continue; }
                    let mut first = main_idr(0, 12000);
                    first.data = big.clone();
                    host.send_video(Main, first);
                    let limits = PolicyLimits {
                        configured: 20000, common: 50000, light_rate: 2000, min_main_for_fps: 2000
                    };
                    host.quality_feedback(12000, 12000, true, limits).await;
                }
                frames += 1;
                let elapsed = Duration::from_nanos(frames * 16_666_667);
                let mut frame = main_idr(0, 12000);
                frame.time = elapsed;
                frame.data = big.clone();
                host.send_video(Main, frame);
                if frames.is_multiple_of(2) {
                    let mut frame = idr(0, 84);
                    frame.data = small.clone();
                    frame.time = elapsed;
                    frame.bitrate_kbps = 2000;
                    frame.light_generation = Some(host.light_generation.load(Ordering::Acquire));
                    host.send_video(Light, frame);
                }
            }
        }
    };
    let _ = writeln!(wire, "{}", json!({"finish":true}));
    drop(wire);
    host.close().await;
    let status = node.wait().unwrap();
    assert!(status.success() && success, "a bancada não completou a sequência");
    let route_only = std::env::var("KEEP_ROUTE_ONLY").as_deref() == Ok("1");
    assert_eq!(samples.len(), if route_only { 1 } else { 5 });
    let duration = std::env::var("KEEP_SAMPLE_MS").map(|s| s.parse().unwrap()).unwrap_or(4000);
    for (index, (sample, height)) in samples.iter().zip([1080, 540, 1080, 540, 1080]).enumerate() {
        let results = &sample["results"];
        assert_eq!(results[0]["height"], 1080);
        assert_eq!(results[1]["height"], height);
        for row in results.as_array().unwrap() {
            assert!(
                valid_sample(row, if index < 3 { duration } else { 3000 }),
                "amostra insuficiente {row}"
            );
        }
    }
}

fn valid_sample(row: &Value, duration: u64) -> bool {
    let minimum = if row["height"] == 1080 { 57.0 } else { 28.5 };
    row["elapsed"].as_u64().unwrap() >= duration
        && (duration < 60000 || row["fps"].as_f64().unwrap() >= minimum)
}

#[test]
fn edge_window_requires_both_viewers_to_complete_the_requested_duration() {
    let a = json!({"height":1080, "elapsed":60001, "fps":60});
    let mut b = json!({"height":540, "elapsed":59999, "fps":10});
    assert!(valid_sample(&a, 60000));
    assert!(!valid_sample(&b, 60000));
    b["fps"] = json!(30);
    assert!(!valid_sample(&b, 60000));
    b["elapsed"] = json!(60000);
    assert!(valid_sample(&b, 60000));
    b["fps"] = json!(28);
    assert!(!valid_sample(&b, 60000));
    assert!(valid_sample(&b, 3000));
}
