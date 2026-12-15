//! Bancada opcional. KEEP_WEB_TEST aponta para o checkout do player com as dependências instaladas.
//! KEEP_SAMPLE_MS=60000 pede três janelas de um minuto e verifica a cadência após cada transição.
//! KEEP_TEST_PHASES=pair executa apenas start, light e auto, sem a entrada limitada.
//! KEEP_TEST_RECOVERY_MS define a duração de loss e recovered (2000 a 120000 ms, padrão de 3000).
//! KEEP_TEST_FAULT_DRAIN_MS=0 dispensa a observação extra após falha com KEEP_TEST_TRACE=1.
//! KEEP_TEST_LOAD=1 completa os quadros com NAL de preenchimento para transmitir 12 e 2 Mbps.
//! KEEP_TEST_GOP=1 intercala deltas reais e recalcula a política de qualidade a cada segundo.
//! Com KEEP_TEST_LOAD=1, KEEP_TEST_MAIN_KBPS=4320..20000 e KEEP_TEST_LIGHT_KBPS=1500 ou 2000
//! definem a carga. KEEP_TEST_MAIN_RAMP=1 sobe de 4320 até a taxa principal a cada segundo.
//! KEEP_TEST_AUDIO_PILOT=1 substitui o silêncio por Opus sintético no teste local, com ambos os receptores mudos.
#[path = "rtc_fhd_edge_audio.rs"]
mod edge_audio;

use super::*;
use VideoProfile::{Light, Main};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
use tokio::time::{MissedTickBehavior, interval, timeout};
use webrtc::stats::StatsReportType;

// Contadores do processo de teste isolado, incluindo os dois receptores.
// Nenhum endereço, identificador de candidato ou pacote é persistido.
pub(super) struct HostWindow(Instant, webrtc::ice::keep_wire::Snapshot);

impl HostWindow {
    pub(super) fn begin() -> Self {
        Self(Instant::now(), webrtc::ice::keep_wire::snapshot())
    }

    pub(super) fn finish(self) -> Value {
        let after = webrtc::ice::keep_wire::snapshot();
        json!({ "elapsedUs": self.0.elapsed().as_micros(), "before": self.1, "after": after })
    }
}

struct BenchRates {
    main: u32,
    configured: u32,
    light: u32,
    custom: bool,
    ramp: Option<crate::bitrate::Controller>,
    bytes: u64,
    credit: i64,
}

impl BenchRates {
    fn parse(
        [main, light, ramp]: [Option<&str>; 3],
        load: bool,
        configured: Option<&str>,
    ) -> std::result::Result<Self, &'static str> {
        if !matches!(ramp, None | Some("0" | "1")) {
            return Err("KEEP_TEST_MAIN_RAMP deve ser 0 ou 1");
        }
        let custom = main.is_some() || light.is_some() || ramp == Some("1");
        if custom && !load {
            return Err("as taxas de teste exigem KEEP_TEST_LOAD=1");
        }
        let ceiling = main
            .unwrap_or("12000")
            .parse::<u32>()
            .ok()
            .filter(|v| (4320..=20000).contains(v))
            .ok_or("KEEP_TEST_MAIN_KBPS deve estar entre 4320 e 20000")?;
        // Separate the stream produced now from the peak reserved for a
        // future rate increase. Preserve the original 20 Mbps control.
        let configured = configured
            .unwrap_or("20000")
            .parse::<u32>()
            .ok()
            .filter(|v| (ceiling..=20000).contains(v))
            .ok_or("KEEP_TEST_CONFIGURED_KBPS abaixo da taxa gerada ou acima de 20000")?;
        let light = match light.unwrap_or("2000") {
            "1500" => 1500,
            "2000" => 2000,
            _ => return Err("KEEP_TEST_LIGHT_KBPS deve ser 1500 ou 2000"),
        };
        let mut rates = Self {
            main: ceiling,
            configured,
            light,
            custom,
            ramp: (ramp == Some("1")).then(|| crate::bitrate::Controller::new(ceiling)),
            bytes: 0,
            credit: 0,
        };
        rates.advance();
        Ok(rates)
    }

    fn advance(&mut self) {
        self.bytes = 0;
        if let Some(controller) = &mut self.ramp {
            // Rampa determinística do emissor em rede saudável, independente do limite em B.
            self.main = controller.update(Default::default());
        }
    }

    fn pad_main(&mut self, data: &mut Vec<u8>) {
        // Saldo em sexagésimos de byte. O IDR natural pode consumir parte
        // da cota dos deltas seguintes. Nunca truncar uma imagem H.264.
        self.credit += i64::from(self.main) * 125;
        pad(data, (self.credit.max(0) / 60) as usize);
        self.credit -= data.len() as i64 * 60;
        self.bytes += data.len() as u64;
    }

    fn offer(&self, elapsed: Duration) -> u32 {
        if self.custom {
            (self.bytes * 8 / elapsed.as_millis().max(1) as u64).min(u64::from(self.main)) as u32
        } else {
            self.main
        }
    }
}

