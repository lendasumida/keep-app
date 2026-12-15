//! Bancada opcional. KEEP_WEB_TEST aponta para o checkout do player com as dependências instaladas.
//! KEEP_SAMPLE_MS=60000 pede três janelas de um minuto e verifica a cadência após cada transição.
//! KEEP_TEST_PHASES=pair executa apenas start, light e auto, sem a entrada limitada.
//! KEEP_TEST_RECOVERY_MS define a duração de loss e recovered (2000 a 120000 ms, padrão de 3000).
//! KEEP_TEST_FAULT_DRAIN_MS=0 dispensa a observação extra após falha com KEEP_TEST_TRACE=1.
//! KEEP_TEST_LOAD=1 completa os quadros com NAL de preenchimento para transmitir 12 e 2 Mbps.
//! KEEP_TEST_GOP=1 intercala deltas reais e recalcula a política de qualidade a cada segundo.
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

struct Pictures {
    units: Vec<Vec<u8>>,
    next: usize,
}

impl Pictures {
    fn new(boot: &Value, key: &str, deltas: &str, bytes: usize) -> Self {
        let decode = |row: &Value| payload(STANDARD.decode(row.as_str().unwrap()).unwrap(), bytes);
        let mut units = vec![decode(&boot[key])];
        for row in boot[deltas].as_array().unwrap() {
            let unit = decode(row);
            assert!(h264::nal_types(&unit).any(|n| n == 1));
            units.push(unit);
        }
        Self { units, next: 0 }
    }

    fn fill(&mut self, frame: &mut VideoFrame, request: &AtomicBool) {
        if request.swap(false, Ordering::AcqRel) {
            self.next = 0;
        }
        frame.keyframe = self.next == 0;
        frame.data.clone_from(&self.units[self.next]);
        self.next = (self.next + 1) % self.units.len();
    }
}

async fn route_details(host: &Host, name: &str) {
    let Some((pc, generation)) =
        host.lock().get(name).and_then(|peer| Some((peer.pc.clone()?, peer.generation)))
    else {
        return;
    };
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
        "EDGE-ICE {name} {:?}/{:?} mdns={mdns} same_port={same_port} generation={generation}",
        pair.local.typ, pair.remote.typ
    );
    if let Some(video) = host.lock().get(name).and_then(|peer| peer.video.as_ref()) {
        eprintln!("EDGE-VIDEO {name} {}", video.lab.snapshot(Instant::now()));
    }
}

pub(super) fn bench_scripts() -> std::path::PathBuf {
    std::env::var_os("KEEP_TEST_SCRIPTS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts"))
}

pub(super) async fn local_host(stun: bool) -> Result<(Arc<Host>, mpsc::UnboundedReceiver<Value>)> {
    let (tx, signals) = mpsc::unbounded_channel();
    let mut host = Host::new(
        Server::new("http://localhost:9")?,
        String::new(),
        String::new(),
        tx,
        Arc::default(),
    )?;
    Arc::get_mut(&mut host).unwrap().enable_adaptive_delivery();
    host.gate.probe.get_or_init(Default::default);
    host.ice.lock().await.put(Instant::now(), if stun { default_stun() } else { Vec::new() });
    Ok((host, signals))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "requer Edge, Node e KEEP_WEB_TEST com Playwright"]
