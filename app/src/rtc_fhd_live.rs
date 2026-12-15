//! Autorização bilateral da conexão normal. A resposta é somente a metade
//! remota da prova: o escritor sempre consulta o transporte local de novo.
use super::*;
use sha2::{Digest, Sha256};
use tokio::time::{MissedTickBehavior, interval, timeout};
use webrtc::{
    dtls_transport::dtls_transport_state::RTCDtlsTransportState,
    ice_transport::{ice_protocol::RTCIceProtocol, ice_transport_state::RTCIceTransportState},
};

const PERIOD: Duration = Duration::from_millis(500);
const LEASE: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EndCause {
    Hidden,
    Budget,
    Economy,
    Route,
    Delivery,
    Other,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Extensions {
    pub(super) pause: bool,
    pub(super) capacity: bool,
    pub(super) prepare: bool,
    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) probe: bool,
}

impl Extensions {
    fn supported() -> Self {
        let enabled = cfg!(any(test, feature = "continuity"));
        #[cfg(test)]
        let enabled = enabled && std::env::var("KEEP_TEST_V1").as_deref() != Ok("1");
        #[cfg(test)]
        let measure = enabled && std::env::var("KEEP_TEST_CAPACITY").as_deref() != Ok("0");
        #[cfg(not(test))]
        let measure = enabled;
        #[cfg(test)]
        let prepare = enabled && std::env::var("KEEP_TEST_PREPARE").as_deref() != Ok("0");
        #[cfg(not(test))]
        let prepare = enabled;
        Self {
            pause: enabled,
            capacity: measure,
            prepare,
            #[cfg(test)]
            probe: prepare && measure && std::env::var("KEEP_TEST_PROBE").as_deref() == Ok("1"),
            #[cfg(all(not(test), feature = "capacity-probe"))]
            probe: prepare && measure,
        }
    }

    fn echo(self, ext: &Value) -> Self {
        Self {
            pause: self.pause && ext["pause"].as_u64() == Some(1),
            capacity: self.capacity && ext["capacity"].as_u64() == Some(1),
            prepare: self.prepare && ext["prepare"].as_u64() == Some(1),
            #[cfg(any(test, feature = "capacity-probe"))]
            probe: self.probe
                && self.prepare
                && self.capacity
                && ["probe", "prepare", "capacity"]
                    .iter()
                    .all(|name| ext[*name].as_u64() == Some(1)),
        }
    }

    fn advertise(self, text: &mut Value) {
        if self.pause {
            text["ext"]["pause"] = json!(1);
        }
        if self.capacity {
            text["ext"]["capacity"] = json!(1);
        }
        if self.prepare {
            text["ext"]["prepare"] = json!(1);
        }
        #[cfg(any(test, feature = "capacity-probe"))]
        if self.probe {
            text["ext"]["probe"] = json!(1);
        }
    }
}

pub(in crate::rtc) struct Live {
    generation: u64,
    round: u64,
    pair: Option<RTCIceCandidatePair>,
    pending: VecDeque<(u64, Instant)>,
    verified: Option<Instant>,
    verified_round: Option<u64>,
    pub(in crate::rtc) economy: bool,
    retry: Retry,
    #[cfg(any(test, feature = "capacity-probe"))]
    remeasure_at: Option<Instant>,
    stable_since: Option<Instant>,
    offer: Extensions,
    pub(super) negotiated: Extensions,
    resume_until: Option<Instant>,
    resumed_until: Option<Instant>,
    capacity: capacity::Capacity,
    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) probing: probe::State,
}

fn direct(pair: &RTCIceCandidatePair) -> bool {
    [&pair.local, &pair.remote].iter().all(|c| {
        matches!(c.typ, RTCIceCandidateType::Host | RTCIceCandidateType::Srflx)
            && c.protocol == RTCIceProtocol::Udp
            && c.component == 1
            && c.port != 0
            && !c.address.is_empty()
    })
}

// Identifica somente um endereço que o próprio receptor já sinalizou.
// A prova é opcional e vale só para esta rodada da mesma conexão ICE.
// A autorização continua exigindo o par local e a resposta ao desafio.
fn route_proof(pair: &RTCIceCandidatePair, ufrag: &str, round: u64) -> Option<String> {
    if !direct(pair) {
        return None;
    }
    let remote = &pair.remote;
    let kind = match remote.typ {
        RTCIceCandidateType::Host => "host",
        RTCIceCandidateType::Srflx => "srflx",
        _ => return None,
    };
    let address = remote.address.to_ascii_lowercase();
    let port = remote.port;
    let input = format!("keep-ice-v1|{ufrag}|{round}|udp|1|{kind}|{address}|{port}");
    Some(Sha256::digest(input.as_bytes()).iter().map(|b| format!("{b:02x}")).collect())
}

impl Live {
    pub(in crate::rtc) fn new(generation: u64) -> Self {
        Self {
            generation,
            round: 0,
            pair: None,
            pending: VecDeque::new(),
            verified: None,
            verified_round: None,
            economy: false,
            retry: Retry::default(),
            #[cfg(any(test, feature = "capacity-probe"))]
            remeasure_at: None,
            stable_since: None,
            offer: Extensions::supported(),
            negotiated: Extensions::default(),
            resume_until: None,
            resumed_until: None,
            capacity: capacity::Capacity::default(),
            #[cfg(any(test, feature = "capacity-probe"))]
            probing: Default::default(),
        }
    }

    fn challenge(&mut self, round: u64, viewer_ufrag: Option<&str>, limit: usize) -> String {
        // O mínimo dos dois SDPs pode comportar o eco, mas não a amostra
        // necessária para sair da sondagem. Preservar a troca protegida.
        if limit < 512 {
            self.offer.capacity = false;
            #[cfg(any(test, feature = "capacity-probe"))]
            {
                self.offer.probe = false;
            }
        }
        let mut message = json!({"type":"route_check","round":round});
        if let Some(pair) = &self.pair
            && let Some(fragment) = viewer_ufrag
            && let Some(proof) = route_proof(pair, fragment, round)
        {
            message["proof"] = Value::String(proof);
        }
        self.offer.advertise(&mut message);
        message.to_string()
    }

