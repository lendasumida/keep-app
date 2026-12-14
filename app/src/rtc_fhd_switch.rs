// B3. Switch pertence ao PeerVideo e só é consultado sob Host::peers.
// O escritor sobrevive à remoção do Peer até terminar a escrita residente.
use super::*;
use VideoProfile::{Light, Main};
use tokio::time::{sleep, timeout};

pub(super) const LAG: Duration = Duration::from_millis(250);
// Prazo de remontagem da T9, a partir do primeiro fragmento no receptor.
const ASSEMBLY: Duration = Duration::from_millis(100);
const STALL: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(5);

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
enum LabMode {
    #[default]
    Rtp,
    Preparing,
    Data,
    Returning,
}

struct Pending {
    frame: OutboundVideo,
    at: Instant,
    chain: u64,
    delay_round: u32,
}

enum Delay {
    Queue,
    Ack,
    Pending,
}

#[derive(Default)]
pub(in crate::rtc) struct Switch {
    pub(in crate::rtc) remote_timing: bool,
    pub(in crate::rtc) cut: bool,
    pub(in crate::rtc) light_epoch: Option<u64>,
    pub(in crate::rtc) light_accepted: u64,
    pub(in crate::rtc) configured: u32,
    mode: LabMode,
    pair: Option<RTCIceCandidatePair>,
    residual: bool,
    sps: Option<[u8; 3]>,
    epoch: u32,
    rate: u32,
    main_rate: u32,
    queue: VecDeque<Pending>,
    chain: u64,
    key: bool,
    wake: Arc<tokio::sync::Notify>,
    peak: usize,
    peak_age: Duration,
    buffered: usize,
    slow: bool,
    // Idade do trabalho ainda sem saída, independente da cadeia de IDR.
    waiting_since: Option<Instant>,
    delayed: Option<Instant>,
    delays: u32,
    queue_delays: u32,
    ack_delays: u32,
    pending_delays: u32,
    peak_ack_age: Option<Duration>,
    peak_pending: Option<Duration>,
    drops: u32,
    sent: u32,
    ack: Option<u32>,
    ack_age: Option<Duration>,
    progress: Option<Instant>,
    reason: Option<&'static str>,
}

impl Switch {
    pub(in crate::rtc) fn observe_pair(&mut self, pair: &RTCIceCandidatePair) {
        if self.pair.as_ref() != Some(pair) {
            self.cancel("route");
        }
    }

    pub(in crate::rtc) fn snapshot(&self, now: Instant) -> Value {
        let mut row = json!({"mode":format!("{:?}",self.mode),"epoch":self.epoch,"kbps":self.rate,
            "queued":self.queue.len(),"peakQueue":self.peak,"peakAgeMs":self.peak_age.as_millis(),
            "ageMs":self.queue.front().map(|p|now.saturating_duration_since(p.at).as_millis()),
            "buffered":self.buffered,"sent":self.sent,"presentedSeq":self.ack,
            "ackAgeMs":self.ack_age.map(|age|age.as_millis()),"residual":self.residual,
            "peakAckAgeMs":self.peak_ack_age.map(|age|age.as_millis()),
            "peakPendingMs":self.peak_pending.map(|age|age.as_millis()),
            "queueDelays":self.queue_delays,"ackDelays":self.ack_delays,"pendingDelays":self.pending_delays,
            "delays":self.delays,"drops":self.drops,"reason":self.reason});
        if self.remote_timing {
            row["recoveries"] = json!(self.chain.saturating_sub(1));
        }
        row
    }

    pub(in crate::rtc) fn cancel(&mut self, reason: &'static str) {
        if matches!(self.mode, LabMode::Preparing | LabMode::Data) {
            self.mode = LabMode::Returning;
            self.reason = Some(reason);
            self.queue.clear();
            self.wake.notify_one();
        }
    }

    fn recover(&mut self, host: &Host) {
        self.drops += self.queue.len() as u32;
        self.queue.clear();
        self.chain += 1;
        self.key = true;
        host.request_keyframe(Main);
    }

    fn late(&mut self, host: &Host, now: Instant, source: Delay) {
        self.waiting_since = None;
        self.delays += 1;
        match source {
            Delay::Queue => self.queue_delays += 1,
            Delay::Ack => self.ack_delays += 1,
            Delay::Pending => self.pending_delays += 1,
        }
        if self.delayed.is_some_and(|t| now.saturating_duration_since(t) <= Duration::from_secs(5))
        {
            self.cancel("lag");
        } else {
            self.delayed = Some(now);
            self.recover(host);
        }
    }

