use super::*;
use std::net::Ipv4Addr;
use tokio::time::timeout;

pub(super) async fn write_signal(write: impl Future<Output = Result<()>>) -> Result<()> {
    // O socket termina no conector local. Não aguardar a rede externa
    // numa escrita bloqueada no mesmo laço dos blocos Opus.
    timeout(Duration::from_millis(40), write).await?
}

pub(super) fn audio_status(refused: u32, faults: &AudioFaults) -> Value {
    let (expired, failed) = faults.delivery_losses();
    json!({"refused":refused,"expired":expired,"writeFailed":failed,
        "total":u64::from(refused)+expired+failed})
}

// Somente candidato STUN público. Não repassar extensões ou a base privada.
pub(super) fn endpoint(line: &str) -> Option<SocketAddr> {
    let f: Vec<_> = line.split_ascii_whitespace().collect();
    if line.contains(['\r', '\n'])
        || f.len() < 8
        || !f[0].starts_with("candidate:")
        || f[1] != "1"
        || !f[2].eq_ignore_ascii_case("udp")
        || f[6..8] != ["typ", "srflx"]
    {
        return None;
    }
    let ip: Ipv4Addr = f[4].parse().ok()?;
    let port: u16 = f[5].parse().ok()?;
    let priority: u32 = f[3].parse().ok()?;
    if port == 0
        || priority == 0
        || ip.is_private()
        || ip.is_documentation()
        || ip.is_link_local()
        || matches!(
            ip.octets(),
            [0 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [192, 0, 0, _]
                | [192, 88, 99, _]
                | [198, 18 | 19, ..]
        )
    {
        return None;
    }
    Some(SocketAddr::new(ip.into(), port))
}

pub(super) fn canonical(line: &str) -> String {
    let addr = endpoint(line).expect("candidato já conferido");
    let priority = line.split_ascii_whitespace().nth(3).unwrap().parse::<u32>().unwrap();
    format!(
        "candidate:1 1 udp {priority} {} {} typ srflx raddr 0.0.0.0 rport 0",
        addr.ip(),
        addr.port()
    )
}

pub(super) async fn apply(
    host: &Host,
    id: &str,
    origin: SocketAddr,
    mut candidate: RTCIceCandidateInit,
) -> Result<u16> {
    use webrtc::{
        ice::{candidate::CandidateType, network_type::NetworkType},
        stats::StatsReportType,
    };
    let dest = endpoint(&candidate.candidate).ok_or_else(|| anyhow::anyhow!("sem STUN"))?;
    ensure!(host.remote_lab && origin.ip() != dest.ip());
    candidate.candidate = canonical(&candidate.candidate);
    let pc = viewer_connection(host, id)?;
    pc.add_ice_candidate(candidate).await?;
    // O prazo de 2 s da aplicação inclui a inserção acima e a releitura.
    loop {
        if pc.get_stats().await.reports.values().any(|r| {
            matches!(r,StatsReportType::RemoteCandidate(c)
            if c.candidate_type==CandidateType::ServerReflexive && c.network_type==NetworkType::Udp4
            && c.port==dest.port() && c.ip==dest.ip().to_string() && !c.deleted)
        }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut peers = host.lock();
    let route = peers
        .get_mut(id)
        .filter(|p| p.pc.as_ref().is_some_and(|current| Arc::ptr_eq(current, &pc)))
        .and_then(|p| p.video.as_mut()?.t7_route.as_mut())
        .ok_or_else(|| anyhow::anyhow!("sem rota"))?;
    route.bind_remote([origin, dest])?;
    Ok(dest.port())
}

fn claim(keys: &mut [Option<String>; 2], msg: &Value) -> Option<usize> {
    let side = IDS.iter().position(|id| msg["role"] == *id)?;
    if msg["type"] != "start" || msg["key"].as_str()? != keys[side].as_deref()? {
        return None;
    }
    keys[side] = None;
    Some(side)
}

// O próprio tungstenite responde ao Ping na próxima leitura. Não tratar
// quadros de manutenção do túnel como mensagens do receptor.
async fn incoming(socket: &mut Socket) -> Incoming {
    loop {
        match socket.next().await {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            event => return event,
        }
    }
}

async fn confirm(links: &mut [Link; 2]) -> Result<()> {
    for link in &mut *links {
        send(&mut link.socket, json!({"type":"ready"})).await?;
    }
    let mut ready = [false; 2];
    while ready != [true; 2] {
        let [main, light] = &mut *links;
        // Priorizar uma desistência já disponível de quem confirmou primeiro.
        let (first, second) = if ready[1] { (light, main) } else { (main, light) };
        let (link, event) = tokio::select! {
            biased;
            msg=incoming(&mut first.socket)=>(first,msg),
            msg=incoming(&mut second.socket)=>(second,msg),
        };
        let side = usize::from(link.id != VIEWER);
        let msg = control(link, event, |_| {})?;
        ensure!(!ready[side] && msg == json!({"type":"ready"}));
        ready[side] = true;
    }
    Ok(())
}

async fn abort_entry(link: &mut Link) {
    let stop = json!({"type":"stop","reason":"entry"});
    let _ = timeout(Duration::from_millis(250), send(&mut link.socket, stop)).await;
}

async fn admit(
    listener: TcpListener,
    domain: String,
    mut keys: [Option<String>; 2],
) -> Result<[Link; 2]> {
    let mut slots: [Option<Link>; 2] = [None, None];
    let mut pending = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            result=async {
                if let Some(first)=slots.iter_mut().flatten().next(){
                    let event=incoming(&mut first.socket).await;
                    control(first,event, |_| {})
                }else{
                    std::future::pending().await
                }
            }=>{
                result?;
                anyhow::bail!("convite abandonado")
            },
            socket=listener.accept(),if pending.len()<24=>{
                let (stream,peer)=socket?;
                ensure!(peer.ip().is_loopback());
                let name=domain.clone();
                pending.spawn(async move {
                    timeout(Duration::from_secs(6),async {
                        let mut socket=serve_at(stream,Lab::Delivery,Some(&name)).await.ok()??;
                        let msg=read_event(incoming(&mut socket).await).ok()?;
                        Some((socket,msg))
                    }).await.ok().flatten()
                });
            }
            result=pending.join_next(),if !pending.is_empty()=>{
                if let Some(Ok(Some((socket,msg))))=result && let Some(side)=claim(&mut keys,&msg){
                    let link=Link{id:IDS[side],socket,ice:Ice{remote:true,..Default::default()}};
                    if msg.get("failure").is_some() {
                        eprintln!("KEEP_FAILURE {}",failure(link.id,&link.ice,&msg));
                        if let Some(waiting) = slots.iter_mut().flatten().next() {
                            abort_entry(waiting).await;
                        }
                        anyhow::bail!("receptor interrompido")
                    }
                    slots[side]=Some(link);
                    if slots.iter().all(Option::is_some){
                        let mut links=slots.map(Option::unwrap);
                        let result=timeout(Duration::from_secs(5),confirm(&mut links)).await;
                        if !matches!(result, Ok(Ok(()))) {
                            let [main,light]=&mut links;
                            tokio::join!(abort_entry(main),abort_entry(light));
                            result??;
                        }
                        return Ok(links);
                    }
                }
            }
        }
    }
}

// Apenas etapas locais e tempos relativos, mesmo quando o navegador não
// consegue entregar o stop. Nunca serializar o erro de transporte.
pub(super) struct Trace {
    started: Instant,
    step: &'static str,
    role: Option<&'static str>,
    pub(super) boundaries: u64,
    pub(super) refused: u32,
}

impl Trace {
    pub(super) fn new() -> Self {
        Self { started: Instant::now(), step: "start", role: None, boundaries: 0, refused: 0 }
    }

    pub(super) fn at(&mut self, step: &'static str, side: Option<usize>) {
        self.step = step;
        self.role = side.map(|i| IDS[i]);
    }

    fn source_progress(&self, row: &mut Value, now: Instant, status: &VideoStatus) {
        row["senderMs"] = json!(now.saturating_duration_since(self.started).as_millis());
        row["mainOffered"] = json!(status.frames);
        row["mainQueueRefused"] = json!(status.dropped_frames);
    }

    // O recibo e o corte usam o mesmo relógio. Na interrupção registrar
    // ambas as saídas, mesmo que só um dos receptores tenha respondido.
    fn video_progress(&self, row: &mut Value, now: Instant, bench: &Bench, role: Option<&str>) {
        self.source_progress(row, now, &bench.pipeline.control.status());
        let peers = bench.host.lock();
        let video = |id: &str| peers.get(id).and_then(|p| p.video.as_ref());
        if role != Some(IDS[1])
            && let Some(v) = video(VIEWER).filter(|v| v.fhd.is_some())
        {
            row["sender"] = sender(&v.lab.snapshot(bench.host.video_now()));
        }
        if role != Some(VIEWER) {
            light_progress(row, &bench.light, video(IDS[1]).map(|v| v.lab.light_accepted));
        }
    }

    pub(super) fn record_progress(&self, mut row: Value, bench: &Bench, id: &str) {
        self.video_progress(&mut row, Instant::now(), bench, Some(id));
        eprintln!("KEEP_PARTIAL {row}");
    }

    fn interruption(&self, timed_out: bool, routes: [&Ice; 2], now: Instant) -> Value {
        let age = |at: Instant| now.saturating_duration_since(at).as_millis() as u64;
        let progress = |ice: &Ice| {
            json!({"checks":ice.checks,"proofs":ice.proofs,
            "checkAgeMs":ice.sent_at.map(age),"verifiedAgeMs":ice.verified_at.map(age)})
        };
        json!({"code":if timed_out {"host.timeout"} else {"host.error"},
            "role":self.role,"step":self.step,"boundaries":self.boundaries,
            "elapsedMs":age(self.started),"viewer":progress(routes[0]),"light":progress(routes[1])})
    }
}

// A identidade vem do convite consumido. Nada de texto livre do WebSocket
// no canal de evidência, nem quando a tentativa falha antes da primeira prova.
fn failure(id: &str, ice: &Ice, msg: &Value) -> Value {
    let d = &msg["failure"];
    let code = d["code"].as_str().unwrap_or_default();
    let known = matches!(
        code,
        "probe"
            | "audio.context"
            | "audio.resume"
            | "audio.module"
            | "audio.node"
            | "audio.state"
            | "audio.resume.timeout"
            | "audio.module.timeout"
            | "audio.processor"
            | "entry.canvas"
            | "entry.peer"
            | "channel.stop"
            | "channel.epoch"
            | "channel.reject"
            | "channel.send"
            | "channel.protocol"
            | "channel.control.close"
            | "channel.control.error"
            | "channel.video.close"
            | "channel.video.error"
            | "pagehide"
            | "hidden"
            | "signal"
            | "socket"
            | "timeout"
            | "no-image"
            | "transport"
            | "playback"
            | "video.config"
            | "video.bitstream"
            | "video.queue"
            | "video.decode"
            | "video.decoder"
            | "video.output"
            | "video.timestamp"
            | "video.size"
            | "video.draw"
            | "video.present"
            | "queue.frames"
            | "queue.bytes"
            | "queue.age"
            | "queue.decoder"
            | "sample"
            | "video-play"
            | "video-attach"
            | "local-candidate"
            | "remote-candidate"
            | "signal-order"
            | "offer"
            | "answer"
            | "apply"
            | "check"
            | "boundary"
            | "generation"
            | "host"
            | "host.entry"
            | "host.lag"
            | "host.stall"
            | "order"
            | "expired"
            | "expired.sample"
            | "expired.check"
            | "expired.stats"
            | "expired.consume"
            | "expired.generation"
            | "expired.transport"
            | "expired.recheck"
            | "expired.settle"
            | "stats"
            | "recheck"
            | "unconfirmed"
            | "stale"
            | "selection"
            | "route"
            | "changed"
            | "transport.count"
            | "transport.identity"
            | "transport.dtls"
            | "transport.sctp"
            | "transport.ice"
            | "pc.connection"
            | "pc.ice"
            | "pair.identity"
            | "pair.role"
            | "pair.transport"
            | "pair.state"
            | "pair.nomination"
            | "pair.changed"
            | "transport.changed"
            | "kind.changed"
            | "changes.changed"
            | "localAddress.changed"
            | "localIp.changed"
            | "remoteAddress.changed"
            | "remoteIp.changed"
    ) || matches!(
        code.split_once('.'),
        Some((
            "local" | "remote",
            "identity"
                | "role"
                | "transport"
                | "protocol"
                | "kind"
                | "relay"
                | "deleted"
                | "network"
                | "ip"
                | "changed"
                | "port.missing"
                | "port.invalid"
                | "port.mismatch"
                | "port.changed"
        ))
    );
    let kind = |field: &str| {
        d[field]
            .as_str()
            .filter(|s| matches!(*s, "host" | "srflx" | "prflx" | "relay" | "missing" | "other"))
    };
    let state = d["pairState"].as_str().filter(|s| {
        matches!(
            *s,
            "frozen" | "waiting" | "in-progress" | "succeeded" | "failed" | "missing" | "other"
        )
    });
    json!({"role":id,"code":if known {code}else{"unknown"},"pairState":state,
        "localType":kind("localType"),"remoteType":kind("remoteType"),"image":d["image"].as_bool(),
        "offered":ice.offered,"answered":ice.answered,"hostMapped":ice.host.is_some(),
        "receiverMapped":ice.receiver.is_some(),"checks":ice.checks,"proofs":ice.proofs})
}

// Não copiar a prova, o objeto de estatísticas do navegador ou o estado
// completo do Host. Apenas escalares limitados, fora de KEEP_RESULT.
fn copy_metrics(out: &mut Value, row: &Value, fields: &[&str]) {
    for &field in fields {
        let value = &row[field];
        let valid = if field.ends_with("Fps") {
            value.as_f64().is_some_and(|n| (0.0..=1000.0).contains(&n))
        } else if field.ends_with("Ms") {
            value.as_f64().is_some_and(|n| (0.0..=300_000.0).contains(&n))
        } else {
            value.as_u64().is_some_and(|n| n <= 1_000_000)
        };
        if valid {
            out[field] = value.clone();
        }
    }
}

fn partial(id: &str, row: &Value) -> Option<Value> {
    let mut out = json!({"role":id});
    copy_metrics(
        &mut out,
        row,
        &[
            "elapsedMs",
            "presented",
            "presentedFps",
            "decoded",
            "decodedMs",
            "decodedFps",
            "maxPauseMs",
            "audioSpanMs",
            "audioPackets",
            "audioLost",
            "audioLossSpanMs",
            "audioConcealedMs",
            "audioPlcSpanMs",
            "audioUsefulMs",
            "audioUsefulSpanMs",
            "audioAgeMs",
            "audioBreaks",
        ],
    );
    out.get("elapsedMs")?;
    if id == VIEWER {
        copy_metrics(
            &mut out,
            row,
            &[
                "skipped",
                "gaps",
                "needIdr",
                "reassembled",
                "decoderInputs",
                "maxReassemblyPauseMs",
                "maxInputPauseMs",
                "idrAfterRequest",
                "lastIdrWaitMs",
                "maxIdrWaitMs",
                "pendingIdrMs",
                "peakDecoderQueue",
                "maxToDrawMs",
                "maxDecodePauseMs",
                "peakAckAgeMs",
                "queueDrops",
                "maxWaitMs",
            ],
        );
    } else {
        copy_metrics(
            &mut out,
            row,
            &[
                "rtpBreaks",
                "rtpDropped",
                "rtpDroppedMs",
                "rtpReceived",
                "rtpReceivedMs",
                "rtpLost",
                "rtpLostMs",
                "nacks",
                "nacksMs",
                "plis",
                "plisMs",
                "callbacks",
                "callbackAgeMs",
                "callbackGaps",
                "mediaStalls",
                "repeats",
                "regressions",
                "wrongSize",
                "unreadable",
                "transparent",
                "noContrast",
                "badHeader",
                "badPhase",
                "badMotion",
                "impossible",
            ],
        );
    }
    Some(out)
}

fn proved(link: &Link) -> bool {
    link.ice.remote && link.ice.proofs > 0
}

pub(super) fn eligible_partial(link: &Link, msg: &Value) -> Option<Value> {
    if !proved(link) {
        return None;
    }
    partial(link.id, &msg["partial"])
}

fn light_progress(row: &mut Value, light: &LightControl, accepted: Option<u64>) {
    row["lightPublished"] = json!(light.published.load(Ordering::Relaxed));
    row["lightEncoded"] = json!(light.encoded.load(Ordering::Relaxed));
    row["lightSuppressed"] = json!(light.suppressed.load(Ordering::Relaxed));
    row["lightQueueRefused"] = json!(light.queue_refused.load(Ordering::Relaxed));
    if let Some(count) = accepted {
        row["lightAccepted"] = json!(count);
    }
}

fn sender(lab: &Value) -> Value {
    let reason = lab["reason"].as_str().filter(|r| {
        matches!(
            *r,
            "lag"
                | "stall"
                | "route"
                | "budget"
                | "transport"
                | "generation"
                | "format"
                | "stopped"
        )
    });
    let mut out = json!({"reason":reason});
    copy_metrics(
        &mut out,
        lab,
        &[
            "sent",
            "drops",
            "recoveries",
            "delays",
            "queueDelays",
            "ackDelays",
            "pendingDelays",
            "ackAgeMs",
            "peakAckAgeMs",
            "peakPendingMs",
            "peakAgeMs",
            "peakQueue",
            "queued",
            "buffered",
        ],
    );
    out
}

pub(super) fn control(link: &Link, event: Incoming, on_stop: impl FnOnce(Value)) -> Result<Value> {
    let msg = read_event(event).inspect_err(|_| {
        let lost = json!({"failure":{"code":"socket"}});
        eprintln!("KEEP_FAILURE {}", failure(link.id, &link.ice, &lost));
    })?;
    if msg["type"] == "stop" && proved(link) {
        // Sem leitura do navegador ainda há o último estado local. Não
        // inventar um tempo de observação ou contadores para o receptor.
        on_stop(partial(link.id, &msg["partial"]).unwrap_or_else(|| json!({"role":link.id})));
    }
    if msg["type"] == "stop" && msg["reason"] != "complete" {
        eprintln!("KEEP_FAILURE {}", failure(link.id, &link.ice, &msg));
        anyhow::bail!("receptor interrompido")
    }
    Ok(msg)
}

// O supervisor lê apenas campos numéricos, booleanos e categorias fechadas.
pub(super) fn report(
    id: &str,
    msg: &Value,
    gate: &Gate,
    peak: u32,
    proofs: u32,
    audio: Value,
) -> Result<Value> {
    let numbers = |row: &Value, fields: &[&str]| {
        let mut out = json!({});
        for field in fields {
            if row[field].is_number() {
                out[field] = row[field].clone()
            }
        }
        out
    };
    let status = |s: &Value| match s.as_str() {
        Some("aprovada") => "aprovada",
        Some("reprovada") => "reprovada",
        _ => "inconclusiva",
    };
    let video = &msg["video"];
    let sync = &msg["sync"];
    let windows: Vec<_> = video["windows"]
        .as_array()
        .filter(|w| w.len() == 3)
        .into_iter()
        .flatten()
        .map(|row| {
            let mut w = numbers(
                row,
                &[
                    "durationMs",
                    "observedDurationMs",
                    "decodedFps",
                    "presentedFps",
                    "maxPauseMs",
                    "width",
                    "height",
                    "audioPackets",
                    "audioPacketsLost",
                    "concealedSamples",
                    "maxAudioGapMs",
                ],
            );
            w["viaOk"] = json!(row["via"] == if id == VIEWER { "data" } else { "rtp" });
            w
        })
        .collect();
    ensure!(proofs > 0 && gate.common_ms.len() == 3);
    let clock_failure = msg["clockFailure"]
        .as_str()
        .filter(|s| matches!(*s, "unavailable" | "inactive" | "regressed" | "skew"));
    let mut av = numbers(
        sync,
        &["pairs", "expected", "missingAudio", "missingVideo", "p95Ms", "maxMs", "driftMs"],
    );
    copy_metrics(
        &mut av,
        sync,
        &[
            "absent",
            "duplicates",
            "untimed",
            "unseen",
            "outside",
            "audioOutside",
            "unmatched",
            "irregular",
        ],
    );
    let mut out = json!({"role":id,"commonMs":gate.common_ms,"commonFlashes":gate.remote_flashes,
        "peakKbps":peak,"proofs":proofs,
        "valid":msg["valid"]==true && audio["total"]==0 && msg.get("clockFailure")==Some(&Value::Null)
            && gate.references.is_some_and(|[first,last]| first>0 && last>=first &&
                sync["expected"].as_u64()==Some(u64::from(last-first+1)))
            && gate.remote_flashes.is_some_and(|n| (182..=511).contains(&n)),
        "clockFailure":clock_failure,"senderAudio":audio,
        "video":status(&video["status"]),"windows":windows,
        "sync":status(&sync["status"]),"av":av});
    copy_metrics(&mut out, msg, &["maxSkewMs"]);
    Ok(out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "T9: exige operador e confirmação dos dois participantes"]
async fn fhd_dual_remote() {
    assert!(
        std::env::var("KEEP_FHD_MODE").as_deref() == Ok("dual")
            && std::env::var("KEEP_REMOTE_SESSION").as_deref() == Ok("T9")
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    // Canal privado do supervisor (não redirecionar para arquivo).
    eprintln!("KEEP_BIND {}", listener.local_addr().unwrap().port());
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    let [domain, a, b]: [String; 3] = serde_json::from_str(&line).expect("configuração ausente");
    assert!(
        domain.strip_suffix(".trycloudflare.com").is_some_and(|s| !s.is_empty()
            && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))
            && a != b
            && [&a, &b].iter().all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
    );
    drop(line);
    let Ok(Ok(mut links)) =
        timeout(Duration::from_secs(360), admit(listener, domain, [Some(a), Some(b)])).await
    else {
        panic!("convites expirados")
    };
    eprintln!("KEEP_PAIRED");
    let mut trace = Trace::new();
    let mut running = None;
    let result = timeout(Duration::from_secs(270), async {
        let (bench, signals) = Bench::start_lab(OfferCase::R3, 60, true, true).await?;
        run(running.insert(bench), &mut links, signals, &mut trace).await
    })
    .await;
    let failure = if !matches!(result, Ok(Ok(()))) {
        let now = Instant::now();
        let mut snapshot =
            trace.interruption(result.is_err(), links.each_ref().map(|l| &l.ice), now);
        if let Some(bench) = &running {
            snapshot["senderAudio"] = audio_status(trace.refused, &bench.host.audio_faults);
            trace.video_progress(&mut snapshot, now, bench, None);
        }
        eprintln!("KEEP_FAILURE {snapshot}");
        Some(snapshot)
    } else {
        None
    };
    shutdown(running, &mut links, failure.as_ref()).await;
    assert!(matches!(result, Ok(Ok(()))), "rodada remota interrompida");
}

async fn notify(link: &mut Link, reason: &str) -> Option<Value> {
    send(&mut link.socket, json!({"type":"stop","reason":reason})).await.ok()?;
    // Pode haver uma prova em trânsito. Não a validar, nem deixar a resposta
    // à limpeza substituir a causa original ou gerar um relatório final.
    while let Ok(msg) = read_event(incoming(&mut link.socket).await) {
        if msg["type"] == "stop" {
            return eligible_partial(link, &msg);
        }
    }
    None
}

async fn dispose<T: Send + 'static>(value: T, limit: Duration) -> bool {
    // O Drop do vídeo faz join na thread do driver. Assim como na T7,
    // manter o temporizador e os dois sockets livres durante a espera.
    let (done, wait) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        drop(value);
        let _ = done.send(());
    });
    matches!(timeout(limit, wait).await, Ok(Ok(())))
}

