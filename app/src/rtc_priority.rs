use super::{FEEDBACK_TTL, ProfileHealth, Reports, VideoProfile};
use crate::bitrate::{
    BAD_LOSS, BAD_SPAN, BAD_WINDOWS, FLOOR_KBPS, LIGHT_CEILING_KBPS, LIGHT_START_KBPS,
    MIN_LOST_PACKETS, UPLOAD_BUDGET_KBPS,
};
use std::time::{Duration, Instant};

/// Perdas de duas cópias principais com até esta distância contam como simultâneas.
const SHARED_LOSS_SPAN: Duration = Duration::from_secs(2);

/// Uma instância por geração e perfil efetivo. Não transferir amostras entre perfis.
pub(super) struct Evidence {
    profile: VideoProfile,
    health: ProfileHealth,
    rates: [Option<u32>; 3],
    last_rate: Option<Instant>,
    last_loss: Option<Instant>,
    full_cycles: u8,
    /// Ciclos com a fila de envio cheia, como as janelas de perda: um IDR grande
    /// pode encher a fila de quem tem boa conexão por um ou dois ciclos.
    full_windows: [Option<Instant>; BAD_WINDOWS],
    healthy_with_spare: u8,
    /// Outra cópia principal perdeu junto neste ciclo.
    shared_loss: bool,
}

impl Evidence {
    pub(super) fn new(profile: VideoProfile) -> Self {
        Self {
            profile,
            health: ProfileHealth::default(),
            rates: [None; 3],
            last_rate: None,
            last_loss: None,
            full_cycles: 0,
            full_windows: [None; BAD_WINDOWS],
            healthy_with_spare: 0,
            shared_loss: false,
        }
    }

    /// A oferta local só calibra a falha. A prova usa os REMBs e a parcela em qualified.
    pub(super) fn observe(
        &mut self,
        now: Instant,
        estimate: Option<u32>,
        loss: Option<f32>,
        full: bool,
        offer: u32,
    ) {
        self.sample(now, estimate, loss, None, offer);
        self.full_cycles = if full { self.full_cycles.saturating_add(1) } else { 0 };
        for slot in &mut self.full_windows {
            *slot = slot.filter(|&at| now.saturating_duration_since(at) <= BAD_SPAN);
        }
        if full {
            self.full_windows.rotate_left(1);
            self.full_windows[BAD_WINDOWS - 1] = Some(now);
        }
    }

    fn sample(
        &mut self,
        at: Instant,
        estimate: Option<u32>,
        loss: Option<f32>,
        lost: Option<u32>,
        offer: u32,
    ) {
        let estimate = estimate.filter(|_| self.last_rate.is_none_or(|last| at > last));
        let loss = loss.filter(|_| self.last_loss.is_none_or(|last| at > last));
        if let Some(rate) = estimate {
            if self.last_rate.is_some_and(|last| at - last > FEEDBACK_TTL) {
                self.rates = [None; 3];
            }
            self.last_rate = Some(at);
            self.rates.rotate_left(1);
            self.rates[2] = (self.profile != VideoProfile::Light || offer > 0).then_some(rate);
        }
        if loss.is_some() {
            self.last_loss = Some(at);
        }
        self.health.report_window(self.profile, estimate, loss, lost, offer, at);
    }

    /// Consumidor único de RTCP. Intercala a pior perda da janela por hora de chegada;
    /// a fila só é avaliada uma vez, mesmo com vários REMBs no ciclo.
    pub(super) fn consume(
        &mut self,
        reports: &mut Reports,
        now: Instant,
        full: bool,
        offer: impl Fn(Instant) -> u32,
    ) -> (Option<u32>, Option<f32>) {
        let mut loss = reports.fresh_loss.take().filter(|&(_, at)| {
            now - at <= FEEDBACK_TTL && self.last_loss.is_none_or(|last| at > last)
        });
        let window_loss = loss.map(|(value, _)| value);
        // A contagem do ciclo acompanha a única amostra de perda dele.
        let lost = reports.take_lost_packets();
        let light_sample = loss
            .filter(|_| self.profile == VideoProfile::Light)
            .map(|(value, at)| value < crate::bitrate::HOLD_LOSS && offer(at) > 0);
        if self.last_loss.is_none_or(|at| now - at > FEEDBACK_TTL) {
            self.healthy_with_spare = 0;
        }
        let mut latest = None;
        let mut shortfall = reports.lowest_estimate.take().is_some_and(|(rate, at)| {
            self.profile == VideoProfile::Light
                && now - at <= FEEDBACK_TTL
                && self.last_rate.is_none_or(|last| at > last)
                && u64::from(rate) * 10 < u64::from(offer(at).min(LIGHT_START_KBPS)) * 7
        });
        let transitions = [reports.light_drop.take(), reports.light_recovery.take()];
        let estimates = std::mem::take(&mut reports.estimates);
        if reports.fresh_estimate.take().is_some() {
            for (rate, at) in transitions.into_iter().chain(estimates).flatten() {
                if now - at > FEEDBACK_TTL || self.last_rate.is_some_and(|last| at <= last) {
                    continue;
                }
                if loss.is_some_and(|(_, time)| time < at)
                    && let Some((value, time)) = loss.take()
                {
                    self.sample(time, None, Some(value), lost, offer(time));
                }
                self.sample(at, Some(rate), None, None, offer(at));
                shortfall |= self.health.degraded();
                latest = Some(rate);
            }
        }
        if let Some((value, at)) = loss {
            self.sample(at, None, Some(value), lost, offer(at));
        }
        let offered = offer(now);
        self.observe(now, None, None, full, offered);
        // Uma imagem quase estática pode manter o REMB abaixo de 1,5 Mbps.
        // Contar uma vez por janela com vídeo e perda medida, após processar
        // as estimativas. Essa contagem nunca serve como prova para dividir banda.
        if self.suspect() || shortfall || offered == 0 || light_sample == Some(false) {
            self.healthy_with_spare = 0;
        } else if light_sample == Some(true) {
            self.healthy_with_spare = self.healthy_with_spare.saturating_add(1);
        }
        (latest, window_loss)
    }

    pub(super) fn qualified(&self, now: Instant, required: u32) -> bool {
        required > 0
            && self.can_promote(now)
            && self.last_rate.is_some_and(|at| now - at <= FEEDBACK_TTL)
            && self.rates.iter().all(|rate| rate.is_some_and(|kbps| kbps >= required))
    }

    pub(super) fn can_promote(&self, now: Instant) -> bool {
        self.stable(now) && self.health.can_try_main(now)
    }

    pub(super) fn can_retry_with_spare(&self, now: Instant) -> bool {
        self.healthy_with_spare >= 15
            && self.health.retry_due(now)
            && self.last_loss.is_some_and(|at| now - at <= FEEDBACK_TTL)
    }

    pub(super) fn stable(&self, now: Instant) -> bool {
        self.profile == VideoProfile::Light && self.recovered(now)
    }

    /// Teve há pouco uma janela de perda que conta para a queda (5% e 10 pacotes),
    /// incluindo o relatório que ainda não foi consumido neste ciclo.
    pub(super) fn losing(&self, reports: &Reports, now: Instant) -> bool {
        let recent = |at: Instant| now.saturating_duration_since(at) <= SHARED_LOSS_SPAN;
        self.health.bad_windows().any(|w| recent(w.at))
            || reports.fresh_loss.is_some_and(|(loss, at)| {
                loss >= BAD_LOSS
                    && recent(at)
                    && reports.lost_packets().is_none_or(|n| n >= MIN_LOST_PACKETS)
            })
    }

    /// Todas as cópias do principal perderam junto: a culpa é do envio. Vale também para
    /// a janela de até 2 s atrás, porque os relatórios não chegam ao mesmo tempo.
    pub(super) fn share_losses(&mut self, now: Instant) {
        self.health.share_losses(now, SHARED_LOSS_SPAN);
    }

    /// Outra cópia principal perdeu ao mesmo tempo: a perda veio de um pico de
    /// quem transmite, e a fila cheia com uma janela de perda não prova nada.
    pub(super) fn set_shared_loss(&mut self, shared: bool) {
        self.shared_loss = shared;
    }

    /// A perda deste ciclo chegou junto de um pico do encoder acima do teto.
    pub(super) fn set_burst(&mut self, burst: bool) {
        self.health.set_burst(burst);
    }

    /// A fila cheia com perda derrubaria o principal agora, se a perda não fosse
    /// simultânea com outra cópia. Verdadeiro uma vez por episódio, para o log.
    pub(super) fn spared_by_shared_loss(&self) -> bool {
        self.profile == VideoProfile::Main
            && self.shared_loss
            && self.full_cycles == 2
            && self.health.viewer_losses() > 0
            && !self.failed()
    }

    /// Chegou relatório de perda há pouco, mesmo que sem perda.
    pub(super) fn heard_loss(&self, now: Instant) -> bool {
        self.last_loss.is_some_and(|at| now.saturating_duration_since(at) <= FEEDBACK_TTL)
    }

    pub(super) fn recovered(&self, now: Instant) -> bool {
        !self.suspect() && self.health.stable(now)
    }

    /// A carência pertence à geração; os relatórios, à entrega contínua.
    pub(super) fn clear_samples(&mut self, profile: VideoProfile) {
        *self = Self { health: self.health.without_samples(), ..Self::new(profile) };
    }

    pub(super) fn defer_trial(&mut self, now: Instant) {
        self.health.defer_trial(now);
    }

    pub(super) fn promotion_failed(&mut self, now: Instant) {
        self.clear_samples(VideoProfile::Light);
        self.health.reset(now);
    }

    pub(super) fn main_held(&mut self, main_for: Duration) {
        self.health.main_held(main_for);
    }

    pub(super) fn light_held(&mut self, light_for: Duration) {
        self.health.light_held(light_for);
    }

    pub(super) fn ceiling_now(&mut self, now: Instant, kbps: u32) {
        self.health.ceiling_now(now, kbps);
    }

    /// Escolhe a espera depois da queda do principal, com teto de `kbps`. Só a perda da
    /// rede de quem assiste a aumenta; pico do nosso envio, perda de todos ao mesmo tempo
    /// e fila local cheia ficam na espera mínima.
    pub(super) fn main_failed(&mut self, now: Instant, main_for: Duration, kbps: u32) {
        let own = self.health.own_losses();
        if own >= BAD_WINDOWS || (own > 0 && self.queue_with_loss()) {
            self.health.trial_failed(now, main_for, kbps);
        } else {
            self.health.defer_trial(now);
        }
    }

    pub(super) fn suspect(&self) -> bool {
        self.full_cycles > 0 || self.health.degraded()
    }

    /// Motivo legível da falha do principal, para o log.
    pub(super) fn describe_failure(&self, now: Instant) -> String {
        let losses = self.loss_windows(now);
        if self.health.failed(VideoProfile::Main) {
            format!("perda em {losses}")
        } else if self.queue_repeated() {
            format!(
                "fila de envio cheia em {BAD_WINDOWS} ciclos dentro de {} s",
                BAD_SPAN.as_secs()
            )
        } else {
            format!(
                "fila de envio cheia em {} ciclos seguidos, com perda em {losses}",
                self.full_cycles
            )
        }
    }

    fn loss_windows(&self, now: Instant) -> String {
        let windows: Vec<String> = self
            .health
            .bad_windows()
            .map(|w| {
                let lost = w.lost.map(|n| format!(", {n} pacotes")).unwrap_or_default();
                let age = now.saturating_duration_since(w.at).as_millis();
                let burst = if w.burst { ", pico de envio" } else { "" };
                let shared = if w.shared { ", em todas as cópias" } else { "" };
                format!("-{age} ms {:.1}%{lost}{burst}{shared}", w.loss * 100.0)
            })
            .collect();
        format!("{} janelas [{}]", windows.len(), windows.join("; "))
    }

    fn queue_with_loss(&self) -> bool {
        self.full_cycles >= 2 && !self.shared_loss && self.health.viewer_losses() > 0
    }

    fn queue_repeated(&self) -> bool {
        self.full_windows.iter().all(Option::is_some)
    }

