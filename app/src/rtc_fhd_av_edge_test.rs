//! Ensaio A/V isolado. O filtro de teste, os três opt-ins e o protocolo
//! privado são obrigatórios mesmo com as variáveis herdadas do ambiente.
//! KEEP_WEB_TEST aponta para o player local. Além de --ignored e do nome
//! edge_av_two_viewers, exigir KEEP_TEST_AV=1, KEEP_TEST_AV_TONES=1 e
//! KEEP_TEST_AV_PILOT=1. Um único piloto de 375 Hz por 180 s na origem.
//! KEEP_TEST_AV_LIMITED=1 limita B do começo ao fim. Sem a opção ambos
//! ficam livres. Três janelas de 60 s por execução, sem STUN público.

use super::*;

use super::fhd_av_capture::{TestCapture, qpc_us};
use super::fhd_edge_test::{HostWindow, bench_scripts, local_host};
use anyhow::{Context, bail, ensure};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::mpsc as blocking,
    thread,
};
use tokio::time::{MissedTickBehavior, interval, timeout};
use windows::Win32::{
    Foundation::HANDLE,
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
};

const TEST: &str = "rtc::quality_test::fhd_av_edge_test::edge_av_two_viewers";
const DURATION_US: u64 = 180_000_000;

fn authorized(args: &[&str], av: bool, tones: bool, pilot: bool, stun: bool) -> bool {
    args.contains(&"--ignored")
        && (args.contains(&TEST) || args.contains(&"edge_av_two_viewers"))
        && av
        && tones
        && pilot
        && !stun
}

fn clock_reply(request: &Value, received: u64, sent: u64) -> Result<Value> {
    let name = request["name"].as_str().context("sem receptor de relógio")?;
    let nonce = request["nonce"].as_u64().context("sem rodada de relógio")?;
    ensure!(
        request["type"] == "av_clock" && matches!(name, "A" | "B") && (1..=12).contains(&nonce)
    );
    ensure!(received <= sent && sent < (1 << 53));
    Ok(json!({"type":"av_clock","name":name,"nonce":nonce,"recvQpcUs":received,"sendQpcUs":sent}))
}

// Lista positiva, também nas folhas. Não encaminhe erros do navegador, SDP,
// identificadores, amostras de origem, relógios absolutos ou eventos individuais.
fn aggregate_only(value: &Value) -> bool {
    const FIELDS: &str = "
        results role profile windows durationMs decodedFps presentedFps maxGapMs nativeMissed
        opposite incomplete audioPackets proofs packetsLost concealedSamples switchesPerMinute
        firstFrameMs flashFrames fallbackCount hiddenMainCount maxUnobservedMs peakPlayableMs switches audio sync diagnostics
        verdict status sampleRate gaps gapSamples playedSamples maxGapSamples pairs p95Ms maxMs
        firstMs lastMs driftMs minOffsetMs maxOffsetMs amplitudeMs expected missingAudio missingVideo
        absent duplicates untimed unseen outside audioOutside unmatched irregular capture captureGaps
        count failed median p95 max output failure video unreadable regressions repeats
        physicalOutputVerified outputClock clocksBracketed clockUncertaintyMs maxClockSkewMs
        clockFailure stampFailure maxStampSkewMs captureClockValid maxCaptureGapUs audioPlayoutDelayMs inputFrames
        continuityPilot expectedSourcePulses sourcePulseMs
        network rttMs limitedKbps admittedKbps sentKbps offeredKbps offeredWireKbps sentWireKbps dropped
        distinctFrames distinctFps transportFps distinctMaxGapMs transportMaxGapMs uncertainAudio
    ";
    match value {
        Value::Null | Value::Number(_) | Value::Bool(_) => true,
        Value::String(s) => matches!(
            s.as_str(),
            "A" | "B"
                | "main"
                | "light"
                | "none"
                | "source"
                | "aprovado"
                | "aprovada"
                | "reprovado"
                | "reprovada"
                | "inconclusivo"
                | "inconclusiva"
                | "audio"
                | "track"
                | "sink"
                | "processor"
                | "render"
                | "clock"
                | "flush"
                | "other"
                | "estimated"
                | "unavailable"
                | "inactive"
                | "regressed"
                | "skew"
                | "coverage"
        ),
        Value::Array(rows) => rows.len() <= 3 && rows.iter().all(aggregate_only),
        Value::Object(map) => map
            .iter()
            .all(|(key, v)| FIELDS.split_ascii_whitespace().any(|f| f == key) && aggregate_only(v)),
    }
}