async fn shutdown(running: Option<Bench>, links: &mut [Link; 2], failure: Option<&Value>) {
    let signal = async {
        let Some(snapshot) = failure else { return };
        let reason = snapshot["sender"]["reason"]
            .as_str()
            .filter(|s| matches!(*s, "lag" | "stall"))
            .unwrap_or("host");
        let finish = async |link: &mut Link| {
            if let Some(row) = notify(link, reason).await {
                eprintln!("KEEP_PARTIAL {row}");
            }
        };
        let [main, light] = links;
        tokio::join!(finish(main), finish(light));
    };
    // Não prolongar a mídia nem deixar o PC indisponível bloquear o celular.
    let close = async move {
        if let Some(bench) = running {
            bench.host.close().await;
            assert!(dispose(bench, Duration::from_secs(5)).await, "falha ao encerrar pipeline");
        }
    };
    let _ = tokio::join!(biased; timeout(Duration::from_millis(750), signal), close);
}

#[test]
fn fhd_remote_final_proof_expires_even_if_the_socket_stays_open() {
    let start = Instant::now();
    let mut light = Ice {
        remote: true,
        checks: 2,
        proofs: 1,
        verified_at: Some(start),
        sent_at: Some(start + Duration::from_millis(500)),
        ..Default::default()
    };
    // A última prova válida vence antes do desafio novo, inclusive se a
    // barreira foi fechada com uma resposta normal ainda em trânsito.
    let expiry = Some((start + Duration::from_millis(1500), IceEvent::Expire));
    assert_eq!(light.next_event(Some(2)), expiry);
    assert_eq!(light.next_event(None), expiry);
    light.proofs = 2;
    light.verified_at = light.sent_at;
    assert_eq!(light.next_event(Some(2)), Some((start + Duration::from_secs(2), IceEvent::Expire)));
    assert_eq!(light.next_event(None), Some((start + Duration::from_secs(1), IceEvent::Renew)));
    light.remote = false;
    assert_eq!(light.next_event(Some(2)), None);
}