    fn expired(&mut self, host: &Host, now: Instant) -> bool {
        let Some(since) = self.waiting_since else { return false };
        let age = now.saturating_duration_since(since);
        self.peak_age = self.peak_age.max(age);
        if age <= LAG {
            return false;
        }
        self.late(host, now, Delay::Queue);
        true
    }

    pub(in crate::rtc) fn capture(
        &mut self,
        host: &Host,
        frame: &OutboundVideo,
        format: Option<(u32, u32, u32)>,
        sets: Option<[u8; 3]>,
        changed: bool,
        now: Instant,
    ) {
        self.main_rate = frame.bitrate_kbps;
        if !matches!(self.mode, LabMode::Preparing | LabMode::Data) {
            return;
        }
        if format != Some((1920, 1080, 60))
            || (changed && sets != self.sps)
            || frame.data.len() > FRAME
            || frame.bitrate_kbps > self.rate
            || frame.bitrate_kbps < crate::bitrate::FLOOR_KBPS
            || (!changed && !h264::nal_types(&frame.data).any(|t| t == 1))
        {
            self.cancel("format");
            return;
        }
        if self.mode != LabMode::Data {
            return;
        }
        // A fila pode encher várias vezes antes que o escritor volte a rodar.
        // Trocar os bytes ou pedir outro IDR não encerra a espera.
        if self.expired(host, now) && self.mode != LabMode::Data {
            return;
        }
        // A T9 pode aguardar o portão do IDR sem nada para escrever. Um
        // delta descartado nessa espera não cria pressão, nem zera a anterior.
        if !self.remote_timing || !self.key || frame.keyframe {
            self.waiting_since.get_or_insert(now);
        }
        if self.queue.len() == 2 {
            self.recover(host);
        }
        if self.key && !frame.keyframe {
            self.drops += 1;
            return;
        }
        self.key = false;
        // Só late() inicia outra rodada de espera. Um estouro da fila
        // troca a cadeia, mas não reinicia a medição do atraso.
        self.queue.push_back(Pending {
            frame: frame.clone(),
            at: now,
            chain: self.chain,
            delay_round: self.delays,
        });
        self.peak = self.peak.max(self.queue.len());
        self.wake.notify_one();
    }
}

pub(in crate::rtc) fn loopback(pair: &RTCIceCandidatePair) -> bool {
    [&pair.local, &pair.remote].into_iter().all(|c| {
        c.typ == RTCIceCandidateType::Host
            && c.port != 0
            && c.address.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
    })
}

impl Channels {
    async fn selected(&self) -> Option<RTCIceCandidatePair> {
        let pc = self.pc.upgrade()?;
        pc.dtls_transport().ice_transport().get_selected_candidate_pair().await
    }
}

impl Host {
    // A concessão vale para mídia ativa. Um escritor em retirada continua
    // integralmente em charged_kbps, inclusive se seu Peer já saiu da sala.
    // As duas condições são simultâneas: total <= 32.000 e
    // total - retiradas <= concessão. Não aumentar a concessão dos peers.
    pub(in crate::rtc) fn retiring_data(&self, peers: &HashMap<String, Peer>) -> u32 {
        let active = self
            .fhd_viewer
            .as_ref()
            .and_then(|id| peers.get(id))
            .and_then(|p| p.video.as_ref())
            .filter(|v| v.lab.mode == LabMode::Data)
            .map_or(0, |v| v.lab.rate);
        self.data_kbps.load(Ordering::Relaxed) - active
    }

    pub(in crate::rtc) fn rtp_budget(&self, peers: &HashMap<String, Peer>, common: u32) -> u32 {
        (common + self.retiring_data(peers)).min(UPLOAD_BUDGET_KBPS)
    }

    // Não reaproveitar a folga transitória entre a autorização e o próximo
    // quadro do encoder de um participante saudável.
    pub(in crate::rtc) fn spare_after_grants(
        &self,
        peers: &HashMap<String, Peer>,
        id: &str,
        budget: u32,
    ) -> u32 {
        let mut used = self.charged_kbps(peers);
        for (name, p) in peers {
            let Some(v) = &p.video else { continue };
            if name == id {
                used -= v.charged_kbps();
            } else {
                used += v.grant[0].max(v.grant[1]).saturating_sub(v.charged_kbps());
            }
        }
        budget.saturating_sub(used)
    }

