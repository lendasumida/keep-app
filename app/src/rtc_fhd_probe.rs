//! Sondagem opcional por espectador. Os degraus curtos só exploram.
//! A decisão exige duas janelas receptoras completas, com o RTP ainda ativo.
use super::*;
use capacity::{Decision, MAX_WIRE, PROBE_HEADER, ProbePlan, Window};
use tokio::sync::{Notify, mpsc};
use tokio::time::{sleep, timeout};

const WATCHDOG: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(5);
const DEADLINE: Duration = Duration::from_secs(6);

#[derive(Clone, Copy)]
struct Key {
    id: u32,
    round: u64,
    duration: u16,
}

fn packet(key: Key, seq: u16, len: usize) -> Bytes {
    let mut bytes = vec![0u8; len + PROBE_HEADER];
    bytes[..4].copy_from_slice(&key.id.to_be_bytes());
    bytes[4..12].copy_from_slice(&key.round.to_be_bytes());
    bytes[12..14].copy_from_slice(&seq.to_be_bytes());
    bytes[14..16].copy_from_slice(&key.duration.to_be_bytes());
    Bytes::from(bytes)
}

#[derive(Default)]
struct Cost(usize);

impl Cost {
    fn spend(&mut self, payload: usize) -> bool {
        if payload > MAX_WIRE.saturating_sub(self.0 + PROBE_HEADER) {
            return false;
        }
        self.0 += payload + PROBE_HEADER;
        true
    }
}

// Reserva independente de Peer. A retirada do peer não quita o que já está no SCTP.
struct Reservation(Arc<AtomicU32>);

impl Reservation {
    fn take(room: &Arc<AtomicU32>, kbps: u32, available: u32, loan: bool) -> Option<Self> {
        if loan || kbps == 0 || kbps > available {
            return None;
        }
        room.compare_exchange(0, kbps, Ordering::AcqRel, Ordering::Acquire).ok()?;
        Some(Self(room.clone()))
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Outcome {
    Confirmed,
    Limited,
    Unknown,
    Revoked,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Wait,
    Probe,
    Protected,
}

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Reading {
    id: u32,
    round: u64,
    ms: u32,
    bytes: u32,
    video: Option<u32>,
    loss: Option<u32>,
    audio_loss: Option<u32>,
    concealed: Option<u32>,
    rtt: Option<u32>,
    late: Option<u32>,
    health_ms: Option<u32>,
    assembly_us: Option<u32>,
    assembled: Option<u32>,
    quiet_us: Option<u32>,
}

#[derive(Debug, PartialEq, Eq)]
enum AfterTimeout {
    WaitForReport,
    SkipSlot,
}

// A extensão já conhece os dois tamanhos. A cauda usa relatórios a
// cada 250 ms, sem poder servir como prova de capacidade.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pulse {
    Step,
    Tail,
    Proof,
}

impl Pulse {
    fn duration(self) -> u16 {
        if self == Self::Step { 100 } else { 2000 }
    }

    fn send_ms(self, kbps: u32, left: Duration, rtt: Option<u32>, used: usize) -> Check<u16> {
        if self != Self::Tail {
            return Ok(self.duration());
        }
        // A primeira escrita pode levar 5 ms. Em fhdCapacity.ts, além
        // da tolerância de coleta (10 ms), o player tem 115 ms para
        // revalidar a rota e mais 60 ms para atualizar contadores em
        // cada segundo inteiro. O prazo externo de 6 s é exclusivo.
        let overhead = u64::from(rtt.ok_or(Outcome::Unknown)?) + 5 + 10 + 115;
        for n in (1..=8u16).rev() {
            let ms = n * 250;
            let cache_ms = if ms % 1000 == 0 { 60 } else { 0 };
            let cost =
                u64::from(kbps) * u64::from(ms) / 8 + u64::from(n) * 50 * PROBE_HEADER as u64;
            if cost <= MAX_WIRE.saturating_sub(used) as u64
                && Duration::from_millis(u64::from(ms) + overhead + cache_ms) < left
            {
                return Ok(ms);
            }
        }
        Err(Outcome::Unknown)
    }

    fn finish(self, samples: &mut Samples, total: u32, sent: [u32; 2]) -> Check<()> {
        if self == Self::Tail {
            // Mesmo sem exposição suficiente para uma prova, esperar
            // a leitura de saúde da última parcela sem voltar a escrever.
            return Ok(());
        }
        samples.finish_slots(total, self.duration(), sent)
    }

    fn can_skip(self, total: u32, slot: u16, sent: u32) -> bool {
        self != Self::Proof || can_still_confirm(total, slot, sent)
    }

    fn record(self, samples: &mut Samples, r: &Reading, sent: u32, queued: usize) -> Check<()> {
        let old = (samples.video, samples.bytes);
        samples.add(r, sent, queued)?;
        if self == Self::Tail {
            if samples.video <= old.0 || samples.bytes <= old.1 {
                return Err(Outcome::Limited);
            }
            samples.windows.clear();
        }
        Ok(())
    }
}

#[derive(Default)]
struct Samples {
    stalled_low: bool,
    short_low: bool,
    write_timeout: bool,
    tail_ready: bool,
    video: u32,
    bytes: u32,
    rtt: Option<u32>,
    queue: Option<usize>,
    bytes_per_ms: usize,
    rtt_grew: bool,
    queue_grew: bool,
    repeat_pressure: bool,
    partial_step: bool,
    drained_repeat: bool,
    min_quiet: Option<u32>,
    step_quiet: Option<u32>,
    windows: Vec<Window>,
}

impl Samples {
    fn tail_due(
        &self,
        plan: &ProbePlan,
        elapsed: Duration,
        used: usize,
        retry_at_target: bool,
    ) -> bool {
        // Outra repetição teria de esperar ao menos 180 ms pelo leve e
        // uma viagem de ida e volta antes dos dois segundos de prova.
        let retry = Duration::from_millis(180 + u64::from(self.rtt.unwrap_or(0)));
        plan.full
            && (self.stalled_low || retry_at_target)
            && self.tail_ready
            && !can_confirm(elapsed.saturating_add(retry), self.rtt, used, plan.extra_kbps)
    }