#[tokio::test]
async fn fhd_remote_audio_includes_stale_blocks_and_write_errors_after_enqueue() {
    let faults = AudioFaults::default();
    let (tx, rx) = mpsc::channel(2);
    tx.try_send((1, Some(Instant::now() - Duration::from_millis(100)))).unwrap();
    tx.try_send((2, None)).unwrap();
    drop(tx);
    consume_audio_queue(rx, None, &faults, Some(FRAME_DURATION), |n| {
        assert_eq!(n, 2);
        std::future::ready(false)
    })
    .await;
    assert_eq!(
        audio_status(1, &faults),
        json!({"refused":1,"expired":1,"writeFailed":1,"total":3})
    );
    let gate = Gate { common_ms: vec![60100; 3], remote_flashes: Some(182), ..Gate::default() };
    let result =
        report(VIEWER, &json!({"valid":true}), &gate, 22000, 420, audio_status(0, &faults))
            .unwrap();
    assert_eq!(result["senderAudio"]["total"], 2);
    assert_eq!(result["valid"], false);
}

#[tokio::test]
async fn fhd_remote_signal_backpressure_is_bounded_before_the_audio_cutoff() {
    let result = timeout(Duration::from_millis(240), write_signal(std::future::pending())).await;
    assert!(matches!(result, Ok(Err(_))));
}