    pub(super) fn revoke(&mut self) {
        #[cfg(any(test, feature = "capacity-probe"))]
        {
            self.remeasure_at = None;
            self.probing.revoke();
        }
        self.pending.clear();
        self.verified = None;
        self.verified_round = None;
        self.capacity.suspend();
        self.stable_since = None;
        self.resumed_until = None;
    }

    pub(in crate::rtc) fn invalidate(&mut self) {
        self.revoke();
        self.capacity = capacity::Capacity::default();
        self.negotiated = Extensions::default();
        self.pair = None;
        self.resume_until = None;
    }

    pub(super) fn can_pause(&self, round: Option<u64>, now: Instant) -> bool {
        self.negotiated.pause
            // O aviso pode cruzar a próxima pergunta. Só revoga a última
            // prova aceita ou uma pergunta ainda válida, nunca uma anterior.
            && round.is_none_or(|n| {
                self.verified_round == Some(n) || self.pending.iter().any(|&(r, at)| {
                    r == n && now.saturating_duration_since(at) < LEASE
                })
            })
            && self.verified.is_some_and(|at| now.saturating_duration_since(at) < LEASE)
    }

    pub(in crate::rtc) fn observe(&mut self, pair: Option<&RTCIceCandidatePair>) {
        if self.pair.as_ref() != pair {
            self.invalidate();
            self.pair = pair.cloned();
        }
    }

    // Até três desafios podem estar simultaneamente dentro da validade.
    // Trocar o par invalida todos, inclusive se o ICE voltar ao par anterior.
    pub(in crate::rtc) fn check(
        &mut self,
        pair: Option<&RTCIceCandidatePair>,
        now: Instant,
    ) -> Option<u64> {
        self.observe(pair);
        if self.round >= (1 << 53) - 1 {
            self.invalidate();
            return None;
        }
        self.round += 1;
        while self.pending.len() >= 3
            || self.pending.front().is_some_and(|&(_, at)| now - at >= LEASE)
        {
            self.pending.pop_front();
        }
        self.pending.push_back((self.round, now));
        Some(self.round)
    }

    pub(in crate::rtc) fn reply(&mut self, generation: u64, msg: &Value, now: Instant) {
        if self.generation != generation || msg["type"] != "route_status" {
            return;
        }
        let Some(round) = msg["round"].as_u64() else { return };
        let Some(i) = self.pending.iter().position(|&(n, _)| n == round) else { return };
        let sent = self.pending[i].1;
        self.pending.drain(..=i);
        if now - sent >= LEASE {
            return;
        }
        let previous = self.negotiated;
        self.negotiated = self.offer.echo(&msg["ext"]);
        let preference = msg["preference"].as_str();
        if matches!(preference, Some("light" | "auto"))
            && msg["direct"].is_boolean()
            && msg["full"].is_boolean()
        {
            self.economy = preference == Some("light");
        }
        if (previous.pause && !self.negotiated.pause)
            || (previous.prepare && !self.negotiated.prepare)
        {
            self.revoke();
            self.resume_until = None;
            return;
        }
        let authorized = preference == Some("auto")
            && msg["direct"] == true
            && msg["full"] == true
            && self.pair.as_ref().is_some_and(direct);
        #[cfg(any(test, feature = "capacity-probe"))]
        {
            let expired = self.verified.is_some_and(|at| now - at >= LEASE);
            let withdrawn = !self.negotiated.probe || !authorized || expired;
            if withdrawn {
                self.remeasure_at = None;
            }
            if withdrawn || self.verified.is_none() {
                self.probing.revoke();
            }
        }
        if !authorized || self.verified.is_none_or(|at| now - at >= LEASE) {
            self.stable_since = authorized.then_some(now);
            // A hipótese é consumida uma única vez na prova de retorno. A
            // preparação continua dependente da prova e do recuo reais.
            self.resumed_until = if authorized && self.negotiated.pause {
                self.resume_until.take().filter(|&limit| now < limit)
            } else {
                None
            };
        }
        if self.economy || msg["direct"] != true || !self.negotiated.pause {
            self.resume_until = None;
        }
        self.verified = authorized.then_some(sent);
        self.verified_round = authorized.then_some(round);
    }

    fn measure(&mut self, generation: u64, msg: &Value, now: Instant, lab: &Switch) {
        // A resposta só é amostrada uma vez, depois da autorização desta
        // geração e rodada. Estatísticas jamais renovam a prova por conta própria.
        let before = self.verified_round;
        self.reply(generation, msg, now);
        if !self.negotiated.capacity || self.verified.is_none() {
            self.capacity.suspend();
            return;
        }
        if before == self.verified_round {
            return;
        }
        let Some(sent) = self.verified else { return };
        let (main_kbps, main_since, queue_bytes) = lab.delivery_sample(now);
        let decision = self.capacity.observe(
            capacity::Sample {
                remote: &msg["sample"],
                sent,
                main_kbps,
                main_since,
                queue_bytes: Some(queue_bytes),
            },
            now,
        );
        self.observe_capacity(decision);
        #[cfg(test)]
        if std::env::var("KEEP_TEST_TRACE").as_deref() == Ok("1") {
            route_trace(
                generation,
                None,
                self.verified_round,
                "capacity",
                Some(queue_bytes),
                &self.capacity.snapshot(now).to_string(),
            );
        }
    }

    pub(super) fn observe_capacity(&mut self, decision: capacity::Decision) {
        if decision == capacity::Decision::Hold {
            // Uma medição negativa do leve rompe a sequência de dúvidas e
            // a hipótese de retorno rápido. Preservar rota, recuo e drenagem.
            self.resumed_until = None;
            #[cfg(any(test, feature = "capacity-probe"))]
            self.probing.revoke();
        }
    }

    pub(super) fn proof_deadline(&self) -> Option<Instant> {
        self.verified.map(|sent| sent + LEASE)
    }

