// Switch pertence ao PeerVideo e só é consultado sob Host::peers.
// O escritor sobrevive à remoção do Peer até terminar a escrita residente.
use super::*;
use VideoProfile::{Light, Main};
use tokio::time::{sleep, timeout};

pub(super) const LAG: Duration = Duration::from_millis(250);
// Prazo de remontagem a partir do primeiro fragmento no receptor.
const ASSEMBLY: Duration = Duration::from_millis(100);
const STALL: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(5);
const BUFFER_LOW: usize = 64 * 1024;
const BUFFER_START: usize = 128 * 1024;
const BUFFER_HIGH: usize = 256 * 1024;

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
    #[cfg(test)]
    pub(in crate::rtc) remote_timing: bool,
    // A cópia leve em paralelo só existe enquanto as duas taxas têm saldo.
    warm_rtp: bool,
    pub(in crate::rtc) cut: bool,
    overlap: bool,
    // Reserva única do RTP ativo ou do seu retorno, inclusive no cancelamento.
    pub(in crate::rtc) return_kbps: u32,
    return_floor: u32,
    #[cfg(any(test, feature = "standby"))]
    confirmed_total: Option<(u32, Instant)>,
    #[cfg(any(test, feature = "standby"))]
    protected_trial: bool,
    cancelled: Arc<tokio::sync::Notify>,
    pub(in crate::rtc) light_epoch: Option<u64>,
    #[cfg(test)]
    pub(in crate::rtc) light_accepted: u64,
    pub(in crate::rtc) configured: u32,
    mode: LabMode,
    pair: Option<RTCIceCandidatePair>,
    residual: bool,
    sps: Option<[u8; 3]>,
    epoch: u32,
    rate: u32,
    main_rate: u32,
    #[cfg(any(test, feature = "capacity-probe"))]
    offer: Option<(u32, Instant)>,
    queue: VecDeque<Pending>,
    chain: u64,
    key: bool,
    // Há um único escritor. Uma chave já iniciada independe dos próximos
    // deltas, mas não de um atraso, revogação ou pedido de recuperação.
    resident_key: bool,
    // Por época, só após o envio bem-sucedido do último fragmento de um IDR.
    pub(in crate::rtc) key_sent: bool,
    wake: Arc<tokio::sync::Notify>,
    #[cfg(test)]
    peak: usize,
    #[cfg(test)]
    peak_age: Duration,
    #[cfg(test)]
    buffered: usize,
    slow: bool,
    standby_warned: Option<Instant>,
    flight: Flight,
    // Idade do trabalho ainda sem saída, independente da cadeia de IDR.
    waiting_since: Option<Instant>,
    delayed: Option<Instant>,
    delays: u32,
    #[cfg(test)]
    queue_delays: u32,
    #[cfg(test)]
    ack_delays: u32,
    #[cfg(test)]
    pending_delays: u32,
    #[cfg(test)]
    peak_ack_age: Option<Duration>,
    #[cfg(test)]
    peak_pending: Option<Duration>,
    #[cfg(test)]
    drops: u32,
    #[cfg(test)]
    sent: u32,
    #[cfg(test)]
    ack: Option<u32>,
    #[cfg(test)]
    ack_age: Option<Duration>,
    progress: Option<Instant>,
    first_presented: Option<Instant>,
    retry_rtt: Option<Duration>,
    reason: Option<&'static str>,
}

// O buffer SCTP inclui o que viaja normalmente durante um RTT. Aprender
// esse piso para cada época, antes da primeira parcela de cada quadro.
// Um IDR grande ou uma pausa no decoder isoladamente não encerra o fluxo.
#[derive(Default)]
struct Flight {
    baseline: usize,
    frames: u32,
    rising: Option<(Instant, usize)>,
    last: Option<Instant>,
    // Piso, quantidade antes do primeiro fragmento e escrita completa da mesma AU.
    previous: Option<(usize, usize, usize)>,
    partial_growth: Option<usize>,
    early_hint: bool,
    last_rate: u32,
    standby_delta: bool,
}
#[derive(Debug, PartialEq, Eq)]
enum FlightAction {
    Send,
    Hold,
    Stop,
}

impl Flight {
    // Uma confirmação já pode estar voltando quando o buffer sobe.
    // Suspender novas escritas desta imagem por até um ciclo de 60 Hz
    // mais uma verificação. A captura, a rota e o cancelamento continuam.
    fn admission(
        &mut self,
        hold: &mut Option<(Instant, usize)>,
        now: Instant,
        bytes: usize,
        kbps: u32,
        progress: Instant,
    ) -> FlightAction {
        self.early_hint = false;
        if let Some((at, peak)) = *hold {
            if now.saturating_duration_since(at) >= Duration::from_millis(20) {
                return FlightAction::Stop;
            }
            let normal = kbps as usize * 1000 / 480;
            let drained = peak.saturating_sub(bytes) >= normal
                || bytes <= self.baseline.saturating_add(normal / 2);
            if progress >= at && progress <= now && drained {
                self.previous = None;
                self.partial_growth = None;
                self.rising = None;
                *hold = None;
                return FlightAction::Send;
            }
            return FlightAction::Hold;
        }
        if self.stalled(now, bytes, kbps, now.saturating_duration_since(progress)) {
            *hold = Some((now, bytes));
            return FlightAction::Hold;
        }
        FlightAction::Send
    }

    fn committed(&mut self, bytes: usize, standby_delta: bool) {
        self.standby_delta = standby_delta;
        if let Some((_, _, written)) = &mut self.previous {
            *written = bytes;
        }
    }

    fn stalled(&mut self, now: Instant, bytes: usize, kbps: u32, since_ack: Duration) -> bool {
        let spacing = self.last.map(|at| now.saturating_duration_since(at));
        let previous = self.previous.take();
        if spacing.is_some_and(|gap| gap < Duration::from_millis(10)) {
            self.partial_growth = None;
            return false;
        }
        self.last = Some(now);
        self.previous = Some((self.baseline, bytes, 0));
        // Uma rajada sem ACK deixa uma AU inteira a mais na fila. A queda
        // de capacidade ainda drena parte dela. Exigir uma escrita normal,
        // crescimento por dois quadros e atraso na confirmação de desenho.
        let typical = kbps as usize * 1000 / 480;
        // Com a reserva ativa, uma drenagem parcial seguida de uma
        // drenagem parcial ou nula antecipa a fila cheia. Um lote inteiro
        // sem crédito não inicia o sinal. Não somar IDRs nem taxas distintas.
        let prior_growth = self.partial_growth.take();
        let last_rate = std::mem::replace(&mut self.last_rate, kbps);
        if self.frames >= 30
            && self.standby_delta
            && last_rate == kbps
            && spacing.is_some_and(|d| d <= Duration::from_millis(27))
            && let Some((base, prior, written)) = previous
            && written > 0
            && (typical * 3 / 4..=typical * 5 / 4).contains(&written)
        {
            let growth = bytes.saturating_sub(prior);
            if (written / 8..=written).contains(&growth) {
                if since_ack >= Duration::from_millis(35)
                    && bytes >= base.saturating_add(typical * 5 / 4)
                    && prior_growth.is_some_and(|last| last + growth >= typical * 2 / 3)
                {
                    return true;
                }
                if growth < written - written / 64 {
                    self.partial_growth = Some(growth);
                    // O quadro anterior já começou com uma imagem extra
                    // na fila e drenou só em parte. Se o último desenho
                    // não avançou, antecipar apenas o aviso ao RTP leve.
                    self.early_hint = spacing.is_some_and(|gap| since_ack >= gap)
                        && prior >= base.saturating_add(typical)
                        && bytes >= base.saturating_add(typical * 5 / 4);
                }
            }
        }
        // Um atraso isolado na confirmação pode coincidir com a entrega
        // parcial de uma AU em ritmo normal. Exigir mais de três períodos
        // sem progresso aqui. A fila crescente abaixo permanece independente.
        if self.frames >= 30
            && since_ack >= Duration::from_millis(60)
            && spacing.is_some_and(|d| {
                (Duration::from_millis(12)..=Duration::from_millis(27)).contains(&d)
            })
            && let Some((base, prior, written)) = previous
            && written > 0
            && (typical * 3 / 4..=typical * 5 / 4).contains(&written)
            && prior >= base.saturating_add(typical / 2)
            && bytes >= base.saturating_add(typical * 5 / 4)
            && (written / 2..=written * 9 / 10).contains(&bytes.saturating_sub(prior))
        {
            return true;
        }
        let extra = ((kbps as usize * 1000) / 320).max(2 * MESSAGE);
        let rising = self.frames >= 30 && bytes > self.baseline.saturating_add(extra);
        if rising {
            if let Some((start, prior)) = self.rising.replace((now, bytes)) {
                if bytes > prior.saturating_add(extra / 4)
                    && now.saturating_duration_since(start) >= Duration::from_millis(12)
                    && since_ack >= Duration::from_millis(35)
                {
                    return true;
                }
                if bytes <= prior && since_ack < Duration::from_millis(35) {
                    self.baseline = (3 * self.baseline + bytes) / 4;
                }
            }
            return false;
        }
        self.rising = None;
        self.baseline = if self.frames == 0 { bytes } else { (15 * self.baseline + bytes) / 16 };
        self.frames = self.frames.saturating_add(1);
        false
    }
}

#[derive(Clone, Copy)]
struct DataBudget {
    aggregate: u32,
    main: u32,
}

impl DataBudget {
    fn admits(self, main: u32, light: Option<u32>) -> bool {
        main <= self.main
            && match light {
                Some(rate) => reserve_overlap(self.aggregate, rate, main).is_some(),
                None => main <= self.aggregate,
            }
    }
}

fn reserve_overlap(spare: u32, light: u32, main: u32) -> Option<u32> {
    let total = light.checked_add(main)?;
    (light > 0 && main > 0 && total <= spare).then_some(total)
}

impl Switch {
    pub(in crate::rtc) fn controls_rtp(&self) -> bool {
        self.cut || self.return_kbps > 0
    }

    pub(super) fn preparing_overlap(&self) -> bool {
        self.overlap && !self.cut && matches!(self.mode, LabMode::Preparing | LabMode::Data)
    }

    fn allows_write(&self, paused: bool) -> bool {
        self.mode == LabMode::Data
            && if self.cut && !self.warm_rtp {
                paused
            } else {
                self.overlap && self.return_kbps > 0 && !paused
            }
    }

    fn provisional_room(&self, offer: u32, _light: u32) -> bool {
        let fits = |rate: u32, extra: u32| u64::from(rate) * 3 >= u64::from(extra) * 16;
        // Na tentativa sem prova completa, admitir 8 + 1,5 somente
        // enquanto a taxa efetiva respeita a mesma proporção de 3/16.
        // O orçamento ainda deve comportar o teto de 2 Mbps.
        #[cfg(any(test, feature = "standby"))]
        if self.protected_trial
            && _light == crate::bitrate::LIGHT_START_KBPS
            && u64::from(offer) * 100 >= u64::from(self.main_rate) * 95
            && fits(self.main_rate, _light)
        {
            return true;
        }
        fits(offer, crate::bitrate::LIGHT_CEILING_KBPS)
    }

    #[cfg(any(test, feature = "standby"))]
    fn reserve_standby(&self, budget: DataBudget, healthy: bool, now: Instant, light: u32) -> bool {
        let ceiling = crate::bitrate::LIGHT_CEILING_KBPS;
        self.overlap
            && healthy
            && self.retry_rtt.is_some_and(|rtt| rtt >= Duration::from_millis(45))
            && self.offer_kbps(now).is_some_and(|rate| {
                // Sem confirmação, a sobreposição é provisória até termos
                // amostras reais saudáveis dos dois fluxos simultâneos.
                self.confirmed_total.is_some_and(|(total, until)| {
                    now < until && total >= self.main_rate.saturating_add(ceiling)
                }) || self.provisional_room(rate, light)
            })
            && budget.admits(self.required_rate(), Some(ceiling))
    }