#[tokio::test]
async fn fhd_remote_pipeline_join_cannot_hold_the_signal_loop() {
    struct Blocked(std::sync::mpsc::Receiver<()>);
    impl Drop for Blocked {
        fn drop(&mut self) {
            let _ = self.0.recv_timeout(Duration::from_millis(300));
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (closed, notified) = tokio::join!(biased; dispose(Blocked(rx), Duration::from_secs(1)), async {
        tokio::task::yield_now().await;
        tx.send(()).is_ok()
    });
    assert!(notified && closed);
    let (_tx, rx) = std::sync::mpsc::channel();
    assert!(!dispose(Blocked(rx), Duration::from_millis(40)).await);
}

#[tokio::test]
async fn fhd_remote_terminal_sender_does_not_depend_on_a_page_reply() {
    for reason in ["lag", "stall", "budget"] {
        let (socket, _page) = b1_sockets().await;
        let mut main = Link { id: VIEWER, socket, ice: Ice { remote: true, ..Default::default() } };
        main.publish(json!({"type":"state","lab":{"mode":"Rtp","reason":null}})).await.unwrap();
        let result =
            main.publish(json!({"type":"state","lab":{"mode":"Rtp","reason":reason}})).await;
        assert!(result.is_err(), "o Host manteve a sessão encerrada pelo escritor");
    }
}

#[tokio::test]
async fn fhd_remote_slow_light_candidate_keeps_the_coordinator_available() {
    let (socket, mut page) = b1_sockets().await;
    let mut light = Link {
        id: IDS[1],
        socket,
        ice: Ice { remote: true, answered: true, ..Default::default() },
    };
    let (ready, wait) = tokio::sync::oneshot::channel::<u16>();
    let candidate = light.candidate(async move { Ok(wait.await?) });
    let result = timeout(Duration::from_millis(100), candidate).await;
    assert!(matches!(result, Ok(Ok(()))), "a negociação bloqueou o laço de áudio");
    assert!(light.ice.receiver.is_none());
    assert!(timeout(Duration::from_millis(20), page.next()).await.is_err());
    assert!(light.candidate(async { Ok(2) }).await.is_err());
    for _ in 0..15 {
        tokio::select! {
            _=light.ice.application()=>panic!("aplicação sem confirmação"),
            _=tokio::time::sleep(FRAME_DURATION)=>{}
        }
    }
    ready.send(1).unwrap();
    let result = timeout(Duration::from_millis(200), light.ice.application()).await.unwrap();
    light.applied(result).await.unwrap();
    assert!(light.ice.receiver.is_some());
    assert_eq!(read_event(page.next().await).unwrap(), json!({"type":"applied"}));
    assert!(timeout(Duration::from_millis(20), light.ice.application()).await.is_err());
}

#[test]
fn fhd_remote_renewal_does_not_wait_for_the_next_tick_after_a_slow_reply() {
    let start = Instant::now();
    let mut main = Ice { remote: true, checks: 1, sent_at: Some(start), ..Default::default() };
    let light = Ice {
        remote: true,
        checks: 1,
        proofs: 1,
        sent_at: Some(start + Duration::from_millis(300)),
        ..Default::default()
    };
    assert!(main.renewal(None).is_none());
    let delay = Duration::from_millis(610);
    main.proofs = 1;
    let next = main.renewal(None).unwrap().max(start + delay);
    assert_eq!(next + delay, start + Duration::from_millis(1220));
    assert_eq!(light.renewal(None), Some(start + Duration::from_millis(800)));
    assert!(main.renewal(Some(1)).is_none());
    main.remote = false;
    assert!(main.renewal(None).is_none());
}

#[test]
fn fhd_remote_interruption_keeps_latest_light_progress_without_peer_or_proof() {
    let trace = Trace::new();
    let light = LightControl::default();
    light.published.store(30, Ordering::Relaxed);
    let mut previous = json!({});
    light_progress(&mut previous, &light, Some(0));
    assert_eq!(previous["lightAccepted"], 0);
    assert_eq!(previous["lightPublished"], 30);

    light.published.store(44, Ordering::Relaxed);
    light.encoded.store(43, Ordering::Relaxed);
    light.suppressed.store(2, Ordering::Relaxed);
    light.queue_refused.store(1, Ordering::Relaxed);
    let ice = Ice::default();
    let now = trace.started + Duration::from_millis(1500);
    let mut last = trace.interruption(true, [&ice, &ice], now);
    let status = VideoStatus { frames: 88, dropped_frames: 2, ..VideoStatus::default() };
    trace.source_progress(&mut last, now, &status);
    light_progress(&mut last, &light, None);
    assert_eq!(last["lightPublished"], 44);
    assert_eq!(last["lightEncoded"], 43);
    assert_eq!(last["lightSuppressed"], 2);
    assert_eq!(last["lightQueueRefused"], 1);
    assert!(last.get("lightAccepted").is_none());
    assert_eq!(last["senderMs"], 1500);
    assert_eq!(last["mainOffered"], 88);
    assert_eq!(last["mainQueueRefused"], 2);
}

#[tokio::test]
async fn fhd_remote_stop_only_attaches_trusted_light_progress_after_a_proof() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let socket = serve_at(stream, Lab::Delivery, Some("test.invalid")).await.unwrap().unwrap();
        let mut link =
            Link { id: "light", socket, ice: Ice { remote: true, ..Default::default() } };
        let light = LightControl::default();
        light.published.store(31, Ordering::Relaxed);
        let event = incoming(&mut link.socket).await;
        assert!(control(&link, event, |_| panic!("sem prova")).is_err());
        link.ice.proofs = 1;
        let mut rows = Vec::new();
        for _ in 0..2 {
            let event = incoming(&mut link.socket).await;
            let result = control(&link, event, |mut row| {
                light_progress(&mut row, &light, Some(28));
                rows.push(row);
            });
            assert!(result.is_err());
        }
        rows
    });
    let mut page = entry_socket(addr).await;
    let stop = json!({"type":"stop","reason":"hidden","partial":{"elapsedMs":1500,"presented":27,
        "lightPublished":999,"lightAccepted":999,"senderMs":999,"raw":"private"}});
    for msg in [&stop, &stop, &json!({"type":"stop","reason":"hidden"})] {
        page.send(Message::text(msg.to_string())).await.unwrap();
    }
    let rows = timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        json!({"role":"light","elapsedMs":1500,"presented":27,"lightPublished":31,
        "lightAccepted":28,"lightEncoded":0,"lightSuppressed":0,"lightQueueRefused":0})
    );
    assert_eq!(
        rows[1],
        json!({"role":"light","lightPublished":31,"lightAccepted":28,
        "lightEncoded":0,"lightSuppressed":0,"lightQueueRefused":0})
    );
}