    pub(in crate::rtc) fn allowed(
        &self,
        generation: u64,
        pair: &RTCIceCandidatePair,
        now: Instant,
    ) -> bool {
        self.generation == generation
            && !self.economy
            && self.verified.is_some_and(|at| now - at < LEASE)
            && self.pair.as_ref() == Some(pair)
            && direct(pair)
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn probe_round(&self, now: Instant) -> Option<u64> {
        self.verified_round.filter(|_| {
            self.negotiated.probe
                && !self.economy
                && self.verified.is_some_and(|at| now.saturating_duration_since(at) < LEASE)
        })
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn can_start_probe(&self, now: Instant, nack: Option<Instant>) -> bool {
        self.capacity.ready_after_repair(now, nack)
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn probe_inputs(&self, now: Instant) -> (bool, bool, Option<u32>) {
        (
            self.resumed_until.is_some_and(|until| now < until),
            self.capacity.healthy_light(now),
            self.capacity.useful_light(now),
        )
    }

    #[cfg(any(test, feature = "standby"))]
    pub(super) fn standby_eligible(&self, now: Instant) -> bool {
        #[cfg(test)]
        if std::env::var("KEEP_TEST_WARM_RTP").as_deref() != Ok("1") {
            return false;
        }
        self.negotiated.probe
            && self.negotiated.prepare
            && self.negotiated.capacity
            && !self.economy
            && self.capacity.long_light(now)
    }

    pub(super) fn admit_preparation(&self, now: Instant) -> bool {
        // O vídeo leve saudável é só um piso. A sobreposição pode resolver
        // a incerteza, mas uma conclusão negativa impede nova pressão.
        !self.negotiated.prepare
            || !self.negotiated.capacity
            || !matches!(
                self.capacity.decision(now),
                capacity::Decision::Hold | capacity::Decision::ReturnLight
            )
    }

    pub(super) fn ready(&self, now: Instant) -> bool {
        // A retirada de suporte no navegador não elimina um recuo já em curso.
        #[cfg(any(test, feature = "capacity-probe"))]
        if !self.probing.retry_ready(now, self.verified_round) {
            return false;
        }
        let ready = self.retry.ready(now);
        // Só antecipar a medição no mesmo par. Na admissão, probe_or_admit
        // exige confirmação nova para a taxa atual. As duas saídas sem
        // confirmação (retorno da aba e dúvidas) esperam o prazo integral.
        #[cfg(any(test, feature = "capacity-probe"))]
        let ready = ready
            || self.remeasure_at.is_some_and(|at| now >= at)
                && self.probe_round(now).is_some()
                && self.resumed_until.is_none()
                && !self.probing.needs_trial()
                && self.capacity.healthy_light(now)
                && self.can_start_probe(now, None);
        ready
            && self
                .stable_since
                .is_some_and(|at| now - at >= PERIOD || self.resumed_until.is_some())
    }

    pub(super) fn pause(&mut self, now: Instant, healthy: bool) {
        // Registrar a hipótese no par atual, antes de drenar o escritor. Uma
        // troca de rede durante a drenagem também a apaga definitivamente.
        self.resume_until = (healthy && self.can_pause(None, now) && !self.economy)
            .then_some(now + Duration::from_secs(10));
        self.revoke();
    }

    pub(super) fn finished(&mut self, now: Instant, playback: Duration, cause: EndCause) {
        // Só há uma tentativa ativa por conexão. Uma nova admissão, mesmo
        // após perder o saldo, requer outra medição. Preservar uma eventual
        // pausa posterior que ainda aguarda a primeira prova de retorno.
        self.resumed_until = None;
        if matches!(cause, EndCause::Hidden | EndCause::Budget) {
            return;
        }
        // A rota continua respondendo durante o recuo em 540p. Só a
        // apresentação sustentada do principal comprova a recuperação.
        if playback >= Duration::from_secs(30) {
            self.retry.recovered();
        }
        self.retry.failed(now, VideoProfile::Main);
        // No último degrau de 30 s, deixar até 10 s para medir e preparar.
        // Reter apenas a identidade do par. Troca, pausa ou perda de suporte
        // extinguem a antecipação. Nenhuma autorização atravessa a falha.
        #[cfg(any(test, feature = "capacity-probe"))]
        let remeasure = {
            let at = now + Duration::from_secs(20);
            if cause == EndCause::Delivery && self.negotiated.probe && !self.retry.ready(at) {
                self.pair.take().map(|pair| (at, pair))
            } else {
                None
            }
        };
        self.invalidate();
        #[cfg(any(test, feature = "capacity-probe"))]
        if let Some((at, pair)) = remeasure {
            self.pair = Some(pair);
            self.remeasure_at = Some(at);
        }
    }

    // A cópia participa da audiência Main, mas sua reserva é do escritor.
    pub(in crate::rtc) fn candidate(
        id: &str,
        generation: u64,
        rate: u32,
    ) -> rtc_priority::Candidate {
        rtc_priority::Candidate {
            id: id.into(),
            generation,
            fixed_main_kbps: rate,
            direct: true,
            main: true,
            known_main: true,
            light: Some(false),
            active: Some(VideoProfile::Main),
            protected: true,
            stable: true,
            prefer_light: false,
            negative: false,
            target: None,
            proof: 0,
            main_block: None,
            probe_block: None,
        }
    }
}

impl PeerVideo {
    pub(in crate::rtc) fn check_delivery_route(
        &mut self,
        pair: Option<&RTCIceCandidatePair>,
        now: Instant,
    ) -> Option<u64> {
        let live = self.live.as_mut()?;
        let round = live.check(pair, now);
        // Uma escrita em espera pode acordar antes do callback de ICE.
        // Revogar sob o mesmo lock em que a prova perdeu a validade.
        if pair.is_none_or(|p| !live.allowed(live.generation, p, now)) {
            self.lab.cancel("route");
        }
        round
    }
}

impl Peer {
    pub(super) fn transport_connected(
        &self,
        connection: &std::sync::Weak<RTCPeerConnection>,
    ) -> bool {
        let Some(pc) = &self.pc else { return false };
        let dtls = pc.dtls_transport();
        self.connected()
            && Arc::as_ptr(pc) == connection.as_ptr()
            && dtls.state() == RTCDtlsTransportState::Connected
            && matches!(
                dtls.ice_transport().state(),
                RTCIceTransportState::Connected | RTCIceTransportState::Completed
            )
    }

    pub(in crate::rtc) fn permits_data(&self, pair: &RTCIceCandidatePair) -> bool {
        let Some(video) = &self.video else { return false };
        if let Some(live) = &video.live {
            return video.selected == Some(false)
                && live.allowed(self.generation, pair, Instant::now())
                && video.fhd.as_ref().is_some_and(|c| {
                    c.open() && self.transport_connected(&c.pc) && video.lab.accepts(c)
                })
                && video.binding.lock().unwrap().paused.as_ref().is_some_and(|paused| !paused());
        }
        #[cfg(test)]
        return self.permits_lab_data(pair);
        #[cfg(not(test))]
        false
    }
}

impl Host {
    pub(crate) fn enable_adaptive_delivery(&mut self) {
        self.adaptive_delivery = true;
    }

    pub(in crate::rtc) fn revoke_excess_data(&self, peers: &mut HashMap<String, Peer>) {
        if !self.adaptive_delivery {
            return;
        }
        let common = self.common_kbps.load(Ordering::Relaxed);
        #[cfg(any(test, feature = "capacity-probe"))]
        if self.probe_kbps.load(Ordering::Acquire) > 0
            && self.charged_kbps(peers) > self.rtp_budget(peers, common)
        {
            // Sob a trava, cancelar a carga opcional antes de qualquer mídia.
            for live in peers.values_mut().filter_map(|p| p.video.as_mut()?.live.as_mut()) {
                if live.probing.busy() {
                    live.probing.revoke();
                }
            }
        }
        if self.data_kbps.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut used = self.charged_kbps(peers) - self.retiring_data(peers);
        if used > common {
            // Ceder o adicional do leve antes de retirar um principal.
            // A cobrança de escrita em voo permanece em charged_kbps().
            for v in peers.values_mut().filter_map(|p| p.video.as_mut()) {
                if v.lab.standby_running() {
                    let before = v.charged_kbps();
                    v.drop_standby();
                    used -= before.saturating_sub(v.charged_kbps());
                    if used <= common {
                        return;
                    }
                }
            }
            let mut active: Vec<_> = peers
                .values_mut()
                .filter_map(|p| {
                    let v = p.video.as_mut()?;
                    (v.lab.active_rate() > 0).then_some((p.generation, &mut v.lab))
                })
                .collect();
            active.sort_by_key(|(generation, _)| std::cmp::Reverse(*generation));
            for (_, switch) in active {
                used -= switch.active_rate();
                switch.cancel("budget");
                if used <= common {
                    break;
                }
            }
        }
    }

    pub(super) fn route_status(&self, id: &str, generation: u64, reply: &Value) {
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(id).filter(|p| p.generation == generation) else { return };
        let Some(v) = &mut peer.video else { return };
        let Some(live) = &mut v.live else { return };
        #[cfg(test)]
        let issued =
            live.pending.iter().find(|(n, _)| Some(*n) == reply["round"].as_u64()).map(|p| p.1);
        let now = Instant::now();
        live.measure(generation, reply, now, &v.lab);
        #[cfg(test)]
        route_trace(
            generation,
            None,
            reply["round"].as_u64(),
            "proof",
            None,
            match issued {
                None => "ignored",
                Some(at) if now.saturating_duration_since(at) >= LEASE => "late",
                Some(_) if live.verified.is_none() => "denied",
                _ => "accepted",
            },
        );
        let authorized = live.verified.is_some();
        // A admissão durante o recuo depende da sonda também entre o
        // ready e o primeiro desenho. A apresentação estabelecida segue
        // os critérios de entrega, independentemente de novas sondagens.
        #[cfg(any(test, feature = "capacity-probe"))]
        let authorized = authorized
            && (!v.lab.preparing_overlap()
                || live.retry.ready(now)
                || live.negotiated.probe && live.remeasure_at.is_some());
        if !authorized {
            v.lab.cancel(if live.economy { "economy" } else { "route" });
        } else if v.lab.preparing_overlap() && !live.admit_preparation(now) {
            v.lab.cancel("lag");
        } else {
            #[cfg(any(test, feature = "standby"))]
            if v.lab.standby_running()
                && (!live.negotiated.probe
                    || !live.negotiated.prepare
                    || !live.negotiated.capacity
                    || live.capacity.standby_pressure(now)
                    || v.lab.standby_due(now) && !live.capacity.healthy_standby(now))
            {
                v.drop_standby();
            }
        }
    }

    // O Peer guarda o JoinHandle e encerra a rotina na substituição ou saída.
    // Não esperar a consulta ICE dentro de callbacks da própria pilha.
    pub(in crate::rtc) fn monitor_delivery(
        self: &Arc<Self>,
        id: String,
        generation: u64,
        channels: Arc<Channels>,
    ) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut ticks = interval(PERIOD);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                let _due = ticks.tick().await;
                match channels.control.ready_state() {
                    RTCDataChannelState::Open => {}
                    RTCDataChannelState::Closing | RTCDataChannelState::Closed => break,
                    _ => continue,
                }
                #[cfg(test)]
                let tick = Instant::now();
                let Ok(limit) = channels.message_limit().await else { continue };
                let pair = channels.selected().await;
                #[cfg(test)]
                let selected = Instant::now();
                let Some(host) = weak.upgrade() else { break };
                #[cfg(test)]
                let trace;
                let (text, attempt) = {
                    let mut peers = host.lock();
                    let Some(peer) = peers.get_mut(&id).filter(|p| p.generation == generation)
                    else {
                        break;
                    };
                    let pair = pair.as_ref().filter(|_| peer.transport_connected(&channels.pc));
                    let Some(v) = &mut peer.video else { break };
                    let now = Instant::now();
                    let Some(round) = v.check_delivery_route(pair, now) else { break };
                    let Some(live) = &mut v.live else { break };
                    #[cfg(test)]
                    {
                        trace = (round, now, live.verified);
                    }
                    let attempt = !v.lab.cut
                        && v.incompatible
                        && live.ready(now)
                        && pair.is_some_and(|p| live.allowed(generation, p, now));
                    let mut text = live.challenge(round, peer.viewer_ufrag.as_deref(), limit);
                    if text.len() > limit.min(512) {
                        live.offer = Extensions::default();
                        text = live.challenge(round, peer.viewer_ufrag.as_deref(), limit);
                    }
                    if text.len() > limit.min(512) {
                        live.invalidate();
                        v.lab.cancel("route");
                        break;
                    }
                    (text, attempt)
                };
                #[cfg(test)]
                let mark = |event: &str, size: Option<usize>, result: &str| {
                    let epoch = if event == "start" {
                        None
                    } else {
                        channels.session.lock().unwrap().epoch
                    };
                    route_trace(generation, epoch, Some(trace.0), event, size, result);
                };
                #[cfg(test)]
                mark(
                    "tick",
                    None,
                    &format!(
                        "late={} pair={} lock={} age={}",
                        tick.saturating_duration_since(_due.into_std()).as_millis(),
                        selected.duration_since(tick).as_millis(),
                        trace.1.duration_since(selected).as_millis(),
                        trace
                            .2
                            .map(|v| trace.1.saturating_duration_since(v).as_millis() as i64)
                            .unwrap_or(-1)
                    ),
                );
                #[cfg(test)]
                mark("send", None, "begin");
                let sent =
                    matches!(timeout(PERIOD, channels.control.send_text(text)).await, Ok(Ok(_)));
                #[cfg(test)]
                if std::env::var("KEEP_TEST_TRACE").as_deref() == Ok("1") {
                    let sample = Duration::from_millis(1);
                    mark(
                        "sent",
                        timeout(sample, channels.control.buffered_amount()).await.ok(),
                        if sent { "ok" } else { "failed" },
                    );
                    mark(
                        "video",
                        timeout(sample, channels.video.buffered_amount()).await.ok(),
                        "buffered",
                    );
                }
                if sent && attempt && host.is_current(&id, generation) {
                    #[cfg(test)]
                    mark("start", None, "begin");
                    let _started = host.start_fhd(&id).await;
                    #[cfg(test)]
                    mark("start", None, if _started { "writer" } else { "skipped" });
                }
            }
        })
    }
}