    pub(super) fn light_failed(&self) -> bool {
        self.profile == VideoProfile::Light && self.failed()
    }

    pub(super) fn failed(&self) -> bool {
        match self.profile {
            // A fila cheia sozinha só derruba o principal se repetir como a perda;
            // em dois ciclos seguidos, só com perda real na rede junto e só dele.
            VideoProfile::Main => {
                self.health.failed(VideoProfile::Main)
                    || self.queue_repeated()
                    || self.queue_with_loss()
            }
            VideoProfile::Light => self.full_cycles >= 2 || self.health.failed(VideoProfile::Light),
        }
    }
}

#[derive(Default)]
pub(super) struct Retry {
    failures: usize,
    until: Option<Instant>,
}

impl Retry {
    pub(super) fn ready(&self, now: Instant) -> bool {
        self.until.is_none_or(|until| now >= until)
    }

    pub(super) fn failed(&mut self, now: Instant, profile: VideoProfile) {
        let delays = match profile {
            VideoProfile::Main => [5, 10, 20, 30],
            VideoProfile::Light => [1, 2, 3, 5],
        };
        self.until = Some(now + Duration::from_secs(delays[self.failures]));
        self.failures = (self.failures + 1).min(delays.len() - 1);
    }

    pub(super) fn recovered(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy)]
pub(super) struct BudgetInput {
    pub(super) main: u32,
    pub(super) light: u32,
    pub(super) cap: u32,
    pub(super) common: u32,
    pub(super) loan: u32,
}

pub(super) struct Allocation {
    pub(super) main_kbps: u32,
    pub(super) light_kbps: u32,
    pub(super) light_slots: u32,
}

pub(super) fn allocate(input: BudgetInput) -> Allocation {
    let common = input.common.min(UPLOAD_BUDGET_KBPS);
    // O chamador já autorizou apenas o déficit da sondagem.
    let loan = input.loan.min(LIGHT_CEILING_KBPS);
    let main_kbps = common
        .saturating_sub(loan)
        .checked_div(input.main)
        .map(|share| share.min(input.cap))
        .filter(|&rate| rate >= FLOOR_KBPS)
        .unwrap_or(0);

    // A divisão limita o produto a common e deixa o resto para o leve.
    let remaining = common - main_kbps * input.main;
    let light_slots = input.light.min(remaining / LIGHT_START_KBPS);
    let light_kbps = remaining.checked_div(light_slots).unwrap_or(0).min(LIGHT_CEILING_KBPS);
    Allocation { main_kbps, light_kbps, light_slots }
}

#[derive(Debug, PartialEq)]
pub(super) enum ProbeAccess {
    Blocked(&'static str),
    DiscoverLight,
    Eligible,
}

pub(super) fn probe_access(
    direct: bool,
    main_ok: bool,
    light_ok: Option<bool>,
    recent_failure: bool,
) -> ProbeAccess {
    if !direct {
        return ProbeAccess::Blocked("route");
    }
    if recent_failure {
        return ProbeAccess::Blocked("health");
    }
    if !main_ok {
        return ProbeAccess::Blocked("capacity");
    }
    match light_ok {
        None => ProbeAccess::DiscoverLight,
        Some(false) => ProbeAccess::Blocked("capacity"),
        Some(true) => ProbeAccess::Eligible,
    }
}

#[derive(Clone, Copy)]
pub(super) struct ProbeInput {
    pub(super) generation: u64,
    pub(super) eligible: bool,
    pub(super) spare: u32,
    pub(super) light_rate: u32,
    pub(super) cadence_safe: bool,
    pub(super) common_pressure: bool,
}

impl ProbeInput {
    /// Simula antes de consultar FrameRate. Zero no principal veta a redução.
    pub(super) fn preview(self, mut input: BudgetInput) -> Allocation {
        input.loan = 0;
        let normal = allocate(input);
        let Some(loan) = self.deficit() else { return normal };
        // Descontar do grupo protegido, não do limite comum: o cap pode
        // já deixar parte do orçamento para leves e sobra normal.
        input.cap = allocate(BudgetInput {
            common: normal.main_kbps * input.main,
            light: 0,
            loan,
            ..input
        })
        .main_kbps;
        input.light = input.light.saturating_add(1);
        let mut allocation = allocate(input);
        allocation.light_kbps = allocation.light_kbps.min(self.rate());
        allocation
    }
    // Zero indica a primeira cópia, não um formato ainda desconhecido.
    fn rate(self) -> u32 {
        if self.light_rate == 0 { LIGHT_START_KBPS } else { self.light_rate }
    }

    fn deficit(self) -> Option<u32> {
        (self.eligible
            && self.cadence_safe
            && !self.common_pressure
            && (LIGHT_START_KBPS..=LIGHT_CEILING_KBPS).contains(&self.rate())
            && self.spare < self.rate())
        .then(|| self.rate() - self.spare)
    }
}

pub(super) enum ProbeOutcome {
    Pending,
    Qualified,
    Cancelled,
}

#[derive(Default)]
pub(super) struct RoomProbe {
    started: Option<Instant>,
    discovery_started: Option<Instant>,
    active: Option<ProbeInput>,
    waiting: Vec<u64>,
    /// Sem encoder leve, reservar para ele só baixaria o principal à toa.
    pub(super) light_down: bool,
    /// Desliga a reserva para testar só o empréstimo. Na regra real, esse caminho hoje só é
    /// alcançável com formatos desconhecidos ou com reservas de dados.
    #[cfg(test)]
    pub(super) no_reserve: bool,
}

impl RoomProbe {
    pub(super) fn discover(&mut self, now: Instant) -> bool {
        if self.discovery_started.is_none_or(|t| now - t >= Duration::from_secs(60)) {
            self.discovery_started = Some(now);
        }
        self.discovery_started.is_some_and(|t| now - t < Duration::from_secs(5))
    }

    /// Visão completa do ciclo, inclusive o dono, antes de processar qualificação.
    pub(super) fn sync(&mut self, now: Instant, candidates: &[ProbeInput]) {
        let mut ready: std::collections::BTreeMap<_, _> = candidates
            .iter()
            .copied()
            .filter(|p| p.deficit().is_some())
            .map(|p| (p.generation, p))
            .collect();
        if let Some(owner) = self.owner() {
            self.finish(now, owner, ProbeOutcome::Pending);
            if self.active.is_some() {
                self.active = ready.remove(&owner);
            }
        }
        self.waiting.retain(|g| ready.remove(g).is_some());
        self.waiting.extend(ready.into_keys());
    }

    fn start_block(&self, now: Instant) -> Option<&'static str> {
        if self.active.is_some() {
            Some("occupied")
        } else if self.started.is_some_and(|t| now.duration_since(t) < Duration::from_secs(60)) {
            Some("cooldown")
        } else {
            None
        }
    }

    pub(super) fn start(&mut self, now: Instant, input: ProbeInput) -> Option<u32> {
        let loan = input.deficit()?;
        if self.start_block(now).is_some()
            || self.waiting.first().is_some_and(|&g| g != input.generation)
        {
            return None;
        }
        self.waiting.retain(|&g| g != input.generation);
        self.started = Some(now);
        self.active = Some(input);
        Some(loan)
    }

    /// Só `true` autoriza considerar promoção. `owner` distingue pendência de revogação.
    pub(super) fn finish(&mut self, now: Instant, generation: u64, outcome: ProbeOutcome) -> bool {
        if self.owner() != Some(generation) {
            return false;
        }
        let expired =
            self.started.is_some_and(|t| now.duration_since(t) >= Duration::from_secs(20));
        if expired || !matches!(outcome, ProbeOutcome::Pending) {
            self.active = None;
        }
        !expired && matches!(outcome, ProbeOutcome::Qualified)
    }

    pub(super) fn owner(&self) -> Option<u64> {
        self.active.map(|p| p.generation)
    }

    pub(super) fn loan_kbps(&self) -> u32 {
        self.active.and_then(ProbeInput::deficit).unwrap_or(0)
    }

    /// Grupo protegido e leves já admitidos, sem a cópia temporária.
    pub(super) fn budget(&self, mut input: BudgetInput) -> Allocation {
        input.loan = 0;
        match self.active {
            Some(p) => p.preview(input),
            None => allocate(input),
        }
    }
}

// Retrato de uma geração. A ordem de entrada no HashMap nunca decide uma vaga.
pub(super) struct Candidate {
    pub main_block: Option<&'static str>,
    pub probe_block: Option<&'static str>,
    pub id: String,
    pub generation: u64,
    // Zero para RTP; o escritor de dados já reservou toda a rampa.
    pub fixed_main_kbps: u32,
    pub direct: bool,
    pub main: bool,
    pub known_main: bool,
    pub light: Option<bool>,
    pub active: Option<VideoProfile>,
    pub protected: bool,
    pub stable: bool,
    pub prefer_light: bool,
    pub negative: bool,
    pub target: Option<VideoProfile>,
    pub proof: u32,
}

pub(super) struct Plan {
    pub ceilings: [u32; 2],
    pub discovery: bool,
    pub loan: Option<(u64, Instant)>,
}

impl Plan {
    /// Só substituir a própria vaga Light depois de atender a sala inteira.
    pub(super) fn retry_with_spare(
        &mut self,
        room: &mut [Candidate],
        limits: super::PolicyLimits,
        charged: u32,
        viewer: impl Fn(&str) -> (u32, bool),
    ) -> Option<u64> {
        use VideoProfile::{Light, Main};
        if self.discovery || self.loan.is_some() || self.ceilings[1] == 0 {
            return None;
        }
        // Já estão cobradas as escritas em voo, inclusive de quem saiu.
        // Completar só a diferença entre cada cobrança e o novo teto reservado.
        let mut reserved = charged;
        let mut main_route = None;
        for c in room.iter() {
            let target = c.target?;
            if c.fixed_main_kbps > 0 || c.proof > 0 {
                return None;
            }
            if target == Main {
                main_route = Some(main_route.unwrap_or(false) || c.direct);
            }
            reserved += self.ceilings[target.index()].saturating_sub(viewer(&c.id).0);
        }
        let budget = limits.common.min(UPLOAD_BUDGET_KBPS);
        for c in room {
            if c.active != Some(Light)
                || c.target != Some(Light)
                || !c.main
                || !c.known_main
                || !c.prefer_light
                || c.negative
            {
                continue;
            }
            let (cost, ready) = viewer(&c.id);
            if !ready {
                continue;
            }
            // Manter a taxa integral dos demais, inclusive de quem usa TURN.
            let rate = if c.direct {
                limits.configured
            } else {
                limits.configured.min(crate::bitrate::RELAY_CEILING_KBPS)
            };
            // Um IDR pendente já pode ter reservado a taxa principal.
            let extra = rate.saturating_sub(cost.max(self.ceilings[1]));
            if reserved + extra > budget
                || main_route.is_some_and(|direct| rate != self.ceilings[0] || c.direct && !direct)
            {
                continue;
            }
            self.ceilings[0] = rate;
            c.target = Some(Main);
            c.main_block = None;
            return Some(c.generation);
        }
        None
    }
}