fn pad(frame: &mut Vec<u8>, bytes: usize) {
    if frame.len() + 6 <= bytes {
        frame.extend_from_slice(&[0, 0, 0, 1, 12]);
        frame.resize(bytes - 1, 0xff);
        frame.push(0x80);
    }
}

struct Pictures {
    units: Vec<Vec<u8>>,
    next: usize,
}

impl Pictures {
    fn new(boot: &Value, key: &str, deltas: &str, bytes: usize) -> Self {
        let decode = |row: &Value| {
            let mut data = STANDARD.decode(row.as_str().unwrap()).unwrap();
            pad(&mut data, bytes);
            data
        };
        let mut units = vec![decode(&boot[key])];
        for row in boot[deltas].as_array().unwrap() {
            let unit = decode(row);
            assert!(h264::nal_types(&unit).any(|n| n == 1));
            units.push(unit);
        }
        Self { units, next: 0 }
    }

    fn fill(&mut self, frame: &mut VideoFrame, requested: bool) {
        if requested {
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
    let load = std::env::var("KEEP_TEST_LOAD").as_deref() == Ok("1");
    let params =
        ["KEEP_TEST_MAIN_KBPS", "KEEP_TEST_LIGHT_KBPS", "KEEP_TEST_MAIN_RAMP"].map(|name| {
            std::env::var_os(name)
                .map(|value| value.into_string().unwrap_or_else(|_| panic!("{name} inválida")))
        });
    let configured = std::env::var_os("KEEP_TEST_CONFIGURED_KBPS")
        .map(|value| value.into_string().expect("KEEP_TEST_CONFIGURED_KBPS inválida"));
    let mut rates =
        BenchRates::parse(params.each_ref().map(Option::as_deref), load, configured.as_deref())
            .unwrap();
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
    let stun = std::env::var("KEEP_TEST_STUN").as_deref() == Ok("1");
    let requested = std::env::var_os("KEEP_TEST_AUDIO_PILOT")
        .map(|value| value.into_string().expect("KEEP_TEST_AUDIO_PILOT inválida"));
    let mut pilot = edge_audio::Pilot::source(requested.as_deref(), stun).unwrap();
    let mut node = Command::new("node")
        .arg(bench_scripts().join("keep-edge-route.cjs"))
        .env("KEEP_TEST_MAIN_KBPS", rates.main.to_string())
        .env("KEEP_TEST_LIGHT_KBPS", rates.light.to_string())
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
    if pilot.is_some() {
        assert_eq!(boot["audioPilot"], "internal-opus", "observador de áudio ausente");
    }
    let fixed = load && !rates.custom;
    let mut big = Pictures::new(&boot, "big", "mainDeltas", if fixed { 25000 } else { 0 });
    let mut light_gate = crate::video::pipeline::KeyframeGate::default();
    let mut main_gate = crate::video::pipeline::KeyframeGate::default();
    let mut small = Pictures::new(&boot, "small", "lightDeltas", if fixed { 8333 } else { 0 });
    if rates.custom {
        assert!(
            big.units.iter().map(Vec::len).sum::<usize>() * 60
                <= rates.main as usize * 125 * big.units.len(),
            "o GOP original excede a taxa inicial"
        );
        // O RTP omite as NALs de preenchimento isoladas. Conferir o SEI
        // colocado antes da imagem pelo gerador JS (arredondamento de 1 B).
        let light_bytes = rates.light as usize * 125 / 30;
        assert!(
            small.units.iter().all(|u| u.len().abs_diff(light_bytes) <= 1),
            "carga RTP incompatível com a taxa leve"
        );
    }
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

    let (host, mut signals) = local_host(stun).await.unwrap();
    host.gate.video_clock.store(true, Ordering::Release);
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
    let mut last_feedback = Instant::now();
    let mut samples = vec![];
    let mut traffic = None;
    let mut phase_traffic = None;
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
                } else if let Some(phase) = message["wirePhase"].as_str() {
                    assert!(phase_traffic.is_none() && traffic.is_none());
                    phase_traffic = Some((phase.to_owned(), HostWindow::begin()));
                } else if let Some(phase) = message["wireStart"].as_str() {
                    assert!(traffic.is_none());
                    traffic = Some((phase.to_owned(), HostWindow::begin()));
                } else {
                    let completed = message.get("results").is_some() || message.get("limitedJoin").is_some();
                    if completed || message["incomplete"] == true {
                        let (phase, window) = phase_traffic.take().expect("sem início da fase de tráfego");
                        assert_eq!(message["phase"], phase);
                        message["phaseWire"] = window.finish();
                        if completed {
                            let (phase, window) = traffic.take().expect("sem início da janela de tráfego");
                            assert_eq!(message["phase"], phase);
                            message["hostWire"] = window.finish();
                        }
                    }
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
                let packet = match &mut pilot {
                    Some(source) => source.packet().unwrap(),
                    None => vec![0xf8, 0xff, 0xfe], // Silêncio Opus de 20 ms.
                };
                host.send_audio(packet, FRAME_DURATION).await;
            }
            _ = tick.tick() => {
                if frames == 0 {
                    if host.connected() != 2 { continue; }
                    let mut first = main_idr(0, rates.main);
                    first.data = big.units[0].clone();
                    if rates.custom {pad(&mut first.data, rates.main as usize * 125 / 60);}
                    host.send_video(Main, first);
                }
                if frames == 0 || ((moving || rates.custom) && frames.is_multiple_of(60)) {
                    let limits = PolicyLimits {
                        configured: rates.configured, common: 50000, light_rate: rates.light, min_main_for_fps: 2000
                    };
                    let now = Instant::now();
                    let offer = rates.offer(now - last_feedback);
                    last_feedback = now;
                    let q = host.quality_feedback(rates.main, offer, true, limits).await;
                    assert!(q.charged_kbps <= 50000);
                    if rates.custom && frames > 0 {
                        eprintln!("EDGE-RATE frame={frames} main={} light={} offer={offer} bytes={}", rates.main, rates.light, rates.bytes);
                        rates.advance();
                    }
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
                let mut frame = main_idr(0, rates.main);
                frame.time = elapsed;
                big.fill(&mut frame, main_gate.take(Instant::now(), &host.keyframes[Main.index()]));
                if rates.custom {rates.pad_main(&mut frame.data);}
                host.send_video(Main, frame);
                if frames.is_multiple_of(2) {
                    let mut frame = idr(0, 84);
                    let generation = host.light_generation.load(Ordering::Acquire);
                    let requested = light_gate.take_light(
                        Instant::now(), &host.keyframes[Light.index()], &host.light_repair, generation,
                    );
                    small.fill(&mut frame, requested);
                    frame.time = elapsed;
                    frame.bitrate_kbps = rates.light;
                    if rates.custom {frame.encoder_format.as_mut().unwrap().bitrate_kbps = rates.light;}
                    frame.light_generation = Some(generation);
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
                    || (reference
                        && row["elapsed"].as_f64().is_some_and(|ms| ms >= measured as f64)),
                "amostra insuficiente {row}"
            );
        }
    }
}

fn valid_sample(row: &Value, duration: u64) -> bool {
    let minimum = if row["height"] == 1080 { 57.0 } else { 28.5 };
    row["elapsed"].as_f64().is_some_and(|ms| ms >= duration as f64)
        && (duration < 60000
            || (row["fps"].as_f64().is_some_and(|rate| rate >= minimum)
                && row["presentedFps"].as_f64().is_some_and(|rate| rate >= minimum)))
}

#[test]
fn edge_rates_preserve_the_original_load_and_reject_invalid_profiles() {
    let legacy = BenchRates::parse([None; 3], false, None).unwrap();
    assert_eq!((legacy.main, legacy.light, legacy.custom), (12000, 2000, false));
    for invalid in [
        [Some("4319"), None, None],
        [Some("20001"), None, None],
        [Some(""), None, None],
        [None, Some("1750"), None],
        [None, None, Some("true")],
    ] {
        assert!(BenchRates::parse(invalid, true, None).is_err());
    }
    assert!(BenchRates::parse([Some("4320"), None, None], false, None).is_err());
}

#[test]
fn edge_rates_match_the_payload_and_offer_for_each_encoder_step() {
    let mut rates = BenchRates::parse([Some("5000"), Some("1500"), Some("1")], true, None).unwrap();
    assert_eq!(rates.light, 1500);
    for expected in [4320, 4665, 5000, 5000] {
        assert_eq!(rates.main, expected);
        let mut bytes = 0;
        for i in 0..60 {
            let mut data = vec![7; if i == 0 { 12000 } else { 500 }];
            rates.pad_main(&mut data);
            if i == 0 {
                assert_eq!(data, vec![7; 12000]);
            }
            bytes += data.len();
        }
        assert_eq!(bytes, expected as usize * 125);
        assert_eq!(rates.offer(Duration::from_secs(1)), expected);
        rates.advance();
    }
}

#[test]
fn edge_rates_high_fixed_profile_counts_bytes_over_real_elapsed_time() {
    let mut rates = BenchRates::parse([Some("20000"), None, None], true, None).unwrap();
    for _ in 0..60 {
        let mut data = vec![0; 9000];
        rates.pad_main(&mut data);
    }
    assert_eq!(rates.offer(Duration::from_millis(1250)), 16000);
    rates.advance();
    assert_eq!(rates.main, 20000);
    assert_eq!(rates.offer(Duration::from_secs(1)), 0);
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
    b["fps"] = Value::Null;
    assert!(!valid_sample(&b, 60000));
}

#[test]
fn edge_rates_allow_an_explicit_reservation_without_undercharging_the_peak() {
    let main = [Some("8000"), Some("1500"), Some("1")];
    let rates = BenchRates::parse(main, true, Some("8000")).unwrap();
    assert_eq!((rates.main, rates.configured), (4320, 8000));
    assert_eq!(BenchRates::parse(main, true, None).unwrap().configured, 20000);
    for value in ["7999", "20001", ""] {
        assert!(BenchRates::parse(main, true, Some(value)).is_err());
    }
}