    fn queue_floor(&self) -> usize {
        // Variação normal de uma parcela sobre o volume em trânsito não indica fila.
        16 * 1024 + self.rtt.unwrap_or_default() as usize * self.bytes_per_ms
    }

    // Uma escrita expirada nunca é compensada. Repetindo uma rampa
    // parcial que chegou inteira e drenou sem pressão, ainda podemos
    // usar os instantes futuros daquele pulso para aquecer o SCTP.
    fn short_write(
        &mut self,
        duration: u16,
        started: bool,
        now: Instant,
        lease: Instant,
        expires: Instant,
    ) -> Check<AfterTimeout> {
        if now >= lease {
            return Err(Outcome::Revoked);
        }
        if !started || now >= expires {
            return Err(Outcome::Unknown);
        }
        match duration {
            100 => {
                self.stalled_low |= self.bytes_per_ms <= 500;
                self.write_timeout = true;
                self.partial_step = true;
                Ok(if self.drained_repeat {
                    AfterTimeout::SkipSlot
                } else {
                    AfterTimeout::WaitForReport
                })
            }
            2000 => Ok(AfterTimeout::SkipSlot),
            _ => Err(Outcome::Unknown),
        }
    }

    fn admit_step(&self, kbps: u32, queued: usize) -> Check<()> {
        ramp(kbps, self.bytes, queued)?;
        if self.partial_step || self.repeat_pressure {
            return Err(Outcome::Unknown);
        }
        Ok(())
    }

    fn finish_slots(&mut self, total: u32, duration: u16, sent: [u32; 2]) -> Check<()> {
        // Na triagem até 4 Mbps, duas parcelas perdidas no relógio
        // ainda deixam as 18 de que o receptor precisa. Aguardar a saúde
        // desse pulso. Só uma nova rampa completa pode aumentar a taxa.
        let low_retest = (1..=500).contains(&self.bytes_per_ms)
            && sent[1] == 0
            && u64::from(sent[0]) >= u64::from(total) * 18 / 20;
        if duration == 100
            && sent[0] > 0
            && sent[0] < total
            && (low_retest || self.partial_step && self.drained_repeat)
        {
            self.partial_step = true;
            return Ok(());
        }
        if !exposed(total, duration, sent) {
            return Err(Outcome::Unknown);
        }
        // Até uma única parcela de rampa pulada pelo relógio tem o mesmo
        // efeito que uma escrita vencida. As duas janelas longas mantêm 95%.
        self.partial_step = duration == 100 && sent[0] != total;
        Ok(())
    }