    fn nominal_room_for_light(&self, light: u32) -> bool {
        #[cfg(any(test, feature = "standby"))]
        let ceiling = crate::bitrate::LIGHT_CEILING_KBPS;
        #[cfg(any(test, feature = "standby"))]
        if self
            .confirmed_total
            .is_some_and(|(total, _)| total >= self.main_rate.saturating_add(ceiling))
        {
            // A validade foi checada na entrada. As respostas e a saúde
            // em tempo real continuam obrigatórias durante a transmissão.
            return true;
        }
        self.provisional_room(self.main_rate, light)
    }

    // Um ACK tardio isolado é normal. Com pressão simultânea, pedir uma
    // chave normal para o RTP já em reserva, sem gastar o reparo de retorno.
    fn warn_standby(&mut self, now: Instant, holding: bool) -> bool {
        let early = std::mem::take(&mut self.flight.early_hint);
        if !self.overlap || !self.standby_running() || self.first_presented.is_none() {
            return false;
        }
        let Some(progress) = self.progress else { return false };
        let pressure = self.slow || holding;
        let recent = now.saturating_duration_since(progress) < Duration::from_millis(35);
        if recent && !pressure && self.standby_warned.is_some_and(|last| progress > last) {
            self.standby_warned = None;
        }
        if self.standby_warned.is_none() && (early || (pressure && !recent)) {
            self.standby_warned = Some(progress);
            return true;
        }
        false
    }

    pub(super) fn standby_running(&self) -> bool {
        self.warm_rtp && self.cut && self.mode == LabMode::Data
    }

