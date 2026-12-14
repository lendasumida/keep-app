use super::*;
use anyhow::ensure;

const IDS: [&str; 2] = [VIEWER, "light"];
const CHECK_INTERVAL: Duration = Duration::from_millis(500);
const LAST_WINDOW_LIMIT: Duration = Duration::from_secs(75);

#[path = "rtc_fhd_remote.rs"]
mod remote;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "T8: uma rodada autorizada com dois receptores locais"]
async fn fhd_dual_local() {
    assert_eq!(std::env::var("KEEP_FHD_MODE").as_deref(), Ok("dual"));
    let mut running = None;
    let result = tokio::time::timeout(Duration::from_secs(280), async {
        let mut links = Vec::new();
        for id in IDS {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
            eprintln!("Bancada {id}: porta {}", listener.local_addr()?.port());
            let mut socket = accept_lab(listener, Lab::Delivery).await?;
            let msg = read_event(socket.next().await)?;
            ensure!(msg == json!({"type":"start","role":id}));
            links.push(Link { id, socket, ice: Ice::default() });
        }
        let (bench, signals) = Bench::start_mode(OfferCase::R3, 60, true).await?;
        run(running.insert(bench), &mut links, signals, &mut remote::Trace::new()).await
    })
    .await;
    if let Some(bench) = running {
        bench.host.close().await;
        drop(bench);
    }
    // Nunca imprimir os erros do transporte.
    assert!(matches!(result, Ok(Ok(()))), "coleta dupla interrompida");
}

type Incoming = Option<std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>;
fn read_event(event: Incoming) -> Result<Value> {
    let Some(Ok(Message::Text(text))) = event else { anyhow::bail!("controle interrompido") };
    Ok(serde_json::from_str(&text)?)
}

#[derive(Default)]
struct Ice {
    remote: bool,
    mapped: Option<SocketAddr>,
    offered: bool,
    answered: bool,
    host: Option<u16>,
    receiver: Option<u16>,
    applying: Option<futures_util::future::BoxFuture<'static, Result<u16>>>,
    checks: u32,
    proofs: u32,
    filtered: u32,
    sent_at: Option<Instant>,
    verified_at: Option<Instant>,
}

impl Ice {
    // O futuro pertence ao receptor. Se outro braço do select vencer,
    // continuar a mesma aplicação na próxima iteração, sem reenviar o ICE.
    async fn application(&mut self) -> Result<u16> {
        match &mut self.applying {
            Some(apply) => apply.await,
            None => std::future::pending().await,
        }
    }

    // Só agenda a próxima leitura. A autorização e a validade continuam no Host.
    fn renewal(&self, final_round: Option<u32>) -> Option<Instant> {
        if !self.remote || final_round.is_some() || self.proofs == 0 || self.checks != self.proofs {
            return None;
        }
        Some(self.sent_at? + CHECK_INTERVAL)
    }