    fn next_step(&mut self) {
        self.write_timeout = false;
        self.tail_ready = false;
        self.partial_step = false;
        self.video = 0;
        self.bytes = 0;
        self.windows.clear();
    }
    fn add(
        &mut self,
        reading: &Reading,
        sent: u32,
        queued: usize,
    ) -> std::result::Result<(), Outcome> {
        let r = reading;
        if [r.loss, r.audio_loss, r.concealed].into_iter().flatten().any(|v| v > 0) {
            return Err(Outcome::Limited);
        }
        if r.health_ms.is_some() && (r.health_ms != Some(180) || r.ms != 100) {
            return Err(Outcome::Unknown);
        }
        // A montagem de várias imagens leves ocupou parte expressiva do
        // intervalo de exploração. Não dobrar a carga diante dessa pressão.
        let repeat = std::mem::take(&mut self.repeat_pressure);
        // A repetição pode começar antes de o RTP acumular outra referência.
        // Uma linha de base nova (ou ausente) não apaga a pressão anterior.
        let quiet = self.step_quiet.take().or(r.quiet_us);
        // A repetição por entrega parcial pode chegar sem três quadros
        // livres para calcular outra referência. Manter a do mesmo patamar.
        if r.ms == 100 {
            self.step_quiet = quiet;
        }
        if let Some(q) = quiet {
            self.min_quiet = Some(self.min_quiet.map_or(q, |old| old.min(q)));
        }
        if repeat
            && (r.health_ms.is_none()
                || r.assembly_us.is_none()
                || r.assembled.is_none_or(|n| n < if self.bytes_per_ms > 500 { 3 } else { 2 }))
        {
            return Err(Outcome::Unknown);
        }
        if r.ms == 100
            && r.health_ms.is_some()
            && let (Some(us), Some(n)) = (r.assembly_us, r.assembled)
            && n >= 2
            && match quiet {
                // Medir a piora sobre o intervalo sem sonda do mesmo par.
                // RTT alto ou espaçamento natural do RTP não bastam.
                Some(floor) => {
                    us >= 10000 && us >= n.saturating_mul(floor.saturating_add(1500).max(2000))
                }
                None => us >= 18000 && us >= n.saturating_mul(4000),
            }
        {
            // Um único atraso de agendamento pode contaminar uma amostra.
            // Só reavaliar no mesmo degrau, sem ampliar o prazo.
            // Até 1 Mbps, 21 ms distribuídos em sete imagens também
            // ocorrem sem limitação. Só repetir com referência local e
            // média abaixo de 3,5 ms, mantendo todos os sinais de perda.
            let mild = self.bytes_per_ms <= 125
                && quiet.is_some()
                && us < 25_000
                && us < n.saturating_mul(3500);
            // Acima da triagem de 4 Mbps, uma escrita interrompida pode
            // coincidir com um atraso breve do receptor. Só repetir se a
            // fila drenou, o RTT não cresceu e a referência é conhecida.
            let drained = self.partial_step
                && self.bytes_per_ms > 500
                && queued == 0
                && self.rtt.zip(r.rtt).is_some_and(|(prev, last)| last <= prev)
                && quiet.is_some()
                && us < 18_000
                && us < n.saturating_mul(3500);
            let low = (1..=250).contains(&self.bytes_per_ms) && (us < 18_000 || mild);
            if repeat || (!low && !drained) {
                return Err(Outcome::Limited);
            }
            self.repeat_pressure = true;
        }
        // Acima da triagem, uma cauda curta isolada é comum. Se a
        // rampa foi escrita inteira, mas faltaram mais de 5% na leitura
        // e o RTP levou mais tempo para montar, repetir antes de manter
        // a carga por dois segundos. Não confundir com falta de escrita.
        if self.bytes_per_ms > 500
            && !self.partial_step
            && r.ms == 100
            && r.health_ms == Some(180)
            && (u64::from(r.bytes) + 1) * 100 < u64::from(sent) * 95
            && let (Some(floor), Some(us), Some(n)) = (quiet, r.assembly_us, r.assembled)
            && n >= 3
            && us >= n.saturating_mul(floor.saturating_add(1000))
        {
            if repeat {
                return Err(Outcome::Limited);
            }
            self.repeat_pressure = true;
        }
        // Na passagem entre 2 e 4 Mbps, olhar também a recuperação
        // entre rajadas. Um atraso de base isolado pede confirmação, não
        // uma troca de perfil. Sem perda de bytes, o RTT não decide.
        if (251..500).contains(&self.bytes_per_ms)
            && r.ms == 100
            && r.health_ms == Some(180)
            && let (Some(floor), Some(base), Some(us), Some(n)) =
                (quiet, self.min_quiet, r.assembly_us, r.assembled)
            && n >= 2
            && (r.quiet_us.is_some_and(|q| q.saturating_sub(base) >= 5000)
                || (u64::from(r.bytes) + 1) * 100 < u64::from(sent) * 95
                    && us >= n.saturating_mul(floor.saturating_add(500)))
        {
            if repeat {
                return Err(Outcome::Limited);
            }
            self.repeat_pressure = true;
            self.step_quiet = self.min_quiet;
        }
        let Some(video) = r.video else {
            return Err(Outcome::Unknown);
        };
        if r.late.unwrap_or_default() > 10
            || r.bytes > sent
            || r.bytes < self.bytes
            || video < self.video
        {
            return Err(Outcome::Unknown);
        }
        // Um relógio ou contador incompleto não comprova margem.
        if r.loss.is_none()
            || r.audio_loss.is_none()
            || r.concealed.is_none()
            || r.rtt.is_none()
            || u64::from(video) * 8 > u64::from(r.ms) * u64::from(UPLOAD_BUDGET_KBPS)
        {
            return Err(Outcome::Unknown);
        }
        let rtt_up = self.rtt.zip(r.rtt).is_some_and(|(a, b)| b > a);
        // O buffer SCTP inclui a taxa em voo. Comparar excesso no mesmo
        // domínio também quando o próximo degrau dobra a carga oferecida.
        let transit = r.rtt.unwrap_or_default() as usize * self.bytes_per_ms;
        let excess = queued.saturating_sub(transit + MESSAGE);
        let queue_up = self.queue.is_some_and(|prev| excess > prev);
        if self.rtt_grew && rtt_up || self.queue_grew && queue_up {
            return Err(Outcome::Limited);
        }
        // Um pulso parcial (por escrita vencida ou atraso do relógio)
        // só autoriza usar parcelas futuras se o leve permaneceu saudável.
        self.drained_repeat = r.ms == 100
            && self.bytes_per_ms > 500
            && self.partial_step
            && !self.repeat_pressure
            && queued == 0
            && r.bytes == sent
            && sent > 0
            && video > 0
            && r.health_ms == Some(180)
            && r.assembled
                .zip(r.assembly_us)
                .is_some_and(|(n, us)| n >= 3 && us < 18_000 && us < n.saturating_mul(3500))
            && self.rtt.zip(r.rtt).is_some_and(|(prev, last)| last <= prev);
        let quiet_rtp =
            self.min_quiet.zip(r.assembled.zip(r.assembly_us)).is_some_and(|(floor, (n, us))| {
                n >= 3 && us < n.saturating_mul(floor.saturating_add(750))
            });
        // A escrita pode caber no buffer local mesmo com a janela
        // pequena. Exigir duas leituras abaixo do piso de 4 Mbps,
        // sem pressão no RTP, antes de aceitar esse outro indício.
        // A leitura pode ter prioridade sobre o fim dos 20 instantes.
        // Conferir a escrita de 100 ms a 4 Mbps mesmo antes de finish_slots.
        if self.bytes_per_ms == 500
            && sent == 50_000
            && !self.partial_step
            && r.ms == 100
            && r.health_ms == Some(180)
            && quiet_rtp
            && !self.repeat_pressure
            && video > 0
            && ramp(4000, r.bytes, queued) == Err(Outcome::Unknown)
        {
            self.stalled_low |= self.short_low;
            self.short_low = true;
        }
        // Uma parcela isolada pouco diz. Exigir ao menos o volume
        // de meio degrau numa ida e volta (de um quadro leve a um pulso).
        let horizon = r.rtt.unwrap_or_default().clamp(34, 100);
        self.tail_ready = self.drained_repeat
            && self.write_timeout
            && quiet_rtp
            && u64::from(sent) * 2 >= u64::from(horizon) * self.bytes_per_ms as u64;
        self.rtt = r.rtt;
        self.queue = Some(excess);
        self.rtt_grew = rtt_up;
        self.queue_grew = queue_up;
        if r.ms == 1000 || r.ms == 2000 {
            let prev = self.windows.first();
            self.windows.push(Window {
                ms: 1000,
                video: video - prev.map_or(0, |w| w.video),
                probe: r.bytes - prev.map_or(0, |w| w.probe),
                queue_grew: self.queue_grew && queued > self.queue_floor(),
            });
        }
        self.video = video;
        self.bytes = r.bytes;
        Ok(())
    }