    fn fhd_spare(&self, peers: &HashMap<String, Peer>, id: &str) -> u32 {
        self.spare_after_grants(peers, id, self.common_kbps.load(Ordering::Relaxed))
    }

    pub(in crate::rtc) fn check_fhd_plan(
        &self,
        peers: &mut HashMap<String, Peer>,
        room: &[rtc_priority::Candidate],
        mut plan: rtc_priority::Plan,
    ) -> rtc_priority::Plan {
        let mut used = self.charged_kbps(peers);
        let mut other = used;
        let mut mains = 0;
        for c in room {
            if let Some(target) = c.target {
                let v = peers[&c.id].video.as_ref().unwrap();
                used += plan.ceilings[target.index()].saturating_sub(v.charged_kbps());
                if target == Main {
                    mains += 1;
                    other -= v.charged_kbps();
                }
            }
        }
        let common = self.common_kbps.load(Ordering::Relaxed);
        if used > common
            && let Some(v) = self
                .fhd_viewer
                .as_ref()
                .and_then(|id| peers.get_mut(id))
                .and_then(|p| p.video.as_mut())
        {
            v.lab.cancel("budget");
        }
        // O cancelamento acima pode iniciar a retirada já nesta decisão.
        // Limitar o encoder compartilhado antes de publicar concessões: as
        // cópias Main substituem suas próprias reservas, não as demais.
        if mains > 0 && self.retiring_data(peers) > 0 {
            let available = self.rtp_budget(peers, common).saturating_sub(other);
            plan.ceilings[0] = plan.ceilings[0].min(available / mains);
        }
        plan
    }

    pub(in crate::rtc) async fn start_fhd(self: &Arc<Self>, id: &str) -> bool {
        let Some((generation, channels)) =
            self.lock().get(id).and_then(|p| Some((p.generation, p.video.as_ref()?.fhd.clone()?)))
        else {
            return false;
        };
        if !channels.open() {
            return false;
        }
        let Some(pair) = channels.selected().await else { return false };
        let writer = {
            let mut peers = self.lock();
            let spare = self.fhd_spare(&peers, id);
            let Some(peer) =
                peers.get_mut(id).filter(|p| p.generation == generation && p.connected())
            else {
                return false;
            };
            if !self.t7 && !loopback(&pair) {
                return false;
            }
            let allowed = peer.permits_data(&pair);
            let Some(v) = peer.video.as_mut() else { return false };
            let Some(stream) = v.router.streams[0] else {
                if v.lab.mode == LabMode::Rtp && v.active(&self.light_generation) {
                    self.request_keyframe(Main);
                }
                return false;
            };
            let rate = v.lab.main_rate.max(v.lab.configured);
            if v.lab.mode != LabMode::Rtp
                || v.lab.residual
                || !allowed
                || v.profile != Light
                || !v.active(&self.light_generation)
                || v.lab.light_epoch != Some(v.epoch.load(Ordering::Acquire))
                || !v.can_request(Light)
                || v.pending.is_some()
                || v.loan_until.is_some()
                || self.probe.lock().unwrap().owner().is_some()
                || stream.format != (1920, 1080, 60)
                || v.lab.main_rate < crate::bitrate::FLOOR_KBPS
                || rate > spare
            {
                return false;
            }
            let Some(epoch) = v.lab.epoch.checked_add(1) else { return false };
            v.lab = Switch {
                remote_timing: self.remote_lab,
                mode: LabMode::Preparing,
                pair: Some(pair),
                sps: Some(stream.sps),
                epoch,
                rate,
                main_rate: v.lab.main_rate,
                configured: v.lab.configured,
                light_epoch: v.lab.light_epoch,
                progress: Some(self.video_now()),
                ..Default::default()
            };
            DataWriter {
                host: Arc::downgrade(self),
                id: id.into(),
                generation,
                epoch,
                stream,
                channels,
                gate: self.gate.clone(),
                wake: v.lab.wake.clone(),
                light: v.grant[1],
                charged: 0,
            }
        };
        tokio::spawn(writer.run());
        true
    }
}