fn validate_summary(report: &Value, limited: bool) -> Result<()> {
    ensure!(aggregate_only(report), "resultado A/V fora do contrato");
    let rows = report["results"].as_array().context("sem resultado A/V")?;
    ensure!(rows.len() == 2);
    ensure!(if limited {
        report["network"]["limitedKbps"] == 3500
    } else {
        report.get("network").is_none()
    });
    for (i, row) in rows.iter().enumerate() {
        ensure!(row["role"] == ["A", "B"][i]);
        ensure!(row["profile"] == if limited && i == 1 { "light" } else { "main" });
        ensure!(row["diagnostics"]["output"] == "none");
        ensure!(row["diagnostics"]["continuityPilot"] == "source");
        ensure!(row["audio"]["continuityPilot"] == "source");
        ensure!(row["diagnostics"]["expectedSourcePulses"] == 180);
        ensure!(row["diagnostics"]["sourcePulseMs"] == 72);
        ensure!(row["diagnostics"]["physicalOutputVerified"] == false);
        for key in ["audio", "sync"] {
            ensure!(matches!(
                row[key]["verdict"].as_str(),
                Some("aprovado" | "reprovado" | "inconclusivo")
            ));
        }
        let windows = row["windows"].as_array().context("sem janelas A/V")?;
        ensure!(
            windows.len() == 3
                && windows.iter().all(|w| w["durationMs"].as_f64().is_some_and(|ms| ms >= 60_000.))
        );
    }
    Ok(())
}

fn check_edge(message: &Value) -> Result<()> {
    if message["type"] == "av_failure" {
        let stage = match message["stage"].as_str() {
            Some("receiver") => "faixa de áudio, estado do receptor ou vídeo sem mudo",
            Some("startup") => "sem mídia estável no perfil solicitado",
            Some("clock") => "calibração QPC",
            Some("schedule") => "programação dos blocos",
            Some("network") => "limite local de B",
            Some("install") => "instalação do receptor",
            Some("unexpected-command" | "eof" | "reply-timeout") => "pipe privado",
            _ => "falha no Edge",
        };
        bail!("ensaio A/V interrompido ({stage})");
    }
    Ok(())
}

fn source_summary(boot: &Value, source: &Value) -> Value {
    let mut summary = json!({
        "hardware":boot["hardware"], "width":boot["width"], "height":boot["height"],
        "fps":boot["fps"], "light":boot["light"], "audioRate":boot["audioRate"],
        "channels":boot["channels"], "markers":source["markers"].as_array().map(Vec::len),
        "captures":source["captures"].as_array().map(Vec::len)
    });
    for key in [
        "continuityPilot",
        "pilotHz",
        "pilotDurationMs",
        "clockValid",
        "captureGaps",
        "maxCaptureGapUs",
        "uncertainHeaders",
        "pendingHeaders",
        "mainFrames",
        "lightFrames",
        "expiredAudio",
        "failedAudio",
    ] {
        summary[key] = source[key].clone();
    }
    summary
}

enum Outgoing {
    Data(Value),
    Clock(Value, u64),
}

struct Edge {
    child: Child,
    writer: Option<blocking::SyncSender<Outgoing>>,
    replies: mpsc::Receiver<(Value, u64)>,
    // O job inclui o navegador e seus processos auxiliares. O gerador fica
    // no seu próprio job de um processo, sem vínculo de áudio com o Edge.
    _job: OwnedHandle,
}