impl RoomProbe {
    pub(super) fn decide(
        &mut self,
        now: Instant,
        room: &mut [Candidate],
        limits: super::PolicyLimits,
        retiring_kbps: u32,
        pressure: bool,
        qualified: impl Fn(&str, u32) -> bool,
    ) -> Plan {
        use VideoProfile::{Light, Main};
        // A retirada ocupa apenas o teto físico; não é uma cópia Main ativa.
        let mut common = limits.common.min(UPLOAD_BUDGET_KBPS - retiring_kbps);
        let mut cap = limits.configured.min(common);
        room.sort_by_key(|c| {
            (c.fixed_main_kbps == 0, !c.protected, c.active != Some(Main), c.generation)
        });
        // Apenas o RTP divide o saldo. Reduzir a taxa do encoder não libera
        // a diferença de uma reserva já assumida pelo escritor de dados.
        let (fixed, room) = room.split_at_mut(room.partition_point(|c| c.fixed_main_kbps > 0));
        let has_data = !fixed.is_empty();
        for c in fixed {
            c.target = Some(Main);
            common = common.saturating_sub(c.fixed_main_kbps);
            cap = cap.min(c.fixed_main_kbps);
        }
        let mut group = BudgetInput { main: 0, light: 0, cap, common, loan: 0 };
        // Um SPS desconhecido pode iniciar a sala, mas não tomar o lugar
        // de um fluxo ativo. O Host solicita IDR mesmo sem conceder vaga.
        let fallback_active = room.iter().any(|c| c.active == Some(Main) && !c.direct);
        let active_lights = room.iter().filter(|c| c.active == Some(Light)).count() as u32;
        let light_active = active_lights != 0;
        // Até o último escritor drenar, preservar a taxa atual dos leves.
        // Uma promoção substitui apenas o leve do próprio candidato.
        let data_reserved = has_data || retiring_kbps > 0;
        let light_rate = if light_active {
            limits.light_rate.clamp(LIGHT_START_KBPS, LIGHT_CEILING_KBPS)
        } else {
            LIGHT_START_KBPS
        };
        let light_slot = if data_reserved { light_rate } else { LIGHT_START_KBPS };
        let keep_light = |c: &Candidate| {
            if data_reserved && c.active == Some(Light) && c.light == Some(true) {
                light_slot
            } else {
                0
            }
        };
        let mut held: u32 = room.iter().map(keep_light).sum();
        let protect = fallback_active || light_active;
        let wants_main = |c: &Candidate| c.main && !c.prefer_light;
        let new_direct = |c: &Candidate| c.direct && c.active.is_none() && !data_reserved;
        let admit_main = |c: &Candidate| {
            wants_main(c) && (!protect || c.known_main || !fallback_active && new_direct(c))
        };
        for c in room.iter_mut() {
            c.probe_block = None;
            if c.main {
                c.main_block = Some(if protect && !c.known_main {
                    "format_unknown"
                } else if c.prefer_light {
                    "health"
                } else {
                    "budget"
                });
            }
        }
        // Somente participantes já confirmados ou a primeira tentativa.
        for c in room.iter_mut().filter(|c| c.direct && admit_main(c)) {
            let others = held - keep_light(c);
            // Enquanto o primeiro IDR não confirma o formato, só usar a sobra
            // depois de preservar a taxa dos leves que já estão na sala.
            let reserved = if c.known_main { others } else { active_lights * light_rate };
            let post = cap.min(common.saturating_sub(reserved) / (group.main + 1));
            if post < FLOOR_KBPS {
                continue;
            }
            if !c.protected && post < cap {
                let veto = if pressure {
                    Some("pressure")
                } else if c.negative {
                    Some("health")
                } else if !c.known_main {
                    Some("format_unknown")
                } else if !qualified(&c.id, post) {
                    Some("proof")
                } else {
                    None
                };
                if veto.is_some() {
                    c.main_block = veto;
                    continue;
                }
                if self.owner() == Some(c.generation)
                    && !self.finish(now, c.generation, ProbeOutcome::Qualified)
                {
                    c.main_block = Some("expired");
                    continue;
                }
                c.proof = post;
            }
            c.target = Some(Main);
            c.main_block = None;
            held = others;
            group.main += 1;
            group.cap = post;
        }
        let mut spare = common - group.cap * group.main;
        // Com um principal via relay, um direto novo aguarda o SPS pedido pelo Host.
        // Entrar no leve agora imporia a ele a espera de recuperação e, com a banda
        // justa, tomaria a vaga reservada para outra pessoa.
        let awaits_main =
            |c: &Candidate| fallback_active && new_direct(c) && wants_main(c) && !c.known_main;
        let indirect_only = group.main == 0 && !has_data;
        if indirect_only {
            // Sem principal direto ou de dados, os indiretos dividem o saldo.
            // Um direto vetado acima não pode voltar por esta alternativa.
            room.sort_by_key(|c| (c.light != Some(false), c.active != Some(Main), c.generation));
            // Sem formato leve conhecido, reservar para quem depende dele: os outros
            // ainda podem ir ao principal assim que o SPS chegar.
            let reserve_light = |c: &Candidate| match c.light {
                Some(light) => light && !awaits_main(c),
                None => !protect || !self.light_down && !wants_main(c),
            };
            let mut lights = room.iter().filter(|c| reserve_light(c)).count() as u32;
            group.cap = cap.min(crate::bitrate::RELAY_CEILING_KBPS);
            for c in room.iter_mut().filter(|c| !c.direct && admit_main(c)) {
                let others = held - keep_light(c);
                if group.cap < FLOOR_KBPS
                    || common.saturating_sub(others) / (group.main + 1) < FLOOR_KBPS
                {
                    continue;
                }
                held = others;
                if reserve_light(c) {
                    lights -= 1;
                }
                group.main += 1;
                c.target = Some(Main);
                c.main_block = None;
            }
            if group.main > 0 {
                // Após a retirada, o piso define quantos cabem. Antes de subir
                // o principal, conservar a taxa dos leves se couberem todos.
                let available = common - group.main * FLOOR_KBPS;
                let slots = lights.min(available / light_slot);
                let reserved = (slots * light_rate).min(available);
                group.cap = group.cap.min((common - reserved) / group.main);
            }
        } else if cap <= crate::bitrate::RELAY_CEILING_KBPS {
            for c in room.iter_mut().filter(|c| !c.direct && admit_main(c)) {
                let others = held - keep_light(c);
                if cap < FLOOR_KBPS || spare.saturating_sub(others) < cap {
                    continue;
                }
                held = others;
                spare -= cap;
                group.main += 1;
                c.target = Some(Main);
                c.main_block = None;
            }
        } else {
            for c in room.iter_mut().filter(|c| !c.direct && admit_main(c)) {
                c.main_block = Some("route");
            }
        }
        // Ninguém sem vídeo: quem ficou fora do principal tem a vaga leve antes de
        // o principal usar o teto inteiro. Reduzir quem já está nele não pede prova.
        let reserve = group.main > 0 && !indirect_only && !self.light_down;
        #[cfg(test)]
        let reserve = reserve && !self.no_reserve;
        let mut light_cap = LIGHT_CEILING_KBPS;
        if reserve {
            let waiting = room
                .iter()
                .filter(|c| c.target.is_none() && c.light != Some(false) && !awaits_main(c))
                .count() as u32;
            // Se o piso não deixar vaga para todos, reservar as que couberem: o leve
            // custa mais que o piso, então tirar alguém do principal não ajudaria.
            let slots = waiting.min((common - group.main * FLOOR_KBPS) / light_slot);
            let reduced = (common - slots * light_slot) / group.main;
            if reduced < group.cap {
                group.cap = reduced;
                // O resto da divisão muda com a sala: somado ao leve, a próxima entrada
                // baixaria o teto dele e cortaria a imagem de quem já está lá.
                light_cap = light_slot;
            }
        }
        let base = allocate(group);
        spare = common - base.main_kbps * group.main;
        room.sort_by_key(|c| {
            // Quem ainda pode ir ao principal só usa a sobra de quem depende do leve.
            let awaits_format = wants_main(c) && !c.known_main;
            (
                self.owner() == Some(c.generation),
                awaits_format,
                !c.stable,
                c.active != Some(Light),
                c.generation,
            )
        });
        // Descobrir no encoder compartilhado antes de reduzir os leves ativos.
        let mut discovery = false;
        for c in room.iter_mut().filter(|c| c.target.is_none() && c.light != Some(false)) {
            if spare < light_slot {
                break;
            }
            if awaits_main(c) {
                continue;
            }
            if light_active && c.light.is_none() {
                discovery = true;
                continue;
            }
            spare -= light_slot;
            group.light += 1;
            c.target = Some(Light);
        }
        let ordinary = allocate(group);
        debug_assert_eq!(ordinary.light_slots, group.light);
        let rate = if group.light == 0 {
            0
        } else {
            limits.light_rate.clamp(LIGHT_START_KBPS, ordinary.light_kbps.min(light_cap))
        };
        spare = common - ordinary.main_kbps * group.main - rate * group.light;
        discovery |= fallback_active
            && !pressure
            && room
                .iter()
                .any(|c| c.target.is_none() && (!c.main || c.prefer_light) && c.light.is_none());
        let mut candidates = Vec::new();
        for c in room.iter_mut().filter(|c| c.target.is_none() && group.main > 0) {
            let access = probe_access(c.direct, c.known_main && c.main, c.light, c.negative);
            if access == ProbeAccess::DiscoverLight
                && !pressure
                && self.started.is_none_or(|t| now - t >= Duration::from_secs(60))
            {
                discovery = true;
            }
            let mut p = ProbeInput {
                generation: c.generation,
                eligible: access == ProbeAccess::Eligible,
                spare,
                light_rate: rate,
                cadence_safe: true,
                common_pressure: pressure,
            };
            p.cadence_safe = p.preview(group).main_kbps >= limits.min_main_for_fps.max(FLOOR_KBPS);
            c.probe_block = match access {
                ProbeAccess::Blocked(reason) => Some(reason),
                _ if pressure => Some("pressure"),
                ProbeAccess::DiscoverLight => Some("discovery"),
                _ if !p.cadence_safe => Some("cadence"),
                _ if p.deficit().is_none() => Some("budget"),
                _ => None,
            };
            candidates.push(p);
        }
        if let Some(owner) = self.owner()
            && room.iter().any(|c| c.generation == owner && c.negative)
        {
            self.finish(now, owner, ProbeOutcome::Cancelled);
        }
        self.sync(now, &candidates);
        for p in candidates {
            if self.start(now, p).is_some() {
                break;
            }
        }
        let allocation = self.budget(group);
        let loan = self.owner().map(|g| {
            room.iter_mut().find(|c| c.generation == g).unwrap().target = Some(Light);
            (g, self.started.unwrap() + Duration::from_secs(20))
        });
        // Só depois da escolha: o dono já tem destino, e os vetos individuais prevalecem.
        if group.main > 0
            && let Some(block) = self.start_block(now)
        {
            for c in room.iter_mut().filter(|c| c.target.is_none()) {
                c.probe_block.get_or_insert(block);
            }
        }
        let light = if discovery && group.light == 0 && loan.is_none() {
            LIGHT_START_KBPS
        } else {
            allocation.light_kbps.min(light_cap)
        };
        let main = if has_data && group.main == 0 { cap } else { allocation.main_kbps };
        Plan { ceilings: [main, light], discovery, loan }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use VideoProfile::{Light, Main};

    fn candidate(generation: u64) -> ProbeInput {
        ProbeInput {
            generation,
            eligible: true,
            spare: 0,
            light_rate: 0,
            cadence_safe: true,
            common_pressure: false,
        }
    }

    #[test]
    fn priority_probe_deficit_and_normal_retry() {
        let now = Instant::now();
        let p = candidate(1);
        for (light_rate, spare, loan) in
            [(2000, 500, 1500), (0, 0, 1500), (2000, 0, 2000), (1750, 100, 1650)]
        {
            let mut room = RoomProbe::default();
            for blocked in [
                ProbeInput { eligible: false, ..p },
                ProbeInput { common_pressure: true, ..p },
                ProbeInput { cadence_safe: false, ..p },
                ProbeInput { spare: 1500, ..p },
                ProbeInput { light_rate: 2000, spare: 2000, ..p },
                ProbeInput { light_rate: 1499, ..p },
                ProbeInput { light_rate: 2001, ..p },
            ] {
                assert_eq!(room.start(now, blocked), None);
            }
            assert_eq!(room.start(now, ProbeInput { light_rate, spare, ..p }), Some(loan));
            assert_eq!(room.start(now, candidate(2)), None);
            assert!(room.finish(now, 1, ProbeOutcome::Qualified));
            assert_eq!(room.owner(), None);
        }
    }

    #[test]
    fn priority_probe_deadline_and_reconnection() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        for (ms, outcome, qualified) in [
            (19999, ProbeOutcome::Qualified, true),
            (20000, ProbeOutcome::Qualified, false),
            (20001, ProbeOutcome::Qualified, false),
            (20000, ProbeOutcome::Pending, false),
            (100, ProbeOutcome::Cancelled, false),
        ] {
            let mut room = RoomProbe::default();
            assert_eq!(room.start(now, candidate(1)), Some(1500));
            assert!(!room.finish(at((ms - 1).min(19999)), 1, ProbeOutcome::Pending));
            assert_eq!(room.owner(), Some(1));
            assert_eq!(room.finish(at(ms), 1, outcome), qualified);
            assert_eq!(room.owner(), None);
            assert_eq!(room.start(at(59999), candidate(2)), None);
            assert_eq!(room.start(at(60000), candidate(2)), Some(1500));
            assert!(!room.finish(at(60001), 1, ProbeOutcome::Qualified));
            assert_eq!(room.owner(), Some(2));
        }
    }