#[cfg(test)]
mod proof_tests {
    use super::*;
    use webrtc::ice_transport::ice_candidate::RTCIceCandidate;

    fn route_for_probe() -> (Live, RTCIceCandidatePair) {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.13".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let mut live = Live::new(1);
        live.offer = Extensions { probe: true, prepare: true, capacity: true, pause: true };
        (live, RTCIceCandidatePair::new(endpoint.clone(), endpoint))
    }

    fn light_proof(live: &mut Live, pair: &RTCIceCandidatePair, at: Instant, patch: &Value) {
        let round = live.check(Some(pair), at).unwrap();
        let mut status = json!({"type":"route_status","round":round,"preference":"auto","direct":true,"full":true,
             "ext":{"pause":1,"prepare":1,"capacity":1,"probe":1},
             "sample":{"ms":500,"video":125000,"data":0,"loss":0,"audioLoss":0,"concealed":0}});
        if let Some(fields) = patch.as_object() {
            for (k, value) in fields {
                status[k] = value.clone();
            }
        }
        live.measure(1, &status, at, &Switch::default());
    }

    #[test]
    fn fhd_probe_same_pair_withdrawal_preserves_only_the_recent_damage() {
        let t = Instant::now();
        for reason in ["pause", "hidden", "support"] {
            let (mut live, pair) = route_for_probe();
            light_proof(
                &mut live,
                &pair,
                t,
                &json!({"sample":{"ms":500,"video":125000,"data":0,"loss":1}}),
            );
            assert!(!live.can_start_probe(t, None));
            match reason {
                "pause" => live.pause(t, false),
                "hidden" => light_proof(&mut live, &pair, t + PERIOD, &json!({"full":false})),
                _ => light_proof(
                    &mut live,
                    &pair,
                    t + PERIOD,
                    &json!({"ext":{"pause":1,"prepare":1}}),
                ),
            }
            assert!(live.capacity.useful_light(t + PERIOD).is_none());
            light_proof(&mut live, &pair, t + PERIOD * 2, &Value::Null);
            assert!(
                !live.can_start_probe(t + PERIOD * 4 - Duration::from_millis(1), None),
                "{reason}"
            );
            assert!(live.can_start_probe(t + PERIOD * 4, None));
        }
    }