    fn verdict(&self, plan: &ProbePlan) -> Outcome {
        // Pequena variação no trânsito pode deslocar um pacote entre as janelas.
        // Não creditar mais do que o programado em nenhuma delas.
        let mut windows = self.windows.clone();
        for w in &mut windows {
            w.probe = w.probe.min(plan.extra_kbps * 125);
            w.video = w.video.min((plan.target_kbps - plan.extra_kbps) * 125);
        }
        match plan.confirm(&windows) {
            Decision::TryMain => Outcome::Confirmed,
            Decision::Hold | Decision::ReturnLight => Outcome::Limited,
            Decision::Measure => Outcome::Unknown,
        }
    }
}

struct Active {
    round: u64,
    expected: Option<(Key, u32)>,
    tx: mpsc::Sender<Reading>,
    cancel: Arc<Notify>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.notify_one();
    }
}

impl Active {
    fn expect(&mut self, key: Key) {
        self.round = key.round;
        self.expected = Some((key, if key.duration == 100 { 100 } else { 250 }));
    }
}

#[derive(Default)]
pub(super) struct State {
    active: Option<Active>,
    retry: Option<(Instant, u64)>,
    unknowns: u8,
    confirmed: Option<Instant>,
    confirmed_rate: u32,
    #[cfg(any(test, feature = "standby"))]
    confirmed_total: u32,
}

impl State {
    fn activate(&mut self, round: u64) -> (mpsc::Receiver<Reading>, Arc<Notify>) {
        let cancel = Arc::new(Notify::new());
        let (tx, rx) = mpsc::channel(8);
        self.active = Some(Active { round, expected: None, tx, cancel: cancel.clone() });
        (rx, cancel)
    }

    fn receive(&mut self, msg: &Value) {
        let Some(active) = &mut self.active else { return };
        let Some((key, ms)) = active.expected else { return };
        let Ok(r) = <Reading as serde::Deserialize>::deserialize(msg) else { return };
        if r.id != key.id || r.round != key.round || r.ms != ms {
            return;
        }
        if active.tx.try_send(r).is_ok() {
            active.expected = (ms < u32::from(key.duration)).then_some((key, ms + 250));
        }
    }

    pub(super) fn revoke(&mut self) {
        self.consume();
        if let Some(active) = self.active.take() {
            self.retry = Some((Instant::now() + RETRY, active.round));
        }
    }

    pub(super) fn consume(&mut self) {
        // O caminho de contingência após duas leituras inconclusivas vale
        // para uma promoção. Uma queda posterior exige nova evidência.
        self.unknowns = 0;
        self.confirmed = None;
    }

    #[cfg(any(test, feature = "standby"))]
    pub(super) fn standby_capacity(&self, now: Instant) -> Option<(u32, Instant)> {
        self.confirmed.filter(|&until| now < until).map(|until| (self.confirmed_total, until))
    }

    fn covers(&self, main: u32) -> bool {
        self.confirmed.is_some() && self.confirmed_rate >= main
    }

    pub(super) fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn retry_ready(&self, now: Instant, round: Option<u64>) -> bool {
        self.retry.is_none_or(|(until, prior)| now >= until && round.is_some_and(|r| r > prior))
    }

    pub(super) fn needs_trial(&self) -> bool {
        self.unknowns >= 2
    }

    fn action(&self, now: Instant, round: u64, healthy: bool) -> Action {
        if self.active.is_some() || !self.retry_ready(now, Some(round)) {
            return Action::Wait;
        }
        if self.needs_trial() {
            return if healthy { Action::Protected } else { Action::Wait };
        }
        if self.confirmed.is_some_and(|expiry| now < expiry) {
            Action::Protected
        } else {
            Action::Probe
        }
    }

    fn finish(&mut self, now: Instant, round: u64, outcome: Outcome) {
        self.active = None;
        self.confirmed =
            (outcome == Outcome::Confirmed).then_some(now + Duration::from_millis(1500));
        self.unknowns = match outcome {
            Outcome::Unknown => self.unknowns.saturating_add(1),
            Outcome::Revoked => self.unknowns,
            _ => 0,
        };
        self.retry = (outcome != Outcome::Confirmed).then_some((now + RETRY, round));
    }
}

// Todas as entradas, inclusive a concessão e o descarte do saldo, sob Host::peers.
// As esperas de rede usam somente referências fracas e nunca retêm essa trava.
impl Host {
    pub(in crate::rtc) fn retiring_probe(&self, peers: &HashMap<String, Peer>) -> u32 {
        let charged = self.probe_kbps.load(Ordering::Acquire);
        if charged > 0
            && peers.values().any(|p| {
                p.video.as_ref().and_then(|v| v.live.as_ref()).is_some_and(|l| l.probing.busy())
            })
        {
            0
        } else {
            charged
        }
    }