    #[test]
    fn priority_probe_queue_rotates_and_drops_disconnected_generations() {
        let mut room = RoomProbe::default();
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let [a, b, c, d] = [3, 4, 5, 6].map(candidate);
        room.sync(now, &[c, b, a]);
        assert_eq!(room.start(now, c), None);
        assert_eq!(room.start(now, a), Some(1500));
        assert!(!room.finish(at(20), 3, ProbeOutcome::Pending));
        room.sync(at(20), &[a, c, d]);
        room.sync(at(60), &[d, c, a]);
        assert_eq!(room.start(at(60), a), None);
        assert_eq!(room.start(at(60), c), Some(1500));
        room.sync(at(61), &[a, d]);
        assert_eq!(room.owner(), None);
        assert_eq!(room.start(at(61), a), None);
        assert_eq!(room.start(at(120), a), Some(1500));
    }

    #[test]
    fn priority_probe_restore_current_group_and_preserve_existing_light() {
        let now = Instant::now();
        let p = candidate(1);
        let budget = |main, cap, light| BudgetInput { main, cap, light, common: 32000, loan: 0 };
        for changed in [
            ProbeInput { eligible: false, ..p },
            ProbeInput { common_pressure: true, ..p },
            ProbeInput { cadence_safe: false, ..p },
            ProbeInput { spare: 1500, ..p },
        ] {
            let mut room = RoomProbe::default();
            room.start(now, p);
            let a = room.budget(budget(2, 20000, 0));
            assert_eq!((a.main_kbps, a.light_kbps, a.light_slots), (15250, 1500, 1));
            room.sync(now, &[changed]);
            assert_eq!(room.owner(), None);
            assert_eq!(room.budget(budget(2, 20000, 0)).main_kbps, 16000);
            assert_eq!(room.budget(budget(3, 20000, 0)).main_kbps, 10666);
        }
        let mut room = RoomProbe::default();
        room.start(now, ProbeInput { light_rate: 2000, spare: 500, ..p });
        let a = room.budget(budget(2, 14750, 1));
        assert_eq!((a.main_kbps, a.light_kbps, a.light_slots), (14000, 2000, 2));
    }

    fn indirect(generation: u64, active: VideoProfile) -> Candidate {
        Candidate {
            id: generation.to_string(),
            generation,
            fixed_main_kbps: 0,
            direct: false,
            main: active == Main,
            known_main: true,
            light: Some(active == Light),
            active: Some(active),
            protected: false,
            stable: true,
            prefer_light: false,
            negative: false,
            target: None,
            proof: 0,
            main_block: None,
            probe_block: None,
        }
    }

    fn draining(room: &mut [Candidate], common: u32) -> [u32; 2] {
        let limits = super::super::PolicyLimits {
            configured: 16000,
            common,
            light_rate: 2000,
            min_main_for_fps: 2000,
        };
        // Dois escritores de dados (18 e 16 Mbps) deixam 16 Mbps físicos livres.
        let plan =
            RoomProbe::default().decide(Instant::now(), room, limits, 34000, true, |_, _| false);
        assert!(plan.loan.is_none());
        plan.ceilings
    }