#[test]
fn fhd_remote_interruption_without_stop_keeps_the_pending_challenge() {
    let start = Instant::now();
    let trace =
        Trace { started: start, step: "renew", role: Some("light"), boundaries: 2, refused: 0 };
    let light = Ice {
        remote: true,
        checks: 12,
        proofs: 11,
        sent_at: Some(start + Duration::from_secs(5)),
        verified_at: Some(start + Duration::from_millis(4400)),
        ..Default::default()
    };
    let main = Ice::default();
    let now = start + Duration::from_millis(6000);
    let message = trace.interruption(false, [&main, &light], now);
    assert_eq!(message["code"], "host.error");
    assert_eq!(message["step"], "renew");
    assert_eq!(message["role"], "light");
    assert_eq!(message["elapsedMs"], 6000);
    assert_eq!(message["boundaries"], 2);
    assert_eq!(message["light"]["checks"], 12);
    assert_eq!(message["light"]["proofs"], 11);
    assert_eq!(message["light"]["checkAgeMs"], 1000);
    assert_eq!(message["light"]["verifiedAgeMs"], 1600);
    assert!(message["viewer"]["checkAgeMs"].is_null());
    assert_eq!(trace.interruption(true, [&main, &light], now)["code"], "host.timeout");
}

#[test]
fn fhd_remote_failure_uses_socket_role_and_drops_untrusted_fields() {
    let ice = Ice { remote: true, answered: true, checks: 1, ..Ice::default() };
    let mut msg = json!({"type":"stop","role":"viewer","reason":"probe","failure":{
        "code":"pair.state","pairState":"in-progress","localType":"private","remoteType":"srflx",
        "proofs":99,"role":"viewer","raw":"private"}});
    let row = failure("light", &ice, &msg);
    assert_eq!(row["role"], "light");
    assert_eq!(row["code"], "pair.state");
    assert_eq!(row["pairState"], "in-progress");
    assert_eq!(row["proofs"], 0);
    assert!(!row.to_string().contains("private"));
    for code in [
        "expired.check",
        "expired.sample",
        "expired.stats",
        "expired.consume",
        "expired.transport",
        "expired.generation",
        "expired.recheck",
        "expired.settle",
    ] {
        msg["failure"]["code"] = json!(code);
        assert_eq!(failure("light", &ice, &msg)["code"], code);
    }
    msg["failure"]["code"] = json!("expired.private");
    assert_eq!(failure("light", &ice, &msg)["code"], "unknown");
    msg["failure"]["code"] = json!("local.port.private");
    msg["failure"]["pairState"] = json!("private");
    msg["reason"] = json!("private");
    let clean = failure("light", &ice, &msg);
    assert_eq!(clean["code"], "unknown");
    assert!(!clean.to_string().contains("private"));
}

#[test]
fn fhd_remote_video_errors_are_closed_categories() {
    for code in [
        "video.config",
        "video.bitstream",
        "video.queue",
        "video.decode",
        "video.decoder",
        "video.output",
        "video.timestamp",
        "video.size",
        "video.draw",
        "video.present",
        "queue.frames",
        "queue.bytes",
        "queue.age",
        "queue.decoder",
        "video.private",
        "queue.private",
    ] {
        let msg = json!({"failure":{"code":code,"raw":"private"}});
        let row = failure(VIEWER, &Ice::default(), &msg);
        assert_eq!(row["code"], if code.ends_with("private") { "unknown" } else { code });
        assert!(!row.to_string().contains("private"));
    }
}