    pub(super) fn on_probe_result(
        &self,
        id: &str,
        generation: u64,
        channels: &Arc<Channels>,
        msg: &Value,
    ) {
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(id).filter(|p| p.generation == generation) else { return };
        if !peer.transport_connected(&channels.pc) {
            return;
        }
        let Some(v) = peer
            .video
            .as_mut()
            .filter(|v| v.fhd.as_ref().is_some_and(|c| Arc::ptr_eq(c, channels)))
        else {
            return;
        };
        let Some(live) = v.live.as_mut() else { return };
        if live.probe_round(Instant::now()).is_some() && v.lab.probe_rate(Instant::now()).is_some()
        {
            live.probing.receive(msg);
        }
    }

    // Retornar true somente quando a transição protegida já pode iniciar.
    pub(super) fn probe_or_admit(
        self: &Arc<Self>,
        (id, generation): (&str, u64),
        v: &mut PeerVideo,
        channels: &Arc<Channels>,
        pair: &RTCIceCandidatePair,
        spare: u32,
        last_nack: Option<Instant>,
    ) -> bool {
        let light = v.charged_kbps().max(v.grant[1]);
        let Some(main) = v.lab.probe_rate(Instant::now()) else { return false };
        let Some(live) = &mut v.live else { return true };
        if !live.negotiated.probe {
            return true;
        }
        let now = Instant::now();
        let Some(round) = live.probe_round(now) else { return false };
        let (resume, healthy, useful) = live.probe_inputs(now);
        let can_probe = live.can_start_probe(now, last_nack);
        #[cfg(any(test, feature = "standby"))]
        let long = live.standby_eligible(now);
        let state = &mut live.probing;
        if resume {
            return true;
        }
        if !state.covers(main) {
            state.confirmed = None;
        }
        match state.action(now, round, healthy) {
            Action::Protected => return true,
            Action::Wait => return false,
            Action::Probe if !can_probe => return false,
            Action::Probe => {}
        }
        let spare = spare.saturating_sub(light);
        if self.probe_kbps.load(Ordering::Acquire) != 0 {
            // A sonda anterior já encerrou as escritas e ainda drena. Se o
            // canal não volta, outra conexão pode avançar com o saldo restante.
            if self.retired_probe.load(Ordering::Acquire) {
                state.finish(now, round, Outcome::Unknown);
            }
            return false;
        }
        let useful = useful.unwrap_or_default().min(light);
        #[cfg(any(test, feature = "standby"))]
        let plan = if long {
            ProbePlan::with_standby(main, useful, spare, crate::bitrate::LIGHT_CEILING_KBPS)
        } else {
            ProbePlan::for_path(main, useful, spare)
        };
        #[cfg(not(any(test, feature = "standby")))]
        let plan = ProbePlan::for_path(main, useful, spare);
        let Some(mut plan) = plan else {
            state.finish(now, round, Outcome::Unknown);
            #[cfg(test)]
            route_trace(generation, None, Some(round), "probe-skip", None, "cost");
            return false;
        };
        plan.limit_first_screen(state.unknowns);
        let loan = self.probe.lock().unwrap_or_else(|e| e.into_inner()).owner().is_some();
        let Some(reservation) = Reservation::take(&self.probe_kbps, plan.extra_kbps, spare, loan)
        else {
            return false;
        };
        let (results, cancel) = state.activate(round);
        let attempt = Attempt {
            host: Arc::downgrade(self),
            id: id.to_owned(),
            generation,
            channels: channels.clone(),
            pair: pair.clone(),
            main,
            light,
            first_screen: state.unknowns == 0,
            cancel,
            results,
            cost: Cost::default(),
            #[cfg(test)]
            accepted: 0,
        };
        tokio::spawn(attempt.run(reservation, plan));
        false
    }
}

struct Attempt {
    host: std::sync::Weak<Host>,
    id: String,
    generation: u64,
    channels: Arc<Channels>,
    pair: RTCIceCandidatePair,
    main: u32,
    light: u32,
    first_screen: bool,
    cancel: Arc<Notify>,
    results: mpsc::Receiver<Reading>,
    cost: Cost,
    #[cfg(test)]
    accepted: usize,
}

type Check<T> = std::result::Result<T, Outcome>;

#[derive(PartialEq, Debug)]
enum Drain {
    Wait,
    Retire,
    Release,
}

fn transport_done(peer: Option<RTCPeerConnectionState>) -> bool {
    // Fechar apenas o DataChannel não conclui as escritas SCTP residentes.
    matches!(peer, None | Some(RTCPeerConnectionState::Closed))
}

fn drain(bytes: usize, elapsed: Duration, transport_closed: bool) -> Drain {
    if bytes == 0 || transport_closed {
        Drain::Release
    } else if elapsed >= WATCHDOG {
        Drain::Retire
    } else {
        Drain::Wait
    }
}

impl Attempt {
    fn same(&self, live: &Live) -> bool {
        live.probing.active.as_ref().is_some_and(|a| Arc::ptr_eq(&a.cancel, &self.cancel))
    }