struct DataWriter {
    host: std::sync::Weak<Host>,
    id: String,
    generation: u64,
    epoch: u32,
    stream: Stream,
    channels: Arc<Channels>,
    gate: Arc<quality_test::Gate>,
    wake: Arc<tokio::sync::Notify>,
    light: u32,
    charged: u32,
}

impl DataWriter {
    fn current<'a>(&self, peers: &'a mut HashMap<String, Peer>) -> Option<&'a mut Peer> {
        peers.get_mut(&self.id).filter(|p| {
            p.generation == self.generation
                && p.video.as_ref().is_some_and(|v| v.lab.epoch == self.epoch)
        })
    }

    async fn run(mut self) {
        let [p, c, l] = self.stream.sps;
        let codec = format!("avc1.{p:02x}{c:02x}{l:02x}");
        if self.authorized().await
            && matches!(timeout(STALL, self.channels.hello(self.epoch, &codec)).await, Ok(Ok(())))
        {
            while let Some(host) = self.host.upgrade() {
                let Ok(next) = self.step(&host).await else { break };
                if let Some(frame) = next {
                    if self.write(&host, frame).await.is_err() {
                        break;
                    }
                } else {
                    drop(host);
                    tokio::select! { _=self.wake.notified()=>{}, _=sleep(POLL)=>{} }
                }
            }
        }
        self.finish().await;
    }

    async fn authorized(&self) -> bool {
        let Some(host) = self.host.upgrade() else { return false };
        if !host.t7 {
            return true;
        }
        let Some(pair) = self.channels.selected().await else { return false };
        self.current(&mut host.lock()).is_some_and(|p| p.connected() && p.permits_data(&pair))
    }

    async fn step(&mut self, host: &Host) -> Result<Option<Pending>> {
        ensure!(self.channels.open() && !self.channels.rejected(self.epoch));
        let pair = self.channels.selected().await.ok_or_else(|| anyhow::anyhow!("route"))?;
        let ready = self.channels.ready(self.epoch);
        let mut peers = host.lock();
        ensure!(host.charged_kbps(&peers) <= host.common_kbps.load(Ordering::Relaxed));
        let spare = host.fhd_spare(&peers, &self.id);
        let peer = self
            .current(&mut peers)
            .filter(|p| p.connected() && p.permits_data(&pair))
            .ok_or_else(|| anyhow::anyhow!("peer"))?;
        let v = peer.video.as_mut().unwrap();
        v.lab.observe_pair(&pair);
        let now = host.video_now();
        ensure!(
            v.bound()
                && v.router.streams[0] == Some(self.stream)
                && v.lab.mode != LabMode::Returning
                && v.lab.main_rate <= v.lab.rate
                && host.probe.lock().unwrap().owner().is_none()
        );
        if v.lab.mode == LabMode::Preparing {
            ensure!(now.saturating_duration_since(v.lab.progress.unwrap()) < STALL, "preparo");
            ensure!(v.lab.rate <= spare);
            if !v.lab.cut {
                ensure!(
                    v.profile == Light
                        && v.active(&host.light_generation)
                        && v.loan_until.is_none()
                        && v.pending.is_none()
                        && v.can_request(Light)
                );
                if !ready {
                    return Ok(None);
                }
                v.pause_video();
                v.lab.cut = true;
            }
            if v.in_flight != 0 {
                return Ok(None);
            }
            self.charged = v.lab.rate;
            host.data_kbps.fetch_add(self.charged, Ordering::Relaxed);
            v.lab.mode = LabMode::Data;
            v.lab.progress = Some(now);
            v.lab.recover(host);
        }
        ensure!(ready && self.charged == v.lab.rate && v.paused);
        self.progress(host, &mut v.lab, now, false);
        ensure!(v.lab.mode == LabMode::Data);
        Ok(v.lab.queue.pop_front())
    }

    fn progress(&self, host: &Host, lab: &mut Switch, now: Instant, writing_key: bool) {
        let mut s = self.channels.session.lock().unwrap();
        let mut late = false;
        let mut skipped = false;
        if let Some(batch) = s.presented.take() {
            let au = batch.last;
            let received = batch.received;
            let previous = lab.progress.unwrap();
            let gap = if lab.remote_timing {
                batch.max_gap.max(batch.first_received.saturating_duration_since(previous))
            } else {
                received.saturating_duration_since(previous)
            };
            if gap >= STALL {
                lab.cancel("stall");
                return;
            }
            lab.ack = Some(au.seq);
            lab.progress = Some(received);
            let age = received.saturating_duration_since(au.at);
            lab.ack_age = Some(age);
            lab.peak_ack_age = lab.peak_ack_age.max(Some(batch.max_age));
            // Uma apresentação da rodada anterior ainda confirma progresso,
            // mas a captura ou o escritor já contabilizou aquela espera.
            if au.delay_round == lab.delays {
                if lab.remote_timing {
                    lab.peak_pending = lab.peak_pending.max(batch.expired_pending);
                    skipped = batch.expired_pending.is_some();
                    late = batch.max_wait > LAG;
                } else {
                    late = batch.max_age > LAG;
                }
            }
        }
        let mut current = s.sent.iter().filter(|au| au.delay_round == lab.delays);
        let stalled_motion = current.next().is_some_and(|au| {
            let age = now.saturating_duration_since(au.at);
            lab.peak_pending = lab.peak_pending.max(Some(age));
            let wait = if lab.remote_timing { s.progress_wait(*au, now) } else { age };
            wait > LAG && current.next().is_some()
        });
        if now.saturating_duration_since(lab.progress.unwrap()) >= STALL {
            lab.cancel("stall");
        } else if late || skipped || stalled_motion {
            s.sent.clear();
            // O atraso já invalida a cadeia e solicita uma chave. Não deixar
            // o pedido simultâneo descartar a chave na próxima inspeção.
            if lab.remote_timing {
                s.need_idr = false;
            }
            lab.late(host, now, if late { Delay::Ack } else { Delay::Pending });
        } else if std::mem::take(&mut s.need_idr)
            && !(lab.remote_timing
                && (writing_key || lab.queue.front().is_some_and(|p| p.frame.keyframe)))
        {
            // A captura pode ter recuperado a fila ou o escritor já estar
            // entregando o IDR. Só a cadeia atual atende ao pedido.
            lab.recover(host);
        }
    }

    async fn buffered(&self) -> usize {
        self.channels
            .video
            .buffered_amount()
            .await
            .max(self.gate.data_buffer.load(Ordering::Acquire) as usize)
    }

    async fn write(&self, host: &Host, pending: Pending) -> Result<()> {
        let frame = &pending.frame;
        let pts_us = u64::try_from(frame.time.as_micros())?;
        let seq =
            self.channels.session.lock().unwrap().next.ok_or_else(|| anyhow::anyhow!("seq"))?;
        let au = Au { epoch: self.epoch, seq, pts_us, key: frame.keyframe, bytes: &frame.data };
        let mut parts = None;
        let mut first_write = None;
        loop {
            let amount = self.buffered().await;
            let pair = self.channels.selected().await.ok_or_else(|| anyhow::anyhow!("route"))?;
            ensure!(self.channels.ready(self.epoch));
            let slow = {
                let mut peers = host.lock();
                ensure!(host.charged_kbps(&peers) <= host.common_kbps.load(Ordering::Relaxed));
                let v = self
                    .current(&mut peers)
                    .filter(|p| p.connected() && p.permits_data(&pair))
                    .and_then(|p| p.video.as_mut())
                    .ok_or_else(|| anyhow::anyhow!("peer"))?;
                v.lab.observe_pair(&pair);
                ensure!(
                    v.bound()
                        && v.router.streams[0] == Some(self.stream)
                        && v.paused
                        && v.lab.mode == LabMode::Data
                        && self.charged == v.lab.rate
                        && frame.bitrate_kbps <= self.charged
                );
                let now = host.video_now();
                let lab = &mut v.lab;
                // Antes da primeira escrita + 100 ms, o receptor não pode
                // ter vencido esta chave. Depois, atender ao pedido mesmo
                // se o escritor ainda estiver com os últimos fragmentos.
                let writing_key = frame.keyframe
                    && pending.chain == lab.chain
                    && first_write.is_none_or(|at| now.saturating_duration_since(at) < ASSEMBLY);
                self.progress(host, lab, now, writing_key);
                ensure!(lab.mode == LabMode::Data);
                if lab.expired(host, now) || pending.chain != lab.chain {
                    return Ok(());
                }
                lab.buffered = amount;
                lab.slow = amount >= if lab.slow { 64 * 1024 } else { 256 * 1024 };
                if !lab.slow && parts.is_none() {
                    ensure!(v.last_queued.is_none_or(|last| frame.time > last));
                    parts = Some(self.channels.session.lock().unwrap().admit(au)?);
                    first_write = Some(now);
                    v.last_queued = Some(frame.time);
                }
                lab.slow
            };
            if slow {
                sleep(POLL).await;
                continue;
            }
            let packets = parts.as_mut().unwrap();
            let packet = packets.next().unwrap();
            let last = packets.len() == 0;
            if last {
                // Publicar apenas ao iniciar o último fragmento. Um ACK pode
                // voltar antes de send() concluir. Só este escritor o consome,
                // após sucesso; falha encerra a sessão sem creditar progresso.
                let mut s = self.channels.session.lock().unwrap();
                ensure!(s.ready(self.epoch) && s.sent.len() < 128);
                s.sent.push_back(Sent {
                    seq,
                    pts_us,
                    at: pending.at,
                    delay_round: pending.delay_round,
                });
            }
            ensure!(timeout(LAG, self.channels.video.send(&packet)).await?? == packet.len());
            if host.gate.data_hold.swap(false, Ordering::AcqRel) {
                host.gate.data_entered.notify_one();
                timeout(STALL, host.gate.data_release.notified()).await?;
            }
            if last {
                let mut peers = host.lock();
                if let Some(v) = self.current(&mut peers).and_then(|p| p.video.as_mut()) {
                    v.lab.sent += 1;
                    if pending.chain == v.lab.chain {
                        v.lab.waiting_since = v.lab.queue.front().map(|p| p.at);
                    }
                }
                return Ok(());
            }
        }
    }

    async fn finish(&mut self) {
        let mut stop = json!({"type":"stop","epoch":self.epoch});
        if let Some(host) = self.host.upgrade()
            && let Some(v) = self.current(&mut host.lock()).and_then(|p| p.video.as_mut())
        {
            v.lab.cancel("stopped");
            if v.lab.remote_timing
                && let Some(reason @ ("lag" | "stall")) = v.lab.reason
            {
                stop["reason"] = json!(reason);
            }
        }
        self.channels.session.lock().unwrap().phase = Phase::Closed;
        let _ = timeout(LAG, self.channels.control.send_text(stop.to_string())).await;
        let drained = self.charged == 0
            || timeout(LAG, async {
                while self.buffered().await > 0 {
                    sleep(POLL).await;
                }
            })
            .await
            .is_ok();
        if let Some(host) = self.host.upgrade() {
            let mut peers = host.lock();
            if drained {
                host.data_kbps.fetch_sub(self.charged, Ordering::Relaxed);
                self.charged = 0;
            }
            if let Some(peer) = self.current(&mut peers) {
                let v = peer.video.as_mut().unwrap();
                v.lab.mode = LabMode::Rtp;
                v.lab.residual = !drained;
                v.lab.rate = 0;
                if std::mem::take(&mut v.lab.cut) {
                    v.invalidate();
                    v.prefer_light = true;
                    v.grant[1] = self.light;
                    *peer.reports.lock().unwrap() = Reports::default();
                    if self.light > 0
                        && host.commit_video(
                            &mut peers,
                            &self.id,
                            self.generation,
                            Light,
                            self.light,
                        )
                    {
                        let v = peers.get_mut(&self.id).unwrap().video.as_mut().unwrap();
                        v.resume_video(Light);
                        host.request_keyframe(Light);
                    } else {
                        peers.get_mut(&self.id).unwrap().video.as_mut().unwrap().pause_video();
                    }
                }
            }
        }
        // O retorno não espera indefinidamente a drenagem. Contabilizar a
        // cópia antiga até esvaziar ou encerrar o transporte dessa geração.
        if self.charged > 0 {
            while self.host.strong_count() != 0
                && self
                    .channels
                    .pc
                    .upgrade()
                    .is_some_and(|pc| pc.connection_state() != RTCPeerConnectionState::Closed)
                && self.buffered().await > 0
            {
                sleep(Duration::from_millis(50)).await;
            }
            if let Some(host) = self.host.upgrade() {
                let mut peers = host.lock();
                host.data_kbps.fetch_sub(self.charged, Ordering::Relaxed);
                if let Some(v) = self.current(&mut peers).and_then(|p| p.video.as_mut()) {
                    v.lab.residual = false;
                }
            }
        }
    }
}