    #[test]
    fn spare_retry_needs_fifteen_loaded_windows_and_the_full_cooldown() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut e = Evidence::new(Light);
        e.promotion_failed(start);
        let sample = |e: &mut Evidence, s, offer, rate, loss, full| {
            let mut reports = Reports::default();
            reports.estimate_at(rate, at(s));
            reports.record_loss(loss, at(s));
            e.consume(&mut reports, at(s), full, |_| offer);
            assert!(!e.stable(at(s)) && !e.qualified(at(s), 8_000));
            e.can_retry_with_spare(at(s))
        };
        for s in 1..=30 {
            assert_eq!(sample(&mut e, s, 100, 125, 0., false), s == 30);
        }
        let mut second = 31;
        for (offer, rate, loss, full) in [
            (0, 125, 0., false),
            (100, 69, 0., false),
            (100, 125, 0.02, false),
            (100, 125, 0., true),
        ] {
            assert!(!sample(&mut e, second, offer, rate, loss, full));
            for n in 1..=15 {
                assert_eq!(sample(&mut e, second + n, 100, 125, 0., false), n == 15);
            }
            second += 16;
        }
        assert!(!sample(&mut e, second + 6, 100, 125, 0., false));
        // A estimativa baixa vale na hora em que chegou, mesmo se a oferta
        // cair depois ou se mais de três estimativas chegarem no mesmo ciclo.
        for s in second + 7..second + 40 {
            let mut r = Reports::default();
            r.estimate_at(69, at(s) - Duration::from_millis(50));
            if s > second + 22 {
                for ms in [30, 20, 10] {
                    r.estimate_at(125, at(s) - Duration::from_millis(ms));
                }
            }
            r.estimate_at(125, at(s));
            r.record_loss(0., at(s));
            e.consume(&mut r, at(s), false, |time| if time < at(s) { 100 } else { 80 });
            assert!(!e.can_retry_with_spare(at(s)));
        }
    }

    #[test]
    fn spare_retry_preserves_other_slots_rates_and_turn() {
        let limits = super::super::PolicyLimits {
            configured: 11_000,
            common: 50_000,
            light_rate: 2_000,
            min_main_for_fps: 2_000,
        };
        for (mains, lights, direct, other_direct, expected) in [
            (0, 1, false, false, 11_000),
            (0, 1, true, true, 11_000),
            (1, 1, true, false, 0),
            // No limite padrão, o relay divide a cópia principal do direto.
            (1, 1, false, true, 11_000),
            (3, 4, true, true, 11_000),
            (3, 5, true, true, 0),
            (3, 6, true, true, 0),
        ] {
            let mut room: Vec<_> = (0..mains + lights)
                .map(|g| {
                    let profile = if g < mains { Main } else { Light };
                    Candidate {
                        direct: if g == mains { direct } else { other_direct },
                        main: true,
                        prefer_light: profile == Light,
                        stable: false,
                        ..indirect(g, profile)
                    }
                })
                .collect();
            let mut plan =
                RoomProbe::default()
                    .decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
            let original = plan.ceilings;
            let eligible = mains.to_string();
            if (mains, lights) == (3, 4) {
                // A tentativa já reservou 11 Mbps. Os outros seis usam 39 Mbps.
                let reserved = |id: &str| {
                    if id == eligible {
                        (11_000, true)
                    } else if id.parse::<u64>().unwrap() < mains {
                        (11_000, false)
                    } else {
                        (2_000, false)
                    }
                };
                assert_eq!(plan.retry_with_spare(&mut room, limits, 50_001, reserved), None);
                assert_eq!(plan.retry_with_spare(&mut room, limits, 50_000, reserved), Some(mains));
                continue;
            }
            plan.retry_with_spare(&mut room, limits, 0, |id| (0, id == eligible));
            for c in room {
                let trial = c.generation == mains && expected != 0;
                assert_eq!(c.target, if trial { Some(Main) } else { c.active });
            }
            assert_eq!(plan.ceilings[0], original[0].max(expected));
            assert_eq!(plan.ceilings[1], 2_000);
        }
    }

    #[test]
    fn a_relay_viewer_shares_the_main_copy_at_the_default_limit() {
        let limits = super::super::PolicyLimits {
            configured: 11_000,
            common: 50_000,
            light_rate: 2_000,
            min_main_for_fps: 2_000,
        };
        let direct = Candidate { direct: true, ..indirect(0, Main) };
        let relay = indirect(1, Main);
        let mut room = [direct, relay];
        let plan =
            RoomProbe::default().decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
        let relay = room.iter().find(|c| c.generation == 1).unwrap();
        assert_eq!((relay.target, relay.main_block), (Some(Main), None));
        assert_eq!(plan.ceilings[0], 11_000);
    }

    fn newcomer(generation: u64, direct: bool) -> Candidate {
        Candidate {
            direct,
            light: Some(true),
            active: None,
            stable: false,
            ..indirect(generation, Main)
        }
    }

    /// Alguns ciclos por mudança na sala: o destino vira o perfil no ar.
    fn settle(probe: &mut RoomProbe, room: &mut [Candidate], configured: u32) -> [u32; 2] {
        let limits = super::super::PolicyLimits {
            configured,
            common: UPLOAD_BUDGET_KBPS,
            light_rate: LIGHT_CEILING_KBPS,
            min_main_for_fps: 2_000,
        };
        let mut ceilings = [0; 2];
        for _ in 0..3 {
            for c in room.iter_mut() {
                (c.target, c.proof) = (None, 0);
            }
            let plan = probe.decide(Instant::now(), room, limits, 0, false, |_, _| false);
            // Com a vaga reservada, ninguém mais depende do empréstimo de 20 s.
            assert!(plan.loan.is_none());
            ceilings = plan.ceilings;
            for c in room.iter_mut() {
                c.active = c.target;
                c.protected = c.direct && c.target == Some(Main);
            }
        }
        ceilings
    }

    fn count(room: &[Candidate], target: Option<VideoProfile>) -> u32 {
        room.iter().filter(|c| c.target == target).count() as u32
    }

    #[test]
    fn a_full_room_gives_everyone_a_picture() {
        for (viewers, configured, main, light, ceiling) in [
            (10, 11_000, 4, 6, 10_250),
            (6, 10_000, 5, 1, 9_700),
            (10, 10_000, 5, 5, 8_500),
            (10, 8_000, 6, 4, 7_333),
            (10, 7_000, 7, 3, 6_500),
            (4, 11_000, 4, 0, 11_000),
        ] {
            let mut probe = RoomProbe::default();
            let mut room = Vec::new();
            let mut ceilings = [0; 2];
            for g in 0..viewers {
                room.push(newcomer(g, true));
                ceilings = settle(&mut probe, &mut room, configured);
            }
            assert_eq!(
                (count(&room, Some(Main)), count(&room, Some(Light)), count(&room, None)),
                (main, light, 0),
                "{viewers} pessoas a {configured}"
            );
            assert_eq!(ceilings[0], ceiling, "{viewers} pessoas a {configured}");
        }
    }

    #[test]
    fn the_light_reserve_spares_who_cannot_use_it() {
        let limits = |common| super::super::PolicyLimits {
            configured: 10_000,
            common,
            light_rate: LIGHT_START_KBPS,
            min_main_for_fps: 2_000,
        };
        let on_main = |g| Candidate { active: Some(Main), protected: true, ..newcomer(g, true) };
        let decide = |probe: &mut RoomProbe, last: Candidate, common| {
            let mut room: Vec<_> = (0..5).map(on_main).chain([last]).collect();
            let plan =
                probe.decide(Instant::now(), &mut room, limits(common), 0, false, |_, _| false);
            assert_eq!(count(&room, Some(Main)), 5);
            (plan.ceilings[0], room.into_iter().find(|c| c.generation == 5).unwrap().target)
        };
        let all = UPLOAD_BUDGET_KBPS;
        let probe = &mut RoomProbe::default();
        assert_eq!(decide(probe, newcomer(5, true), all), (9_700, Some(Light)));
        // O primeiro leve da sala ainda não tem formato conhecido.
        let unknown = Candidate { light: None, ..newcomer(5, true) };
        assert_eq!(decide(probe, unknown, all), (9_700, Some(Light)));
        let main_only = Candidate { light: Some(false), ..newcomer(5, true) };
        assert_eq!(decide(probe, main_only, all), (10_000, None));
        // Sem encoder leve, ninguém ganharia com a redução.
        let probe = &mut RoomProbe { light_down: true, ..Default::default() };
        let unknown = Candidate { light: None, ..newcomer(5, true) };
        assert_eq!(decide(probe, unknown, all).0, 10_000);
        // Se nem o piso deixa a vaga, quem já está no principal continua nele.
        let probe = &mut RoomProbe::default();
        assert_eq!(decide(probe, newcomer(5, true), 7_499), (1_499, None));
        assert_eq!(decide(probe, newcomer(5, true), 7_500), (1_200, Some(Light)));
    }

    #[test]
    fn a_new_direct_viewer_waiting_for_the_main_format_does_not_enter_light() {
        // Sem sobra, com sobra só para o leve, e numa sala só de relays.
        for (configured, viewers, direct) in
            [(10_000, 5, true), (11_000, 4, true), (10_000, 5, false)]
        {
            let limits = super::super::PolicyLimits {
                configured,
                common: UPLOAD_BUDGET_KBPS,
                light_rate: LIGHT_START_KBPS,
                min_main_for_fps: 2_000,
            };
            let mut room: Vec<_> = (0..viewers).map(|g| indirect(g, Main)).collect();
            (room[0].direct, room[0].protected) = (direct, direct);
            room.push(Candidate { known_main: false, ..newcomer(viewers, true) });
            let plan =
                RoomProbe::default()
                    .decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
            assert_eq!(plan.ceilings[0], configured);
            assert_eq!((count(&room, Some(Main)), count(&room, None)), (viewers as u32, 1));
        }
    }

    /// Uma sala com o ritmo dos formatos: o SPS de cada perfil só aparece alguns ciclos
    /// depois de o encoder ser pedido, e o do principal pode se mostrar incompatível.
    #[derive(Default)]
    struct FormatRoom {
        probe: RoomProbe,
        people: Vec<Candidate>,
        /// Ciclos que faltam para o SPS do principal e do leve, e se o principal serve.
        formats: std::collections::HashMap<u64, ([u32; 2], bool)>,
        /// Quem já recebeu vídeo alguma vez.
        served: std::collections::HashSet<u64>,
        configured: u32,
    }

    impl FormatRoom {
        fn enter(&mut self, generation: u64, direct: bool, waits: [u32; 2], main_fits: bool) {
            let light = (waits[1] == 0).then_some(true);
            let known_main = waits[0] == 0;
            let main = main_fits || !known_main;
            self.people.push(Candidate { known_main, light, main, ..newcomer(generation, direct) });
            self.formats.insert(generation, (waits, main_fits));
        }

        fn falls(&mut self, generation: u64, fallen: bool) {
            for c in self.people.iter_mut().filter(|c| c.generation == generation) {
                (c.prefer_light, c.negative) = (fallen, fallen);
                (c.protected, c.stable) = (c.protected && !fallen, !fallen);
            }
        }

        fn cycle(&mut self, case: &str) {
            let limits = super::super::PolicyLimits {
                configured: self.configured,
                common: UPLOAD_BUDGET_KBPS,
                light_rate: LIGHT_CEILING_KBPS,
                min_main_for_fps: 2_000,
            };
            for c in &mut self.people {
                (c.target, c.proof) = (None, 0);
            }
            let light_active = self.people.iter().any(|c| c.active == Some(Light));
            let now = Instant::now();
            let plan = self.probe.decide(now, &mut self.people, limits, 0, false, |_, _| false);
            // Com a vaga reservada, ninguém mais depende do empréstimo de 20 s.
            assert!(plan.loan.is_none(), "{case}");
            let on = |p| count(&self.people, Some(p)) * plan.ceilings[p.index()];
            let used = on(Main) + on(Light);
            assert!(used <= UPLOAD_BUDGET_KBPS, "{case}: {used}");
            let light_on = plan.discovery || count(&self.people, Some(Light)) > 0;
            // Um IDR leve, pedido ou o primeiro de uma cópia, ensina o formato à sala toda.
            let light_idr = light_on
                && self.people.iter().any(|c| match c.light {
                    None => self.formats[&c.generation].0[1] <= 1,
                    Some(_) => c.target == Some(Light) && c.active != Some(Light),
                });
            for c in &mut self.people {
                // Só fica sem vaga quem acabou de chegar e ainda espera um formato, ou quem
                // precisa aprender o de um encoder leve que já serve outra pessoa.
                let newcomer = !self.served.contains(&c.generation);
                let waits =
                    newcomer && !c.known_main || c.light.is_none() && (newcomer || light_active);
                assert!(c.target.is_some() || waits, "{case}: {} perdeu a vaga", c.generation);
                let (wait, main_fits) = self.formats.get_mut(&c.generation).unwrap();
                wait[0] = wait[0].saturating_sub(1);
                wait[1] = wait[1].saturating_sub(u32::from(light_on));
                if wait[0] == 0 {
                    (c.known_main, c.main) = (true, *main_fits);
                }
                if light_idr {
                    c.light = Some(true);
                }
                // Sem o formato novo, a volta ao principal espera no leve; a queda libera
                // o principal na hora e espera o primeiro IDR leve.
                match c.target {
                    Some(Main) if !c.known_main || !c.main => {}
                    Some(Light) if c.light.is_none() => c.active = None,
                    target => c.active = target,
                }
                if c.active.is_some() {
                    self.served.insert(c.generation);
                }
                c.protected = c.direct && c.active == Some(Main) && c.target == Some(Main);
            }
        }

        /// O SPS chega `delay` ciclos depois; no seguinte, todos já têm destino.
        fn settle(&mut self, delay: u32, case: &str) {
            for _ in 0..=delay {
                self.cycle(case);
            }
            for _ in 0..2 {
                assert_eq!(count(&self.people, None), 0, "{case}");
                self.cycle(case);
            }
        }
    }

    #[test]
    fn no_viewer_is_left_without_video() {
        // Dois ciclos cobrem o pedido do IDR e a chegada do primeiro quadro.
        for (delay, at_once, light_only) in [
            (0, false, false),
            (2, false, false),
            (2, false, true),
            (2, true, false),
            (2, true, true),
        ] {
            for viewers in 1..=10 {
                let step = if delay == 0 { 500 } else { 1_500 };
                for configured in (1_500..=22_000).step_by(step) {
                    for relays in [0, viewers / 2, viewers] {
                        // Quem usa o relay chega antes ou depois dos diretos.
                        for relays_first in [false, true] {
                            for leaver in 0..viewers {
                                let case = format!(
                                    "{viewers} pessoas, {relays} por relay (antes={relays_first}), \
                                     limite {configured}, sai {leaver}, formato em {delay} ciclos, \
                                     juntos={at_once}, só leve={light_only}"
                                );
                                let mut room = FormatRoom { configured, ..Default::default() };
                                for g in 0..viewers {
                                    let direct = if relays_first {
                                        g >= relays
                                    } else {
                                        g < viewers - relays
                                    };
                                    // Cada pessoa descobre os formatos no seu ritmo, de 0 a `delay`.
                                    let wait = |n| (n % (u64::from(delay) + 1)) as u32;
                                    let waits = [wait(g + leaver), wait(g / 3 + leaver)];
                                    room.enter(g, direct, waits, !light_only || g % 3 != 1);
                                    if at_once {
                                        room.cycle(&case);
                                    } else {
                                        room.settle(delay, &case);
                                    }
                                }
                                room.settle(delay, &case);
                                // Outra pessoa cai do principal, alguém sai, e ela volta.
                                let fallen = (leaver + 1) % viewers;
                                room.falls(fallen, true);
                                room.settle(delay, &case);
                                room.people.retain(|c| c.generation != leaver);
                                room.settle(delay, &case);
                                room.falls(fallen, false);
                                room.settle(delay, &case);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_reserved_slot_does_not_go_to_who_still_waits_for_the_main_format() {
        // Dois diretos e três relays no principal; entram um direto sem SPS e um relay.
        let on_main = |g| Candidate { active: Some(Main), protected: g < 2, ..newcomer(g, g < 2) };
        let mut room: Vec<_> = (0..5).map(on_main).collect();
        room.push(Candidate { known_main: false, ..newcomer(5, true) });
        room.push(newcomer(6, false));
        let limits = super::super::PolicyLimits {
            configured: 10_000,
            common: UPLOAD_BUDGET_KBPS,
            light_rate: LIGHT_START_KBPS,
            min_main_for_fps: 2_000,
        };
        let plan =
            RoomProbe::default().decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
        assert_eq!(plan.ceilings, [9_700, 1_500]);
        let target = |g| room.iter().find(|c| c.generation == g).unwrap().target;
        assert_eq!((target(5), target(6)), (None, Some(Light)));
    }

    #[test]
    fn a_relay_room_reserves_the_first_light_copy_before_its_format_is_known() {
        for (relays, configured, ceilings) in [
            (5, 10_000, [10_000, 2_000]),
            (6, 10_000, [9_700, 1_500]),
            (10, 10_000, [5_388, 1_508]),
        ] {
            let mut room: Vec<_> = (1..=relays)
                .map(|g| Candidate {
                    light: None,
                    prefer_light: g == 2,
                    negative: g == 2,
                    stable: g != 2,
                    ..indirect(g, Main)
                })
                .collect();
            // Quem ainda não tem formato algum não toma a vaga de quem já assistia.
            room.push(Candidate { known_main: false, light: None, ..newcomer(0, false) });
            let limits = super::super::PolicyLimits {
                configured,
                common: UPLOAD_BUDGET_KBPS,
                light_rate: LIGHT_START_KBPS,
                min_main_for_fps: 2_000,
            };
            for light_down in [false, true] {
                room.iter_mut().for_each(|c| c.target = None);
                let mut probe = RoomProbe { light_down, ..Default::default() };
                let plan = probe.decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
                if light_down {
                    // Sem encoder leve, baixar o principal não daria vídeo a ninguém.
                    let main = 10_000.min(UPLOAD_BUDGET_KBPS / (relays as u32 - 1));
                    assert_eq!(plan.ceilings[0], main, "{relays} relays");
                    continue;
                }
                let fallen = room.iter().find(|c| c.prefer_light).unwrap();
                assert_eq!(fallen.target, Some(Light), "{relays} relays");
                assert_eq!(plan.ceilings, ceilings, "{relays} relays");
            }
        }
    }

    #[test]
    fn the_light_ceiling_ignores_the_division_remainder() {
        for configured in [7_000, 8_000, 10_000, 11_000] {
            let mut probe = RoomProbe::default();
            let mut room = Vec::new();
            for g in 0..10 {
                room.push(newcomer(g, true));
                let [main, light] = settle(&mut probe, &mut room, configured);
                let lights = count(&room, Some(Light));
                // Com o principal reduzido, o leve fica com a vaga reservada e nada mais.
                if lights > 0 && main < configured {
                    assert_eq!(light, LIGHT_START_KBPS, "{} pessoas a {configured}", g + 1);
                }
            }
        }
    }

    #[test]
    fn new_direct_main_respects_the_active_light_budget_before_its_first_idr() {
        for (common, expected) in [(12_999, Light), (13_000, Main)] {
            let limits = super::super::PolicyLimits {
                configured: 11_000,
                common,
                light_rate: 2_000,
                min_main_for_fps: 2_000,
            };
            let newcomer = Candidate {
                direct: true,
                known_main: false,
                light: Some(true),
                active: None,
                stable: false,
                ..indirect(1, Main)
            };
            let mut room = [indirect(0, Light), newcomer];
            RoomProbe::default().decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
            for c in room {
                assert_eq!(c.target, Some(if c.generation == 0 { Light } else { expected }));
            }
        }
    }

    #[test]
    fn new_direct_viewer_waits_for_main_sps_without_displacing_a_relay() {
        // Um limite acima do teto do relay, para separar as duas taxas.
        let limits = super::super::PolicyLimits {
            configured: 14_000,
            common: UPLOAD_BUDGET_KBPS,
            light_rate: 2_000,
            min_main_for_fps: 2_000,
        };
        for known_main in [false, true] {
            let relay = Candidate { light: Some(true), ..indirect(0, Main) };
            let direct = Candidate {
                direct: true,
                known_main,
                light: Some(true),
                active: None,
                stable: false,
                ..indirect(1, Main)
            };
            let mut room = [relay, direct];
            let plan =
                RoomProbe::default()
                    .decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
            let relay = crate::bitrate::RELAY_CEILING_KBPS;
            assert_eq!(plan.ceilings[0], if known_main { 14_000 } else { relay });
            for c in room {
                if c.direct {
                    assert_eq!(c.target, known_main.then_some(Main));
                } else {
                    assert_eq!(c.target, Some(if known_main { Light } else { Main }));
                }
            }
        }
    }

    #[test]
    fn priority_room_draining_charges_active_light_before_the_indirect_floor() {
        for (common, main) in
            [(3199, 0), (3200, 1200), (12999, 10999), (13000, 11000), (32000, 11000)]
        {
            let mut room = [indirect(0, Light), indirect(1, Main)];
            assert_eq!(draining(&mut room, common), [main, 2000], "saldo {common}");
            for c in room {
                assert_eq!(
                    c.target,
                    if c.generation == 0 { Some(Light) } else { (main > 0).then_some(Main) }
                );
            }
        }
    }

    #[test]
    fn priority_room_draining_splits_the_balance_without_retrying_a_vetoed_direct() {
        let direct = Candidate { direct: true, active: None, ..indirect(4, Main) };
        let mut room =
            [indirect(0, Light), indirect(1, Main), indirect(2, Light), indirect(3, Main), direct];
        // 34.000 em retirada + 2 × 2.000 já admitidos + 2 × 6.000.
        assert_eq!(draining(&mut room, 32000), [6000, 2000]);
        for c in room {
            if c.direct {
                assert_eq!((c.target, c.main_block), (None, Some("pressure")));
            } else {
                assert_eq!(c.target, c.active);
            }
        }
    }

    #[test]
    fn priority_room_draining_releases_only_the_promoted_light_slot() {
        let promotion = Candidate { main: true, ..indirect(2, Light) };
        let mut room = [indirect(0, Light), indirect(1, Main), promotion];
        assert_eq!(draining(&mut room, 5200), [1600, 2000]);
        for c in room {
            assert_eq!(c.target, Some(if c.generation == 0 { Light } else { Main }));
        }
    }

    #[test]
    fn priority_room_mixed_routes_reserve_main_only_first() {
        let mut room: Vec<_> = (0..6)
            .map(|g| Candidate {
                main_block: None,
                probe_block: None,
                id: g.to_string(),
                generation: g,
                fixed_main_kbps: 0,
                direct: false,
                main: g != 0,
                known_main: true,
                light: Some(g != 5),
                active: None,
                protected: false,
                stable: false,
                prefer_light: false,
                negative: false,
                target: None,
                proof: 0,
            })
            .collect();
        let limits = super::super::PolicyLimits {
            configured: 20000,
            common: 32000,
            light_rate: 1500,
            min_main_for_fps: 2000,
        };
        let plan =
            RoomProbe::default().decide(Instant::now(), &mut room, limits, 0, false, |_, _| false);
        assert_eq!(plan.ceilings, [6100, 1500]);
        for c in room {
            assert_eq!(c.target, Some(if c.generation == 0 { Light } else { Main }));
        }
    }

    #[test]
    fn priority_diagnostics_probe_queue() {
        // Só o empréstimo: na regra real ele exige formatos desconhecidos ou reservas de dados.
        let mut probe = RoomProbe { no_reserve: true, ..Default::default() };
        let t = Instant::now();
        let limits = super::super::PolicyLimits {
            configured: 20000,
            common: 32000,
            light_rate: 1500,
            min_main_for_fps: 2000,
        };
        let minute = Duration::from_secs(60);
        for (elapsed, owner, first, second) in [
            (Duration::ZERO, Some(2), None, Some("occupied")),
            (Duration::from_secs(1), Some(2), None, Some("occupied")),
            (Duration::from_secs(5), None, Some("health"), Some("cooldown")),
            (minute - Duration::from_nanos(1), None, Some("cooldown"), Some("cooldown")),
            (minute, Some(3), Some("occupied"), None),
        ] {
            // O antigo dono volta à fila atrás de quem já aguardava.
            let mut room = [4, 3, 2, 1, 0].map(|g| Candidate {
                id: g.to_string(),
                generation: g,
                fixed_main_kbps: 0,
                direct: g != 4,
                main: true,
                known_main: true,
                light: Some(true),
                active: (g < 2).then_some(Main),
                protected: g < 2,
                stable: false,
                prefer_light: false,
                negative: g == 2 && elapsed == Duration::from_secs(5),
                target: None,
                proof: 0,
                main_block: None,
                probe_block: None,
            });
            let plan = probe.decide(t + elapsed, &mut room, limits, 0, false, |_, _| false);
            let block = |g| room.iter().find(|c| c.generation == g).unwrap().probe_block;
            assert_eq!(plan.loan.map(|(g, _)| g), owner);
            assert_eq!(plan.ceilings, if owner.is_some() { [15250, 1500] } else { [16000, 0] });
            assert_eq!(
                (block(2), block(3), block(4)),
                (first, second, Some("route")),
                "{elapsed:?}"
            );
        }
    }

    #[test]
    fn priority_room_retries_inconclusive_and_protects_normal_lights() {
        let mut room: Vec<_> = (0..5)
            .map(|g| Candidate {
                main_block: None,
                probe_block: None,
                id: g.to_string(),
                generation: g,
                fixed_main_kbps: 0,
                direct: true,
                main: g < 2 || g == 4,
                known_main: true,
                light: Some(true),
                active: if g < 2 {
                    Some(Main)
                } else if g < 4 {
                    Some(Light)
                } else {
                    None
                },
                protected: g < 2,
                stable: false,
                prefer_light: false,
                negative: false,
                target: None,
                proof: 0,
            })
            .collect();
        // Só o empréstimo: na regra real ele exige formatos desconhecidos ou reservas de dados.
        let mut probe = RoomProbe { no_reserve: true, ..Default::default() };
        let t = Instant::now();
        let limits = super::super::PolicyLimits {
            configured: 14125,
            common: 32000,
            light_rate: 1750,
            min_main_for_fps: 2000,
        };
        for s in [0, 1, 20, 59, 60] {
            for c in &mut room {
                c.target = None;
                if s > 0 && c.generation == 4 {
                    c.prefer_light = true;
                    c.active = (s <= 20).then_some(Light);
                }
            }
            let plan =
                probe.decide(t + Duration::from_secs(s), &mut room, limits, 0, false, |_, _| false);
            let running = s < 20 || s == 60;
            assert_eq!(plan.ceilings, if running { [13375, 1750] } else { [14125, 1875] }, "t={s}");
            assert_eq!(probe.owner(), running.then_some(4));
            assert!(
                room.iter()
                    .filter(|c| (2..4).contains(&c.generation))
                    .all(|c| c.target == Some(Light))
            );
        }
    }

    #[test]
    fn priority_room_distributions_in_both_orders() {
        // Os dois sem lugar no principal têm a vaga leve reservada.
        for (cap, n, high, low) in [
            (15000, 2, 14500, 1500),
            (10000, 3, 9666, 1500),
            (20000, 2, 14500, 1500),
            (20000, 4, 7250, 1500),
        ] {
            for reverse in [false, true] {
                let mut room: Vec<_> = (0..n + 2)
                    .map(|g| Candidate {
                        main_block: None,
                        probe_block: None,
                        id: g.to_string(),
                        generation: g,
                        fixed_main_kbps: 0,
                        direct: true,
                        main: g < n,
                        known_main: true,
                        light: Some(true),
                        active: if g < n { Some(Main) } else { None },
                        protected: g < n,
                        stable: false,
                        prefer_light: false,
                        negative: false,
                        target: None,
                        proof: 0,
                    })
                    .collect();
                if reverse {
                    room.reverse();
                }
                let limits = super::super::PolicyLimits {
                    configured: cap,
                    common: 32000,
                    light_rate: 2000,
                    min_main_for_fps: 2000,
                };
                let plan = RoomProbe::default().decide(
                    Instant::now(),
                    &mut room,
                    limits,
                    0,
                    false,
                    |_, _| false,
                );
                assert_eq!(plan.ceilings, [high, low]);
                assert!(plan.loan.is_none());
                for c in room {
                    assert_eq!(c.target, Some(if c.generation < n { Main } else { Light }));
                }
            }
        }
    }

    #[test]
    fn priority_room_probe_partial_multiple_lights_and_group_change() {
        let budget = |main, cap, light| BudgetInput { main, cap, light, common: 32000, loan: 0 };
        let t = Instant::now();
        let mut room = RoomProbe::default();
        let p = ProbeInput { light_rate: 1750, spare: 250, ..candidate(9) };
        room.sync(t, &[p]);
        assert_eq!(room.start(t, p), Some(1500));
        let a = room.budget(budget(2, 14125, 2));
        assert_eq!((a.main_kbps, a.light_kbps, a.light_slots), (13375, 1750, 3));
        room.sync(t + Duration::from_secs(1), &[ProbeInput { spare: 10000, ..p }]);
        assert_eq!(room.owner(), None);
        let a = room.budget(budget(1, 14125, 3));
        assert_eq!((a.main_kbps, a.light_slots), (14125, 3));
    }

    #[test]
    fn priority_probe_discovery_and_floor() {
        use ProbeAccess::*;
        for light in [None, Some(false), Some(true)] {
            assert_eq!(probe_access(false, true, light, false), Blocked("route"));
            assert_eq!(probe_access(true, false, light, false), Blocked("capacity"));
            assert_eq!(probe_access(true, true, light, true), Blocked("health"));
        }
        assert_eq!(probe_access(true, true, None, false), DiscoverLight);
        assert_eq!(probe_access(true, true, Some(false), false), Blocked("capacity"));
        assert_eq!(probe_access(true, true, Some(true), false), Eligible);
        let mut p = candidate(1);
        let group = BudgetInput { main: 2, light: 0, cap: 20000, common: 3898, loan: 0 };
        let proposed = p.preview(group);
        assert_eq!(proposed.main_kbps, 0);
        p.cadence_safe =
            crate::bitrate::FrameRate::default().probe_safe(proposed.main_kbps, 1920, 1080, 30);
        assert_eq!(RoomProbe::default().start(Instant::now(), p), None);
        assert_eq!(candidate(1).preview(BudgetInput { common: 3900, ..group }).main_kbps, 1200);
    }

    #[test]
    fn priority_probe_cadence_does_not_advance_streak() {
        let mut rate = crate::bitrate::FrameRate::default();
        for _ in 0..4 {
            assert_eq!(rate.limit(1999, 1920, 1080, 60), 0);
        }
        assert!(!rate.probe_safe(1999, 1920, 1080, 60));
        assert!(rate.probe_safe(2000, 1920, 1080, 60));
        assert!(rate.probe_safe(1200, 1920, 1080, 30));
        assert!(!rate.probe_safe(1199, 1920, 1080, 30));
        assert_eq!(rate.limit(1999, 1920, 1080, 60), 30);
        assert!(rate.probe_safe(1500, 1920, 1080, 60));
        assert!(!rate.probe_safe(1500, 1280, 720, 60));
    }

    #[test]
    fn priority_evidence() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut e = Evidence::new(Light);
        for s in 0..15 {
            e.observe(at(s), None, Some(0.019), false, 10666);
        }
        assert!(e.stable(at(14)));
        assert!(e.can_promote(at(14)));
        assert!(!e.qualified(at(14), 10666));
        for (s, rate) in (15..).zip([10666, 10666, 10665, 10666, 10666, 10666]) {
            e.observe(at(s), Some(rate), Some(0.0), false, 10666);
            assert_eq!(e.qualified(at(s), 10666), s == 20);
        }
        assert!(!e.qualified(at(20), 10667));
        assert!(e.qualified(at(25), 10666));
        assert!(!e.qualified(at(25) + Duration::from_millis(1), 10666));
        assert!(!Evidence::new(Light).qualified(at(20), 10666));
        e.observe(at(26), Some(10666), Some(0.0), false, 10666);
        assert!(!e.qualified(at(26), 10666));
    }

    #[test]
    fn priority_evidence_missing_duplicate_and_cooldown() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut e = Evidence::new(Light);
        e.promotion_failed(start);
        for s in 1..=29 {
            e.observe(at(s), Some(12000), Some(0.0), false, 10666);
        }
        assert!(e.stable(at(29)));
        assert!(!e.can_promote(at(29)));
        assert!(!e.qualified(at(29), 10666));
        assert!(e.qualified(at(30), 10666));
        e.observe(at(30), None, Some(0.02), false, 10666);
        for s in 31..45 {
            e.observe(at(s), Some(12000), Some(0.0), false, 10666);
        }
        e.observe(at(44), Some(12000), Some(0.0), false, 10666);
        e.observe(at(45), Some(12000), None, false, 10666);
        assert!(!e.qualified(at(45), 10666));
        e.observe(at(46), None, Some(0.0), false, 10666);
        assert!(e.qualified(at(46), 10666));
    }

    #[test]
    fn priority_evidence_consumes_remb_once_at_arrival() {
        let mut reports = Reports::default();
        let mut e = Evidence::new(Light);
        let start = Instant::now();
        for s in 0..15 {
            let at = start - Duration::from_secs(14 - s);
            reports.record_loss(0.0, at);
            e.consume(&mut reports, at, false, |_| 10666);
        }
        assert!(e.stable(start));
        let at = |ms| start + Duration::from_millis(ms);
        reports.estimate_at(10666, start);
        for _ in 0..3 {
            e.consume(&mut reports, start, false, |_| 10666);
        }
        assert!(!e.qualified(start, 10666));
        for (ms, rate) in (1..).zip([10666, 10665, 10666, 10666]) {
            reports.estimate_at(rate, at(ms));
        }
        e.consume(&mut reports, at(4), false, |_| 10666);
        assert!(!e.qualified(at(4), 10666));
        reports.estimate_at(10666, at(5));
        let arrival = reports.fresh_estimate.unwrap();
        let delayed = arrival + Duration::from_secs(4);
        reports.record_loss(0.0, delayed);
        e.consume(&mut reports, delayed, false, |_| 10666);
        assert!(reports.fresh_estimate.is_none() && reports.fresh_loss.is_none());
        assert!(e.qualified(arrival + Duration::from_secs(5), 10666));
        assert!(!e.qualified(arrival + Duration::from_secs(6), 10666));
    }

    #[test]
    fn priority_evidence_overflow_resets_light_until_fifteen_new_reports() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for (loss_ms, good_in_window) in [(None, 0), (Some(16), 0), (Some(19), 0), (Some(21), 1)] {
            let mut reports = Reports::default();
            let mut e = Evidence::new(Light);
            for ms in 0..15 {
                reports.record_loss(0.0, at(ms));
                e.consume(&mut reports, at(ms), false, |_| 10666);
            }
            assert!(e.stable(at(14)));
            for ms in 16..=22 {
                if Some(ms) == loss_ms {
                    reports.record_loss(0.0, at(ms));
                }
                if ms == 18 {
                    reports.estimate_at(1000, at(ms));
                }
                // Nas variantes com perda, a primeira recuperação também sai do histórico.
                if loss_ms.is_some() && ms == 20 {
                    reports.estimate_at(1500, at(ms));
                }
                if loss_ms.is_some() && ms == 22 {
                    reports.estimate_at(10666, at(ms));
                }
            }
            for ms in [24, 26, 28] {
                reports.estimate_at(10666, at(ms));
            }
            e.consume(&mut reports, at(30), false, |_| 10666);
            assert!(!e.qualified(at(30), 10666), "perda em {loss_ms:?}");
            assert!(!e.stable(at(30)));
            assert_eq!(e.consume(&mut reports, at(31), false, |_| 10666), (None, None));
            for n in 1..=15 - good_in_window {
                let now = at(31 + n);
                reports.record_loss(0.0, now);
                e.consume(&mut reports, now, false, |_| 10666);
                assert_eq!(
                    e.qualified(now, 10666),
                    n + good_in_window == 15,
                    "perda em {loss_ms:?}"
                );
            }
        }
    }

    #[test]
    fn priority_evidence_overflow_expires_by_arrival() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for (age, expected) in [(5000, false), (5001, true)] {
            let mut reports = Reports::default();
            let mut e = Evidence::new(Light);
            for ms in 0..15 {
                reports.record_loss(0.0, at(ms));
                e.consume(&mut reports, at(ms), false, |_| 10666);
            }
            reports.estimate_at(1499, at(20));
            reports.record_loss(0.0, at(4900));
            for ms in [4901, 4902, 4903] {
                reports.estimate_at(10666, at(ms));
            }
            let now = at(20 + age);
            e.consume(&mut reports, now, false, |_| 10666);
            assert_eq!(e.qualified(now, 10666), expected, "idade {age}");
        }
    }

    #[test]
    fn priority_evidence_one_window_for_health_and_feedback() {
        let mut reports = Reports::default();
        let mut e = Evidence::new(Main);
        let now = Instant::now();
        let old = now - Duration::from_secs(6);
        reports.record_loss(0.3, old);
        reports.estimate_at(100, old);
        assert_eq!(e.consume(&mut reports, now, false, |_| 10000), (None, None));
        assert!(!e.suspect());
        reports.record_loss(0.15, now);
        reports.estimate_at(6900, now);
        assert_eq!(e.consume(&mut reports, now, true, |_| 10000), (Some(6900), Some(0.15)));
        assert!(e.suspect() && !e.failed());
        assert_eq!(e.consume(&mut reports, now, false, |_| 10000), (None, None));
        assert!(!e.failed());
    }

    #[test]
    fn main_needs_persistent_loss() {
        let start = Instant::now();
        // (segundos das janelas anteriores com perda, perda da última janela, fila cheia, cai)
        for (earlier, loss, full, failed) in [
            (&[][..], 0.45, false, false),
            (&[3, 4][..], 0.39, false, false),
            (&[2, 3, 4][..], 0.049, false, false),
            (&[2, 3, 4][..], 0.05, false, true),
            (&[0, 3, 4][..], 0.05, false, false),
            // Fila cheia em dois ciclos seguidos, sem perda: não basta.
            (&[][..], 0.0, true, false),
        ] {
            let mut e = Evidence::new(Main);
            e.observe(start, None, Some(0.0), full, 11_000);
            for &second in earlier {
                e.observe(start + Duration::from_secs(second), None, Some(0.3), false, 11_000);
            }
            let now = start + Duration::from_secs(14);
            let mut reports = Reports::default();
            reports.record_loss(loss, now - Duration::from_millis(400));
            // O REMB baixo da rampa inicial não conta como prova.
            for ms in [300, 200, 100] {
                reports.estimate_at(1_500, now - Duration::from_millis(ms));
            }
            e.consume(&mut reports, now, full, |_| 11_000);
            assert_eq!(e.failed(), failed, "antes={earlier:?}, perda={loss}, fila={full}");
        }
    }

    #[test]
    fn only_the_viewer_losses_lengthen_the_wait_for_main() {
        let start = Instant::now();
        #[derive(Debug)]
        enum Cause {
            Loss,
            Burst,
            Queue,
            QueueAndLoss,
            Shared,
            QueueAndShared,
        }
        for (cause, waits) in [
            (Cause::Loss, [30, 60, 120]),
            (Cause::QueueAndLoss, [30, 60, 120]),
            // Pico do próprio envio e fila local cheia não são culpa de quem assiste.
            (Cause::Burst, [30, 30, 30]),
            (Cause::Queue, [30, 30, 30]),
            // Nem a perda que todas as cópias do principal tiveram junto.
            (Cause::Shared, [30, 30, 30]),
            (Cause::QueueAndShared, [30, 30, 30]),
        ] {
            let mut e = Evidence::new(Main);
            let mut now = start;
            for wait in waits {
                let mut windows = 0;
                while !e.failed() {
                    now += Duration::from_secs(1);
                    windows += 1;
                    let (loss, full) = match cause {
                        Cause::Loss | Cause::Burst | Cause::Shared => (0.3, false),
                        Cause::Queue => (0.0, true),
                        Cause::QueueAndLoss | Cause::QueueAndShared => (0.3, true),
                    };
                    e.set_burst(matches!(cause, Cause::Burst));
                    e.observe(now, None, Some(loss), full, 11_000);
                    if matches!(cause, Cause::Shared | Cause::QueueAndShared) {
                        e.share_losses(now);
                    }
                }
                e.main_failed(now, Duration::from_secs(windows), 11_000);
                e.clear_samples(Light);
                for second in 1..=wait {
                    now += Duration::from_secs(1);
                    e.observe(now, Some(11_000), Some(0.0), false, 11_000);
                    assert_eq!(e.can_promote(now), second == wait, "{cause:?}, {second} s");
                }
                e.clear_samples(Main);
            }
        }
    }

    #[test]
    fn shared_loss_excuses_only_the_failure_that_needs_it() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // Só a última janela foi de todos; as outras passaram de 2 s e são dele.
        for (windows, wait) in [(4, 30), (5, 60)] {
            let mut e = Evidence::new(Main);
            // Uma queda anterior, só dele: a próxima que contar espera 60 s.
            for ms in 0..4 {
                e.observe(at(ms), None, Some(0.3), false, 11_000);
            }
            e.main_failed(at(3), Duration::from_secs(4), 11_000);
            e.clear_samples(Main);
            let mut now = at(40_000);
            for _ in 0..windows {
                now += Duration::from_millis(2_100);
                e.observe(now, None, Some(0.3), false, 11_000);
            }
            // O relatório de quem perdeu junto chegou um segundo depois.
            e.share_losses(now + Duration::from_secs(1));
            assert!(e.failed());
            assert_eq!(e.describe_failure(now).matches("em todas as cópias").count(), 1);
            e.main_failed(now, Duration::from_secs(4), 11_000);
            e.clear_samples(Light);
            for second in 1..=wait {
                now += Duration::from_secs(1);
                e.observe(now, Some(11_000), Some(0.0), false, 11_000);
                assert_eq!(e.can_promote(now), second == wait, "{windows} janelas, {second} s");
            }
        }
    }

    #[test]
    fn main_counts_lost_packets_from_receiver_reports() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        for (per_cycle, failed) in [(9, false), (10, true)] {
            let mut e = Evidence::new(Main);
            let mut reports = Reports::default();
            // O primeiro RR só marca a base do contador acumulado.
            reports.count_lost(7, 100, 1_000);
            for s in 1..=4u32 {
                let now = at(u64::from(s));
                reports.count_lost(7, 100 + per_cycle * s, 1_000 + 120 * s);
                reports.record_loss(0.08, now - Duration::from_millis(500));
                e.consume(&mut reports, now, false, |_| 11_000);
            }
            assert_eq!(e.failed(), failed, "{per_cycle} pacotes por ciclo");
            let reason = e.describe_failure(at(4));
            if failed {
                assert_eq!(
                    reason,
                    "perda em 4 janelas [-3500 ms 8.0%, 10 pacotes; -2500 ms 8.0%, 10 pacotes; \
                     -1500 ms 8.0%, 10 pacotes; -500 ms 8.0%, 10 pacotes]"
                );
            }
        }
    }

    #[test]
    fn main_queue_full_with_loss_shared_by_another_copy_keeps_main() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // Live naebm37fha, 447–448 s: um pico do encoder encheu a fila do celular
        // e o relay perdeu 64% no mesmo segundo.
        let mut e = Evidence::new(Main);
        e.observe(at(0), None, Some(0.109), true, 11_000);
        e.set_shared_loss(true);
        e.observe(at(1_000), None, None, true, 11_000);
        assert!(e.suspect() && !e.failed() && e.spared_by_shared_loss());
        // Perda só dele: os mesmos dois ciclos rebaixam.
        e.set_shared_loss(false);
        assert!(e.failed());
        // As regras fortes continuam valendo com perda simultânea.
        let mut e = Evidence::new(Main);
        e.set_shared_loss(true);
        for s in 0..4 {
            e.observe(at(s * 1_000), None, Some(0.3), false, 11_000);
        }
        assert!(e.failed());
        let mut e = Evidence::new(Main);
        e.set_shared_loss(true);
        for s in 0..4 {
            e.observe(at(s * 1_000), None, None, true, 11_000);
        }
        assert!(e.failed());
    }

    #[test]
    fn main_loss_during_a_send_burst_does_not_count_against_the_viewer() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let lose = |e: &mut Evidence, second, burst| {
            e.set_burst(burst);
            e.observe(at(second), None, Some(0.6), false, 11_000);
        };
        // Live de 22/12: a perda veio junto dos picos do próprio encoder.
        let mut e = Evidence::new(Main);
        for s in 0..5 {
            lose(&mut e, s, true);
        }
        assert!(!e.failed());
        // Quatro janelas fora de pico continuam bastando, com picos no meio.
        let mut e = Evidence::new(Main);
        for (s, burst) in [(0, false), (1, true), (2, false), (3, false)] {
            lose(&mut e, s, burst);
            assert!(!e.failed(), "segundo {s}");
        }
        lose(&mut e, 4, false);
        assert!(e.failed());
        // Perda sem trégua prejudica quem assiste, seja qual for a causa.
        let mut e = Evidence::new(Main);
        for s in 0..6 {
            assert!(!e.failed(), "segundo {s}");
            lose(&mut e, s, true);
        }
        assert!(e.failed());
        assert!(e.describe_failure(at(5)).contains("-5000 ms 60.0%, pico de envio"));
        // Espaçadas, as mesmas seis não cabem na janela.
        let mut e = Evidence::new(Main);
        for s in 0..6 {
            lose(&mut e, s * 3, true);
            assert!(!e.failed());
        }
    }

    #[test]
    fn main_queue_full_with_loss_from_a_burst_keeps_main() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        for burst in [false, true] {
            let mut e = Evidence::new(Main);
            e.set_burst(burst);
            e.observe(at(0), None, Some(0.3), false, 11_000);
            e.set_burst(false);
            e.observe(at(1), None, None, true, 11_000);
            e.observe(at(2), None, None, true, 11_000);
            assert_eq!(e.failed(), !burst);
            // Para comparar as cópias entre si, a perda no pico continua valendo.
            assert!(e.losing(&Reports::default(), at(2)));
        }
    }

    #[test]
    fn losing_counts_recent_and_pending_loss() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut e = Evidence::new(Main);
        let mut reports = Reports::default();
        e.observe(at(0), None, Some(0.04), false, 11_000);
        assert!(!e.losing(&reports, at(0)), "abaixo de 5%");
        e.observe(at(1_000), None, Some(0.05), false, 11_000);
        assert!(e.losing(&reports, at(3_000)));
        assert!(!e.losing(&reports, at(3_001)), "mais de 2 s atrás");
        // O relatório deste ciclo ainda não consumido também conta, se perdeu
        // pelo menos 10 pacotes, como na regra de queda.
        reports.record_loss(0.6, at(4_000));
        assert!(e.losing(&reports, at(4_500)), "sem contagem, vale a fração");
        reports.count_lost(1, 100, 1_000);
        reports.count_lost(1, 109, 1_020);
        assert!(!e.losing(&reports, at(4_500)), "9 pacotes");
        reports.count_lost(1, 110, 1_040);
        assert!(e.losing(&reports, at(4_500)), "10 pacotes");
        // Uma janela consumida com poucos pacotes não conta.
        let mut e = Evidence::new(Main);
        let mut reports = Reports::default();
        reports.count_lost(1, 100, 1_000);
        reports.record_loss(0.5, at(5_000));
        reports.count_lost(1, 102, 1_004);
        e.consume(&mut reports, at(5_000), false, |_| 11_000);
        assert!(!e.losing(&reports, at(5_500)));
    }

    #[test]
    fn main_queue_full_needs_repetition_or_real_loss() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        // Live de 19/12, 1458–1459 s: um IDR grande encheu a fila por dois ciclos
        // com 0% de perda e REMB de 14,9 Mbps.
        let mut e = Evidence::new(Main);
        e.observe(at(1), Some(14_865), Some(0.0), true, 11_000);
        e.observe(at(2), Some(14_865), Some(0.0), true, 11_000);
        assert!(e.suspect() && !e.failed());

        // Com uma janela de perda real, dois ciclos seguidos bastam.
        let mut e = Evidence::new(Main);
        e.observe(at(0), None, Some(0.3), false, 11_000);
        e.observe(at(1), None, None, true, 11_000);
        assert!(!e.failed());
        e.observe(at(2), None, None, true, 11_000);
        assert!(e.failed());
        assert_eq!(
            e.describe_failure(at(2)),
            "fila de envio cheia em 2 ciclos seguidos, com perda em 1 janelas [-2000 ms 30.0%]"
        );

        // Sem perda, a fila precisa encher em quatro ciclos dentro de 13 s.
        for (seconds, fails) in
            [([0, 4, 8, 12], true), ([0, 4, 8, 13], true), ([0, 5, 10, 15], false)]
        {
            let mut e = Evidence::new(Main);
            for (i, second) in seconds.into_iter().enumerate() {
                e.observe(at(second), None, Some(0.0), false, 11_000);
                e.observe(at(second) + Duration::from_millis(500), None, None, true, 11_000);
                assert_eq!(e.failed(), fails && i == 3, "{seconds:?}");
            }
            if fails {
                assert_eq!(
                    e.describe_failure(at(13)),
                    "fila de envio cheia em 4 ciclos dentro de 13 s"
                );
            }
        }

        // No leve, dois ciclos seguidos continuam pausando o envio.
        let mut e = Evidence::new(Light);
        e.observe(at(1), None, None, true, 1_500);
        e.observe(at(2), None, None, true, 1_500);
        assert!(e.light_failed());
    }

    #[test]
    fn priority_evidence_individual_signals() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        for (profile, boundary) in [(Light, 1050), (Main, 7000)] {
            for (estimate, loss, full, n) in [
                (Some(boundary - 1), None, false, 3),
                (None, Some(0.101), false, 3),
                // O principal pede quatro ciclos de fila cheia em 13 s, contando o de at(1).
                (None, None, true, if profile == Light { 2 } else { 3 }),
            ] {
                let mut e = Evidence::new(profile);
                e.observe(start, Some(boundary), Some(0.04), false, 10000);
                assert!(!e.suspect());
                e.observe(at(1), estimate, loss, full, 10000);
                assert!(e.suspect() && !e.failed());
                e.observe(at(2), Some(boundary), Some(0.04), false, 10000);
                assert!(!e.suspect());
                for s in 1..=n {
                    e.observe(at(2 + s), estimate, loss, full, 10000);
                    assert!(e.suspect());
                    // O REMB baixo sozinho não derruba nenhum perfil.
                    let failure = s == n && estimate.is_none();
                    assert_eq!(e.failed(), failure);
                    assert_eq!(e.light_failed(), failure && profile == Light);
                }
            }
        }
    }

    #[test]
    fn priority_light_loss_windows() {
        let mut e = Evidence::new(Light);
        let start = Instant::now();
        let mut reports = Reports::default();
        let mut tick = |s, losses: &[f32]| {
            let now = start + Duration::from_secs(s);
            for (i, &loss) in losses.iter().enumerate() {
                reports.record_loss(loss, now - Duration::from_millis((losses.len() - i) as u64));
            }
            e.consume(&mut reports, now, false, |_| 1500);
            (e.suspect(), e.failed())
        };
        assert_eq!(tick(1, &[0.11]), (true, false));
        assert_eq!(tick(2, &[0.27]), (true, false));
        assert_eq!(tick(3, &[0.10]), (false, false));
        assert_eq!(tick(4, &[0.30, 0.40, 0.50]), (true, false));
        assert_eq!(tick(5, &[]), (true, false));
        assert_eq!(tick(6, &[0.25]), (true, false));
        // A série anterior venceu. Só três novas leituras causam pausa.
        assert_eq!(tick(12, &[0.15]), (true, false));
        assert_eq!(tick(13, &[0.20]), (true, false));
        assert_eq!(tick(14, &[0.25]), (true, true));
    }

    #[test]
    fn priority_retry() {
        for (profile, delays) in [(Main, [5, 10, 20, 30, 30, 5]), (Light, [1, 2, 3, 5, 5, 1])] {
            let mut retry = Retry::default();
            let mut now = Instant::now();
            assert!(retry.ready(now));
            for (i, delay) in delays.into_iter().enumerate() {
                if i == 5 {
                    retry.recovered();
                }
                retry.failed(now, profile);
                now += Duration::from_secs(delay);
                assert!(!retry.ready(now - Duration::from_millis(1)));
                assert!(retry.ready(now), "{profile:?}, tentativa {i}");
            }
        }
    }

    #[test]
    fn priority_budget() {
        let cases = [
            ((2, 2, 15000, 32000, 0), (15000, 2000, 1)),
            ((3, 1, 10000, 32000, 0), (10000, 2000, 1)),
            ((2, 1, 20000, 32000, 0), (16000, 0, 0)),
            ((2, 1, 20000, 32000, 1500), (15250, 1500, 1)),
            ((4, 1, 20000, 32000, 0), (8000, 0, 0)),
            ((4, 1, 20000, 50000, 0), (12500, 0, 0)),
            ((3, 1, 16000, 50000, 0), (16000, 2000, 1)),
            ((4, 2, 20000, 50001, u32::MAX), (12000, 2000, 1)),
            ((0, 5, 20000, 32000, 0), (0, 2000, 5)),
            ((0, 0, 20000, 32000, 0), (0, 0, 0)),
            ((2, 2, 20000, 32001, u32::MAX), (15000, 2000, 1)),
            ((2, 1, 20000, 32000, 1499), (15250, 1500, 1)),
            ((2, 2, 14250, 32000, 0), (14250, 1750, 2)),
            ((2, 1, 20000, 2399, 0), (0, 2000, 1)),
            ((2, 1, 1200, 2400, 0), (1200, 0, 0)),
            ((1, 1, 1199, 32000, 0), (0, 2000, 1)),
            ((u32::MAX, u32::MAX, u32::MAX, 32000, 0), (0, 1523, 21)),
            ((u32::MAX, u32::MAX, u32::MAX, u32::MAX, 0), (0, 1515, 33)),
        ];
        for (args, expected) in cases.into_iter().chain(cases.into_iter().rev()) {
            let (main, light, cap, common, loan) = args;
            let a = allocate(BudgetInput { main, light, cap, common, loan });
            assert_eq!((a.main_kbps, a.light_kbps, a.light_slots), expected, "{args:?}");
        }
    }

    #[test]
    fn priority_budget_respects_balance_and_floors() {
        for main in 0..=32 {
            for light in 0..=32 {
                for common in [0, 1499, 1500, 8000, 32000, 50000] {
                    for loan in [0, 1500, 2000, u32::MAX] {
                        let a = allocate(BudgetInput { main, light, cap: 20000, common, loan });
                        assert!(a.main_kbps == 0 || (1200..=20000).contains(&a.main_kbps));
                        assert_eq!(
                            a.main_kbps > 0,
                            main > 0 && main * 1200 + loan.min(2000) <= common
                        );
                        assert!(a.light_slots <= light);
                        assert_eq!(a.light_slots == 0, a.light_kbps == 0);
                        assert!(a.light_kbps == 0 || (1500..=2000).contains(&a.light_kbps));
                        let used = main * a.main_kbps + a.light_slots * a.light_kbps;
                        assert!(used <= common);
                        assert!(a.light_slots == light || common - used < 1500);
                    }
                }
            }
        }
    }
}