async fn edge_adaptive_two_viewers() {
    let pair = std::env::var("KEEP_TEST_PHASES").as_deref() == Ok("pair");
    let route_only = !pair && std::env::var("KEEP_ROUTE_ONLY").as_deref() == Ok("1");
    let cold = !pair
        && std::env::var("KEEP_TEST_COLD").as_deref() == Ok("1")
        && std::env::var("KEEP_TEST_NET").as_deref() == Ok("1");
    let window_ms = |name, default| std::env::var(name).map_or(default, |s| s.parse().unwrap());
    let duration = window_ms("KEEP_SAMPLE_MS", 4000);
    let recovery = window_ms("KEEP_TEST_RECOVERY_MS", 3000);
    assert!((2000..=120000).contains(&duration) && (2000..=120000).contains(&recovery));
    let phases = [
        ("start", 1080, duration),
        ("light", 540, duration),
        ("auto", 1080, duration),
        ("loss", 540, recovery),
        ("recovered", 1080, recovery),
    ];
    let expected = if route_only {
        &phases[..1]
    } else if pair {
        &phases[..3]
    } else {
        &phases[..]
    };
    let mut node = Command::new("node")
        .arg(bench_scripts().join("keep-edge-route.cjs"))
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
    let mut big = Pictures::new(&boot, "big", "mainDeltas", 25000);
    let mut small = Pictures::new(&boot, "small", "lightDeltas", 8333);
    let moving = std::env::var("KEEP_TEST_GOP").as_deref() == Ok("1");
    if moving {
        assert_eq!((big.units.len(), small.units.len()), (30, 15));
    }
    eprintln!(
        "EDGE-LOAD bytes por IDR {} / {}, GOP {} / {}",
        big.units[0].len(),
        small.units[0].len(),
        big.units.len(),
        small.units.len()
    );
    assert!(h264::active_sps(&big.units[0], 1920, 1080).is_some());
    assert!(h264::active_sps(&small.units[0], 960, 540).is_some());

    let stun = std::env::var("KEEP_TEST_STUN").as_deref() == Ok("1");
    let (host, mut signals) = local_host(stun).await.unwrap();
    host.offer_to("A".into());
    host.offer_to("B".into());
    let generations = {
        let peers = host.lock();
        [peers["A"].generation, peers["B"].generation]
    };
    writeln!(wire, "{}", json!({"generations":generations})).unwrap();
    let mut tick = interval(Duration::from_nanos(16_666_667));
    let mut audio = interval(FRAME_DURATION);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    audio.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut frames = 0u64;
    let mut samples = vec![];
    let mut limited_join = false;
    let mut peak_charge = 0;
    let mut diagnostics = tokio::task::JoinSet::new();
    let mut last_source = None;
    let mut longest_source = Duration::ZERO;
    // Até 35 s para cada transição, uma observação extra de 30 s e folga para as leituras.
    let windows_ms = expected.iter().map(|(_, _, ms)| ms + 36_000).sum::<u64>()
        + if cold { duration + 36_000 } else { 0 };
    let end = tokio::time::sleep(Duration::from_millis((windows_ms + 40_000).max(550_000)));
    tokio::pin!(end);
    let success = loop {
        tokio::select! {
            _ = &mut end => break false,
            Some(signal) = signals.recv() => {
                writeln!(wire, "{signal}").unwrap();
            }
            reply = replies.recv() => {
                let Some(mut message) = reply else { break false };
                if let Some(name) = message["name"].as_str() {
                    host.handle_signal(name, message["data"].clone()).await;
                } else if message["done"] == true {
                    break true;
                } else {
                    // Somente contadores, dimensões e tipos ICE. Nenhum endereço ou SDP.
                    message["peakReservedKbps"] = json!(peak_charge);
                    eprintln!("EDGE {message}");
                    // Uma leitura de estatísticas não pode reter o relógio da fonte
                    // compartilhada. Não enfileirar outra enquanto a antiga estiver viva.
                    if message.get("status").is_some() {
                        if let Some(done)=diagnostics.try_join_next(){done.unwrap();}
                        if diagnostics.is_empty() {
                            let watch=host.clone();
                            diagnostics.spawn(async move {
                                let began=Instant::now();
                                for name in ["A","B"] {route_details(&watch,name).await;}
                                if began.elapsed()>=Duration::from_millis(30){
                                    eprintln!("EDGE-STATS elapsedMs={}",began.elapsed().as_millis());
                                }
                            });
                        }
                    }
                    if message.get("failure").is_some() { break false; }
                    if message.get("limitedJoin").is_some() {
                        limited_join = true;
                        assert!(message["initialFullFrames"].is_u64());
                        assert_eq!(message["limitedJoin"].as_array().unwrap().len(), 2);
                    }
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
                    first.data = big.units[0].clone();
                    host.send_video(Main, first);
                }
                if frames == 0 || (moving && frames.is_multiple_of(60)) {
                    let limits = PolicyLimits {
                        configured: 20000, common: 50000, light_rate: 2000, min_main_for_fps: 2000
                    };
                    let q = host.quality_feedback(12000, 12000, true, limits).await;
                    assert!(q.charged_kbps <= 50000);
                }
                peak_charge = peak_charge.max(host.charged_kbps(&host.lock()));
                assert!(peak_charge <= 50000, "reserva total {peak_charge} kbps");
                let at=Instant::now();
                if let Some(last)=last_source.replace(at){
                    let gap=at.saturating_duration_since(last);
                    longest_source=longest_source.max(gap);
                    if gap>Duration::from_millis(45){
                        eprintln!("EDGE-SOURCE frame={frames} gapMs={}",gap.as_millis());
                    }
                }
                frames += 1;
                let elapsed = Duration::from_nanos(frames * 16_666_667);
                let mut frame = main_idr(0, 12000);
                frame.time = elapsed;
                big.fill(&mut frame, &host.keyframes[Main.index()]);
                host.send_video(Main, frame);
                if frames.is_multiple_of(2) {
                    let mut frame = idr(0, 84);
                    small.fill(&mut frame, &host.keyframes[Light.index()]);
                    frame.time = elapsed;
                    frame.bitrate_kbps = 2000;
                    frame.light_generation = Some(host.light_generation.load(Ordering::Acquire));
                    host.send_video(Light, frame);
                }
            }
        }
    };
    diagnostics.shutdown().await;
    eprintln!("EDGE-SOURCE frames={frames} maxGapMs={}", longest_source.as_millis());
    let _ = writeln!(wire, "{}", json!({"finish":true}));
    drop(wire);
    host.close().await;
    let status = node.wait().unwrap();
    assert!(status.success() && success, "a bancada não completou a sequência");
    assert_eq!(limited_join, cold);
    assert_eq!(samples.len(), expected.len());
    for (sample, &(phase, height, measured)) in samples.iter().zip(expected) {
        assert_eq!(sample["phase"], phase);
        assert_eq!(sample["continuity"].as_array().unwrap().len(), 2);
        let results = &sample["results"];
        assert_eq!(results[0]["height"], 1080);
        assert_eq!(results[1]["height"], height);
        for row in results.as_array().unwrap() {
            let reference = sample["reference"] == true;
            assert!(
                valid_sample(row, measured)
                    || (reference && row["elapsed"].as_f64().unwrap() >= measured as f64),
                "amostra insuficiente {row}"
            );
        }
    }
}

fn valid_sample(row: &Value, duration: u64) -> bool {
    let minimum = if row["height"] == 1080 { 57.0 } else { 28.5 };
    row["elapsed"].as_f64().unwrap() >= duration as f64
        && (duration < 60000
            || (row["fps"].as_f64().unwrap() >= minimum
                && row["presentedFps"].as_f64().is_some_and(|rate| rate >= minimum)))
}

#[test]
fn edge_window_requires_both_viewers_to_complete_the_requested_duration() {
    let a = json!({"height":1080, "elapsed":60001, "fps":60, "presentedFps":59});
    let mut b = json!({"height":540, "elapsed":59999, "fps":10});
    assert!(valid_sample(&a, 60000));
    assert!(!valid_sample(&b, 60000));
    b["fps"] = json!(30);
    assert!(!valid_sample(&b, 60000));
    b["elapsed"] = json!(60000);
    assert!(!valid_sample(&b, 60000));
    b["presentedFps"] = json!(27);
    assert!(!valid_sample(&b, 60000));
    b["presentedFps"] = json!(28.5);
    assert!(valid_sample(&b, 60000));
    b["fps"] = json!(28);
    assert!(!valid_sample(&b, 60000));
    assert!(valid_sample(&b, 3000));
}