    // Uma mudança de par, de perfil ou de titular invalida todo o ensaio.
    async fn validate(&self, key: Option<(u32, u16)>) -> Check<(u64, Instant)> {
        if self.channels.selected().await.as_ref() != Some(&self.pair) {
            return Err(Outcome::Revoked);
        }
        let host = self.host.upgrade().ok_or(Outcome::Revoked)?;
        let mut peers = host.lock();
        let limit = host.rtp_budget(&peers, host.common_kbps.load(Ordering::Relaxed));
        if host.spare_after_grants(&peers, &self.id, limit) < self.light
            || host.probe.lock().unwrap_or_else(|e| e.into_inner()).owner().is_some()
        {
            return Err(Outcome::Revoked);
        }
        let peer = peers
            .get_mut(&self.id)
            .filter(|p| p.generation == self.generation && p.permits_data(&self.pair))
            .ok_or(Outcome::Revoked)?;
        let v = peer.video.as_mut().ok_or(Outcome::Revoked)?;
        if v.lab.probe_rate(Instant::now()).is_none()
            || !v.fhd.as_ref().is_some_and(|c| Arc::ptr_eq(c, &self.channels))
        {
            return Err(Outcome::Revoked);
        }
        if !v.can_leave_light(&host) {
            return Err(Outcome::Limited);
        }
        let live = v.live.as_mut().filter(|l| self.same(l)).ok_or(Outcome::Revoked)?;
        let now = Instant::now();
        let round = live.probe_round(now).ok_or(Outcome::Revoked)?;
        if !live.admit_preparation(now) {
            return Err(Outcome::Limited);
        }
        if let Some((id, duration)) = key {
            live.probing.active.as_mut().unwrap().expect(Key { id, round, duration });
        }
        Ok((round, live.proof_deadline().ok_or(Outcome::Revoked)?))
    }

    async fn open(&self) -> Check<Arc<RTCDataChannel>> {
        self.validate(None).await?;
        let channel = self
            .channels
            .probe
            .get_or_try_init(|| async {
                let pc = self.channels.pc.upgrade().ok_or(Outcome::Revoked)?;
                pc.create_data_channel(
                    "keep-fhd-probe-v1",
                    Some(RTCDataChannelInit {
                        ordered: Some(false),
                        max_retransmits: Some(0),
                        ..Default::default()
                    }),
                )
                .await
                .map_err(|_| Outcome::Unknown)
            })
            .await?;
        while channel.ready_state() == RTCDataChannelState::Connecting {
            sleep(Duration::from_millis(5)).await;
        }
        if channel.ready_state() != RTCDataChannelState::Open {
            return Err(Outcome::Unknown);
        }
        Ok(channel.clone())
    }

    async fn run(mut self, reservation: Reservation, plan: ProbePlan) {
        let cancel = self.cancel.clone();
        let start = Instant::now();
        let result = tokio::select! {
            biased;
            _ = cancel.notified()=>Outcome::Revoked,
            measured=before_deadline(start+DEADLINE,self.measure(&plan, start))=>match measured {
                Some(Ok(value))|Some(Err(value))=>value,
                None=>Outcome::Unknown
            },
        };
        #[cfg(test)]
        if self.accepted != self.cost.0 {
            route_trace(
                self.generation,
                None,
                None,
                "probe-unsent",
                Some(self.cost.0 - self.accepted),
                "reserved",
            );
        }
        #[cfg(test)]
        route_trace(
            self.generation,
            None,
            None,
            "probe-finish",
            Some(self.accepted),
            &format!("{result:?} elapsed={}", start.elapsed().as_millis()),
        );
        // Nunca liberar enquanto os dados continuam enfileirados. Só a
        // desconexão do transporte torna desnecessário esperar pelos ACKs.
        if let Some(dc) = self.channels.probe.get() {
            let draining = Instant::now();
            let mut retired = false;
            while self.host.strong_count() > 0 {
                let closed =
                    transport_done(self.channels.pc.upgrade().map(|pc| pc.connection_state()));
                if closed {
                    break;
                }
                let amount = timeout(Duration::from_millis(50), dc.buffered_amount())
                    .await
                    .unwrap_or(usize::MAX);
                match drain(amount, draining.elapsed(), closed) {
                    Drain::Release => break,
                    Drain::Retire if !retired => {
                        retired = true;
                        // Retirar apenas o canal opcional. Seu débito continua cobrado
                        // no teto físico até o SCTP drenar ou o transporte fechar.
                        if let Some(host) = self.host.upgrade() {
                            let mut peers = host.lock();
                            if let Some(live) = peers
                                .get_mut(&self.id)
                                .filter(|p| p.generation == self.generation)
                                .and_then(|p| p.video.as_mut()?.live.as_mut())
                                .filter(|l| self.same(l))
                            {
                                live.probing.revoke();
                            }
                            host.retired_probe.store(true, Ordering::Release);
                        }
                        // O reset do stream não prova drenagem e impediria o
                        // reaproveitamento deste canal após os últimos ACKs.
                    }
                    _ => sleep(Duration::from_millis(if retired { 100 } else { 10 })).await,
                }
            }
        }
        let Some(host) = self.host.upgrade() else { return };
        let mut peers = host.lock();
        host.retired_probe.store(false, Ordering::Release);
        drop(reservation);
        let Some(v) = peers
            .get_mut(&self.id)
            .filter(|p| p.generation == self.generation)
            .and_then(|p| p.video.as_mut())
        else {
            return;
        };
        let Some(live) = v.live.as_mut().filter(|l| self.same(l)) else { return };
        let now = Instant::now();
        let covers = v.lab.probe_rate(now).is_some_and(|rate| rate <= self.main);
        if let Some(round) = live.probe_round(now) {
            let result = if (!covers || start.elapsed() > DEADLINE) && result == Outcome::Confirmed
            {
                Outcome::Unknown
            } else {
                result
            };
            #[cfg(test)]
            route_trace(
                self.generation,
                None,
                Some(round),
                "probe-decision",
                None,
                &format!("{result:?} covers={covers} elapsed={}", start.elapsed().as_millis()),
            );
            live.probing.finish(now, round, result);
            live.probing.confirmed_rate = self.main;
            #[cfg(any(test, feature = "standby"))]
            {
                live.probing.confirmed_total = (u64::from(plan.target_kbps) * 19 / 20) as u32;
            }
        } else {
            live.probing.revoke();
        }
    }