impl Edge {
    fn start(limited: bool) -> Result<Self> {
        let job = unsafe { CreateJobObjectW(None, None)? };
        let owned = unsafe { OwnedHandle::from_raw_handle(job.0) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;
        }
        let nonce = format!("{:032x}", rand::random::<u128>());
        let child = Command::new("node")
            .arg(bench_scripts().join("keep-edge-av-bench.cjs"))
            .arg("--private-av")
            .env("KEEP_AV_BENCH_NONCE", &nonce)
            .env("KEEP_TEST_STUN", "0")
            .env_remove("KEEP_TEST_TRACE")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (tx, replies) = mpsc::channel(64);
        let (writer, queue) = blocking::sync_channel(64);
        let mut edge = Self { child, writer: Some(writer), replies, _job: owned };
        // O filho aguarda av_init antes de carregar Playwright ou criar processos.
        unsafe { AssignProcessToJobObject(job, HANDLE(edge.child.as_raw_handle()))? };
        let output = edge.child.stdout.take().context("sem saída do Edge")?;
        let mut input = edge.child.stdin.take().context("sem entrada do Edge")?;
        thread::Builder::new().name("av-read".into()).spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(received) = qpc_us() else { break };
                let Ok(message) = serde_json::from_str(&line) else { break };
                if tx.blocking_send((message, received)).is_err() {
                    break;
                }
            }
        })?;
        // Uma escrita bloqueada não pode suspender a vigilância da janela
        // nem a interrupção da fonte. Amostrar QPC só ao sair da fila.
        thread::Builder::new().name("av-write".into()).spawn(move || -> Result<()> {
            for item in queue {
                let message = match item {
                    Outgoing::Clock(request, received) => {
                        clock_reply(&request, received, qpc_us()?)?
                    }
                    Outgoing::Data(mut data) => {
                        if data["type"] == "av_arm" {
                            data["sendQpcUs"] = json!(qpc_us()?);
                        }
                        data
                    }
                };
                writeln!(input, "{message}")?;
                input.flush()?;
            }
            Ok(())
        })?;
        edge.send(Outgoing::Data(json!({"type":"av_init","nonce":nonce,"limited":limited,
            "continuityPilot":"source"})))?;
        Ok(edge)
    }

    fn send(&self, item: Outgoing) -> Result<()> {
        self.writer
            .as_ref()
            .context("Edge encerrado")?
            .try_send(item)
            .map_err(|_| anyhow::anyhow!("pipe do Edge indisponível"))
    }
}

impl Drop for Edge {
    fn drop(&mut self) {
        drop(self.writer.take());
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        // O fechamento do job privado revoga também os descendentes do Node.
    }
}