    fn delivery_retries(t: Instant, cause: EndCause) -> (Live, RTCIceCandidatePair) {
        let (mut live, pair) = route_for_probe();
        for seconds in [0, 5, 15, 35] {
            let now = t + Duration::from_secs(seconds);
            light_proof(&mut live, &pair, now, &Value::Null);
            live.finished(now, Duration::ZERO, cause);
            assert!(!live.allowed(1, &pair, now));
        }
        (live, pair)
    }

    #[test]
    fn fhd_probe_remeasures_only_after_twenty_seconds_of_the_last_delivery_backoff() {
        let t = Instant::now();
        let (mut live, pair) = delivery_retries(t, EndCause::Delivery);
        let at = t + Duration::from_secs(55);
        light_proof(&mut live, &pair, at - PERIOD * 2, &Value::Null);
        light_proof(&mut live, &pair, at - PERIOD, &Value::Null);
        assert!(!live.ready(at - Duration::from_millis(1)));
        light_proof(&mut live, &pair, at, &Value::Null);
        assert!(!live.retry.ready(at));
        assert!(live.ready(at));
        for reason in [EndCause::Route, EndCause::Economy, EndCause::Other] {
            let (mut other, pair) = delivery_retries(t, reason);
            light_proof(&mut other, &pair, at - PERIOD, &Value::Null);
            light_proof(&mut other, &pair, at, &Value::Null);
            assert!(!other.ready(at));
            assert!(other.ready(at + Duration::from_secs(10)));
        }
        live.finished(at, Duration::from_secs(30), EndCause::Delivery);
        assert!(!live.retry.ready(at + Duration::from_secs(4)));
        assert!(live.retry.ready(at + Duration::from_secs(5)));
    }