    fn next_event(&self, final_round: Option<u32>) -> Option<(Instant, IceEvent)> {
        if !self.remote {
            return None;
        }
        if let Some(at) = self.renewal(final_round) {
            return Some((at, IceEvent::Renew));
        }
        // Um desafio pendente não prolonga a concessão anterior. Também
        // vigiar a prova de saída enquanto se aguarda o relatório.
        let issued = self.verified_at.or(self.sent_at)?;
        Some((issued + fhd_lab::ROUTE_LEASE, IceEvent::Expire))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IceEvent {
    Renew,
    Expire,
}

struct Link {
    id: &'static str,
    socket: Socket,
    ice: Ice,
}

impl Link {
    async fn send(&mut self, msg: Value) -> Result<()> {
        let write = send(&mut self.socket, msg);
        if self.ice.remote { remote::write_signal(write).await } else { write.await }
    }

    async fn publish(&mut self, state: Value) -> Result<()> {
        // A página pode continuar respondendo às provas sem devolver stop.
        // A decisão do escritor encerra a dupla por conta própria na T9.
        ensure!(!self.ice.remote || state["lab"]["reason"].is_null(), "emissor interrompido");
        self.send(state).await
    }

    async fn candidate(
        &mut self,
        apply: impl Future<Output = Result<u16>> + Send + 'static,
    ) -> Result<()> {
        ensure!(self.ice.receiver.is_none() && self.ice.applying.is_none());
        if self.ice.remote {
            self.ice.applying = Some(Box::pin(async move {
                tokio::time::timeout(Duration::from_secs(2), apply).await?
            }));
            Ok(())
        } else {
            self.applied(apply.await).await
        }
    }

    async fn applied(&mut self, result: Result<u16>) -> Result<()> {
        self.ice.applying = None;
        let port = result?;
        self.send(json!({"type":"applied"})).await?;
        self.ice.receiver = Some(port);
        Ok(())
    }

    async fn signal(&mut self, data: &Value) -> Result<()> {
        let ice = &mut self.ice;
        if data["sdp"].is_object() {
            ensure!(!ice.offered && !embedded(&data["sdp"]));
            ice.offered = true;
            self.send(json!({"type":"offer","sdp":data["sdp"]})).await?;
        } else if ice.remote
            && ice.host.is_none()
            && let Some(line) = data["candidate"]["candidate"].as_str()
            && let Some(addr) = remote::endpoint(line)
        {
            ice.host = Some(addr.port());
            ice.mapped = Some(addr);
            let mut candidate = data["candidate"].clone();
            candidate["candidate"] = json!(remote::canonical(line));
            self.send(json!({"type":"candidate","candidate":candidate})).await?;
        } else if !ice.remote
            && ice.host.is_none()
            && let Some(port) = data["candidate"]["candidate"].as_str().and_then(local_port)
        {
            ice.host = Some(port);
            self.send(json!({"type":"candidate","candidate":data["candidate"]})).await?;
        } else if data["candidate"].is_object() {
            ice.filtered += 1
        }
        Ok(())
    }

    async fn receive(&mut self, host: &Arc<Host>, msg: &Value) -> Result<()> {
        let ice = &mut self.ice;
        match msg["type"].as_str() {
            Some("answer")
                if ice.offered
                    && !ice.answered
                    && msg["sdp"]["type"] == "answer"
                    && !embedded(&msg["sdp"]) =>
            {
                host.handle_signal(self.id, json!({"sdp":msg["sdp"]})).await;
                viewer_connection(host, self.id)?;
                ice.answered = true;
            }
            Some("candidate") if ice.answered && ice.receiver.is_none() && ice.checks == 0 => {
                let c: RTCIceCandidateInit = serde_json::from_value(msg["candidate"].clone())?;
                let (host, id, remote, mapped) = (host.clone(), self.id, ice.remote, ice.mapped);
                self.candidate(async move {
                    if remote {
                        let origin = mapped.ok_or_else(|| anyhow::anyhow!("sem origem"))?;
                        remote::apply(&host, id, origin, c).await
                    } else {
                        let port = local_port(&c.candidate)
                            .ok_or_else(|| anyhow::anyhow!("sem origem"))?;
                        apply_for(&host, id, c).await?;
                        Ok(port)
                    }
                })
                .await?;
            }
            Some("proof") if ice.answered => {
                ensure!(host.t7_reply(self.id, msg).await);
                ice.proofs += 1;
                ice.verified_at = ice.sent_at;
            }
            _ => anyhow::bail!("sinal inválido"),
        }
        Ok(())
    }

    async fn state(&mut self, bench: &Bench, dropped: u32) -> Result<()> {
        let ice = &mut self.ice;
        let mut pair = false;
        if ice.answered
            && (!ice.remote || ice.receiver.is_some())
            && let Some(port) = ice.host
        {
            let (verified, check) = bench.host.t7_check(self.id, port, ice.receiver).await?;
            pair = verified;
            if let Some(msg) = check {
                ice.sent_at = Some(Instant::now());
                ice.checks += 1;
                self.send(msg).await?;
            }
        }
        let ice = &self.ice;
        ensure!(pair || ice.proofs == 0);
        let mut state = bench.viewer_state(self.id)?;
        let status = bench.pipeline.control.status();
        state["localPair"] = json!(pair);
        state["iceChecks"] = json!(ice.checks);
        state["iceProofs"] = json!(ice.proofs);
        state["iceFiltered"] = json!(ice.filtered);
        state["hardware"] = json!(status.hardware);
        state["encoded"] = json!(status.frames);
        state["sourceDrops"] = json!(status.dropped_frames);
        state["audioDrops"] = if ice.remote {
            remote::audio_status(dropped, &bench.host.audio_faults)["total"].clone()
        } else {
            json!(dropped)
        };
        self.publish(state).await
    }
}

async fn run(
    bench: &Bench,
    links: &mut [Link],
    mut signals: mpsc::UnboundedReceiver<Value>,
    trace: &mut remote::Trace,
) -> Result<()> {
    let host = &bench.host;
    let feedback = bench.feedback();
    tokio::pin!(feedback);
    let mut encoder = OpusEncoder::new()?;
    let start = Instant::now();
    let mut audio = tokio::time::interval_at(
        (start + FRAME_DURATION + Duration::from_millis(4)).into(),
        FRAME_DURATION,
    );
    let mut at = Duration::ZERO;
    let mut marker = 0u16;
    let mut onset = None;
    let mut tick = tokio::time::interval(CHECK_INTERVAL);
    let mut gate = Gate::new(host.remote_lab);
    let mut joined = false;
    let mut departed = false;
    let mut verified = false;
    let mut final_round = [None; 2];
    let mut peak = 0;
    loop {
        let active = if joined && !departed { 2 } else { 1 };
        let renewal = links[..active]
            .iter()
            .enumerate()
            .filter_map(|(side, link)| {
                link.ice.next_event(final_round[side]).map(|(at, event)| (at, side, event))
            })
            .min_by_key(|&(at, _, _)| at);
        trace.at("wait", None);
        let last_limit = gate.last_limit();
        let (main, light) = links.split_at_mut(1);
        let (main, light) = (&mut main[0], &mut light[0]);
        let (side, event) = tokio::select! {
            _=&mut feedback=>{
                trace.at("encoder",None);
                anyhow::bail!("encoder")
            },
            // Uma resposta após o tick de 500 ms já pode liberar a próxima
            // solicitação. Não aguardar outro tick nem sobrepor desafios.
            (side,event)=async {
                let Some((at,side,event))=renewal else {return std::future::pending().await};
                tokio::time::sleep_until(at.into()).await;
                (side,event)
            }=>{
                if event==IceEvent::Expire {
                    trace.at("expired",Some(side));
                    anyhow::bail!("prova expirada")
                }
                let link=&mut links[side];
                let closing=if side==0 {verified} else {gate.complete()};
                if closing {
                    final_round[side]=Some(link.ice.checks+1);
                }
                trace.at(if closing {"final-check"} else {"renew"},Some(side));
                link.state(bench,trace.refused).await?;
                continue
            }
            _=audio.tick()=>{
                trace.at("audio",None);
                let begin=start+at;
                ensure!(begin.elapsed()<Duration::from_millis(250));
                if let Some((time,pts,seq))=bench.pipeline.control.status().flash
                    && time>=begin && time<begin+FRAME_DURATION {
                    marker+=1;
                    ensure!(marker<=511);
                    onset=Some(time);
                    let msg=json!({"type":"flash","ptsUs":pts.as_micros(),"id":marker,"seq":seq});
                    for (side,link) in links.iter_mut().enumerate().take(if joined && !gate.complete(){2}else{1}){
                        trace.at("flash",Some(side));
                        link.send(msg.clone()).await?;
                    }
                    gate.flash(time,marker);
                }
                let pcm=pulse(begin,onset,marker);
                if !host.offer_audio(encoder.encode(&pcm)?.into(),at,Instant::now()) {trace.refused+=1}
                at+=FRAME_DURATION;
                continue
            }
            _=async {
                if let Some(limit)=last_limit {
                    // A última barreira não precisa esperar o próximo tick.
                    let _=tokio::time::timeout_at(limit.into(),tick.tick()).await;
                } else {
                    tick.tick().await;
                }
            }=>{
                trace.at("budget",None);
                {
                    let peers=host.lock();
                    peak=peak.max(host.charged_kbps(&peers));
                    ensure!(peak<=UPLOAD_BUDGET_KBPS);
                    for v in peers.values().filter_map(|p|p.video.as_ref()){
                        ensure!(v.selected==Some(false) || v.charged_kbps()<=RELAY_CEILING_KBPS);
                    }
                }
                for (side,link) in links.iter_mut().enumerate().take(active){
                    let closing=if side==0 {verified} else {gate.complete()};
                    if closing || link.ice.renewal(final_round[side]).is_some() {continue}
                    trace.at("state",Some(side));
                    link.state(bench,trace.refused).await?;
                }
                let now=Instant::now();
                if gate.ready(now){
                    trace.at("measure",None);
                    ensure!(host.connected()==2);
                    let index=gate.issue(now)?;
                    let mut command=json!({"type":"measure","index":index});
                    if host.remote_lab && index==3 {
                        command["references"]=json!(gate.references);
                    }
                    for link in &mut *links {
                        link.send(command.clone()).await?;
                    }
                }
                continue
            }
            Some(msg)=signals.recv()=>{
                trace.at("signal",None);
                let i=IDS.iter().position(|id|msg["to"]==*id).ok_or_else(||anyhow::anyhow!("destino"))?;
                ensure!(i==0 || (joined && !departed));
                links[i].signal(&msg["data"]).await?;
                continue
            }
            result=main.ice.application()=>{
                trace.at("apply",Some(0));
                main.applied(result).await?;
                continue
            }
            result=light.ice.application(),if joined && !departed=>{
                trace.at("apply",Some(1));
                light.applied(result).await?;
                continue
            }
            msg=main.socket.next()=>(0,msg),
            msg=light.socket.next(),if !departed=>(1,msg),
        };
        if host.remote_lab && matches!(event, Some(Ok(Message::Ping(_) | Message::Pong(_)))) {
            continue;
        }
        trace.at("control", Some(side));
        let msg = if host.remote_lab {
            let link = &links[side];
            remote::control(link, event, |row| trace.record_progress(row, bench, link.id))?
        } else {
            read_event(event)?
        };
        match msg["type"].as_str() {
            Some("join") if side == 0 && !joined && links[0].ice.proofs > 0 => {
                ensure!(bench.state()?["lab"]["mode"] == "Data" && host.connected() == 1);
                joined = true;
                host.offer_to(IDS[1].into());
            }
            Some("armed") if joined && links[side].ice.proofs > 0 => gate.arm(side)?,
            Some("boundary") => {
                trace.at("boundary", Some(side));
                let index = msg["index"].as_u64().ok_or_else(|| anyhow::anyhow!("índice"))?;
                gate.ack(side, index, Instant::now())?;
                trace.boundaries = gate.next;
                if gate.complete() && !host.remote_lab {
                    ensure!(host.connected() == 2);
                    links[1]
                        .send(json!({"type":"leave","commonMs":gate.common_ms,"peakKbps":peak}))
                        .await?;
                }
            }
            Some("verified") if side == 0 && departed && !verified => {
                ensure!(host.connected() == 1 && bench.state()?["lab"]["mode"] == "Data");
                verified = true;
                if !host.remote_lab {
                    links[0].send(json!({"type":"done"})).await?;
                }
            }
            Some("stop") if gate.complete() && msg["reason"] == "complete" => {
                trace.at("report", Some(side));
                if host.remote_lab {
                    let link = &mut links[side];
                    ensure!(
                        final_round[side] == Some(link.ice.proofs)
                            && host.t7_current(link.id).await
                    );
                    ensure!(side == 1 || (verified && bench.state()?["lab"]["mode"] == "Data"));
                    let report = remote::report(
                        link.id,
                        &msg["report"],
                        &gate,
                        peak,
                        link.ice.proofs,
                        remote::audio_status(trace.refused, &host.audio_faults),
                    )?;
                    link.send(json!({"type":"accepted"})).await?;
                    eprintln!("KEEP_RESULT {report}");
                }
                if side == 0 {
                    ensure!(verified);
                    return Ok(());
                }
                host.remove(IDS[1]);
                departed = true;
                ensure!(host.connected() == 1);
                links[0]
                    .send(json!({"type":"departed","commonMs":gate.common_ms,"peakKbps":peak}))
                    .await?;
            }
            _ => {
                let link = &mut links[side];
                if msg["type"] == "proof" {
                    trace.at("proof", Some(side))
                }
                link.receive(host, &msg).await?;
                if host.remote_lab
                    && msg["type"] == "proof"
                    && let Some(row) = remote::eligible_partial(link, &msg)
                {
                    trace.record_progress(row, bench, link.id);
                }
                if msg["type"] == "proof" && final_round[side] == Some(link.ice.proofs) {
                    trace.at("final-proof", Some(side));
                    ensure!(host.t7_current(link.id).await);
                    let command = if side == 1 {
                        ensure!(host.connected() == 2);
                        json!({"type":"leave","commonMs":gate.common_ms,"peakKbps":peak})
                    } else {
                        ensure!(verified && host.connected() == 1);
                        json!({"type":"done"})
                    };
                    link.send(command).await?;
                }
            }
        }
    }
}

// O instante do último recibo é posterior às duas leituras. O próximo
// comando precede ambas as leituras seguintes, mesmo se os relógios diferem.
#[derive(Default)]
struct Gate {
    armed: [bool; 2],
    received: [bool; 2],
    pending: bool,
    next: u64,
    last: Option<Instant>,
    common_ms: Vec<u64>,
    remote_flashes: Option<u16>,
    common_start: Option<Instant>,
    first_reference: Option<u16>,
    last_flash: Option<(Instant, u16)>,
    references: Option<[u16; 2]>,
}

impl Gate {
    fn new(remote: bool) -> Self {
        Self { remote_flashes: remote.then_some(0), ..Self::default() }
    }
    fn last_limit(&self) -> Option<Instant> {
        if self.next == 3 && !self.pending && self.remote_flashes.is_some() {
            return self.last.map(|last| last + LAST_WINDOW_LIMIT);
        }
        None
    }
    fn flash(&mut self, now: Instant, id: u16) {
        if (1..=3).contains(&self.next)
            && !(self.next == 3 && self.pending)
            && self.last_limit().is_none_or(|limit| now <= limit)
            && let Some(start) = self.common_start
            && now >= start
            && let Some(n) = &mut self.remote_flashes
        {
            *n += 1;
            if now.duration_since(start) >= Duration::from_millis(400) {
                self.first_reference.get_or_insert(id);
            }
            self.last_flash = Some((now, id));
        }
    }
    fn arm(&mut self, side: usize) -> Result<()> {
        anyhow::ensure!(side < 2 && !self.armed[side]);
        self.armed[side] = true;
        Ok(())
    }
    fn ready(&self, now: Instant) -> bool {
        self.armed == [true; 2]
            && !self.pending
            && !self.complete()
            && self.last.is_none_or(|t| {
                let elapsed = now.duration_since(t);
                // O padrão gera um flash a cada 60 imagens, não a cada segundo.
                // Na última janela reservar um a cada borda de 400 ms. Contar
                // emissões, nunca esperar que o receptor acerte um par perdido.
                let short = self.next == 3 && self.remote_flashes.is_some_and(|n| n < 182);
                elapsed >= Duration::from_millis(60100) && (!short || elapsed >= LAST_WINDOW_LIMIT)
            })
    }
    fn issue(&mut self, now: Instant) -> Result<u64> {
        anyhow::ensure!(self.ready(now));
        // Fixar as duas margens pelo relógio da origem. O atraso individual
        // de um aviso WSS não pode retirar um par da medição de um receptor.
        if self.next == 3
            && let (Some(first), Some((at, last))) = (self.first_reference, self.last_flash)
        {
            let trim = u16::from(now.duration_since(at) < Duration::from_millis(400));
            self.references = Some([first, last - trim]);
        }
        if let Some(prev) = self.last {
            self.common_ms.push(now.duration_since(prev).as_millis() as u64);
        }
        self.pending = true;
        self.received = [false; 2];
        Ok(self.next)
    }
    fn ack(&mut self, side: usize, index: u64, now: Instant) -> Result<()> {
        anyhow::ensure!(self.pending && index == self.next && side < 2 && !self.received[side]);
        self.received[side] = true;
        if self.received == [true; 2] {
            if index == 0 && self.remote_flashes.is_some() {
                self.common_start = Some(now);
            }
            self.last = Some(now);
            self.pending = false;
            self.next += 1;
        }
        Ok(())
    }
    fn complete(&self) -> bool {
        self.next == 4
    }
}

#[test]
fn fhd_remote_measurement_waits_for_enough_common_flashes_but_is_bounded() {
    let mut gate = Gate::new(true);
    let start = Instant::now();
    gate.arm(0).unwrap();
    gate.arm(1).unwrap();
    for i in 0..3 {
        let at = start + Duration::from_millis(i * 60100);
        assert_eq!(gate.issue(at).unwrap(), i);
        gate.ack(0, i, at).unwrap();
        if i == 0 {
            // O aquecimento e a espera pelo segundo recibo não são comuns.
            for _ in 0..40 {
                gate.flash(at, 1);
            }
        }
        gate.ack(1, i, at).unwrap();
        for _ in 0..59 {
            gate.flash(at, 1);
        }
    }
    assert!(!gate.ready(start + Duration::from_millis(180300)));
    assert!(!gate.ready(start + Duration::from_millis(195199)));
    assert!(gate.ready(start + Duration::from_millis(195200)));
    for _ in 0..4 {
        gate.flash(start + Duration::from_secs(184), 1);
    }
    assert!(!gate.ready(start + Duration::from_secs(185)));
    gate.flash(start + Duration::from_secs(186), 1);
    assert_eq!(gate.issue(start + Duration::from_secs(186)).unwrap(), 3);
    gate.flash(start + Duration::from_secs(187), 1);
    assert_eq!(
        gate.remote_flashes,
        Some(182),
        "a espera pelos recibos finais não gera referências comuns"
    );
    assert_eq!(gate.common_ms, [60100, 60100, 65800]);
}

#[test]
fn fhd_remote_measurement_pins_the_two_edges_by_source_time() {
    let start = Instant::now();
    for (edge_ms, expected) in [(399, [32, 211]), (400, [31, 212]), (500, [31, 212])] {
        let mut gate = Gate::new(true);
        gate.arm(0).unwrap();
        gate.arm(1).unwrap();
        for i in 0..3 {
            let now = start + Duration::from_secs(61 * i);
            gate.issue(now).unwrap();
            gate.ack(0, i, now).unwrap();
            gate.ack(1, i, now).unwrap();
            if i == 0 {
                gate.flash(start + Duration::from_millis(edge_ms), 31);
            }
            for j in 1..=60 {
                gate.flash(now + Duration::from_millis(500 + 1000 * j), (31 + i * 60 + j) as u16);
            }
        }
        let end = start + Duration::from_secs(183);
        gate.flash(end - Duration::from_millis(edge_ms), 212);
        assert_eq!(gate.issue(end).unwrap(), 3);
        assert_eq!(gate.remote_flashes, Some(182));
        assert_eq!(gate.references, Some(expected));
    }
}

#[test]
fn fhd_remote_measurement_cannot_count_after_the_wait_limit() {
    let start = Instant::now();
    let mut gate = Gate {
        armed: [true; 2],
        next: 3,
        last: Some(start),
        common_start: Some(start),
        remote_flashes: Some(181),
        ..Gate::default()
    };
    gate.flash(start + Duration::from_millis(75001), 182);
    assert_eq!(gate.issue(start + Duration::from_millis(75200)).unwrap(), 3);
    assert_eq!(gate.remote_flashes, Some(181), "um tick atrasado não amplia a coleta");
}

#[test]
fn fhd_dual_requires_two_distinct_receipts_before_each_minute() {
    let mut gate = Gate::default();
    let t = Instant::now();
    assert!(!gate.ready(t));
    assert!(gate.ack(0, 0, t).is_err());
    gate.arm(0).unwrap();
    assert!(gate.arm(0).is_err());
    assert!(!gate.ready(t));
    gate.arm(1).unwrap();
    for i in 0..4 {
        let at = t + Duration::from_secs(i * 62);
        assert!(gate.ready(at));
        assert_eq!(gate.issue(at).unwrap(), i);
        assert!(gate.ack(1, i + 1, at).is_err());
        gate.ack(1, i, at).unwrap();
        assert!(gate.ack(1, i, at).is_err());
        assert!(!gate.ready(at + Duration::from_secs(61)));
        gate.ack(0, i, at + Duration::from_secs(1)).unwrap();
        assert!(!gate.ready(at + Duration::from_millis(60999)));
        assert_eq!(gate.complete(), i == 3);
    }
    assert!(!gate.ready(t + Duration::from_secs(300)));
    assert_eq!(gate.common_ms, [61000; 3]);
}

#[tokio::test]
async fn fhd_dual_light_has_own_route_without_channels() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut host = local_host(tx, Arc::default(), OfferCase::R3).await.unwrap();
    let cfg = Arc::get_mut(&mut host).unwrap();
    cfg.t7 = true;
    cfg.fhd_viewer = Some(VIEWER.into());
    host.offer_to("light".into());
    tokio::time::timeout(Duration::from_secs(4), async {
        while let Some(msg) = rx.recv().await {
            if msg["data"]["sdp"].is_object() {
                return;
            }
        }
        panic!("sem oferta")
    })
    .await
    .unwrap();
    {
        let peers = host.lock();
        let video = peers["light"].video.as_ref().unwrap();
        assert!(video.fhd.is_none() && video.t7_route.is_some());
    }
    host.close().await;
}