    #[cfg(any(test, feature = "standby"))]
    pub(super) fn standby_due(&self, now: Instant) -> bool {
        self.warm_rtp
            && self.mode == LabMode::Data
            && self.cut
            && self
                .first_presented
                .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(1500))
    }

    // O SCTP inclui no buffer os bytes em trânsito. Descontar uma janela
    // inteira à taxa reservada, usando o tempo de ida e volta de hello/ready.
    // Quatro quadros a 60 Hz e duas viagens dão tempo para o player confirmar
    // a recuperação. Uma chave grande sozinha não caracteriza congestionamento.
    fn retry_backlogged(&self, sent: &VecDeque<Sent>, now: Instant, buffered: usize) -> bool {
        let Some(rtt) = self.retry_rtt else { return false };
        if self.first_presented.is_some() || sent.len() < 4 || buffered <= BUFFER_LOW {
            return false;
        }
        let in_flight = u128::from(self.rate) * rtt.as_micros() / 8000;
        (buffered - BUFFER_LOW) as u128 > in_flight
            && now.saturating_duration_since(sent[0].at) >= rtt * 2 + Duration::from_millis(67)
    }

    // Em rotas longas, o volume de um RTT à taxa gerada pode exceder
    // 64 KiB mesmo sem fila. Evitar paradas no meio da mesma imagem.
    fn buffer_limits(&self) -> (usize, usize) {
        let Some(rtt) = self.retry_rtt.filter(|_| self.overlap) else {
            return (BUFFER_LOW, BUFFER_HIGH);
        };
        // Um RTT a 20 Mbps pode exceder 256 KiB mesmo sem dados na fila.
        // Deixar duas imagens entre a retomada e a parada, sempre com teto.
        const MAX_BUFFER: usize = 384 * 1024;
        let flight = u128::from(self.main_rate) * rtt.as_micros() / 8000;
        let headroom = (self.main_rate as usize * 1000)
            .div_ceil(240)
            .saturating_add(8 * HEADER)
            .clamp(BUFFER_LOW, MAX_BUFFER - BUFFER_LOW);
        let low = flight.clamp(BUFFER_LOW as u128, (MAX_BUFFER - headroom) as u128) as usize;
        (low, BUFFER_HIGH.max(low + headroom))
    }

    fn buffer_gate(
        &mut self,
        amount: usize,
        written: usize,
        delta_wire: Option<usize>,
    ) -> (usize, bool) {
        let (low, high) = self.buffer_limits();
        self.slow = amount >= if self.slow { low } else { high };
        // Uma AU incompleta não produz imagem. Descontar somente os bytes
        // desta AU já admitida, até 48 KiB no total, incluindo cabeçalhos.
        // A pressão continua valendo para o aviso e para a próxima imagem.
        let finish = self.overlap
            && self.cut
            && self.first_presented.is_some()
            && written > 0
            && delta_wire.is_some_and(|size| written < size && size <= 3 * MESSAGE)
            && amount.saturating_sub(written) < high;
        (low, self.slow && !finish)
    }

    fn track_progress(&self) -> bool {
        #[cfg(test)]
        return self.remote_timing;
        #[cfg(not(test))]
        true
    }

    fn pause_failure(&self, session: &Session, now: Instant) -> Option<&'static str> {
        if self
            .delayed
            .is_some_and(|at| now.saturating_duration_since(at) <= Duration::from_secs(5))
        {
            return Some("lag");
        }
        if session.epoch != Some(self.epoch) {
            return None;
        }
        let batch = session.presented.as_ref()?;
        if session.committed? < batch.last.seq {
            return None;
        }
        let gap = batch.first_received.saturating_duration_since(self.progress?);
        if gap.max(batch.max_gap) >= STALL {
            return Some("stall");
        }
        (batch.last.delay_round == self.delays
            && (batch.max_wait > LAG || batch.expired_pending.is_some()))
        .then_some("lag")
    }

    pub(in crate::rtc) fn active_rate(&self) -> u32 {
        if self.mode == LabMode::Data { self.rate } else { 0 }
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    fn offer_kbps(&self, now: Instant) -> Option<u32> {
        self.offer
            .filter(|(_, at)| {
                now.checked_duration_since(*at).is_some_and(|age| age < Duration::from_millis(1500))
            })
            .map(|(rate, _)| rate.min(self.main_rate))
    }

    pub(super) fn delivery_sample(&self, _now: Instant) -> (u32, Option<Instant>, usize) {
        let active_since = self.first_presented.filter(|_| self.mode == LabMode::Data);
        let queued = self.queue.iter().map(|p| p.frame.data.len()).sum();
        let rate = self.main_rate;
        #[cfg(any(test, feature = "capacity-probe"))]
        let rate = self.offer_kbps(_now).unwrap_or(rate);
        (rate, active_since, queued)
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(in crate::rtc) fn observe_offer(&mut self, useful: u32, now: Instant) {
        self.offer = (useful > 0).then_some((useful, now));
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn probe_rate(&self, now: Instant) -> Option<u32> {
        // A estimativa de demanda usa bytes gerados no último segundo.
        // Uma cena quase estática ainda precisa suportar a taxa de partida.
        // O custo da reserva da sala continua sendo required_rate().
        let rate = self.offer_kbps(now).map_or(self.main_rate, |useful| {
            // Uma janela de cadência variável pode terminar com um quadro
            // a menos. Perto da taxa atual, sondar o valor inteiro antes de
            // começar. Não afrouxar a cobertura na hora de aceitar a prova.
            if u64::from(useful) * 100 >= u64::from(self.main_rate) * 95 {
                self.main_rate
            } else {
                useful.max(crate::bitrate::START_KBPS).min(self.main_rate)
            }
        });
        (self.mode == LabMode::Rtp && !self.residual && !self.cut).then_some(rate)
    }

    fn required_rate(&self) -> u32 {
        self.main_rate.max(self.configured)
    }

    pub(super) fn accepts(&self, channels: &Channels) -> bool {
        match self.mode {
            LabMode::Rtp => true,
            LabMode::Preparing => !channels.rejected(self.epoch),
            LabMode::Data => channels.ready(self.epoch),
            LabMode::Returning => false,
        }
    }

    pub(in crate::rtc) fn observe_pair(&mut self, pair: &RTCIceCandidatePair) {
        if self.pair.as_ref() != Some(pair) {
            self.cancel("route");
        }
    }

    #[cfg(test)]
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
        if self.overlap {
            row["cut"] = json!(self.cut);
            row["standby"] = json!(self.warm_rtp && self.cut);
            row["returnKbps"] = json!(self.return_kbps);
        }
        if self.remote_timing {
            row["recoveries"] = json!(self.chain.saturating_sub(1));
        }
        row
    }

    pub(in crate::rtc) fn cancel(&mut self, reason: &'static str) {
        if matches!(self.mode, LabMode::Preparing | LabMode::Data) {
            self.mode = LabMode::Returning;
            self.reason = Some(reason);
            self.cancelled.notify_one();
            self.queue.clear();
            self.wake.notify_one();
        }
    }

    fn recover(&mut self, host: &Host) {
        self.resident_key = false;
        self.discard_queue(host);
    }

    fn discard_queue(&mut self, host: &Host) {
        #[cfg(test)]
        {
            self.drops += self.queue.len() as u32;
        }
        self.queue.clear();
        self.chain += 1;
        self.flight.previous = None;
        self.key = true;
        host.request_keyframe(Main);
    }

    fn late(&mut self, host: &Host, now: Instant, _source: Delay) {
        self.waiting_since = None;
        if self.preparing_overlap() {
            self.cancel("lag");
            return;
        }
        self.delays += 1;
        #[cfg(test)]
        match _source {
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
        #[cfg(test)]
        {
            self.peak_age = self.peak_age.max(age);
        }
        if age <= LAG {
            return false;
        }
        self.late(host, now, Delay::Queue);
        true
    }

    // O primeiro ACK do desenho ainda está em voo. Uma espera curta
    // do SCTP não deve quebrar a cadeia logo após exibir o primeiro IDR.
    // A folga fica antes do transporte e não renova o prazo de progresso.
    fn startup_room(&self, next: &OutboundVideo, now: Instant) -> bool {
        let Some(rtt) = self.retry_rtt else { return false };
        self.overlap
            && self.key_sent
            && !next.keyframe
            && self.delays == 0
            && rtt >= Duration::from_millis(45)
            && self.first_presented.is_none_or(|first| {
                now.saturating_duration_since(first) < rtt.min(Duration::from_millis(150))
            })
            && self.queue.len() < 4
            && self.queue.front().is_some_and(|oldest| {
                now.saturating_duration_since(oldest.at) < Duration::from_millis(55)
            })
            && self.queue.iter().map(|p| p.frame.data.len()).sum::<usize>() + next.data.len()
                <= 192 * 1024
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
            || (self.mode == LabMode::Data && frame.bitrate_kbps > self.rate)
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
        // Aguardar o portão do IDR sem nada para escrever é normal. Um
        // delta descartado nessa espera não cria pressão, nem zera a anterior.
        if !self.track_progress() || !self.key || frame.keyframe {
            self.waiting_since.get_or_insert(now);
        }
        if self.queue.len() >= 2 && !self.startup_room(frame, now) {
            self.discard_queue(host);
        }
        if self.key && !frame.keyframe {
            #[cfg(test)]
            {
                self.drops += 1;
            }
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
        #[cfg(test)]
        {
            self.peak = self.peak.max(self.queue.len());
        }
        self.wake.notify_one();
    }
}

#[cfg(test)]
#[test]
fn fhd_switch_overlap_charges_the_configured_rate_and_keeps_a_return_slot() {
    for (configured, other, expected) in [
        (12000, 37000, None),
        (12000, 36000, Some(14000)),
        (20000, 28000, Some(22000)),
        (20000, 29000, None),
        (20000, 27000, Some(22000)),
    ] {
        let lab = Switch { configured, main_rate: 12000, ..Default::default() };
        let total = reserve_overlap(50000 - other, 2000, lab.required_rate());
        assert_eq!(total, expected);
    }
    let relay = DataBudget { aggregate: 42000, main: 8000 };
    assert!(relay.admits(8000, Some(2000)));
    assert!(!relay.admits(8001, Some(2000)));
    assert!(!relay.admits(8001, None));
    assert_eq!(reserve_overlap(50000, 0, 12000), None);
    assert_eq!(reserve_overlap(50000, 2000, u32::MAX), None);
}

#[test]
fn fhd_live_hidden_checks_committed_ack_before_revoking() {
    let start = Instant::now();
    let mut lab = Switch {
        remote_timing: true,
        progress: Some(start),
        epoch: 1,
        mode: LabMode::Data,
        ..Default::default()
    };
    let mut s = Session { epoch: Some(1), phase: Phase::Ready, limit: 512, ..Default::default() };
    let now = start + LAG + Duration::from_millis(1);
    let au = Sent { seq: 4, pts_us: 21, at: start, delay_round: 0 };
    s.sent.push_back(au);
    s.message(json!({"type":"presented","epoch":1,"seq":4,"ptsUs":21}), 50, now);
    assert_eq!(lab.pause_failure(&s, now), None);
    s.committed = Some(4);
    assert_eq!(lab.pause_failure(&s, now), Some("lag"));
    lab.delays = 1;
    assert_eq!(lab.pause_failure(&s, now), None);
    s.presented.as_mut().unwrap().max_gap = STALL;
    assert_eq!(lab.pause_failure(&s, now), Some("stall"));
}

#[test]
fn fhd_switch_retry_accounts_for_flight_time_and_requires_several_unconfirmed_frames() {
    let at = Instant::now();
    let frame = Sent { seq: 0, pts_us: 0, at, delay_round: 0 };
    let mut sent = VecDeque::from([frame; 3]);
    let mut trial = Switch { rate: 12000, ..Default::default() };
    let now = at + Duration::from_millis(200);
    let bytes = BUFFER_LOW + 75001; // 50 ms a 12 Mbps + um byte além da margem.
    assert!(!trial.retry_backlogged(&sent, now, bytes));
    trial.retry_rtt = Some(Duration::from_millis(50));
    assert!(!trial.retry_backlogged(&sent, now, bytes));
    sent.push_back(frame);
    assert!(!trial.retry_backlogged(&sent, at + Duration::from_millis(166), bytes));
    assert!(!trial.retry_backlogged(&sent, now, bytes - 1));
    assert!(trial.retry_backlogged(&sent, now, bytes));
    trial.first_presented = Some(now);
    assert!(!trial.retry_backlogged(&sent, now, bytes));
}

#[cfg(test)]
pub(in crate::rtc) fn loopback(pair: &RTCIceCandidatePair) -> bool {
    [&pair.local, &pair.remote].into_iter().all(|c| {
        c.typ == RTCIceCandidateType::Host
            && c.port != 0
            && c.address.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
    })
}

impl Channels {
    pub(super) async fn selected(&self) -> Option<RTCIceCandidatePair> {
        let pc = self.pc.upgrade()?;
        pc.dtls_transport().ice_transport().get_selected_candidate_pair().await
    }
}

impl PeerVideo {
    fn can_reserve_data(&mut self, spare: DataBudget) -> bool {
        let light = self.lab.overlap.then(|| self.charged_kbps().max(self.grant[1]));
        if !spare.admits(self.lab.required_rate(), light) {
            if self.lab.overlap {
                self.lab.cancel("budget");
            }
            return false;
        }
        !self.lab.overlap
            || self.live.as_ref().is_some_and(|live| {
                live.negotiated.prepare && live.admit_preparation(Instant::now())
            })
    }

    fn holds_light_for_repair(&self) -> bool {
        self.lab.mode == LabMode::Rtp
            && !self.lab.warm_rtp
            && !self.paused
            && self.profile == Light
            // Até o primeiro IDR entrar na fila, a vaga está em committed.
            // Bytes residuais em voo, sozinhos, não concedem outra chave.
            && self.reserved.max(self.committed) > 0
            && self.grant[1] > 0
    }

    fn standby_active(&self, host: &Host) -> bool {
        self.lab.warm_rtp
            && self.profile == Light
            && self.lab.return_kbps > 0
            && self.grant[1] == self.lab.return_kbps
            && self.lab.light_epoch == Some(self.epoch.load(Ordering::Acquire))
            && self.active(&host.light_generation)
            && self.can_request(Light)
    }

    pub(super) fn drop_standby(&mut self) {
        if std::mem::take(&mut self.lab.warm_rtp) {
            self.lab.flight.standby_delta = false;
            self.lab.flight.partial_growth = None;
            self.lab.return_kbps = self.lab.return_floor;
        }
        self.pause_video();
    }

    // A mesma condição na reserva inicial, no hello e na retirada de RTP.
    pub(super) fn can_leave_light(&self, host: &Host) -> bool {
        self.profile == Light
            && self.active(&host.light_generation)
            && self.lab.light_epoch == Some(self.epoch.load(Ordering::Acquire))
            && self.can_request(Light)
            && self.pending.is_none()
            && self.loan_until.is_none()
            && self.live.as_ref().is_none_or(|live| {
                live.ready(Instant::now())
                    && self.incompatible
                    && !self.can_request(Main)
                    && !self.evidence.suspect()
                    && !self.full_in_window
                    && self.negative_until.is_none_or(|end| host.video_now() >= end)
            })
    }
}

impl Host {
    // A concessão vale para mídia ativa. Um escritor em retirada continua
    // integralmente em charged_kbps, inclusive se seu Peer já saiu da sala.
    // As duas condições são simultâneas: total <= teto da sala e
    // total - retiradas <= concessão. Não aumentar a concessão dos peers.
    pub(in crate::rtc) fn retiring_data(&self, peers: &HashMap<String, Peer>) -> u32 {
        let total = self.data_kbps.load(Ordering::Relaxed);
        #[cfg(any(test, feature = "capacity-probe"))]
        let total = total + self.retiring_probe(peers);
        if total == 0 {
            return 0;
        }
        let active: u32 =
            peers.values().filter_map(|p| p.video.as_ref()).map(|v| v.lab.active_rate()).sum();
        total - active
    }

    pub(in crate::rtc) fn rtp_budget(&self, peers: &HashMap<String, Peer>, common: u32) -> u32 {
        if common >= UPLOAD_BUDGET_KBPS {
            UPLOAD_BUDGET_KBPS
        } else {
            (common + self.retiring_data(peers)).min(UPLOAD_BUDGET_KBPS)
        }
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

    fn fhd_spare(&self, peers: &HashMap<String, Peer>, id: &str) -> DataBudget {
        let budget = self.rtp_budget(peers, self.common_kbps.load(Ordering::Relaxed));
        let spare = self.spare_after_grants(peers, id, budget);
        // Um Main via relay compartilha o mesmo encoder. Não expulsá-lo para
        // instalar uma cópia de dados acima do seu teto.
        let main = if self.adaptive_delivery
            && peers
                .values()
                .filter_map(|p| p.video.as_ref())
                .any(|v| v.selected != Some(false) && v.grant[0] > 0)
        {
            spare.min(RELAY_CEILING_KBPS)
        } else {
            spare
        };
        DataBudget { aggregate: spare, main }
    }

    #[cfg(test)]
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

    pub(super) fn on_fhd_fallback(
        &self,
        id: &str,
        generation: u64,
        channels: &Arc<Channels>,
        msg: &Value,
    ) {
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(id).filter(|p| p.generation == generation) else { return };
        let Some(v) = peer.video.as_mut() else { return };
        let Some(live) = v.live.as_mut() else { return };
        if !v.fhd.as_ref().is_some_and(|c| Arc::ptr_eq(c, channels))
            || !live.negotiated.prepare
            || !v.lab.overlap
            || msg["epoch"] != v.lab.epoch
            || !matches!(v.lab.mode, LabMode::Preparing | LabMode::Data)
        {
            return;
        }
        let mut session = channels.session.lock().unwrap();
        if session.epoch == Some(v.lab.epoch) && session.phase != Phase::Closed {
            session.phase = Phase::Closed;
            live.revoke();
            v.lab.cancel("lag");
        }
    }

    // Ordem única de travas: peers antes da sessão. Um reject da versão
    // anterior encerra a época, mas só um aviso negociado evita o recuo.
    pub(super) fn on_fhd_pause(
        &self,
        id: &str,
        generation: u64,
        channels: &Arc<Channels>,
        msg: Value,
        len: usize,
    ) {
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(id).filter(|p| p.generation == generation) else { return };
        let Some(v) = peer.video.as_mut() else { return };
        if !v.fhd.as_ref().is_some_and(|c| Arc::ptr_eq(c, channels)) {
            return;
        }
        let Some(live) = v.live.as_mut() else {
            channels.session.lock().unwrap().message(msg, len, self.video_now());
            return;
        };
        let now = Instant::now();
        let mut session = channels.session.lock().unwrap();
        let hidden = msg["reason"] == "hidden";
        let paused = if msg["type"] == "pause" {
            let current = matches!(v.lab.mode, LabMode::Rtp | LabMode::Preparing)
                && msg["round"].as_u64().is_some_and(|n| live.can_pause(Some(n), now));
            #[cfg(any(test, feature = "capacity-probe"))]
            if current && live.negotiated.probe && !hidden {
                // Antes de hello, a rodada identifica a sonda. Revogar sem
                // preservar retomada rápida nem liberar dados ainda em voo.
                let reason = match msg["reason"].as_str() {
                    Some("economy") => {
                        live.economy = true;
                        live.pause(now, false);
                        "economy"
                    }
                    Some("route") => {
                        live.invalidate();
                        "route"
                    }
                    _ => return,
                };
                v.lab.cancel(reason);
                return;
            }
            current
        } else {
            let current = session.epoch == Some(v.lab.epoch)
                && msg["epoch"] == v.lab.epoch
                && session.phase != Phase::Closed
                && len <= session.limit;
            session.message(msg, len, self.video_now());
            let may_pause = current && live.can_pause(None, now);
            if current && (!hidden || !may_pause) {
                v.lab.cancel("stopped");
            }
            may_pause
        };
        if paused && hidden {
            let failure = v.lab.pause_failure(&session, self.video_now());
            let healthy = v.lab.mode == LabMode::Data
                && failure.is_none()
                && v.lab
                    .first_presented
                    .zip(v.lab.progress)
                    .is_some_and(|(first, last)| last > first);
            live.pause(now, healthy);
            v.lab.cancel(failure.unwrap_or("hidden"));
        }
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
            let allowed = peer.permits_data(&pair);
            let Some(v) = peer.video.as_mut() else { return false };
            let Some(stream) = v.router.streams[0] else {
                if v.lab.mode == LabMode::Rtp && v.active(&self.light_generation) {
                    self.request_keyframe(Main);
                }
                return false;
            };
            let rate = v.lab.required_rate();
            let overlap = v.live.as_ref().is_some_and(|live| live.negotiated.prepare);
            let blocked = if v.lab.mode != LabMode::Rtp {
                Some("active")
            } else if v.lab.residual {
                Some("draining")
            } else if !allowed {
                Some("route")
            } else if !v.can_leave_light(self) {
                Some(if v.evidence.suspect() {
                    "rtp-loss"
                } else if v.negative_until.is_some_and(|end| self.video_now() < end) {
                    "rtp-backoff"
                } else if v.full_in_window {
                    "rtp-queue"
                } else if v.lab.light_epoch != Some(v.epoch.load(Ordering::Acquire)) {
                    "light-idr"
                } else {
                    "light"
                })
            } else if v.live.as_ref().is_some_and(|live| !live.admit_preparation(Instant::now())) {
                Some("delivery")
            } else if self.probe.lock().unwrap().owner().is_some() {
                Some("room-probe")
            } else if stream.format != (1920, 1080, 60)
                || v.lab.main_rate < crate::bitrate::FLOOR_KBPS
            {
                Some("format")
            } else if !spare.admits(rate, overlap.then(|| v.charged_kbps().max(v.grant[1]))) {
                Some("budget")
            } else {
                None
            };
            if let Some(_reason) = blocked {
                #[cfg(test)]
                route_trace(generation, Some(v.lab.epoch), None, "blocked", None, _reason);
                return false;
            }
            #[cfg(any(test, feature = "capacity-probe"))]
            {
                let last_nack = peer.reports.lock().unwrap_or_else(|e| e.into_inner()).last_nack;
                if !self.probe_or_admit(
                    (id, generation),
                    v,
                    &channels,
                    &pair,
                    spare.aggregate,
                    last_nack,
                ) {
                    return false;
                }
            }
            let Some(epoch) = v.lab.epoch.checked_add(1) else { return false };
            #[cfg(any(test, feature = "standby"))]
            let confirmed_total =
                v.live.as_ref().and_then(|live| live.probing.standby_capacity(Instant::now()));
            #[cfg(any(test, feature = "standby"))]
            let protected_trial = v
                .live
                .as_ref()
                .is_some_and(|live| live.negotiated.probe && live.probing.needs_trial());
            #[cfg(any(test, feature = "capacity-probe"))]
            if let Some(live) = &mut v.live {
                live.probing.consume();
            }
            v.lab = Switch {
                #[cfg(test)]
                remote_timing: self.remote_lab || self.adaptive_delivery,
                mode: LabMode::Preparing,
                overlap,
                pair: Some(pair),
                sps: Some(stream.sps),
                epoch,
                rate,
                main_rate: v.lab.main_rate,
                #[cfg(any(test, feature = "capacity-probe"))]
                offer: v.lab.offer,
                #[cfg(any(test, feature = "standby"))]
                confirmed_total,
                #[cfg(any(test, feature = "standby"))]
                protected_trial,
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
                #[cfg(test)]
                gate: self.gate.clone(),
                wake: v.lab.wake.clone(),
                cancelled: v.lab.cancelled.clone(),
                overlap,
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
    #[cfg(test)]
    gate: Arc<quality_test::Gate>,
    wake: Arc<tokio::sync::Notify>,
    cancelled: Arc<tokio::sync::Notify>,
    overlap: bool,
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
        #[cfg(test)]
        route_trace(self.generation, Some(self.epoch), None, "writer", None, "spawned");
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
        let Some(pair) = self.channels.selected().await else { return false };
        let mut peers = host.lock();
        let spare = host.fhd_spare(&peers, &self.id);
        self.current(&mut peers).is_some_and(|p| {
            p.connected()
                && p.permits_data(&pair)
                && p.video.as_mut().is_some_and(|v| {
                    v.lab.mode == LabMode::Preparing
                        && v.can_leave_light(&host)
                        && v.can_reserve_data(spare)
                        && v.router.streams[0] == Some(self.stream)
                })
        })
    }

    async fn step(&mut self, host: &Host) -> Result<Option<Pending>> {
        ensure!(self.channels.open() && !self.channels.rejected(self.epoch));
        let pair = self.channels.selected().await.ok_or_else(|| anyhow::anyhow!("route"))?;
        let ready = self.channels.ready(self.epoch);
        let mut peers = host.lock();
        ensure!(
            host.charged_kbps(&peers)
                <= host.rtp_budget(&peers, host.common_kbps.load(Ordering::Relaxed))
        );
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
                && host.probe.lock().unwrap().owner().is_none()
        );
        if v.lab.mode == LabMode::Preparing {
            ensure!(now.saturating_duration_since(v.lab.progress.unwrap()) < STALL, "preparo");
            // O hello negocia o SPS, não congela a taxa. Conferir a rampa
            // atual antes do corte e de novo se havia uma escrita RTP em voo.
            v.lab.rate = v.lab.required_rate();
            ensure!(v.can_reserve_data(spare));
            if !v.lab.cut {
                ensure!(v.can_leave_light(host));
                if !ready {
                    return Ok(None);
                }
                if v.live.is_some() && (v.lab.epoch > 1 || v.lab.overlap) {
                    v.lab.retry_rtt = Some(now.saturating_duration_since(v.lab.progress.unwrap()));
                }
                if v.lab.overlap {
                    // Esta verificação e o débito são feitos com a mesma trava
                    // da sala. Um segundo escritor vê as duas reservas.
                    self.light = v.charged_kbps().max(v.grant[1]);
                    v.lab.return_floor = self.light;
                    #[cfg(any(test, feature = "standby"))]
                    {
                        let healthy =
                            v.live.as_ref().is_some_and(|live| live.standby_eligible(now));
                        v.lab.warm_rtp =
                            v.lab.reserve_standby(spare, healthy, now, host.light_rate());
                        if v.lab.warm_rtp {
                            self.light = self.light.max(crate::bitrate::LIGHT_CEILING_KBPS);
                            v.grant[1] = self.light;
                        }
                    }
                    v.lab.return_kbps = self.light;
                } else {
                    v.pause_video();
                    v.lab.cut = true;
                }
            }
            if !v.lab.overlap && v.in_flight != 0 {
                return Ok(None);
            }
            self.charged = v.lab.rate;
            host.data_kbps.fetch_add(self.charged, Ordering::Relaxed);
            v.lab.mode = LabMode::Data;
            v.lab.progress = Some(now);
            v.lab.recover(host);
        }
        if v.lab.standby_running()
            && (!v.standby_active(host) || !v.lab.nominal_room_for_light(host.light_rate()))
        {
            v.drop_standby();
        }
        ensure!(ready && self.charged == v.lab.rate && v.lab.allows_write(v.paused));
        self.progress(host, &mut v.lab, now, false, 0);
        ensure!(v.lab.mode == LabMode::Data);
        if v.lab.overlap && !v.lab.cut {
            if v.lab.first_presented.is_some() {
                if !v.standby_active(host) {
                    v.drop_standby();
                }
                v.lab.cut = true;
            } else {
                ensure!(v.active(&host.light_generation));
                let rtt = v.lab.retry_rtt.unwrap_or(Duration::from_millis(150));
                let deadline =
                    (Duration::from_millis(650) + rtt * 2).min(Duration::from_millis(1400));
                if now.saturating_duration_since(v.lab.progress.unwrap()) >= deadline {
                    v.lab.cancel("stall");
                    anyhow::bail!("preparo sem apresentação");
                }
            }
        }
        Ok(v.lab.queue.pop_front())
    }

    fn progress(
        &self,
        host: &Host,
        lab: &mut Switch,
        now: Instant,
        writing_key: bool,
        buffered: usize,
    ) {
        let mut s = self.channels.session.lock().unwrap();
        let mut late = false;
        let mut skipped = false;
        if let Some(batch) = s.presented.take() {
            let au = batch.last;
            let received = batch.received;
            let previous = lab.progress.unwrap();
            let gap = if lab.track_progress() {
                batch.max_gap.max(batch.first_received.saturating_duration_since(previous))
            } else {
                received.saturating_duration_since(previous)
            };
            if gap >= STALL {
                lab.cancel("stall");
                return;
            }
            if lab.preparing_overlap()
                && (au.delay_round != lab.delays
                    || s.committed.is_none_or(|seq| seq < au.seq)
                    || batch.max_age >= LAG
                    || batch.expired_pending.is_some()
                    || now.saturating_duration_since(au.at) >= LAG)
            {
                lab.cancel("lag");
                return;
            }
            lab.first_presented.get_or_insert(batch.first_received);
            lab.progress = Some(received);
            #[cfg(test)]
            {
                lab.ack = Some(au.seq);
                lab.ack_age = Some(received.saturating_duration_since(au.at));
                lab.peak_ack_age = lab.peak_ack_age.max(Some(batch.max_age));
            }
            // Uma apresentação da rodada anterior ainda confirma progresso,
            // mas a captura ou o escritor já contabilizou aquela espera.
            if au.delay_round == lab.delays {
                if lab.track_progress() {
                    #[cfg(test)]
                    {
                        lab.peak_pending = lab.peak_pending.max(batch.expired_pending);
                    }
                    skipped = batch.expired_pending.is_some();
                    late = batch.max_wait > LAG;
                } else {
                    late = batch.max_age > LAG;
                }
            }
        }
        let track_progress = lab.track_progress();
        let mut current = s.sent.iter().filter(|au| au.delay_round == lab.delays);
        let stalled_motion = current.next().is_some_and(|au| {
            let age = now.saturating_duration_since(au.at);
            #[cfg(test)]
            {
                lab.peak_pending = lab.peak_pending.max(Some(age));
            }
            let wait = if track_progress { s.progress_wait(*au, now) } else { age };
            wait > LAG && current.next().is_some()
        });
        if now.saturating_duration_since(lab.progress.unwrap()) >= STALL {
            lab.cancel("stall");
        } else if lab.retry_backlogged(&s.sent, now, buffered) {
            lab.cancel("lag");
        } else if late || skipped || stalled_motion {
            s.sent.clear();
            // O atraso já invalida a cadeia e solicita uma chave. Não deixar
            // o pedido simultâneo descartar a chave na próxima inspeção.
            if lab.track_progress() {
                s.need_idr = false;
            }
            lab.late(host, now, if late { Delay::Ack } else { Delay::Pending });
        } else if std::mem::take(&mut s.need_idr)
            && !(lab.track_progress()
                && (writing_key || lab.queue.front().is_some_and(|p| p.frame.keyframe)))
        {
            // A captura pode ter recuperado a fila ou o escritor já estar
            // entregando o IDR. Só a cadeia atual atende ao pedido.
            lab.recover(host);
        }
    }

    async fn buffered(&self) -> usize {
        let amount = self.channels.video.buffered_amount().await;
        #[cfg(test)]
        let amount = amount.max(self.gate.data_buffer.load(Ordering::Acquire) as usize);
        amount
    }

    async fn write(&self, host: &Host, pending: Pending) -> Result<()> {
        let frame = &pending.frame;
        let pts_us = u64::try_from(frame.time.as_micros())?;
        let seq =
            self.channels.session.lock().unwrap().next.ok_or_else(|| anyhow::anyhow!("seq"))?;
        let au = Au { epoch: self.epoch, seq, pts_us, key: frame.keyframe, bytes: &frame.data };
        let mut parts = None;
        let mut first_write = None;
        let mut written = 0;
        let mut delta_wire = None;
        let mut hold = None;
        let mut assembling = None;
        loop {
            let amount = self.buffered().await;
            let pair = self.channels.selected().await.ok_or_else(|| anyhow::anyhow!("route"))?;
            ensure!(self.channels.ready(self.epoch));
            let (slow, lease) = {
                let mut peers = host.lock();
                ensure!(
                    host.charged_kbps(&peers)
                        <= host.rtp_budget(&peers, host.common_kbps.load(Ordering::Relaxed))
                );
                let v = self
                    .current(&mut peers)
                    .filter(|p| p.connected() && p.permits_data(&pair))
                    .and_then(|p| p.video.as_mut())
                    .ok_or_else(|| anyhow::anyhow!("peer"))?;
                v.lab.observe_pair(&pair);
                ensure!(
                    v.bound()
                        && v.router.streams[0] == Some(self.stream)
                        && v.lab.allows_write(v.paused)
                        && self.charged == v.lab.rate
                        && frame.bitrate_kbps <= self.charged
                );
                let now = host.video_now();
                let lab = &mut v.lab;
                // Antes da primeira escrita + 100 ms, o receptor não pode
                // ter vencido esta chave. Depois, atender ao pedido mesmo
                // se o escritor ainda estiver com os últimos fragmentos.
                let writing_key = frame.keyframe
                    && (pending.chain == lab.chain || lab.resident_key)
                    && first_write.is_none_or(|at| now.saturating_duration_since(at) < ASSEMBLY);
                self.progress(host, lab, now, writing_key, amount);
                ensure!(lab.mode == LabMode::Data);
                if lab.expired(host, now) || (pending.chain != lab.chain && !lab.resident_key) {
                    return Ok(());
                }
                #[cfg(test)]
                {
                    lab.buffered = amount;
                }
                let (low, blocked) = lab.buffer_gate(amount, written, delta_wire);
                let mut waiting = false;
                if lab.overlap
                    && lab.cut
                    && parts.is_none()
                    && (!lab.slow || hold.is_some())
                    && let Some(progress) = lab.progress
                    && lab.first_presented.is_some()
                {
                    // A captura pode ter adiantado a taxa enquanto esta
                    // imagem aguardava na fila. Usar a taxa da própria AU.
                    let action =
                        lab.flight.admission(&mut hold, now, amount, frame.bitrate_kbps, progress);
                    let stop = action == FlightAction::Stop;
                    waiting = action == FlightAction::Hold;
                    #[cfg(test)]
                    if waiting || stop || std::env::var("KEEP_TEST_FLIGHT").as_deref() == Ok("1") {
                        route_trace(
                            self.generation,
                            Some(self.epoch),
                            None,
                            "flight",
                            Some(amount),
                            &format!(
                                "baseline={} idle={} stop={} waiting={}",
                                lab.flight.baseline,
                                now.saturating_duration_since(progress).as_millis(),
                                stop,
                                waiting
                            ),
                        );
                    }
                    if stop {
                        lab.cancel("lag");
                        anyhow::bail!("janela de entrega esgotada");
                    }
                }
                #[cfg(test)]
                if blocked
                    && let Some(progress) = lab.progress
                    && std::env::var("KEEP_TEST_FLIGHT").as_deref() == Ok("1")
                {
                    route_trace(
                        self.generation,
                        Some(self.epoch),
                        None,
                        "flight",
                        Some(amount),
                        &format!(
                            "baseline={} idle={} slow=true partial={}",
                            lab.flight.baseline,
                            now.saturating_duration_since(progress).as_millis(),
                            parts.is_some()
                        ),
                    );
                }
                // A janela inicial do SCTP ainda está crescendo. Antes do
                // primeiro desenho, evitar que a próxima chave fique atrás
                // de uma rajada de deltas. Nunca interromper uma unidade
                // iniciada por causa desse limite temporário.
                let starting = v.live.is_some()
                    && (lab.epoch == 1 || lab.overlap)
                    && lab.key_sent
                    && lab.first_presented.is_none()
                    && parts.is_none()
                    && amount >= BUFFER_START.max(low);
                if !lab.slow && !starting && !waiting && parts.is_none() {
                    if !lab.overlap {
                        ensure!(v.last_queued.is_none_or(|last| frame.time > last));
                    }
                    // Durante a sobreposição, o RTP pode já ter enfileirado
                    // o mesmo instante. A sessão confere o PTS de dados.
                    let packets = self.channels.session.lock().unwrap().admit(au)?;
                    if !frame.keyframe {
                        delta_wire = Some(au.bytes.len() + packets.len() * HEADER);
                    }
                    parts = Some(packets);
                    lab.resident_key = v.live.is_some() && frame.keyframe;
                    first_write = Some(now);
                    if !lab.overlap {
                        v.last_queued = Some(frame.time);
                    }
                }
                if assembling.is_some_and(|at| Instant::now() >= at) {
                    lab.cancel("lag");
                    anyhow::bail!("prazo de montagem esgotado");
                }
                let slow = blocked || starting || waiting;
                if lab.warn_standby(now, waiting)
                    && v.standby_active(host)
                    && let Some(generation) =
                        v.router.streams[Light.index()].and_then(|s| s.generation)
                {
                    host.light_repair.hint(now, generation);
                    #[cfg(test)]
                    route_trace(
                        self.generation,
                        Some(self.epoch),
                        None,
                        "standby-key",
                        Some(amount),
                        if waiting { "hold" } else { "pressure" },
                    );
                }
                (slow, v.live.as_ref().and_then(Live::proof_deadline))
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
            let now = Instant::now();
            if self.overlap {
                assembling.get_or_insert(now + ASSEMBLY);
            }
            let (until, cause) = write_deadline(now, assembling, lease);
            let sent = tokio::select! {
                biased;
                _ = self.cancelled.notified() => anyhow::bail!("envio revogado"),
                result = before_deadline(until, async {
                    #[cfg(test)]
                    if host.gate.data_pre_hold.swap(false, Ordering::AcqRel)
                        || (self.overlap && host.gate.data_hold.swap(false, Ordering::AcqRel))
                    {
                        host.gate.data_entered.notify_one();
                        host.gate.data_release.notified().await;
                    }
                    self.channels.video.send(&packet).await
                }) => result,
            };
            let Some(sent) = sent else {
                if let Some(v) = self.current(&mut host.lock()).and_then(|peer| peer.video.as_mut())
                {
                    v.lab.cancel(cause);
                }
                #[cfg(test)]
                route_trace(
                    self.generation,
                    Some(self.epoch),
                    None,
                    "video-timeout",
                    Some(self.channels.video.buffered_amount().await),
                    &format!("fragment={} cause={cause}", packet.len()),
                );
                anyhow::bail!("prazo do envio esgotado");
            };
            ensure!(sent? == packet.len());
            written += packet.len();
            if last {
                let mut session = self.channels.session.lock().unwrap();
                if session.epoch == Some(self.epoch) {
                    session.committed = Some(seq);
                }
            }
            #[cfg(test)]
            if !self.overlap && host.gate.data_hold.swap(false, Ordering::AcqRel) {
                host.gate.data_entered.notify_one();
                timeout(STALL, host.gate.data_release.notified()).await?;
            }
            if last {
                let mut peers = host.lock();
                if let Some(v) = self.current(&mut peers).and_then(|p| p.video.as_mut()) {
                    v.lab.key_sent |= frame.keyframe;
                    if pending.chain == v.lab.chain {
                        let standby_delta = !frame.keyframe && v.lab.standby_running();
                        v.lab.flight.committed(written, standby_delta);
                    }
                    #[cfg(test)]
                    {
                        v.lab.sent += 1;
                    }
                    let completed_key = std::mem::take(&mut v.lab.resident_key);
                    if pending.chain == v.lab.chain || completed_key {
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
            // Um ACK pode chegar durante o último send. Só agora sabemos
            // se o envio que o originou foi concluído com sucesso.
            if v.lab.reason == Some("hidden")
                && let Some(reason) =
                    v.lab.pause_failure(&self.channels.session.lock().unwrap(), host.video_now())
            {
                v.lab.reason = Some(reason);
            }
            if v.lab.track_progress()
                && let Some(reason @ ("lag" | "stall")) = v.lab.reason
            {
                stop["reason"] = json!(reason);
            }
        }
        self.channels.session.lock().unwrap().phase = Phase::Closed;
        #[cfg(test)]
        route_trace(self.generation, Some(self.epoch), None, "restore", None, "requested");
        if self.overlap {
            // O crédito de retorno é desta época. Pedir a chave RTP antes de
            // esperar pelo canal de controle ou por dados antigos em voo.
            self.restore_rtp(self.charged == 0, true);
        }
        let _ = timeout(LAG, self.channels.control.send_text(stop.to_string())).await;
        let remaining = if self.charged == 0 { 0 } else { self.buffered().await };
        #[cfg(test)]
        route_trace(self.generation, Some(self.epoch), None, "drain", Some(remaining), "begin");
        let drained = remaining == 0;
        if !self.overlap && !self.restore_rtp(drained, false) {
            let drained = timeout(LAG, async {
                while self.buffered().await > 0 {
                    sleep(POLL).await;
                }
            })
            .await
            .is_ok();
            self.restore_rtp(drained, true);
        }
        // Mesmo após retomar o RTP, contabilizar os dados antigos até
        // esvaziar ou encerrar o transporte dessa geração.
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

    // O primeiro IDR pode cruzar com a fila do canal de dados. Reforçar
    // uma vez e só pedir outra chave se este receptor apontar perda.
    fn repair_light_keys(&self, rtp: u64, light: u64, started: Instant) {
        let host = self.host.clone();
        let id = self.id.clone();
        let generation = self.generation;
        let epoch = self.epoch;
        tokio::spawn(async move {
            for (delay, conditional) in [(95, false), (195, true)] {
                tokio::time::sleep_until((started + Duration::from_millis(delay)).into()).await;
                let Some(host) = host.upgrade() else { return };
                let peers = host.lock();
                let Some(peer) =
                    peers.get(&id).filter(|p| p.generation == generation && p.connected())
                else {
                    return;
                };
                if !peer.video.as_ref().is_some_and(|v| {
                    v.lab.epoch == epoch
                        && v.epoch.load(Ordering::Acquire) == rtp
                        && host.light_generation.load(Ordering::Acquire) == light
                        && v.holds_light_for_repair()
                        && v.can_request(Light)
                }) {
                    return;
                }
                let nack = peer.reports.lock().unwrap_or_else(|e| e.into_inner()).last_nack;
                let now = Instant::now();
                if reinforce_due(started, now, conditional, nack) {
                    host.light_repair.request(now, light);
                    #[cfg(test)]
                    route_trace(
                        generation,
                        Some(epoch),
                        None,
                        "light-repair",
                        None,
                        if conditional { "nack" } else { "reinforce" },
                    );
                }
            }
        });
    }

    fn restore_rtp(&mut self, drained: bool, deadline: bool) -> bool {
        if let Some(host) = self.host.upgrade() {
            let mut peers = host.lock();
            // Não atrasar o leve por dados que já foram enviados. Conferir
            // ambas as reservas e efetivar o retorno sob a mesma trava.
            if !drained && !deadline {
                let budget = host.rtp_budget(&peers, host.common_kbps.load(Ordering::Relaxed));
                if !host.adaptive_delivery
                    || self.light == 0
                    || host.spare_after_grants(&peers, &self.id, budget) < self.light
                {
                    return false;
                }
            }
            if drained {
                host.data_kbps.fetch_sub(self.charged, Ordering::Relaxed);
                self.charged = 0;
            }
            if let Some(peer) = self.current(&mut peers) {
                let v = peer.video.as_mut().unwrap();
                if let Some(live) = &mut v.live {
                    let playback = v
                        .lab
                        .first_presented
                        .zip(v.lab.progress)
                        .map_or(Duration::ZERO, |(first, last)| {
                            last.saturating_duration_since(first)
                        });
                    use super::live::EndCause;
                    let cause = match v.lab.reason {
                        Some("hidden") => EndCause::Hidden,
                        Some("budget") if self.overlap => EndCause::Budget,
                        Some("economy") => EndCause::Economy,
                        Some("route" | "transport") => EndCause::Route,
                        Some("lag" | "stall") => EndCause::Delivery,
                        _ => EndCause::Other,
                    };
                    live.finished(Instant::now(), playback, cause);
                }
                let already_active = v.standby_active(&host);
                if self.overlap && v.lab.return_kbps > 0 {
                    self.light = v.lab.return_kbps;
                }
                v.lab.warm_rtp = false;
                v.lab.mode = LabMode::Rtp;
                v.lab.residual = !drained;
                v.lab.rate = 0;
                if std::mem::take(&mut v.lab.cut) {
                    if !already_active {
                        v.invalidate();
                    }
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
                        if self.overlap && matches!(v.lab.reason, Some("lag" | "stall")) {
                            let light = host.light_generation.load(Ordering::Acquire);
                            let started = Instant::now();
                            host.light_repair.request(started, light);
                            self.repair_light_keys(v.epoch.load(Ordering::Acquire), light, started);
                        }
                        host.request_keyframe(Light);
                    } else {
                        peers.get_mut(&self.id).unwrap().video.as_mut().unwrap().pause_video();
                    }
                }
                // A gravação do RTP ou a retirada do crédito termina sob
                // a mesma trava, sem intervalo para outra concessão.
                peers.get_mut(&self.id).unwrap().video.as_mut().unwrap().lab.return_kbps = 0;
            }
        }
        true
    }
}

fn write_deadline(
    now: Instant,
    assembly: Option<Instant>,
    lease: Option<Instant>,
) -> (Instant, &'static str) {
    let media = assembly.map_or(now + LAG, |end| end.min(now + LAG));
    match lease {
        Some(end) if end <= media => (end, "route"),
        _ => (media, "lag"),
    }
}

fn reinforce_due(started: Instant, now: Instant, conditional: bool, nack: Option<Instant>) -> bool {
    now.saturating_duration_since(started) <= Duration::from_millis(280)
        && (!conditional || nack.is_some_and(|at| at >= started))
}

#[cfg(test)]
#[test]
fn fhd_switch_only_aborts_when_the_connection_builds_up_a_debt_and_stops_reporting() {
    for baseline in [0, 92000, 170000] {
        let start = Instant::now();
        let mut flow = Flight::default();
        for i in 0..90 {
            if i == 43 {
                assert!(!flow.stalled(
                    start + Duration::from_millis(17 * i),
                    baseline + 85000,
                    12000,
                    Duration::from_millis(6)
                ));
            } else {
                assert!(!flow.stalled(
                    start + Duration::from_millis(17 * i),
                    baseline + (i as usize % 3) * 8000,
                    12000,
                    Duration::from_millis(18)
                ));
            }
        }
        // A pressa de um ACK isolado não muda a decisão da sala.
        assert!(!flow.stalled(
            start + Duration::from_millis(1530),
            baseline + 20000,
            12000,
            Duration::from_millis(45)
        ));
        assert!(!flow.stalled(
            start + Duration::from_millis(1547),
            baseline + 50000,
            12000,
            Duration::from_millis(22)
        ));
        assert!(flow.stalled(
            start + Duration::from_millis(1564),
            baseline + 75000,
            12000,
            Duration::from_millis(39)
        ));
    }
}

#[test]
fn fhd_switch_large_idr_draining_or_a_new_stable_rtt_is_not_congestion() {
    let mut flow = Flight::default();
    let start = Instant::now();
    for i in 0..90 {
        assert!(!flow.stalled(
            start + Duration::from_millis(17 * i),
            92000,
            12000,
            Duration::from_millis(16)
        ));
    }
    for (i, (bytes, age)) in [(177000, 8), (170000, 21), (160000, 38)].into_iter().enumerate() {
        assert!(!flow.stalled(
            start + Duration::from_millis(1530 + 17 * i as u64),
            bytes,
            12000,
            Duration::from_millis(age)
        ));
    }
    for i in 0..60 {
        assert!(!flow.stalled(
            start + Duration::from_millis(1581 + 17 * i),
            170000,
            12000,
            Duration::from_millis(17)
        ));
    }
    assert!(flow.baseline > 160000);
}

#[test]
fn fhd_switch_long_paths_resume_before_the_transport_drains_below_a_normal_flight() {
    let mut trial = Switch {
        overlap: true,
        main_rate: 12_000,
        configured: 20_000,
        retry_rtt: Some(Duration::from_millis(110)),
        ..Default::default()
    };
    assert_eq!(trial.buffer_limits().0, 165_000);
    trial.retry_rtt = Some(Duration::from_millis(5));
    assert_eq!(trial.buffer_limits().0, BUFFER_LOW);
    trial.retry_rtt = Some(Duration::from_millis(400));
    assert!(trial.buffer_limits().1 <= 384 * 1024);
    trial.overlap = false;
    assert_eq!(trial.buffer_limits().0, BUFFER_LOW);
}

#[test]
fn fhd_switch_uses_fresh_generated_media_for_a_probe_without_lowering_the_reservation() {
    let now = Instant::now();
    let mut v = Switch { configured: 20000, main_rate: 20000, ..Default::default() };
    assert_eq!(v.probe_rate(now), Some(20000));
    v.observe_offer(12000, now);
    assert_eq!(v.probe_rate(now), Some(12000));
    assert_eq!(v.required_rate(), 20000);
    assert_eq!(v.probe_rate(now + Duration::from_secs(2)), Some(20000));
    v.observe_offer(0, now);
    assert_eq!(v.probe_rate(now), Some(20000));
    v.observe_offer(300, now);
    assert_eq!(v.probe_rate(now), Some(4000));
    v.main_rate = 2200;
    assert_eq!(v.probe_rate(now), Some(2200));
}

#[test]
fn fhd_switch_twenty_megabit_transit_does_not_split_a_normal_picture() {
    let mut trial = Switch {
        overlap: true,
        main_rate: 20_000,
        retry_rtt: Some(Duration::from_millis(110)),
        ..Default::default()
    };
    let (low, high) = trial.buffer_limits();
    assert_eq!(low, 275_000);
    assert!(high >= low + 2 * 41_744);
    assert!(high <= 384 * 1024);
    trial.retry_rtt = Some(Duration::from_secs(2));
    let (low, high) = trial.buffer_limits();
    assert!(high <= 384 * 1024 && high >= low + 2 * 41_744);
    trial.overlap = false;
    assert_eq!(trial.buffer_limits(), (BUFFER_LOW, BUFFER_HIGH));
}

#[test]
fn fhd_switch_completes_only_a_bounded_delta_across_the_high_watermark() {
    let mut s = Switch {
        overlap: true,
        cut: true,
        first_presented: Some(Instant::now()),
        main_rate: 20_000,
        retry_rtt: Some(Duration::from_millis(125)),
        ..Default::default()
    };
    let (low, high) = s.buffer_limits();
    // 20 Mbps, RTT adicional de 100 ms. Restavam 8.976 bytes da imagem
    // quando a fila cruzou a marca de parada com 2 fragmentos escritos.
    assert!(!s.buffer_gate(375_702, 0, None).1);
    assert!(!s.buffer_gate(392_086, MESSAGE, Some(41_744)).1);
    assert!(!s.buffer_gate(408_470, 2 * MESSAGE, Some(41_744)).1);
    assert!(s.slow);
    assert!(s.buffer_gate(low, 0, None).1);
    assert!(!s.buffer_gate(low - 1, 0, None).1);

    for (amount, written, size) in [
        (high, 0, Some(41_744)),
        (high, MESSAGE, None),
        (high, MESSAGE, Some(3 * MESSAGE + 1)),
        (high + MESSAGE, MESSAGE, Some(41_744)),
        (high, MESSAGE, Some(MESSAGE)),
    ] {
        s.slow = false;
        assert!(s.buffer_gate(amount, written, size).1);
    }
    for (cut, overlap, shown) in [(false, true, true), (true, false, true), (true, true, false)] {
        s.slow = false;
        s.cut = cut;
        s.overlap = overlap;
        s.first_presented = shown.then(Instant::now);
        assert!(s.buffer_gate(high, MESSAGE, Some(41_744)).1);
    }
}

#[test]
fn fhd_switch_detects_a_partial_drain_only_after_a_normal_confirmed_write() {
    let now = Instant::now();
    for (sent, dt, idle, queue, stop) in [
        (25_052, 16, 62, 225_995, true),
        (25_052, 16, 19, 225_995, false),
        (25_052, 16, 26, 225_995, false),
        (25_052, 16, 44, 225_995, false),
        (25_052, 16, 59, 225_995, false),
        (25_052, 16, 60, 225_995, true),
        (25_052, 16, 62, 232_973, false),
        (25_052, 16, 62, 213_000, false),
        (25_052, 33, 62, 225_995, false),
        (95_000, 16, 62, 225_995, false),
        (0, 16, 62, 225_995, false),
    ] {
        let mut flow = Flight { baseline: 183804, frames: 60, ..Default::default() };
        assert!(!flow.stalled(now, 207921, 12000, Duration::from_millis(46)));
        flow.committed(sent, true);
        assert_eq!(
            flow.stalled(
                now + Duration::from_millis(dt),
                queue,
                12000,
                Duration::from_millis(idle)
            ),
            stop,
            "sent {sent}, dt {dt}, idle {idle}, queue {queue}"
        );
    }
}

#[test]
fn fhd_switch_repeated_partial_drain_can_be_followed_by_a_fully_blocked_write_only_in_that_order() {
    let now = Instant::now();
    // B at 12 Mbps: 16,809 bytes accumulated, then no credit at all.
    for (middle, end, rate, deltas, pause) in [
        (182869, 207921, 12000, [true, true], true),
        (191112, 207921, 12000, [true, true], false),
        (182869, 207922, 12000, [true, true], false),
        (189869, 211921, 12960, [true, true], false),
        (182869, 207921, 12000, [false, true], false),
        (182869, 207921, 12000, [true, false], false),
        (182869, 207921, 12000, [false, false], false),
    ] {
        let mut flight = Flight { baseline: 174795, frames: 300, ..Default::default() };
        assert!(!flight.stalled(now, 166060, 12000, Duration::from_millis(14)));
        flight.committed(25052, deltas[0]);
        assert!(!flight.stalled(
            now + Duration::from_millis(16),
            middle,
            12000,
            Duration::from_millis(30)
        ));
        flight.committed(25052, deltas[1]);
        assert_eq!(
            flight.stalled(now + Duration::from_millis(30), end, rate, Duration::from_millis(44)),
            pause,
            "middle={middle} end={end} rate={rate}"
        );
    }
}

#[test]
fn fhd_switch_repeated_partial_drain_excludes_queued_frames_from_an_earlier_rate() {
    let start = Instant::now();
    for (initial, expected) in [(8000, false), (8640, true)] {
        let mut flight = Flight { baseline: 109000, frames: 300, ..Default::default() };
        assert!(!flight.stalled(start, 119000, initial, Duration::from_millis(15)));
        flight.committed(16696, true);
        assert!(!flight.stalled(
            start + Duration::from_millis(16),
            127000,
            8640,
            Duration::from_millis(31)
        ));
        flight.committed(18052, true);
        assert_eq!(
            flight.stalled(
                start + Duration::from_millis(32),
                140000,
                8640,
                Duration::from_millis(46)
            ),
            expected
        );
    }
}

#[test]
fn fhd_switch_repeated_partial_drain_protects_a_stalled_subscriber_before_a_third_write() {
    let start = Instant::now();
    for (age, first, second, interval, sent, expect) in [
        (46, 8000, 13000, 16, 16696, true),
        (35, 8000, 13000, 12, 16696, true),
        (34, 8000, 13000, 16, 16696, false),
        (46, 8000, 13000, 31, 16696, false),
        (46, 8000, 13000, 16, 58000, false),
        (46, 8000, 13000, 16, 0, false),
        (46, 0, 13000, 16, 16696, false),
        (46, 8000, 0, 16, 16696, false),
        (46, 16696, 13000, 16, 16696, false),
    ] {
        let mut flight = Flight { baseline: 109000, frames: 300, ..Default::default() };
        let mut hold = None;
        for (dt, queue, idle) in [(0, 119000, 15), (16, 119000 + first, 31)] {
            let now = start + Duration::from_millis(dt);
            assert_eq!(
                flight.admission(&mut hold, now, queue, 8000, now - Duration::from_millis(idle)),
                FlightAction::Send
            );
            flight.committed(sent, true);
        }
        let now = start + Duration::from_millis(16 + interval);
        assert_eq!(
            flight.admission(
                &mut hold,
                now,
                119000 + first + second,
                8000,
                now - Duration::from_millis(age)
            ),
            if expect { FlightAction::Hold } else { FlightAction::Send },
            "age={age}, first={first}, second={second}, interval={interval}, sent={sent}"
        );
    }
}

#[test]
fn fhd_switch_partial_drain_with_fresh_presentation_must_not_cut_a_healthy_ramp() {
    let now = Instant::now();
    let mut flow = Flight { baseline: 271178, frames: 309, ..Default::default() };
    assert!(!flow.stalled(now, 300000, 20000, Duration::from_millis(10)));
    flow.committed(41744, true);
    assert!(!flow.stalled(
        now + Duration::from_millis(16),
        329306,
        20000,
        Duration::from_millis(26)
    ));
}

#[test]
fn fhd_switch_standby_requires_a_long_path_valid_light_and_room_for_its_peak() {
    let check = |prepare, healthy, rtt, rate, aggregate| {
        let budget = DataBudget { aggregate, main: 20_000 };
        let lab = Switch {
            overlap: prepare,
            retry_rtt: Some(Duration::from_millis(rtt)),
            main_rate: rate,
            configured: 20_000,
            ..Default::default()
        };
        let now = Instant::now();
        let mut lab = lab;
        lab.observe_offer(rate, now);
        lab.reserve_standby(budget, healthy, now, 2000)
    };
    assert!(check(true, true, 100, 12_000, 22_000));
    assert!(check(true, true, 60, 20_000, 22_000));
    assert!(!check(false, true, 100, 12_000, 22_000));
    assert!(!check(true, false, 100, 12_000, 22_000));
    assert!(!check(true, true, 10, 12_000, 22_000));
    assert!(!check(true, true, 100, 12_000, 21_999));
    assert!(!check(true, true, 100, 4_320, 22_000));
}

#[test]
fn fhd_switch_standby_never_masks_a_paused_or_uncharged_copy() {
    let mut lab = Switch {
        mode: LabMode::Data,
        cut: true,
        overlap: true,
        warm_rtp: true,
        return_kbps: 2000,
        ..Default::default()
    };
    assert!(lab.allows_write(false));
    assert!(!lab.allows_write(true));
    lab.return_kbps = 0;
    assert!(!lab.allows_write(false));
    lab.return_kbps = 2000;
    lab.overlap = false;
    assert!(!lab.allows_write(false));
    lab.warm_rtp = false;
    assert!(lab.allows_write(true));
    assert!(!lab.allows_write(false));
}

#[test]
fn fhd_switch_standby_covers_the_actual_offer_and_releases_only_surplus() {
    let now = Instant::now();
    let mut s = Switch {
        main_rate: 12_000,
        configured: 20_000,
        overlap: true,
        retry_rtt: Some(Duration::from_millis(100)),
        ..Default::default()
    };
    let budget = DataBudget { aggregate: 22_000, main: 20_000 };
    for (rate, can) in
        [(4_320, false), (8_000, false), (10_666, false), (10_667, true), (12_000, true)]
    {
        s.observe_offer(rate, now);
        assert_eq!(s.reserve_standby(budget, true, now, 2000), can);
    }
    s.mode = LabMode::Data;
    s.first_presented = Some(now);
    s.observe_offer(3000, now);
    assert_eq!(s.delivery_sample(now).0, 3000);
    assert_eq!(s.required_rate(), 20_000);
    assert_eq!(s.delivery_sample(now + Duration::from_millis(1500)).0, 12_000);
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let mut v = PeerVideo::new(tx);
    v.lab = s;
    v.lab.cut = true;
    v.lab.warm_rtp = true;
    v.lab.return_kbps = 2000;
    v.lab.return_floor = 1500;
    v.in_flight = 2000;
    v.lab.flight = Flight { baseline: 174795, frames: 300, ..Default::default() };
    assert!(!v.lab.flight.stalled(now, 166060, 12000, Duration::from_millis(14)));
    v.lab.flight.committed(25052, true);
    assert!(!v.lab.flight.stalled(
        now + Duration::from_millis(16),
        182869,
        12000,
        Duration::from_millis(30)
    ));
    v.lab.flight.committed(25052, true);
    v.drop_standby();
    assert!(!v.lab.flight.stalled(
        now + Duration::from_millis(30),
        207921,
        12000,
        Duration::from_millis(44)
    ));
    assert_eq!(v.charged_kbps(), 2000);
    v.in_flight = 0;
    assert_eq!(v.charged_kbps(), 1500);
    assert!(v.lab.allows_write(v.paused));
}

#[test]
fn fhd_switch_trial_charges_the_light_peak_and_rechecks_the_real_rate() {
    let now = Instant::now();
    let mut s = Switch {
        overlap: true,
        main_rate: 8000,
        configured: 8000,
        retry_rtt: Some(Duration::from_millis(105)),
        ..Default::default()
    };
    let budget = DataBudget { aggregate: 10_000, main: 8000 };
    s.observe_offer(7850, now);
    assert!(!s.reserve_standby(budget, true, now, 1500));
    s.protected_trial = true;
    assert!(s.reserve_standby(budget, true, now, 1500));
    assert!(s.nominal_room_for_light(1500));
    for light in [0, 1499, 1501, 2000] {
        assert!(!s.reserve_standby(budget, true, now, light));
        assert!(!s.nominal_room_for_light(light));
    }
    assert!(!s.reserve_standby(DataBudget { aggregate: 9999, ..budget }, true, now, 1500));
    assert!(!s.reserve_standby(budget, false, now, 1500));
    assert!(!s.reserve_standby(budget, true, now + Duration::from_millis(1500), 1500));
    s.observe_offer(7599, now);
    assert!(!s.reserve_standby(budget, true, now, 1500));
    s.main_rate = 7999;
    s.observe_offer(7999, now);
    assert!(!s.reserve_standby(budget, true, now, 1500));
    assert!(!s.nominal_room_for_light(1500));
}

#[test]
fn fhd_switch_factory_bitrate_only_keeps_both_copies_with_combined_evidence() {
    let now = Instant::now();
    let mut v = Switch {
        overlap: true,
        main_rate: 8000,
        configured: 8000,
        retry_rtt: Some(Duration::from_millis(100)),
        ..Default::default()
    };
    v.observe_offer(8000, now);
    let spare = DataBudget { aggregate: 10_000, main: 8_000 };
    assert!(!v.reserve_standby(spare, true, now, 2000));
    v.confirmed_total = Some((9999, now + Duration::from_millis(100)));
    assert!(!v.reserve_standby(spare, true, now, 2000));
    v.confirmed_total = Some((10000, now + Duration::from_millis(100)));
    assert!(v.reserve_standby(spare, true, now, 2000));
    assert!(!v.reserve_standby(spare, true, now + Duration::from_millis(100), 2000));
    assert!(!v.reserve_standby(DataBudget { aggregate: 9999, ..spare }, true, now, 2000));
}

#[cfg(test)]
#[test]
fn fhd_switch_reinforces_only_a_recent_return_and_requires_feedback_for_a_third_key() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    assert!(reinforce_due(start, at(95), false, None));
    assert!(!reinforce_due(start, at(195), true, None));
    assert!(!reinforce_due(start, at(195), true, Some(start - Duration::from_millis(1))));
    assert!(reinforce_due(start, at(195), true, Some(at(115))));
    assert!(!reinforce_due(start, at(281), true, Some(at(240))));
    assert!(!reinforce_due(start, at(281), false, None));
}

#[cfg(test)]
#[test]
fn fhd_switch_reinforces_a_committed_light_copy_before_its_first_successful_key() {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let mut v = PeerVideo::new(tx);
    v.paused = false;
    v.profile = Light;
    v.grant[1] = 1_500;
    v.invalidate();
    v.committed = 1_500;
    assert!(v.needs_keyframe && v.reserved == 0);
    assert!(v.holds_light_for_repair());
    v.committed = 0;
    v.in_flight = 1_500;
    assert!(!v.holds_light_for_repair());
    v.reserved = 1_500;
    assert!(v.holds_light_for_repair());
    v.grant[1] = 0;
    assert!(!v.holds_light_for_repair());
    v.grant[1] = 1_500;
    v.profile = Main;
    assert!(!v.holds_light_for_repair());
    v.profile = Light;
    v.pause_video();
    assert!(!v.holds_light_for_repair());
}

#[cfg(test)]
#[test]
fn fhd_switch_probe_covers_small_encoder_jitter_without_spending_the_room_ceiling() {
    let now = Instant::now();
    let mut v = Switch { configured: 20_000, main_rate: 8_000, ..Default::default() };
    for (observed, demand) in [
        (7_843, 8_000),
        (7_999, 8_000),
        (7_600, 8_000),
        (7_599, 7_599),
        (3_000, 4_000),
        (8_100, 8_000),
    ] {
        v.observe_offer(observed, now);
        assert_eq!(v.probe_rate(now), Some(demand));
        assert_eq!(v.delivery_sample(now).0, observed.min(8_000));
        assert_eq!(v.required_rate(), 20_000);
    }
    v.observe_offer(7_990, now);
    v.main_rate = 12_000;
    assert_eq!(v.probe_rate(now), Some(7_990));
    assert_eq!(v.probe_rate(now + Duration::from_millis(1500)), Some(12_000));
}

#[cfg(test)]
#[test]
fn fhd_switch_waits_for_drain_and_a_fresh_presentation_before_dismissing_pressure() {
    let now = Instant::now();
    let ago = now - Duration::from_millis(61);
    let mut hold = None;
    let mut f = Flight {
        frames: 100,
        baseline: 99724,
        rising: Some((now - Duration::from_millis(16), 150312)),
        ..Default::default()
    };
    assert_eq!(f.admission(&mut hold, now, 175364, 12000, ago), FlightAction::Hold);
    // A notificação sozinha ou a drenagem parcial não bastam.
    assert_eq!(
        f.admission(&mut hold, now + Duration::from_millis(5), 175364, 12000, now),
        FlightAction::Hold
    );
    assert_eq!(
        f.admission(&mut hold, now + Duration::from_millis(10), 150312, 12000, ago),
        FlightAction::Hold
    );
    assert_eq!(
        f.admission(&mut hold, now + Duration::from_millis(15), 150312, 12000, now),
        FlightAction::Send
    );
    assert_eq!(
        f.admission(&mut hold, now + Duration::from_millis(31), 150312, 12000, now),
        FlightAction::Send
    );
}

#[cfg(test)]
#[test]
fn fhd_switch_pressure_without_real_progress_stops_on_the_original_short_deadline() {
    for (drained, fresh) in [(0, true), (0, false), (24999, false), (1000, true)] {
        let now = Instant::now();
        let ago = now - Duration::from_millis(65);
        let mut hold = None;
        let mut f = Flight {
            frames: 100,
            baseline: 99724,
            rising: Some((now - Duration::from_millis(16), 150312)),
            ..Default::default()
        };
        assert_eq!(f.admission(&mut hold, now, 175364, 12000, ago), FlightAction::Hold);
        for ms in [4, 10, 18, 20] {
            assert_eq!(
                f.admission(
                    &mut hold,
                    now + Duration::from_millis(ms),
                    175364 - drained,
                    12000,
                    if fresh { now } else { ago }
                ),
                if ms == 20 { FlightAction::Stop } else { FlightAction::Hold }
            );
        }
    }
}

#[cfg(test)]
#[test]
fn fhd_switch_write_uses_the_earliest_media_and_route_deadline() {
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    assert_eq!(write_deadline(now, None, None), (at(250), "lag"));
    assert_eq!(write_deadline(now, Some(at(80)), None), (at(80), "lag"));
    assert_eq!(write_deadline(now, Some(at(80)), Some(at(70))), (at(70), "route"));
    assert_eq!(write_deadline(now, Some(at(80)), Some(at(80))), (at(80), "route"));
    assert_eq!(write_deadline(now, Some(at(80)), Some(at(101))), (at(80), "lag"));
}

#[cfg(test)]
#[test]
fn fhd_switch_stale_drain_cannot_be_rescued_by_an_early_ack() {
    let now = Instant::now();
    for (delay, ack, expected) in [
        (19, 5, FlightAction::Send),
        (20, 5, FlightAction::Stop),
        (40, 5, FlightAction::Stop),
        (40, 22, FlightAction::Stop),
    ] {
        let mut f = Flight { baseline: 99724, ..Default::default() };
        let mut hold = Some((now, 175364));
        assert_eq!(
            f.admission(
                &mut hold,
                now + Duration::from_millis(18),
                175364,
                12000,
                now + Duration::from_millis(5)
            ),
            FlightAction::Hold
        );
        assert_eq!(
            f.admission(
                &mut hold,
                now + Duration::from_millis(delay),
                150312,
                12000,
                now + Duration::from_millis(ack)
            ),
            expected
        );
    }
}

#[cfg(test)]
#[test]
fn fhd_switch_standby_uses_partial_drain_for_a_hint_before_holding() {
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    for scenario in ["pressure", "progress", "rate", "key", "bunched", "low", "inactive"] {
        let mut s = Switch {
            overlap: true,
            cut: true,
            warm_rtp: scenario != "inactive",
            mode: LabMode::Data,
            progress: Some(t),
            first_presented: Some(t),
            flight: Flight { baseline: 115386, frames: 300, ..Default::default() },
            ..Default::default()
        };
        let mut hold = None;
        let prior = if scenario == "low" { 131500 } else { 133750 };
        let gap = if scenario == "bunched" { 8 } else { 16 };
        for (ms, q) in [(0, 117031), (15, prior), (15 + gap, 141164)] {
            if ms > 15 && scenario == "progress" {
                s.progress = Some(at(ms - 5));
            }
            let rate = if ms > 15 && scenario == "rate" { 8100 } else { 8000 };
            let action = s.flight.admission(&mut hold, at(ms), q, rate, s.progress.unwrap());
            assert_eq!(action, FlightAction::Send);
            assert_eq!(
                s.warn_standby(at(ms), false),
                ms > 15 && scenario == "pressure",
                "{scenario}"
            );
            assert!(!s.warn_standby(at(ms + 1), false));
            s.flight.committed(16719, ms != 15 || scenario != "key");
        }
        if scenario == "pressure" {
            assert_eq!(s.flight.admission(&mut hold, at(47), 155557, 8000, t), FlightAction::Hold);
            assert!(!s.warn_standby(at(47), true));
            assert_eq!(s.mode, LabMode::Data);
        }
    }
}

#[test]
fn fhd_switch_requests_a_normal_light_key_only_once_per_standby_pressure_episode() {
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let mut s = Switch {
        overlap: true,
        cut: true,
        warm_rtp: true,
        mode: LabMode::Data,
        slow: true,
        progress: Some(now),
        ..Default::default()
    };
    assert!(!s.warn_standby(at(35), false));
    s.first_presented = Some(now);
    assert!(!s.warn_standby(at(34), false));
    assert!(s.warn_standby(at(35), false));
    assert!(!s.warn_standby(at(55), true));
    s.slow = false;
    assert!(!s.warn_standby(at(56), false));
    assert!(!s.warn_standby(at(57), true));
    s.progress = Some(at(60));
    assert!(!s.warn_standby(at(61), false));
    assert!(!s.warn_standby(at(95), false));
    assert!(s.warn_standby(at(95), true));
    assert_eq!(s.mode, LabMode::Data);
    assert!(s.standby_running());
    for flag in 0..4 {
        let mut inactive = Switch {
            overlap: flag != 0,
            cut: flag != 1,
            warm_rtp: flag != 2,
            mode: if flag == 3 { LabMode::Returning } else { LabMode::Data },
            first_presented: Some(now),
            progress: Some(now),
            slow: true,
            ..Default::default()
        };
        assert!(!inactive.warn_standby(at(48), true));
    }
}

#[cfg(test)]
mod probe_stop {
    use super::*;
    use webrtc::ice_transport::{ice_candidate::RTCIceCandidate, ice_protocol::RTCIceProtocol};

    fn channels() -> Arc<Channels> {
        Arc::new(Channels {
            pc: Default::default(),
            control: Default::default(),
            video: Default::default(),
            probe: Default::default(),
            probe_id: Default::default(),
            session: Default::default(),
            negotiated_limit: Default::default(),
        })
    }

    fn status(round: u64) -> Value {
        json!({"type":"route_status", "round":round, "preference":"auto", "direct":true, "full":true,
            "ext":{"pause":1, "probe":1, "prepare":1, "capacity":1}})
    }

    fn setup(mode: LabMode, now: Instant) -> (Arc<Host>, Arc<Channels>, RTCIceCandidatePair) {
        let (tx, _rx) = mpsc::unbounded_channel();
        let host = Host::new(
            Server::new("http://localhost:1").unwrap(),
            "room01".into(),
            String::new(),
            tx,
            Arc::default(),
        )
        .unwrap();
        let endpoint = RTCIceCandidate {
            address: "192.0.2.12".into(),
            port: 2000,
            protocol: RTCIceProtocol::Udp,
            typ: RTCIceCandidateType::Host,
            component: 1,
            ..Default::default()
        };
        let pair = RTCIceCandidatePair::new(endpoint.clone(), endpoint);
        let mut live = Live::new(7);
        for n in 1..=2 {
            assert_eq!(live.check(Some(&pair), now), Some(n));
            live.reply(7, &status(n), now);
        }
        // A negociação nesta prova independe das opções da bancada externa.
        live.negotiated.pause = true;
        live.negotiated.probe = true;
        assert_eq!(live.check(Some(&pair), now), Some(3));
        let wire = channels();
        let (tx, _rx) = mpsc::channel(1);
        let mut video = PeerVideo::new(tx);
        video.lab.mode = mode;
        video.live = Some(live);
        video.fhd = Some(wire.clone());
        host.lock().insert(
            "B".into(),
            Peer {
                generation: 7,
                video: Some(video),
                pc: None,
                audio: None,
                audio_track: None,
                feedback: vec![],
                pending: vec![],
                ice_before_offer: None,
                viewer_ufrag: None,
                answered: false,
                reports: Arc::default(),
                relays: HashSet::new(),
            },
        );
        (host, wire, pair)
    }

    fn pause(host: &Host, wire: &Arc<Channels>, generation: u64, round: u64, reason: &str) {
        let msg = json!({"type":"pause", "round":round, "reason":reason});
        let len = msg.to_string().len();
        host.on_fhd_pause("B", generation, wire, msg, len);
    }

    #[tokio::test]
    async fn fhd_probe_economy_before_any_probe_keeps_quiet_period() {
        let t = Instant::now();
        let (host, wire, pair) = setup(LabMode::Rtp, t);
        let mut damaged = status(3);
        damaged["sample"] = json!({"ms":500,"video":125000,"data":0,"loss":1});
        host.route_status("B", 7, &damaged);
        {
            let mut peers = host.lock();
            let live = peers.get_mut("B").unwrap().video.as_mut().unwrap().live.as_mut().unwrap();
            assert!(!live.can_start_probe(t, None));
            live.negotiated.probe = true;
        }
        pause(&host, &wire, 7, 3, "economy");
        let peers = host.lock();
        let live = peers["B"].video.as_ref().unwrap().live.as_ref().unwrap();
        assert!(live.economy);
        assert!(!live.allowed(7, &pair, t));
        assert!(!live.can_start_probe(t + Duration::from_secs(1), None));
        assert!(live.can_start_probe(t + Duration::from_secs(2), None));
    }

    #[tokio::test]
    async fn fhd_probe_withdrawal_cancels_only_the_unfinished_early_switch() {
        for (cut, elapsed, expected) in
            [(false, 25, Some("route")), (true, 25, None), (false, 30, None)]
        {
            let t = Instant::now();
            let (host, _wire, pair) = setup(LabMode::Data, t);
            let round = {
                let mut peers = host.lock();
                let v = peers.get_mut("B").unwrap().video.as_mut().unwrap();
                v.lab.overlap = true;
                v.lab.cut = cut;
                let live = v.live.as_mut().unwrap();
                for offset in [35, 30, 20, 0] {
                    let then = t - Duration::from_secs(elapsed + offset);
                    live.check(Some(&pair), then).unwrap();
                    live.negotiated.probe = true;
                    live.finished(then, Duration::ZERO, super::super::live::EndCause::Delivery);
                }
                let previous = live.check(Some(&pair), t - Duration::from_millis(500)).unwrap();
                live.reply(7, &status(previous), t - Duration::from_millis(500));
                live.negotiated.probe = true;
                live.check(Some(&pair), t).unwrap()
            };
            let mut withdrawn = status(round);
            withdrawn["ext"]["probe"] = Value::Null;
            host.route_status("B", 7, &withdrawn);
            assert_eq!(host.lock()["B"].video.as_ref().unwrap().lab.reason, expected);
        }
    }

    #[tokio::test]
    async fn fhd_probe_stop_revokes_live_and_pending_proof_but_keeps_drain_and_cooldown() {
        for (reason, round) in [("economy", 2), ("route", 3)] {
            let (host, wire, pair) = setup(LabMode::Rtp, Instant::now());
            let (reservation, cancelled) = host.hold_probe_for_test("B", 13000);
            assert_eq!(host.retiring_probe(&host.lock()), 0);
            pause(&host, &wire, 7, round, reason);
            assert_eq!(host.retiring_probe(&host.lock()), 13000);
            timeout(Duration::from_millis(20), cancelled.notified()).await.unwrap();
            host.route_status("B", 7, &status(3));
            {
                let mut peers = host.lock();
                let live =
                    peers.get_mut("B").unwrap().video.as_mut().unwrap().live.as_mut().unwrap();
                let now = Instant::now();
                assert_eq!(live.economy, reason == "economy");
                assert!(!live.allowed(7, &pair, now));
                let next = live.check(Some(&pair), now).unwrap();
                live.reply(7, &status(next), now);
                assert!(live.allowed(7, &pair, now));
                assert!(!live.ready(now + Duration::from_secs(4)));
                assert!(live.ready(now + Duration::from_secs(5)));
            }
            drop(reservation);
            assert_eq!(host.retiring_probe(&host.lock()), 0);
        }
    }

    #[test]
    fn fhd_probe_stop_cancels_preparation_without_granting_fast_resume() {
        for reason in ["economy", "route"] {
            let (host, wire, pair) = setup(LabMode::Preparing, Instant::now());
            pause(&host, &wire, 7, 2, reason);
            let mut peers = host.lock();
            let v = peers.get_mut("B").unwrap().video.as_mut().unwrap();
            assert_eq!(v.lab.mode, LabMode::Returning);
            assert_eq!(v.lab.reason, Some(reason));
            let live = v.live.as_mut().unwrap();
            let now = Instant::now();
            let next = live.check(Some(&pair), now).unwrap();
            live.reply(7, &status(next), now);
            assert!(live.allowed(7, &pair, now));
            assert!(!live.ready(now));
        }
    }

    #[test]
    fn fhd_probe_stop_ignores_foreign_stale_or_unnegotiated_requests() {
        for (mode, age) in [(LabMode::Preparing, 0), (LabMode::Data, 0), (LabMode::Preparing, 1500)]
        {
            let (host, wire, _) = setup(mode, Instant::now() - Duration::from_millis(age));
            if mode == LabMode::Preparing && age == 0 {
                pause(&host, &wire, 6, 2, "economy");
                pause(&host, &channels(), 7, 2, "route");
                pause(&host, &wire, 7, 1, "economy");
                pause(&host, &wire, 7, 4, "route");
                pause(&host, &wire, 7, 2, "other");
                for (allow_pause, probe) in [(true, false), (false, true)] {
                    {
                        let mut peers = host.lock();
                        let live = peers
                            .get_mut("B")
                            .unwrap()
                            .video
                            .as_mut()
                            .unwrap()
                            .live
                            .as_mut()
                            .unwrap();
                        assert!(live.proof_deadline().is_some());
                        live.negotiated.pause = allow_pause;
                        live.negotiated.probe = probe;
                    }
                    pause(&host, &wire, 7, 2, "route");
                }
            } else {
                pause(&host, &wire, 7, 2, "economy");
            }
            let peers = host.lock();
            let v = peers["B"].video.as_ref().unwrap();
            assert_eq!(v.lab.mode, mode);
            assert!(v.live.as_ref().unwrap().proof_deadline().is_some());
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn fhd_switch_preserves_a_short_startup_burst_only_while_round_trip_is_in_flight() {
    let (tx, _rx) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://localhost:1").unwrap(),
        "room01".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    let now = Instant::now();
    let make = || Switch {
        mode: LabMode::Data,
        overlap: true,
        key_sent: true,
        rate: 20_000,
        retry_rtt: Some(Duration::from_millis(110)),
        remote_timing: true,
        ..Default::default()
    };
    let enqueue = |s: &mut Switch, ms: u64, bytes: usize| {
        let mut data = vec![0u8; bytes];
        data[..5].copy_from_slice(&[0, 0, 0, 1, 0x41]);
        let time = Duration::from_millis(ms);
        let frame = OutboundVideo {
            data: data.into(),
            time,
            keyframe: false,
            epoch: 1,
            starts_main_trial: false,
            light_generation: None,
            bitrate_kbps: 20_000,
        };
        s.capture(&host, &frame, Some((1920, 1080, 60)), None, false, now + time);
    };
    let mut s = make();
    for ms in [0, 17, 33] {
        enqueue(&mut s, ms, 41666);
    }
    assert_eq!(s.queue.len(), 3);
    s.cut = true;
    s.first_presented = Some(now + Duration::from_millis(40));
    enqueue(&mut s, 50, 41666);
    assert_eq!(s.queue.len(), 4);
    assert_eq!(s.drops, 0);
    assert_eq!(s.waiting_since, Some(now));
    enqueue(&mut s, 66, 41666);
    assert!(s.queue.is_empty() && s.key);
    assert_eq!(s.drops, 5);
    assert_eq!(s.waiting_since, Some(now));
    for case in 0..6 {
        let mut s = make();
        match case {
            0 => s.overlap = false,
            1 => s.retry_rtt = Some(Duration::from_millis(30)),
            2 => {
                s.cut = true;
                s.first_presented = Some(now - Duration::from_secs(1));
            }
            3 => s.delays = 1,
            _ => {}
        }
        for ms in [0, 17, if case == 4 { 75 } else { 33 }] {
            enqueue(&mut s, ms, if case == 5 { 70_000 } else { 41666 });
        }
        assert!(s.queue.is_empty() && s.key, "case {case}");
    }
}