    async fn measure(&mut self, plan: &ProbePlan, began: Instant) -> Check<Outcome> {
        let end = began + DEADLINE;
        let start_at = began + Duration::from_millis(125);
        let dc = timeout(WATCHDOG, self.open()).await.map_err(|_| Outcome::Unknown)??;
        let limit = self.channels.message_limit().await.map_err(|_| Outcome::Unknown)?.min(MESSAGE);
        // 5 ms por parcela. O consumo máximo inclui cabeçalhos e cauda.
        let payload = (plan.extra_kbps as usize * 5).div_ceil(8);
        if payload + PROBE_HEADER > limit || plan.wire_bytes() > MAX_WIRE as u64 {
            return Err(Outcome::Unknown);
        }
        // Deslocar as coletas de estatísticas das verificações de rota a cada 500 ms.
        tokio::time::sleep_until(start_at.into()).await;
        let mut progress = Samples::default();
        for &rate in &plan.steps {
            screen_step(self.first_screen, rate, plan, began.elapsed(), progress.rtt, self.cost.0)?;
            // O espaçamento de 500 ms começa no primeiro envio de cada
            // taxa. A mesma taxa pode ser repetida após resposta saudável
            // e drenagem. Não abre novo prazo nem renova o saldo de bytes.
            progress.step_quiet = None;
            progress.drained_repeat = false;
            let mut step = None;
            loop {
                let start = self.burst(&dc, rate, Pulse::Step, &mut progress, end).await?;
                let increase = rate < plan.extra_kbps && progress.admit_step(rate, 0).is_ok();
                let due = ramp_due(&mut step, start, increase, dc.buffered_amount().await);
                if due > Instant::now() {
                    tokio::time::sleep_until(due.into()).await;
                }
                match progress.admit_step(rate, dc.buffered_amount().await) {
                    Ok(()) => break,
                    Err(Outcome::Unknown)
                        if progress.tail_due(
                            plan,
                            began.elapsed(),
                            self.cost.0,
                            !self.first_screen && rate == plan.extra_kbps,
                        ) =>
                    {
                        // A mesma taxa continua sob o mesmo orçamento e prazo.
                        // A rampa parcial jamais aceita a transição.
                        self.burst(&dc, rate, Pulse::Tail, &mut progress, end).await?;
                        return Err(Outcome::Unknown);
                    }
                    Err(Outcome::Unknown) => continue,
                    Err(other) => return Err(other),
                }
            }
        }
        if !plan.full || !can_confirm(began.elapsed(), progress.rtt, self.cost.0, plan.extra_kbps) {
            return Err(Outcome::Unknown);
        }
        self.burst(&dc, plan.extra_kbps, Pulse::Proof, &mut progress, end).await?;
        self.validate(None).await?;
        Ok(progress.verdict(plan))
    }

    async fn burst(
        &mut self,
        dc: &RTCDataChannel,
        kbps: u32,
        pulse: Pulse,
        samples: &mut Samples,
        end: Instant,
    ) -> Check<Instant> {
        let duration = pulse.duration();
        let last_id = self.channels.probe_id.load(Ordering::Relaxed);
        let id = last_id.checked_add(1).ok_or(Outcome::Unknown)?;
        self.channels
            .probe_id
            .compare_exchange(last_id, id, Ordering::Relaxed, Ordering::Relaxed)
            .map_err(|_| Outcome::Unknown)?;
        let (round, _) = self.validate(Some((id, duration))).await?;
        let key = Key { id, round, duration };
        let total = kbps * u32::from(duration) / 8;
        let slots = duration / 5;
        let mut sent = [0; 2];
        samples.next_step();
        samples.bytes_per_ms = (kbps as usize).div_ceil(8);
        let start = Instant::now();
        let mut first_write = None;
        let send_ms =
            pulse.send_ms(kbps, end.saturating_duration_since(start), samples.rtt, self.cost.0)?;
        let mut ticks = paced_ticks(start, send_ms / 5);
        let mut last = start;
        let mut received = 0;
        let mut complete = false;
        while !complete || received < u32::from(send_ms) {
            let expires = last + WATCHDOG;
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(expires.into())=>return Err(Outcome::Unknown),
                next=self.results.recv()=>{
                    let r=next.ok_or(Outcome::Revoked)?;
                    last=Instant::now();
                    if r.id!=id || r.round!=round || last>=expires ||
                       last.saturating_duration_since(start)+Duration::from_millis(1)<Duration::from_millis(u64::from(r.ms)) {
                        return Err(Outcome::Unknown);
                    }
                    let queued=dc.buffered_amount().await;
                    let offered=sent[0]+sent[1];
                    #[cfg(test)]
                    route_trace(self.generation,None,Some(round),"probe-report",Some(queued),
                      &format!("kbps={kbps} sent={offered} {r:?}"));
                    pulse.record(samples,&r,offered,queued)?;
                    received=r.ms;
                }
                tick=ticks.recv(), if !complete=>{
                    let Some(slot)=tick else {
                        pulse.finish(samples,total,sent)?;
                        complete=true;
                        continue;
                    };
                    let deadline=slot_deadline(start,slot,expires,end);
                    let part=|n:u16| (u64::from(total)*u64::from(n)/u64::from(slots)) as u32;
                    let len=part(slot+1)-part(slot);
                    let bytes=packet(key,slot,len as usize);
                    if dc.buffered_amount().await>256*1024 {return Err(Outcome::Limited);}
                    let (_,lease)=self.validate(None).await?;
                    let now=Instant::now();
                    if now>=lease {return Err(Outcome::Revoked);}
                    if now>=deadline {
                        if slot==0 || now>=expires || now>=end {return Err(Outcome::Unknown);}
                        continue;
                    }
                    if !self.cost.spend(len as usize) {return Err(Outcome::Unknown);}
                    let Some(write_result)=before_deadline(deadline.min(lease),dc.send(&bytes)).await else {
                        #[cfg(test)]
                        route_trace(self.generation,None,Some(round),"probe-timeout",Some(self.cost.0),
                            &format!("kbps={kbps} slot={slot}"));
                        // Nunca compensar a parcela expirada. O custo permanece cobrado
                        // e só as escritas concluídas entram em sent e nos dois pisos.
                        match samples.short_write(duration,first_write.is_some(),Instant::now(),lease,expires.min(end))? {
                            AfterTimeout::WaitForReport => complete=true,
                            AfterTimeout::SkipSlot if pulse.can_skip(total,slot,sent[usize::from(slot/200)]) => {},
                            AfterTimeout::SkipSlot => return Err(Outcome::Unknown),
                        }
                        continue;
                    };
                    let count=write_result.map_err(|_|Outcome::Unknown)?;
                    if count!=bytes.len(){return Err(Outcome::Unknown);}
                    #[cfg(test)]
                    { self.accepted+=count; }
                    if slot==0 {first_write=Some(Instant::now());}
                    sent[usize::from(slot/200)]+=len;
                }
            }
        }
        first_write.ok_or(Outcome::Unknown)
    }
}