#[test]
fn fhd_remote_only_public_udp_reflexive() {
    let valid = "candidate:1 1 UDP 123 8.8.8.8 54321 typ srflx raddr 0.0.0.0 rport 0";
    assert!(endpoint(valid).is_some());
    assert!(local_port(valid).is_none());
    for bad in [
        "127.0.0.1",
        "192.168.0.1",
        "100.64.1.2",
        "169.254.5.6",
        "224.0.0.1",
        "0.0.0.0",
        "localhost",
        "192.0.2.1",
    ] {
        assert!(endpoint(&valid.replace("8.8.8.8", bad)).is_none());
    }
    for bad in [
        valid.replace("UDP", "TCP"),
        valid.replace("srflx", "relay"),
        valid.replace("54321", "0"),
        format!("{valid}\n{valid}"),
    ] {
        assert!(endpoint(&bad).is_none());
    }
}

#[test]
fn fhd_remote_invitations_cannot_swap_or_repeat() {
    let mut keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let mut start = json!({"type":"start","role":"light","key":"a".repeat(64)});
    assert_eq!(claim(&mut keys, &start), None);
    start["role"] = json!("viewer");
    assert_eq!(claim(&mut keys, &start), Some(0));
    assert_eq!(claim(&mut keys, &start), None);
    start["role"] = json!("light");
    start["key"] = json!("b".repeat(64));
    assert_eq!(claim(&mut keys, &start), Some(1));
}