async fn measure(
    host: &mut Arc<Host>,
    mut signals: mpsc::UnboundedReceiver<Value>,
    limited: bool,
) -> Result<Value> {
    // Em erro, fechar o job dos receptores antes do join de drivers externos.
    let mut capture;
    let mut edge = Edge::start(limited)?;
    let (ready, _) =
        timeout(Duration::from_secs(35), edge.replies.recv()).await?.context("Edge não iniciou")?;
    check_edge(&ready)?;
    ensure!(ready["type"] == "av_boot", "Edge indisponível para A/V");
    ensure!(ready["continuityPilot"] == "source", "piloto A/V não confirmado");
    // TestCapture liga as duas filas de vídeo antes do primeiro clone do Host.
    capture = Some(TestCapture::start(host)?);
    let boot = capture.as_ref().unwrap().boot();
    host.offer_to("A".into());
    host.offer_to("B".into());
    let mut health = interval(Duration::from_millis(200));
    let mut feedback = interval(Duration::from_secs(1));
    health.set_missed_tick_behavior(MissedTickBehavior::Skip);
    feedback.set_missed_tick_behavior(MissedTickBehavior::Skip);
    feedback.reset();
    let mut peak = 0;
    let mut traffic: Option<HostWindow> = None;
    let mut host_wire = None;
    let mut start = None;
    let mut last_contact = Instant::now();
    let mut calibrated = [false; 2];
    let mut summary = None;
    loop {
        tokio::select! {
            Some(message) = signals.recv(), if capture.is_some() => {
                ensure!(matches!(message["to"].as_str(), Some("A" | "B")));
                edge.send(Outgoing::Data(message))?;
            }
            reply = edge.replies.recv() => {
                let (mut message, received) = reply.context("Edge encerrou o pipe A/V")?;
                check_edge(&message)?;
                last_contact = Instant::now();
                match message["type"].as_str() {
                    Some("av_alive") if capture.is_some() => {}
                    Some("av_clock") if capture.is_some() => {
                        let index = match message["name"].as_str() {
                            Some("A") => 0,
                            Some("B") => 1,
                            _ => bail!("receptor de relógio inválido"),
                        };
                        ensure!(start.is_none_or(|t| received >= t + DURATION_US));
                        calibrated[index] = true;
                        edge.send(Outgoing::Clock(message, received))?;
                    }
                    Some("av_arm") if start.is_none() => {
                        ensure!(calibrated == [true; 2]);
                        let at = qpc_us()? / 1000 * 1000 + 2_000_000;
                        capture.as_mut().context("origem indisponível")?.arm(at)?;
                        ensure!(qpc_us()? < at, "programação A/V atrasada");
                        start = Some(at);
                        calibrated = [false; 2];
                        edge.send(Outgoing::Data(json!({"type":"av_arm","startQpcUs":at})))?;
                    }
                    Some("av_source") if summary.is_none() => {
                        ensure!(calibrated == [true; 2]);
                        ensure!(start.is_some_and(|t| received >= t + DURATION_US));
                        if let Some(window) = traffic.take() {
                            host_wire = Some(window.finish());
                        }
                        let source = capture.as_mut().context("origem indisponível")?.report()?;
                        summary = Some(source_summary(&boot, &source));
                        edge.send(Outgoing::Data(json!({"type":"av_source","source":source})))?;
                        drop(capture.take());
                    }
                    Some("av_result") if summary.is_some() => {
                        let mut data = message["data"].take();
                        validate_summary(&data, limited)?;
                        data["source"] = summary.take().unwrap();
                        data["scenario"] = if limited { json!("limitedJoin") } else { json!("start") };
                        data["sampledPeakReservedKbps"] = json!(peak);
                        data["hostWire"] = host_wire.take().unwrap_or(Value::Null);
                        return Ok(data);
                    }
                    None if capture.is_some() && message["data"].is_object() => {
                        let name = message["name"].as_str().context("sem receptor")?;
                        ensure!(matches!(name, "A" | "B"));
                        host.handle_signal(name, message["data"].clone()).await;
                    }
                    _ => bail!("ensaio A/V interrompido pelo Edge"),
                }
            }
            _ = health.tick() => {
                let limit = if capture.is_some() { 8 } else { 18 };
                ensure!(last_contact.elapsed() < Duration::from_secs(limit), "Edge sem resposta");
                if let Some(media) = &mut capture {
                    if let Some(at) = start
                        && host_wire.is_none()
                    {
                        let now = qpc_us()?;
                        if now >= at + DURATION_US {
                            host_wire = traffic.take().map(HostWindow::finish);
                        } else if now >= at && traffic.is_none() {
                            traffic = Some(HostWindow::begin());
                        }
                    }
                    media.check()?;
                    ensure!(start.is_none() || host.connected() == 2, "receptor desconectado");
                    peak = peak.max(host.charged_kbps(&host.lock()));
                }
            }
            _ = feedback.tick(), if capture.is_some() => {
                peak = peak.max(capture.as_mut().unwrap().feedback().await?);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "janela, tons e piloto de 180 s, requer KEEP_TEST_AV, KEEP_TEST_AV_TONES e KEEP_TEST_AV_PILOT iguais a 1"]
async fn edge_av_two_viewers() -> Result<()> {
    ensure!(std::env::var_os("KEEP_AV_DEVICE_ID").is_none());
    let args: Vec<_> = std::env::args().skip(1).collect();
    let enabled = |key| std::env::var(key).as_deref() == Ok("1");
    ensure!(
        authorized(
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            enabled("KEEP_TEST_AV"),
            enabled("KEEP_TEST_AV_TONES"),
            enabled("KEEP_TEST_AV_PILOT"),
            enabled("KEEP_TEST_STUN")
        ),
        "bancada A/V sem autorização local"
    );
    let limited = match std::env::var("KEEP_TEST_AV_LIMITED").as_deref() {
        Ok("1") => true,
        Ok("0") | Err(std::env::VarError::NotPresent) => false,
        _ => bail!("KEEP_TEST_AV_LIMITED deve ser 0 ou 1"),
    };
    let (mut host, signals) = local_host(false).await?;
    let result = timeout(Duration::from_secs(300), measure(&mut host, signals, limited)).await;
    timeout(Duration::from_secs(10), host.close()).await?;
    let report = result??;
    eprintln!("EDGE-AV {report}");
    Ok(())
}

#[cfg(test)]
mod contract {
    use super::*;

    #[test]
    fn fhd_av_preserves_edge_cadence_across_both_json_encodings() {
        let sample: Value = serde_json::from_str(r#"{"distinctFps":59.982733505998276}"#).unwrap();
        let cadence = 3599.0_f64 * 1000.0 / 60000.6;
        assert_eq!(sample["distinctFps"].as_f64(), Some(cadence));
        let encoded = serde_json::to_string(&sample).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&encoded).unwrap()["distinctFps"].as_f64(),
            Some(cadence)
        );
    }

    #[test]
    fn aggregate_contract_keeps_only_observed_totals_and_all_three_windows() {
        let origin = json!({"markers":[{"id":1,"drawQpcUs":10}], "captures":[{"seq":1}],
            "clockValid":false, "captureGaps":2, "hwnd":19});
        let totals = source_summary(&json!({"hardware":true,"pid":7}), &origin);
        assert_eq!(totals["markers"], 1);
        assert_eq!(totals["captures"], 1);
        assert!(totals.get("pid").is_none() && totals.get("hwnd").is_none());
        let unknown = check_edge(&json!({"type":"av_failure","stage":"private-device"}));
        assert!(!unknown.unwrap_err().to_string().contains("private"));
        let profile = |role, profile| {
            json!({
                "role": role, "profile": profile,
                "windows":vec![json!({"durationMs":DURATION_US / 3000}); 3],
                "audio":{"verdict":"inconclusivo","continuityPilot":"source"}, "sync":{"verdict":"reprovado"},
                "diagnostics":{"output":"none","physicalOutputVerified":false,
                    "continuityPilot":"source","expectedSourcePulses":180,"sourcePulseMs":72}
            })
        };
        let mut report = json!({"results":[profile("A","main"),profile("B","light")],
            "network":{"limitedKbps":3500}});
        assert!(validate_summary(&report, true).is_ok());
        assert!(validate_summary(&report, false).is_err());
        for section in ["audio", "diagnostics"] {
            for mode in [json!("post-capture"), Value::Null] {
                let mut invalid = report.clone();
                invalid["results"][1][section]["continuityPilot"] = mode;
                assert!(validate_summary(&invalid, true).is_err());
            }
        }
        for output in [json!("default"), json!("virtual"), Value::Null] {
            let mut invalid = report.clone();
            invalid["results"][1]["diagnostics"]["output"] = output;
            assert!(validate_summary(&invalid, true).is_err());
        }
        report["results"][0]["windows"][2]["durationMs"] = json!(59_999);
        assert!(validate_summary(&report, true).is_err());
    }

    #[test]

    fn explicit_filter_ignored_and_three_opt_ins_are_mandatory() {
        let args = ["--ignored", "--nocapture", "edge_av_two_viewers"];
        for mask in 0..16 {
            assert_eq!(
                authorized(&args, mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0),
                mask == 7
            );
        }
        assert!(authorized(&["--ignored", TEST], true, true, true, false));
        assert!(!authorized(&["--ignored"], true, true, true, false));
        assert!(!authorized(&["--ignored", "edge_adaptive_two_viewers"], true, true, true, false));
        assert!(!authorized(&["--include-ignored", TEST], true, true, true, false));
    }

    #[test]
    fn qpc_replies_reject_unknown_views_and_backwards_samples() {
        let request = json!({"type":"av_clock", "name":"B", "nonce":1, "t0Ms":42.0});
        let response = clock_reply(&request, 234, 237).unwrap();
        assert_eq!(
            response,
            json!({"type":"av_clock","name":"B","nonce":1,
            "recvQpcUs":234,"sendQpcUs":237})
        );
        assert!(clock_reply(&request, 237, 234).is_err());
        assert!(clock_reply(&json!({"name":"C","nonce":1}), 1, 1).is_err());
        assert!(clock_reply(&json!({"name":"A","nonce":0}), 1, 1).is_err());
    }

    #[test]
    fn untrusted_pipes_cannot_print_identifiers_and_media() {
        let sample = json!({"role":"A","profile":"main","diagnostics":{"output":"none"},
            "windows":[{"maxGapMs":23.2}], "fallbackCount":1, "hiddenMainCount":1,
            "sync":{"pairs":180,"status":"aprovada"}});
        assert!(aggregate_only(&sample));
        for secret in [
            json!({"id":123}),
            json!({"sdp":"..." }),
            json!({"seq":3}),
            json!({"source":[{"drawQpcUs":999}]}),
            json!({"role":"secret"}),
        ] {
            assert!(!aggregate_only(&secret));
        }
    }
}