fn slot_deadline(start: Instant, slot: u16, expires: Instant, end: Instant) -> Instant {
    (start + Duration::from_millis(5 * u64::from(slot + 1))).min(expires).min(end)
}

// Repetir um degrau pode esgotar o tempo ou os bytes da confirmação
// mesmo em um plano que cabia no início. Na primeira triagem, conservar
// a verificação do leve até 4 Mbps. A segunda ainda testa a oferta completa.
fn screen_step(
    first: bool,
    rate: u32,
    plan: &ProbePlan,
    elapsed: Duration,
    rtt: Option<u32>,
    used: usize,
) -> Check<()> {
    if first && rate > 4000 && !can_confirm(elapsed, rtt, used, plan.extra_kbps) {
        return Err(Outcome::Unknown);
    }
    Ok(())
}

fn can_confirm(elapsed: Duration, rtt: Option<u32>, used: usize, extra: u32) -> bool {
    let proof = Duration::from_millis(2000 + u64::from(rtt.unwrap_or(150)));
    let need = u64::from(extra) * 250 + (400 * PROBE_HEADER) as u64;
    need <= MAX_WIRE.saturating_sub(used) as u64 && elapsed.saturating_add(proof) <= DEADLINE
}

// Com pendência, preservar a espera integral desde a última emissão.
// Uma retransmissão de controle não pode encurtar o prazo de drenagem.
fn ramp_due(first: &mut Option<Instant>, last: Instant, increase: bool, queued: usize) -> Instant {
    let step = *first.get_or_insert(last);
    if queued > 0 {
        last + WATCHDOG
    } else if increase {
        last.max(step + Duration::from_millis(500))
    } else {
        last
    }
}

// A primeira janela SCTP pode ser menor que um degrau de 100 ms.
// Uma cauda que drenou sem perdas não mede um déficit sustentado e
// também não autoriza dobrar a carga.
fn ramp(kbps: u32, bytes: u32, queued: usize) -> Check<()> {
    // O envio trunca primeiro o total da rampa e depois a posição
    // de cada parcela. Comparar exatamente os 18 primeiros de 20 blocos.
    let first_eighteen = (u64::from(kbps) * 100 / 8) * 18 / 20;
    if queued > 0 {
        Err(Outcome::Limited)
    } else if u64::from(bytes) < first_eighteen {
        Err(Outcome::Unknown)
    } else {
        Ok(())
    }
}

// A granularidade do timer do executor no Windows pode superar a parcela de 5 ms.
// Uma única espera relativa nativa segue prazos absolutos. A fila tem uma vaga:
// o temporizador jamais empilha parcelas atrasadas ou altera a resolução global.
fn paced_ticks(start: Instant, count: u16) -> mpsc::Receiver<u16> {
    let (tx, rx) = mpsc::channel(1);
    tokio::task::spawn_blocking(move || {
        for n in 0..count {
            let due = start + Duration::from_millis(5 * u64::from(n));
            if tx.is_closed() {
                break;
            }
            if let Some(remaining) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(remaining);
            }
            offer_tick(&tx, n, due, Instant::now());
        }
    });
    rx
}

fn offer_tick(tx: &mpsc::Sender<u16>, slot: u16, due: Instant, now: Instant) {
    // Não ocupar a vaga com uma parcela vencida. O consumidor confere
    // o prazo de novo e interrompe a tentativa se faltou a abertura.
    if slot == 0 || now < due + Duration::from_millis(5) {
        let _ = tx.try_send(slot);
    }
}

fn can_still_confirm(total: u32, slot: u16, offered: u32) -> bool {
    // Mesma divisão inteira que a do emissor, em duas janelas de 200 parcelas.
    if slot >= 400 {
        return false;
    }
    let split = |index: u16| u64::from(total) * u64::from(index) / 400;
    let remaining = split(if slot < 200 { 200 } else { 400 }) - split(slot + 1);
    (u64::from(offered) + remaining) * 200 >= u64::from(total) * 95
}

fn exposed(total: u32, duration: u16, sent: [u32; 2]) -> bool {
    // Os tamanhos das parcelas podem diferir em um byte. Com dezenove
    // parcelas inteiras, esperar o relatório e só permitir uma repetição.
    match duration {
        100 => u64::from(sent[0]) >= u64::from(total) * 19 / 20,
        2000 => sent.iter().all(|&actual| u64::from(actual) * 200 >= u64::from(total) * 95),
        _ => false,
    }
}

#[cfg(test)]
#[path = "rtc_fhd_probe_test.rs"]
mod tests;