    #[test]
    fn fhd_probe_no_early_retry_after_pause_pair_change_or_support_withdrawal() {
        let t = Instant::now();
        let at = t + Duration::from_secs(55);
        for change in ["pair", "pause", "full", "support", "loss", "missing", "resume", "expired"] {
            let (mut live, mut pair) = delivery_retries(t, EndCause::Delivery);
            light_proof(&mut live, &pair, at - PERIOD, &Value::Null);
            light_proof(&mut live, &pair, at, &Value::Null);
            assert!(live.ready(at));
            match change {
                "pair" => {
                    pair.remote.port += 1;
                    live.observe(Some(&pair));
                    pair.remote.port -= 1;
                }
                "pause" => live.pause(at, true),
                "expired" => {
                    light_proof(&mut live, &pair, at + LEASE, &Value::Null);
                    light_proof(&mut live, &pair, at + LEASE + PERIOD, &Value::Null);
                    assert!(!live.ready(at + LEASE + PERIOD));
                    continue;
                }
                "full" => light_proof(&mut live, &pair, at + PERIOD, &json!({"full":false})),
                "support" => light_proof(
                    &mut live,
                    &pair,
                    at + PERIOD,
                    &json!({"ext":{"pause":1,"prepare":1,"capacity":1}}),
                ),
                "loss" => light_proof(
                    &mut live,
                    &pair,
                    at + PERIOD,
                    &json!({"sample":{"ms":500,"video":125000,"data":0,"loss":1}}),
                ),
                "missing" => light_proof(&mut live, &pair, at + PERIOD, &json!({"sample":null})),
                _ => live.resumed_until = Some(at + Duration::from_secs(5)),
            }
            assert!(!live.ready(at + PERIOD), "{change}");
            if change != "missing" {
                light_proof(&mut live, &pair, at + PERIOD * 2, &Value::Null);
                light_proof(&mut live, &pair, at + PERIOD * 3, &Value::Null);
                assert!(!live.ready(at + PERIOD * 3), "{change}");
            }
            assert!(live.ready(at + Duration::from_secs(10)), "{change}");
        }
    }

    #[test]
    fn fhd_probe_pair_loss_clears_damage_but_does_not_grant_permission() {
        let mut live = Live::new(1);
        let now = Instant::now();
        let d = json!({"ms":500,"video":125000,"data":0,"loss":1});
        let damage = live.capacity.observe(
            capacity::Sample {
                remote: &d,
                sent: now,
                main_kbps: 12000,
                main_since: None,
                queue_bytes: None,
            },
            now,
        );
        live.observe_capacity(damage);
        assert!(!live.can_start_probe(now, None));
        live.invalidate();
        assert!(live.can_start_probe(now, None));
        assert!(live.probe_round(now).is_none());
    }

    #[test]
    fn fhd_live_a_stable_route_without_presentations_does_not_reset_the_retry_delay() {
        let direct = RTCIceCandidate {
            address: "192.0.2.10".into(),
            port: 2000,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            component: 1,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(direct.clone(), direct);
        let mut live = Live::new(1);
        let mut now = Instant::now();
        for wait in [5, 10, 20, 30, 30] {
            // Autorização renovada a cada meio segundo mesmo em RTP leve.
            for _ in 0..=wait * 2 {
                let round = live.check(Some(&pair), now).unwrap();
                let msg = json!({"type":"route_status","round":round,"preference":"auto",
                    "direct":true,"full":true});
                live.reply(1, &msg, now);
                now += PERIOD;
            }
            assert!(live.ready(now));
            live.finished(now, Duration::ZERO, EndCause::Delivery);
            assert!(!live.retry.ready(now + Duration::from_secs(wait) - PERIOD));
            assert!(live.retry.ready(now + Duration::from_secs(wait)));
        }
        live.finished(now, Duration::from_millis(29999), EndCause::Delivery);
        assert!(!live.retry.ready(now + Duration::from_secs(29)));
        live.finished(now, Duration::from_secs(30), EndCause::Delivery);
        assert!(!live.retry.ready(now + Duration::from_secs(4)));
        assert!(live.retry.ready(now + Duration::from_secs(5)));
    }

    #[test]
    fn fhd_live_hidden_preserves_failed_history_and_requires_a_new_direct_round() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.4".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let status = |round: u64| json!({"type":"route_status","round":round,"direct":true,"preference":"auto","full":true,"ext":{"pause":1,"unsupported":1}});
        for seconds in [1, 5, 30] {
            let mut live = Live::new(1);
            live.offer.pause = true;
            let now = Instant::now();
            live.finished(now, Duration::ZERO, EndCause::Delivery);
            let ready = now + Duration::from_secs(5);
            let round = live.check(Some(&pair), ready).unwrap();
            live.reply(1, &status(round), ready);
            assert!(live.can_pause(Some(round), ready));
            assert!(!live.can_pause(Some(round), ready + LEASE));
            let in_flight = live.check(Some(&pair), ready + PERIOD).unwrap();
            // O envio do desafio seguinte pode cruzar a pausa.
            assert!(live.can_pause(Some(round), ready + PERIOD));
            assert!(!live.can_pause(Some(round - 1), ready + PERIOD));
            assert!(live.can_pause(Some(in_flight), ready + PERIOD));
            live.pause(ready + PERIOD, true);
            assert!(!live.can_pause(Some(in_flight), ready + PERIOD));
            live.finished(ready + PERIOD, Duration::from_secs(40), EndCause::Hidden);
            live.reply(1, &status(in_flight), ready + PERIOD);
            assert!(!live.allowed(1, &pair, ready + PERIOD));
            let shown = ready + PERIOD + Duration::from_secs(seconds);
            assert!(!live.ready(shown));
            let fresh = live.check(Some(&pair), shown).unwrap();
            live.reply(1, &status(fresh), shown);
            assert!(live.allowed(1, &pair, shown));
            assert_eq!(live.ready(shown), seconds < 10);
            assert!(live.ready(shown + PERIOD));
            live.finished(shown + PERIOD, Duration::ZERO, EndCause::Delivery);
            assert!(!live.retry.ready(shown + PERIOD + Duration::from_secs(9)));
            assert!(live.retry.ready(shown + PERIOD + Duration::from_secs(10)));
        }
    }