#[tokio::test]
async fn fhd_remote_handshake_in_reverse_order_without_media() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let domain = "test.invalid";
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let server = tokio::spawn(admit(listener, domain.into(), keys.clone()));
    timeout(Duration::from_secs(5),async {
        for (path,proto,ok) in [("/","https",true),("/keep-fhd-remote.mjs","https",true),
            ("/keep-fhd-worklet.mjs?retry=1","https",true),
            ("/keep-fhd-worklet.mjs?retry=2","https",false),
            ("/keep-fhd-remote-run.mjs","https",false),("/","http",false)]{
            let mut stream=TcpStream::connect(addr).await.unwrap();
            stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: {domain}\r\nX-Forwarded-Proto: {proto}\r\n\r\n").as_bytes()).await.unwrap();
            let mut body=String::new();
            stream.read_to_string(&mut body).await.unwrap();
            assert_eq!(body.starts_with("HTTP/1.1 200 OK"),ok);
            if ok && path.contains("worklet") {assert!(body.ends_with(include_str!("../../scripts/keep-fhd-worklet.mjs")));}
            if ok {assert!(body.contains("connect-src wss://test.invalid;") && body.contains("no-store"));}
        }
        let connect=async |side:usize,origin:&str|{
            let mut req=format!("ws://{addr}/ws").into_client_request().unwrap();
            req.headers_mut().insert("host",domain.parse().unwrap());
            req.headers_mut().insert("origin",origin.parse().unwrap());
            req.headers_mut().insert("x-forwarded-proto","https".parse().unwrap());
            let (mut socket,_)=tokio_tungstenite::connect_async(req).await.ok()?;
            let msg=json!({"type":"start","role":IDS[side],"key":keys[side]});
            socket.send(Message::text(msg.to_string())).await.ok()?;
            Some(socket)
        };
        assert!(connect(0,"https://other.invalid").await.is_none());
        let mut light=connect(1,"https://test.invalid").await.unwrap();
        assert!(timeout(Duration::from_millis(80),light.next()).await.is_err());
        let mut duplicate=connect(1,"https://test.invalid").await.unwrap();
        assert!(!matches!(duplicate.next().await,Some(Ok(Message::Text(_)))));
        let mut main=connect(0,"https://test.invalid").await.unwrap();
        for socket in [&mut main,&mut light]{
            assert_eq!(read_event(socket.next().await).unwrap(),json!({"type":"ready"}));
            socket.send(Message::text(r#"{"type":"ready"}"#)).await.unwrap();
        }
        let links=server.await.unwrap().unwrap();
        assert_eq!(links.map(|l|l.id),IDS);
    }).await.unwrap();
}

async fn entry_socket(
    addr: SocketAddr,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>> {
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert("host", "test.invalid".parse().unwrap());
    req.headers_mut().insert("origin", "https://test.invalid".parse().unwrap());
    req.headers_mut().insert("x-forwarded-proto", "https".parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

#[tokio::test]
async fn fhd_remote_interruption_reaches_both_pages_before_light_offer() {
    for (cause, expected) in [("lag", "lag"), ("stall", "stall"), ("private", "host")] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
        let server = tokio::spawn(admit(listener, "test.invalid".into(), keys.clone()));
        let mut main = entry_socket(addr).await;
        let mut light = entry_socket(addr).await;
        for (i, socket) in [&mut main, &mut light].into_iter().enumerate() {
            let msg = json!({"type":"start","role":IDS[i],"key":keys[i]});
            socket.send(Message::text(msg.to_string())).await.unwrap();
        }
        for socket in [&mut main, &mut light] {
            assert_eq!(read_event(socket.next().await).unwrap(), json!({"type":"ready"}));
            socket.send(Message::text(r#"{"type":"ready"}"#)).await.unwrap();
        }
        let mut links = timeout(Duration::from_secs(2), server).await.unwrap().unwrap().unwrap();
        let closing = tokio::spawn(async move {
            let snapshot = json!({"sender":{"reason":cause},"raw":"private"});
            shutdown(None, &mut links, Some(&snapshot)).await;
        });
        // O PC não responde. Isso não pode impedir o aviso ao celular.
        for socket in [&mut light, &mut main] {
            let event = timeout(Duration::from_millis(500), socket.next()).await.unwrap();
            assert_eq!(read_event(event).ok(), Some(json!({"type":"stop","reason":expected})));
        }
        light.close(None).await.unwrap();
        if cause != "lag" {
            main.close(None).await.unwrap();
        }
        timeout(Duration::from_secs(2), closing).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn fhd_remote_shutdown_recovers_only_the_final_filtered_partial() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let socket = serve_at(stream, Lab::Delivery, Some("test.invalid")).await.unwrap().unwrap();
        let mut link =
            Link { id: VIEWER, socket, ice: Ice { remote: true, proofs: 1, ..Default::default() } };
        notify(&mut link, "lag").await
    });
    let mut page = entry_socket(addr).await;
    page.send(Message::text(r#"{"type":"proof","partial":{"elapsedMs":100}}"#)).await.unwrap();
    assert_eq!(read_event(page.next().await).unwrap(), json!({"type":"stop","reason":"lag"}));
    let stop = json!({"type":"stop","failure":{"code":"private"},
        "partial":{"role":"light","elapsedMs":150,"presented":8,"raw":"private"}});
    let _ = page.send(Message::text(stop.to_string())).await;
    let row = timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
    assert_eq!(row, Some(json!({"role":VIEWER,"elapsedMs":150,"presented":8})));
}

#[tokio::test]
async fn fhd_remote_stop_after_ready_cancels_before_the_second_reply() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let server = tokio::spawn(admit(listener, "test.invalid".into(), keys.clone()));
    let connect = async |side: usize| {
        let mut socket = entry_socket(addr).await;
        let msg = json!({"type":"start","role":IDS[side],"key":keys[side]});
        socket.send(Message::text(msg.to_string())).await.unwrap();
        socket
    };
    let mut main = connect(0).await;
    let mut light = connect(1).await;
    for socket in [&mut main, &mut light] {
        assert_eq!(read_event(socket.next().await).unwrap(), json!({"type":"ready"}));
    }
    main.send(Message::text(r#"{"type":"ready"}"#)).await.unwrap();
    main.send(Message::text(r#"{"type":"stop","reason":"hidden"}"#)).await.unwrap();
    let result = timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
    assert_eq!(result.err().unwrap().to_string(), "receptor interrompido");
    assert_eq!(read_event(light.next().await).ok(), Some(json!({"type":"stop","reason":"entry"})));
}

#[tokio::test]
async fn fhd_remote_ping_does_not_replace_invite_or_ready() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let server = tokio::spawn(admit(listener, "test.invalid".into(), keys.clone()));
    let mut socket = entry_socket(addr).await;
    for msg in [
        json!({"type":"start","role":VIEWER,"key":keys[0]}),
        json!({"type":"stop","reason":"hidden"}),
    ] {
        socket.send(Message::Ping(Default::default())).await.unwrap();
        assert!(matches!(
            timeout(Duration::from_secs(1), socket.next()).await.unwrap(),
            Some(Ok(Message::Pong(_)))
        ));
        socket.send(Message::text(msg.to_string())).await.unwrap();
    }
    let result = timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
    assert_eq!(result.err().unwrap().to_string(), "receptor interrompido");
}

#[tokio::test]
async fn fhd_remote_entry_failure_requires_valid_invite_and_never_pairs() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let server = tokio::spawn(admit(listener, "test.invalid".into(), keys.clone()));
    let connect = async |msg: Value| {
        let mut socket = entry_socket(addr).await;
        socket.send(Message::text(msg.to_string())).await.unwrap();
        socket
    };
    let mut msg = json!({"type":"start","role":VIEWER,"key":keys[1],
        "failure":{"code":"audio.module","raw":"private"}});
    let mut wrong = connect(msg.clone()).await;
    assert!(!matches!(
        timeout(Duration::from_secs(1), wrong.next()).await.unwrap(),
        Some(Ok(Message::Text(_)))
    ));
    let mut light = connect(json!({"type":"start","role":"light","key":keys[1]})).await;
    assert!(timeout(Duration::from_millis(80), light.next()).await.is_err());
    msg["key"] = json!(keys[0]);
    let mut main = connect(msg).await;
    assert!(!matches!(
        timeout(Duration::from_secs(1), main.next()).await.unwrap(),
        Some(Ok(Message::Text(_)))
    ));
    let result = timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
    assert_eq!(result.err().unwrap().to_string(), "receptor interrompido");
    assert_eq!(read_event(light.next().await).ok(), Some(json!({"type":"stop","reason":"entry"})));
}

#[test]
fn fhd_remote_light_only_exports_bounded_callback_diagnostics() {
    let row = json!({"elapsedMs":500,"callbacks":16,"callbackAgeMs":12.5,"callbackGaps":1,"mediaStalls":10,
        "repeats":1,"regressions":2,"wrongSize":3,"unreadable":4,
        "patternSeq":987,"mediaTime":55,"pixels":"private"});
    assert_eq!(partial(VIEWER, &row).unwrap(), json!({"role":VIEWER,"elapsedMs":500}));
    assert_eq!(
        partial("light", &row).unwrap(),
        json!({"role":"light","elapsedMs":500,
            "callbacks":16,"callbackAgeMs":12.5,"callbackGaps":1,"mediaStalls":10,"repeats":1,
        "regressions":2,"wrongSize":3,"unreadable":4})
    );
    let bad = json!({"elapsedMs":500,"callbacks":"private","callbackAgeMs":300001,"wrongSize":-1});
    assert_eq!(partial("light", &bad).unwrap(), json!({"role":"light","elapsedMs":500}));
}

#[test]
fn fhd_remote_measurement_requires_explicit_clock_and_host_count() {
    let mut gate = Gate { common_ms: vec![60100; 3], remote_flashes: Some(182), ..Gate::default() };
    gate.references = Some([31, 211]);
    let filtered =
        |msg: &Value| report(VIEWER, msg, &gate, 22000, 420, json!({"total":0})).unwrap();
    let mut msg = json!({"valid":true,"maxSkewMs":5,"sync":{"expected":181}});
    assert_eq!(filtered(&msg)["valid"], false, "relógio omitido");
    msg["clockFailure"] = Value::Null;
    assert_eq!(filtered(&msg)["valid"], true);
    msg["sync"]["expected"] = json!(180);
    assert_eq!(filtered(&msg)["valid"], false, "aviso omitido na borda");
}

#[test]
fn fhd_remote_measurement_keeps_only_bounded_reasons_and_counts() {
    let msg = json!({"valid":false,"clockFailure":"skew","maxSkewMs":280,
        "sync":{"status":"inconclusiva","absent":1,"duplicates":0,"untimed":2,
            "unseen":2,"outside":1,"ptsUs":123,"raw":"private"}});
    let gate = Gate { common_ms: vec![60100; 3], remote_flashes: Some(182), ..Gate::default() };
    let filtered =
        |data: &Value| report("light", data, &gate, 22000, 420, json!({"total":0})).unwrap();
    let clean = filtered(&msg);
    assert_eq!(clean["clockFailure"], "skew");
    assert_eq!(clean["maxSkewMs"], 280);
    assert_eq!(clean["av"], json!({"absent":1,"duplicates":0,"untimed":2,"unseen":2,"outside":1}));
    let bad = filtered(&json!({"clockFailure":"private","maxSkewMs":-3,
        "sync":{"outside":"private","unseen":1000001}}));
    assert!(bad["clockFailure"].is_null() && bad["maxSkewMs"].is_null());
    assert_eq!(bad["av"], json!({}));
}

#[test]
fn fhd_remote_light_cadence_reports_read_failures_not_images() {
    let row = json!({"elapsedMs":0,"transparent":8,"noContrast":2,"badHeader":4,"badPhase":1,
        "badMotion":3,"impossible":4,"pixels":"private","raw":"private","seq":37});
    assert_eq!(
        partial("light", &row).unwrap(),
        json!({"role":"light","elapsedMs":0,
            "transparent":8,"noContrast":2,"badHeader":4,"badPhase":1,"badMotion":3,"impossible":4})
    );
}

#[test]
fn fhd_remote_partial_filters_reassembly_and_audio_diagnostics_by_role() {
    let row = json!({"elapsedMs":700,"reassembled":42,"decoderInputs":39,
        "maxReassemblyPauseMs":120.5,"maxInputPauseMs":140,"idrAfterRequest":2,
        "lastIdrWaitMs":72,"maxIdrWaitMs":118,"pendingIdrMs":20,
        "audioSpanMs":500,"audioPackets":23,"audioLost":2,"audioConcealedMs":40,
        "audioUsefulMs":460,"audioAgeMs":60,"audioBreaks":1,
        "audioLossSpanMs":400,"audioPlcSpanMs":200,"audioUsefulSpanMs":100,
        "raw":"private","ptsUs":999,"statsMs":999,"generation":5});
    let mut expected = json!({"role":"light","elapsedMs":700,"audioSpanMs":500,"audioPackets":23,
        "audioLost":2,"audioConcealedMs":40,"audioUsefulMs":460,"audioAgeMs":60,"audioBreaks":1,
        "audioLossSpanMs":400,"audioPlcSpanMs":200,"audioUsefulSpanMs":100});
    assert_eq!(partial("light", &row).unwrap(), expected);
    expected["role"] = json!(VIEWER);
    for name in [
        "reassembled",
        "decoderInputs",
        "maxReassemblyPauseMs",
        "maxInputPauseMs",
        "idrAfterRequest",
        "lastIdrWaitMs",
        "maxIdrWaitMs",
        "pendingIdrMs",
    ] {
        expected[name] = row[name].clone();
    }
    assert_eq!(partial(VIEWER, &row).unwrap(), expected);
    let invalid = json!({"elapsedMs":500,"decoderInputs":-1,"reassembled":1000001,
        "pendingIdrMs":"private","maxInputPauseMs":300001,"audioPackets":0.5,
        "audioLost":-2,"audioSpanMs":null,"audioAgeMs":-1,"audioConcealedMs":300001,
        "audioLossSpanMs":-1,"audioPlcSpanMs":300001,"audioUsefulSpanMs":"private"});
    assert_eq!(partial(VIEWER, &invalid).unwrap(), json!({"role":VIEWER,"elapsedMs":500}));
}

#[test]
fn fhd_remote_partial_rtp_keeps_separate_observation_spans_only_for_light() {
    let row = json!({"elapsedMs":0,"rtpReceived":75,"rtpReceivedMs":2500,"rtpDroppedMs":1000,
        "nacksMs":500.5,"plisMs":900,"rtpLostMs":1500,"rtpBreaks":1,"timestamp":999999999,
        "generation":77,"decodedMs":null});
    assert_eq!(
        partial("light", &row).unwrap(),
        json!({"role":"light","elapsedMs":0,"rtpReceived":75,"rtpReceivedMs":2500,
            "rtpDroppedMs":1000,"nacksMs":500.5,"plisMs":900,"rtpLostMs":1500,"rtpBreaks":1})
    );
    assert_eq!(partial(VIEWER, &row).unwrap(), json!({"role":VIEWER,"elapsedMs":0}));
    let bad = json!({"elapsedMs":0,"rtpReceivedMs":300001,"nacksMs":-1,"plisMs":"private",
        "rtpBreaks":-1,"rtpLostMs":null,"rtpDroppedMs":[]});
    assert_eq!(partial("light", &bad).unwrap(), json!({"role":"light","elapsedMs":0}));
}

#[test]
fn fhd_remote_light_cadence_never_takes_sender_counters_from_the_browser() {
    let row = json!({"elapsedMs":500,"rtpReceived":23,"rtpLost":2,"nacks":3,"plis":1,
        "senderMs":777,"lightEncoded":800,"lightWrites":799,"sourceDrops":9});
    let clean = partial("light", &row).unwrap();
    assert_eq!(
        clean,
        json!({"role":"light","elapsedMs":500,"rtpReceived":23,"rtpLost":2,"nacks":3,"plis":1})
    );
    assert_eq!(partial(VIEWER, &row).unwrap(), json!({"role":VIEWER,"elapsedMs":500}));
}

#[test]
fn fhd_remote_partial_whitelists_metrics_and_never_trusts_identity() {
    let row = json!({"role":"light","elapsedMs":500,"decodedFps":60,"presentedFps":42.5,
        "maxPauseMs":315,"skipped":8,"gaps":-1,"needIdr":"private","ptsUs":10,"raw":"private",
        "key":"private","address":"private","report":{"valid":true},"rtpDropped":99});
    let clean = partial(VIEWER, &row).unwrap();
    assert_eq!(
        clean,
        json!({"role":VIEWER,"elapsedMs":500,"decodedFps":60,"presentedFps":42.5,
        "maxPauseMs":315,"skipped":8})
    );
    assert!(partial(VIEWER, &json!({"elapsedMs":"private"})).is_none());
    assert!(partial(VIEWER, &json!({"elapsedMs":300001})).is_none());
    let light = partial("light", &row).unwrap();
    assert_eq!(light["rtpDropped"], 99);
    assert!(light.get("skipped").is_none());
}

#[test]
fn fhd_remote_sender_keeps_delay_sources_and_peaks_without_free_text() {
    let row = sender(&json!({"reason":"lag","delays":2,"queueDelays":0,"pendingDelays":1,
        "ackDelays":1,"peakAckAgeMs":253,"peakPendingMs":308,"ackAgeMs":91,"recoveries":3,
        "ptsUs":123,"raw":"private"}));
    assert_eq!(
        row,
        json!({"reason":"lag","delays":2,"queueDelays":0,"pendingDelays":1,
        "ackDelays":1,"peakAckAgeMs":253,"peakPendingMs":308,"ackAgeMs":91,"recoveries":3})
    );
    let bad = sender(&json!({"reason":"private","queueDelays":-1,"pendingDelays":"private",
        "ackDelays":1000001,"peakAckAgeMs":300001,"peakPendingMs":-1}));
    assert_eq!(bad, json!({"reason":null}));
}

#[test]
fn fhd_remote_sender_keeps_reason_and_channel_codes_without_raw_errors() {
    for code in [
        "channel.stop",
        "channel.video.close",
        "channel.video.error",
        "channel.control.close",
        "channel.control.error",
        "channel.protocol",
        "channel.send",
        "channel.epoch",
        "channel.reject",
        "channel.private",
    ] {
        let msg = json!({"failure":{"code":code}});
        assert_eq!(
            failure(VIEWER, &Ice::default(), &msg)["code"],
            if code == "channel.private" { "unknown" } else { code }
        );
    }
    for reason in [
        "lag",
        "stall",
        "route",
        "budget",
        "transport",
        "generation",
        "format",
        "stopped",
        "private",
    ] {
        let lab =
            json!({"reason":reason,"sent":120,"drops":3,"delays":2,"ackAgeMs":260,"raw":"private"});
        let row = sender(&lab);
        assert_eq!(row["reason"], if reason == "private" { Value::Null } else { json!(reason) });
        assert_eq!(row["ackAgeMs"], 260);
        assert_eq!(row["drops"], 3);
        assert!(!row.to_string().contains("private"));
    }
}

#[test]
fn fhd_remote_entry_codes_exclude_free_text() {
    for code in [
        "audio.context",
        "audio.resume",
        "audio.module",
        "audio.node",
        "audio.state",
        "audio.resume.timeout",
        "audio.module.timeout",
        "audio.processor",
        "entry.canvas",
        "entry.peer",
        "audio.private",
    ] {
        let msg = json!({"failure":{"code":code,"raw":"private"}});
        let row = failure(VIEWER, &Ice::default(), &msg);
        assert_eq!(row["code"], if code == "audio.private" { "unknown" } else { code });
        assert!(!row.to_string().contains("private"));
    }
}

#[tokio::test]
async fn fhd_remote_stop_while_waiting_keeps_diagnostic() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let server = tokio::spawn(admit(listener, "test.invalid".into(), keys.clone()));
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert("host", "test.invalid".parse().unwrap());
    req.headers_mut().insert("origin", "https://test.invalid".parse().unwrap());
    req.headers_mut().insert("x-forwarded-proto", "https".parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    for msg in [
        json!({"type":"start","role":"light","key":keys[1]}),
        json!({"type":"stop","reason":"probe","failure":{"code":"hidden","raw":"private"}}),
    ] {
        socket.send(Message::text(msg.to_string())).await.unwrap();
    }
    let result = timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
    assert_eq!(result.err().unwrap().to_string(), "receptor interrompido");
}

#[tokio::test]
async fn fhd_remote_abandoned_invitation_aborts_pairing() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = [Some("a".repeat(64)), Some("b".repeat(64))];
    let server = tokio::spawn(admit(listener, "test.invalid".into(), keys.clone()));
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert("host", "test.invalid".parse().unwrap());
    req.headers_mut().insert("origin", "https://test.invalid".parse().unwrap());
    req.headers_mut().insert("x-forwarded-proto", "https".parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let msg = json!({"type":"start","role":VIEWER,"key":keys[0]});
    socket.send(Message::text(msg.to_string())).await.unwrap();
    socket.close(None).await.unwrap();
    assert!(matches!(timeout(Duration::from_secs(1), server).await, Ok(Ok(Err(_)))));
}