    #[test]
    fn fhd_live_hidden_new_light_damage_ends_only_the_fast_resume_assumption() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.58".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let mut live = Live::new(1);
        live.offer = Extensions { pause: true, capacity: true, prepare: true, probe: true };
        let status = |n: u64| {
            json!({"type":"route_status","round":n,"direct":true,
            "preference":"auto","full":true,"ext":{"pause":1,"capacity":1,"prepare":1,"probe":1}})
        };
        let t = Instant::now();
        let start = live.check(Some(&pair), t).unwrap();
        live.reply(1, &status(start), t);
        live.pause(t, true);
        let resume = t + Duration::from_secs(1);
        let next = live.check(Some(&pair), resume).unwrap();
        let switch = Switch::default();
        live.measure(1, &status(next), resume, &switch);
        assert!(live.probe_inputs(resume).0);
        let later = resume + PERIOD;
        let latest = live.check(Some(&pair), later).unwrap();
        let mut damaged = status(latest);
        damaged["sample"] = json!({"ms":500,"video":125000,"data":0,
            "loss":1,"audioLoss":0,"concealed":0,"rtt":60});
        live.measure(2, &damaged, later, &switch);
        assert!(live.probe_inputs(later).0);
        live.measure(1, &damaged, later, &switch);
        assert_eq!(live.capacity.decision(later), capacity::Decision::Hold);
        assert!(live.allowed(1, &pair, later));
        assert!(!live.probe_inputs(later).0);
        let last = later + PERIOD;
        let round = live.check(Some(&pair), last).unwrap();
        live.measure(1, &status(round), last, &switch);
        assert!(!live.probe_inputs(last).0);
    }

    #[test]
    fn fhd_live_hidden_does_not_fast_track_economy_or_a_changed_pair() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.5".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let mut pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let mut live = Live::new(1);
        live.offer.pause = true;
        let mut now = Instant::now();
        for change in ["economy", "pair", "unsupported", "missing"] {
            let round = live.check(Some(&pair), now).unwrap();
            let mut status = json!({"type":"route_status","round":round,"direct":true,"preference":"auto","full":true,"ext":{"pause":1}});
            live.reply(1, &status, now);
            live.pause(now, true);
            if change == "pair" {
                pair.remote.port += 1;
            }
            now += Duration::from_secs(1);
            status["round"] = json!(live.check(Some(&pair), now).unwrap());
            if change == "economy" {
                status["preference"] = json!("light");
            }
            if change == "unsupported" {
                status["ext"]["pause"] = json!(2);
            }
            if change == "missing" {
                status.as_object_mut().unwrap().remove("ext");
            }
            live.reply(1, &status, now);
            assert!(!live.ready(now));
            assert_eq!(live.allowed(1, &pair, now), change == "pair");
            // Uma drenagem antiga não pode recriar a hipótese em outra rota.
            live.finished(now, Duration::from_secs(1), EndCause::Hidden);
            assert!(live.resume_until.is_none());
            assert_eq!(live.can_pause(None, now), change == "pair");
            now += PERIOD;
        }
    }

    #[test]
    fn fhd_live_hidden_only_revokes_the_last_verified_or_outstanding_check() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.8".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let start = Instant::now();
        let mut live = Live::new(1);
        live.offer.pause = true;
        let grant = |round: u64| {
            json!({"type":"route_status","round":round,
            "direct":true,"preference":"auto","full":true,"ext":{"pause":1}})
        };
        let first = live.check(Some(&pair), start).unwrap();
        live.reply(1, &grant(first), start);
        let now = start + PERIOD;
        let next = live.check(Some(&pair), now).unwrap();
        assert!(live.can_pause(Some(first), now));
        live.reply(1, &grant(next), now);
        assert!(!live.can_pause(Some(first), now));
        assert!(live.can_pause(Some(next), now));
        live.pause(now, true);
        live.finished(now + PERIOD, Duration::from_secs(2), EndCause::Hidden);
        assert_eq!(live.resume_until, Some(now + Duration::from_secs(10)));
        let fresh = live.check(Some(&pair), now + PERIOD).unwrap();
        let mut downgraded = grant(fresh);
        downgraded.as_object_mut().unwrap().remove("ext");
        live.reply(1, &downgraded, now + PERIOD);
        assert!(!live.allowed(1, &pair, now + PERIOD));
        let fresh = live.check(Some(&pair), now + PERIOD * 2).unwrap();
        downgraded["round"] = json!(fresh);
        live.reply(1, &downgraded, now + PERIOD * 2);
        assert!(live.allowed(1, &pair, now + PERIOD * 2));
    }

    #[test]
    fn fhd_live_hidden_resume_does_not_expire_halfway_through_ready() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.11".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let start = Instant::now();
        let mut live = Live::new(1);
        live.offer.pause = true;
        let grant = |round: u64| {
            json!({"type":"route_status","round":round,"direct":true,
            "preference":"auto","full":true,"ext":{"pause":1}})
        };
        let round = live.check(Some(&pair), start).unwrap();
        live.reply(1, &grant(round), start);
        live.pause(start, true);
        let resume = start + Duration::from_millis(9600);
        let round = live.check(Some(&pair), resume).unwrap();
        live.reply(1, &grant(round), resume);
        assert!(live.ready(resume + Duration::from_millis(390)));
        assert!(live.ready(resume + Duration::from_millis(410)));
        live.revoke();
        let round = live.check(Some(&pair), resume + PERIOD).unwrap();
        live.reply(1, &grant(round), resume + PERIOD);
        assert!(!live.ready(resume + PERIOD));
    }

    #[test]
    fn fhd_live_hidden_fast_path_expires_with_budget_and_after_one_admission() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.15".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let start = Instant::now();
        for cancel in [true, false] {
            let mut live = Live::new(1);
            live.offer.pause = true;
            let grant = |round: u64| {
                json!({"type":"route_status","round":round,
                "direct":true,"preference":"auto","full":true,"ext":{"pause":1}})
            };
            let round = live.check(Some(&pair), start).unwrap();
            live.reply(1, &grant(round), start);
            live.pause(start, true);
            for i in 2..=82 {
                let now = start + PERIOD * i;
                let round = live.check(Some(&pair), now).unwrap();
                live.reply(1, &grant(round), now);
                assert_eq!(
                    live.probe_inputs(now).0,
                    i < 20 && (!cancel || i == 2),
                    "cancel={cancel} tick={i}"
                );
                if i == 2 && cancel {
                    live.finished(now, Duration::ZERO, EndCause::Budget);
                }
            }
        }
    }

    #[test]
    fn fhd_capacity_only_accepts_current_proven_reports() {
        let endpoint = RTCIceCandidate {
            address: "192.0.2.14".into(),
            port: 1234,
            component: 1,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            ..Default::default()
        };
        let mut pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let mut live = Live::new(1);
        live.offer.capacity = true;
        let now = Instant::now();
        let round = live.check(Some(&pair), now).unwrap();
        let mut grant = json!({"type":"route_status","round":round,
            "direct":true,"preference":"auto","full":true,"ext":{"capacity":1},
            "sample":{"ms":500,"video":125000,"data":0,"rtt":100}});
        let switch = Switch::default();
        live.measure(2, &grant, now, &switch);
        assert!(live.capacity.snapshot(now)["lightKbps"].is_null());
        live.measure(1, &grant, now, &switch);
        assert_eq!(live.capacity.snapshot(now)["lightKbps"], 2000);
        assert_eq!(live.capacity.snapshot(now)["decision"], "Measure");
        grant["sample"]["video"] = json!(937500);
        live.measure(1, &grant, now, &switch);
        assert_eq!(live.capacity.snapshot(now)["lightKbps"], 2000);
        pair.remote.port += 1;
        live.observe(Some(&pair));
        assert!(live.capacity.snapshot(now)["lightKbps"].is_null());
        let stale = live.check(Some(&pair), now + PERIOD).unwrap();
        grant["round"] = json!(stale);
        live.measure(1, &grant, now + PERIOD + LEASE, &switch);
        assert!(live.capacity.snapshot(now + PERIOD + LEASE)["lightKbps"].is_null());
    }

    #[test]
    fn fhd_live_small_sctp_limits_measurement_on_either_side() {
        let sctp = |size| {
            advertised(&format!(
                "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=max-message-size:{size}\r\n"
            ))
            .unwrap()
        };
        for (local, remote, measure) in [
            (192, 192, false),
            (192, 16384, false),
            (16384, 192, false),
            (511, 512, false),
            (512, 512, true),
            (16384, 0, true),
        ] {
            let limit = sctp(local).min(sctp(remote));
            let mut live = Live::new(1);
            live.offer = Extensions { pause: true, capacity: true, prepare: true, probe: true };
            let challenge = live.challenge(1, None, limit);
            assert!(challenge.len() <= limit);
            let message: Value = serde_json::from_str(&challenge).unwrap();
            let offered = &message["ext"];
            assert_eq!(offered["pause"], 1);
            assert_eq!(offered["prepare"], 1);
            assert_eq!(offered.get("capacity").is_some(), measure, "{local}/{remote}");
            assert_eq!(offered.get("probe").is_some(), measure, "{local}/{remote}");
            // Uma resposta mais permissiva não pode ativar medições que não oferecemos.
            let echo = live.offer.echo(&json!({"pause":1, "capacity":1, "prepare":1, "probe":1}));
            assert!(echo.pause && echo.prepare);
            assert_eq!(echo.capacity, measure);
            assert_eq!(echo.probe, measure);
        }
    }

    #[test]
    fn fhd_live_proof_matches_the_player_only_for_known_direct_routes() {
        let endpoint = |address: &str, port| RTCIceCandidate {
            address: address.into(),
            port,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            component: 1,
            ..Default::default()
        };
        let mut pair = RTCIceCandidatePair::new(
            endpoint("192.0.2.10", 2000),
            endpoint("keep-test.local", 1001),
        );
        let mut live = Live::new(1);
        let fragment = answer_ufrag("a=ice-ufrag:viewerA1\r\na=ice-ufrag:viewerA1\r\n");
        live.observe(Some(&pair));
        let message: Value = serde_json::from_str(&live.challenge(1, fragment, 512)).unwrap();
        assert_eq!(
            message["proof"],
            "e08af60f312913a41f4b5eaedc71688c2546612c680503d86a796d3dce965f5b"
        );
        let ambiguous = answer_ufrag("a=ice-ufrag:viewerA1\r\na=ice-ufrag:viewerA2\r\n");
        assert!(!live.challenge(1, ambiguous, 512).contains("proof"));
        pair.remote.address = "203.0.113.15".into();
        pair.remote.typ = RTCIceCandidateType::Srflx;
        assert_eq!(
            route_proof(&pair, "viewerA1", 1).unwrap(),
            "c89e78f043332b9d92a09f6ae7a72dce9bb1b1cd20f6ea9ac88223af453a9e5a"
        );
        for kind in [RTCIceCandidateType::Prflx, RTCIceCandidateType::Relay] {
            pair.remote.typ = kind;
            assert!(route_proof(&pair, "viewerA1", 1).is_none());
            pair.remote.typ = RTCIceCandidateType::Host;
            pair.local.typ = kind;
            assert!(route_proof(&pair, "viewerA1", 1).is_none());
            pair.local.typ = RTCIceCandidateType::Host;
        }
    }
}
