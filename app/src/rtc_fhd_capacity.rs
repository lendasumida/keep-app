//! Observação local de uma geração e de um par ICE. Live descarta o medidor
//! quando revoga a prova e só entrega respostas da rodada válida.
use serde::Deserialize;
use serde_json::Value;
use std::time::{Duration, Instant};

const LEASE: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Decision {
    Hold,
    #[default]
    Measure,
    TryMain,
    ReturnLight,
}

#[derive(Clone, Copy)]
pub(super) struct Sample<'a> {
    pub(super) remote: &'a Value,
    pub(super) sent: Instant,
    /// Taxa útil gerada. A reserva configurada pertence à contabilidade da sala.
    pub(super) main_kbps: u32,
    pub(super) main_since: Option<Instant>,
    pub(super) queue_bytes: Option<usize>,
}

// O receptor já calculou os deltas. Nunca subtrair relógios entre máquinas.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delta {
    ms: u32,
    video: u32,
    data: u32,
    loss: Option<u32>,
    audio_loss: Option<u32>,
    concealed: Option<u32>,
    rtt: Option<u32>,
    // Estimativa do RTP, não mede a entrega pelo canal de dados.
    #[serde(rename = "hint")]
    _rtp_hint: Option<u32>,
}

impl Delta {
    fn damaged(&self) -> bool {
        [self.loss, self.audio_loss, self.concealed].into_iter().flatten().any(|v| v > 0)
    }

    fn read(remote: &Value, partial: Option<Self>) -> Option<(Self, bool)> {
        remote.as_object()?;
        let mut d = Self::deserialize(remote).ok()?;
        if !(1..=1000).contains(&d.ms) {
            return None;
        }
        // Só a parcela nova pode renovar a espera. Não datar a perda
        // da anterior como se tivesse ocorrido no fim da soma.
        let damaged = d.damaged();
        // Dois ciclos de 499 e 501 ms formam uma janela completa. RTT e
        // estimativa são instantâneos; apenas os contadores são aditivos.
        if let Some(p) = partial.filter(|p| p.ms + d.ms <= 1000) {
            d.ms += p.ms;
            d.video = d.video.checked_add(p.video)?;
            d.data = d.data.checked_add(p.data)?;
            for (old, new) in [
                (p.loss, &mut d.loss),
                (p.audio_loss, &mut d.audio_loss),
                (p.concealed, &mut d.concealed),
            ] {
                *new = match (old, *new) {
                    (Some(a), Some(b)) => Some(a.checked_add(b)?),
                    (Some(n), None) | (None, Some(n)) if n > 0 => Some(n),
                    _ => None,
                };
            }
        }
        Some((d, damaged))
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Signal {
    #[default]
    Unknown,
    Light,
    Audio,
    VideoLoss,
    Queue,
    Rtt,
    Deficit,
    Stable,
}

#[derive(Default)]
pub(super) struct Capacity {
    latest: Option<Instant>,
    last_light_damage: Option<Instant>,
    sent: Option<Instant>,
    partial: Option<(Instant, Delta)>,
    last: Option<Delta>,
    queue_bytes: Option<usize>,
    queue_up: bool,
    rtt_up: bool,
    #[cfg(test)]
    min_rtt: Option<u32>,
    main_active: bool,
    signal: Signal,
    repeated: bool,
}

fn fresh(sent: Instant, now: Instant) -> bool {
    now.checked_duration_since(sent).is_some_and(|age| age < LEASE)
}

impl Capacity {
    // Uma suspensão no mesmo par apaga a medição, sem adiantar uma
    // sonda que deveria esperar a recuperação do leve.
    pub(super) fn suspend(&mut self) {
        *self = Self { last_light_damage: self.last_light_damage, ..Self::default() };
    }

    pub(super) fn observe(&mut self, sample: Sample<'_>, now: Instant) -> Decision {
        let Sample { remote, sent, main_kbps, main_since, queue_bytes } = sample;
        let main_active = main_since.is_some();
        if !fresh(sent, now) || self.latest.is_some_and(|old| sent <= old) {
            return self.decision(now);
        }
        let partial = self
            .partial
            .take()
            .filter(|(at, _)| fresh(*at, now) && self.main_active == main_active);
        if self.sent.is_none_or(|old| !fresh(old, now)) || self.main_active != main_active {
            *self = Self {
                main_active,
                last_light_damage: if main_active { None } else { self.last_light_damage },
                ..Self::default()
            };
        }
        let start = partial.as_ref().map_or(sent, |p| p.0);
        let Some((d, damaged)) = Delta::read(remote, partial.map(|p| p.1)) else {
            *self = Self {
                latest: Some(sent),
                last_light_damage: self.last_light_damage,
                ..Self::default()
            };
            return Decision::Measure;
        };
        if !main_active && damaged {
            self.last_light_damage = Some(sent);
        }
        self.latest = Some(sent);
        if d.ms < 500 {
            self.partial = Some((start, d));
            return self.decision(now);
        }

        let queue_up = queue_bytes.zip(self.queue_bytes).is_some_and(|(a, b)| a > b);
        let last_rtt = self.last.as_ref().and_then(|d| d.rtt);
        let rtt_up = d.rtt.zip(last_rtt).is_some_and(|(a, b)| a > b);
        let deficit = u64::from(d.data) * 8 * 100 < u64::from(main_kbps) * u64::from(d.ms) * 95;
        // O primeiro delta pode incluir a fase em que só havia RTP. Medir
        // a idade no envio do desafio, sem somar o tempo da resposta e sem
        // comparar relógios das duas pontas. Vale também para deltas somados.
        let startup = main_since.is_some_and(|since| {
            sent.saturating_duration_since(since) < Duration::from_millis(u64::from(d.ms))
        });
        // Perdas simultâneas não interrompem a contagem de janelas
        // completas com entrega insuficiente.
        let signal = if main_active && !startup && deficit {
            Signal::Deficit
        } else if d.audio_loss.unwrap_or(0) > 0 || d.concealed.unwrap_or(0) > 0 {
            Signal::Audio
        } else if d.loss.unwrap_or(0) > 0 {
            Signal::VideoLoss
        } else if !main_active && queue_up && self.queue_up {
            Signal::Queue
        } else if !main_active && rtt_up && self.rtt_up {
            Signal::Rtt
        } else if !main_active && d.data == 0 {
            if d.video > 0 { Signal::Light } else { Signal::Unknown }
        } else if main_kbps == 0 || startup {
            Signal::Unknown
        } else if deficit {
            Signal::Deficit
        } else {
            Signal::Stable
        };
        #[cfg(test)]
        if let Some(rtt) = d.rtt {
            self.min_rtt = Some(self.min_rtt.unwrap_or(rtt).min(rtt));
        }
        self.sent = Some(sent);
        self.last = Some(d);
        self.queue_bytes = queue_bytes;
        self.queue_up = queue_up;
        self.rtt_up = rtt_up;
        self.repeated = self.signal == signal;
        self.signal = signal;
        self.decision(now)
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn useful_light(&self, now: Instant) -> Option<u32> {
        self.sent.filter(|&at| fresh(at, now) && self.signal == Signal::Light)?;
        let d = self.last.as_ref()?;
        u32::try_from(u64::from(d.video) * 8 / u64::from(d.ms)).ok()
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn ready_after_repair(&self, now: Instant, nack: Option<Instant>) -> bool {
        // packetsLost pode voltar a zero depois de um reparo. Enquanto o
        // dano ainda for recente, esperar um segundo sem NACK do vídeo.
        // Reordenação com reparos bem-sucedidos por si só não veta a sonda.
        let recent =
            |at: Instant, seconds| now.saturating_duration_since(at) < Duration::from_secs(seconds);
        self.can_start_probe(now)
            && !(self.last_light_damage.is_some_and(|at| recent(at, 10))
                && nack.is_some_and(|at| recent(at, 1)))
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn can_start_probe(&self, now: Instant) -> bool {
        // Quatro períodos de rota sem novo dano ao leve. Corre em paralelo
        // ao recuo e não serve como prova, permissão ou resultado de sonda.
        self.last_light_damage
            .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(2))
    }

    #[cfg(any(test, feature = "capacity-probe"))]
    pub(super) fn healthy_light(&self, now: Instant) -> bool {
        self.signal == Signal::Light
            && self.partial.as_ref().is_none_or(|(_, d)| {
                d.loss == Some(0) && d.audio_loss == Some(0) && d.concealed == Some(0)
            })
            && self.sent.is_some_and(|at| fresh(at, now))
            && self.last.as_ref().is_some_and(|d| {
                d.loss == Some(0) && d.audio_loss == Some(0) && d.concealed == Some(0)
            })
    }

    #[cfg(any(test, feature = "standby"))]
    pub(super) fn long_light(&self, now: Instant) -> bool {
        !self.main_active
            && self.healthy_light(now)
            && self.last.as_ref().and_then(|d| d.rtt).is_some_and(|rtt| rtt >= 45)
    }

    #[cfg(any(test, feature = "standby"))]
    pub(super) fn standby_pressure(&self, now: Instant) -> bool {
        self.sent.is_some_and(|at| fresh(at, now)) && self.last.as_ref().is_some_and(Delta::damaged)
            || self.partial.as_ref().is_some_and(|(at, d)| fresh(*at, now) && d.damaged())
    }

    // A autorização é sempre feita em Live. Aqui só decidimos se vale
    // manter o vídeo leve redundante depois de observar a carga combinada.
    #[cfg(any(test, feature = "standby"))]
    pub(super) fn healthy_standby(&self, now: Instant) -> bool {
        self.main_active
            && self.sent.is_some_and(|at| fresh(at, now))
            && self.decision(now) != Decision::ReturnLight
            && self.last.as_ref().is_some_and(|d| {
                d.video > 0
                    && d.data > 0
                    && d.rtt.is_some()
                    && d.loss == Some(0)
                    && d.audio_loss == Some(0)
                    && d.concealed == Some(0)
            })
            && self.partial.as_ref().is_none_or(|(_, d)| {
                d.loss == Some(0) && d.audio_loss == Some(0) && d.concealed == Some(0)
            })
    }

    pub(super) fn decision(&self, now: Instant) -> Decision {
        // A taxa exige uma janela completa. Uma perda positiva no leve já
        // basta para suspender a sondagem, inclusive num ciclo de 499 ms.
        if !self.main_active
            && self.partial.as_ref().is_some_and(|(at, d)| fresh(*at, now) && d.damaged())
        {
            return Decision::Hold;
        }
        if self.sent.is_none_or(|sent| !fresh(sent, now)) {
            return Decision::Measure;
        }
        match self.signal {
            Signal::Unknown | Signal::Light => Decision::Measure,
            Signal::Stable if self.main_active && self.repeated => Decision::TryMain,
            Signal::Stable => Decision::Measure,
            Signal::Deficit if !self.repeated => Decision::Measure,
            _ if !self.main_active => Decision::Hold,
            _ if self.repeated => Decision::ReturnLight,
            _ => Decision::Measure,
        }
    }

    #[cfg(test)]
    pub(super) fn snapshot(&self, now: Instant) -> Value {
        let decision = self.decision(now);
        let blocked = match decision {
            Decision::Measure => Some("insufficient"),
            Decision::TryMain => None,
            _ => Some(match self.signal {
                Signal::Audio => "audio",
                Signal::VideoLoss => "video_loss",
                Signal::Queue => "queue",
                Signal::Rtt => "rtt",
                _ => "bandwidth",
            }),
        };
        let d = self.last.as_ref().filter(|_| self.sent.is_some_and(|s| fresh(s, now)));
        serde_json::json!({
            "decision":format!("{decision:?}"), "blockedBy":blocked,
            "lightKbps":d.map(|d| u64::from(d.video) * 8 / u64::from(d.ms)),
            "dataKbps":d.map(|d| u64::from(d.data) * 8 / u64::from(d.ms)),
            "hintKbps":d.and_then(|d| d._rtp_hint), "rttMs":d.and_then(|d| d.rtt),
            "videoLoss":d.and_then(|d| d.loss), "audioLoss":d.and_then(|d| d.audio_loss),
            "concealed":d.and_then(|d| d.concealed),
            "minRttMs":d.and(self.min_rtt), "queueBytes":d.and(self.queue_bytes),
        })
    }
}

#[cfg(any(test, feature = "capacity-probe"))]
pub(super) const PROBE_HEADER: usize = 16;
#[cfg(any(test, feature = "capacity-probe"))]
pub(super) const MAX_WIRE: usize = 4 * 1024 * 1024;

// Apenas a aritmética da sonda. Não cria canal, não reserva banda, não
// autoriza envio. Cada degrau de 100 ms exige resposta saudável antes do próximo.
#[cfg(any(test, feature = "capacity-probe"))]
pub(super) struct ProbePlan {
    pub(super) full: bool,
    pub(super) target_kbps: u32,
    pub(super) extra_kbps: u32,
    pub(super) steps: Vec<u32>,
    pub(super) total_bytes: u64,
}

#[cfg(any(test, feature = "capacity-probe"))]
#[derive(Clone, Copy)]
pub(super) struct Window {
    pub(super) ms: u32,
    pub(super) video: u32,
    pub(super) probe: u32,
    pub(super) queue_grew: bool,
}

#[cfg(any(test, feature = "capacity-probe"))]
impl ProbePlan {
    pub(super) fn wire_bytes(&self) -> u64 {
        let packets = self.steps.len() * 20 + if self.full { 400 } else { 0 };
        self.total_bytes + (packets * PROBE_HEADER) as u64
    }

    pub(super) fn new(main_kbps: u32, light_kbps: u32, spare_kbps: u32) -> Option<Self> {
        let target_kbps = main_kbps.checked_add(main_kbps.div_ceil(4))?;
        Self::full_target(target_kbps, light_kbps, spare_kbps)
    }

    fn full_target(target_kbps: u32, light_kbps: u32, spare_kbps: u32) -> Option<Self> {
        let extra_kbps = target_kbps.checked_sub(light_kbps)?;
        if extra_kbps == 0 || extra_kbps > spare_kbps {
            return None;
        }
        let mut total_bytes = u64::from(extra_kbps) * 2000 / 8;
        let mut steps = Vec::new();
        let mut next = 500;
        loop {
            let rate = extra_kbps.min(next);
            steps.push(rate);
            total_bytes += (u64::from(rate) * 100).div_ceil(8);
            if total_bytes > MAX_WIRE as u64 || steps.len() * 500 + 2000 > 6000 {
                return None;
            }
            if rate == extra_kbps {
                break;
            }
            next *= 2;
        }
        Some(Self { full: true, target_kbps, extra_kbps, steps, total_bytes })
    }

    // Os dois segundos de confirmação têm tolerância de 5%. Para manter
    // também o RTP, o piso comprovado deve cobrir o vídeo combinado.
    #[cfg(any(test, feature = "standby"))]
    pub(super) fn with_standby(main: u32, light: u32, spare: u32, ceiling: u32) -> Option<Self> {
        let ordinary = Self::for_path(main, light, spare)?;
        let target =
            u32::try_from((u64::from(main.checked_add(ceiling)?) * 20).div_ceil(19)).ok()?;
        if !ordinary.full || ordinary.target_kbps >= target {
            return Some(ordinary);
        }
        Some(
            Self::full_target(target, light, spare)
                .and_then(|plan| plan.screen_light(light))
                .unwrap_or(ordinary),
        )
    }

    fn screen_light(mut self, light: u32) -> Option<Self> {
        let mid = 4500u32.saturating_sub(light).clamp(2500, 4000);
        // Observar o efeito de um pequeno excesso antes de dobrar a sonda.
        if mid < 4000
            && let Some(index) = self.steps.iter().position(|&rate| rate > mid)
        {
            self.steps.insert(index, mid);
            self.total_bytes += (u64::from(mid) * 100).div_ceil(8);
        }
        (self.wire_bytes() <= MAX_WIRE as u64 && self.steps.len() * 500 + 2000 <= 6000)
            .then_some(self)
    }

    // Não abandonar toda a triagem se uma prova de dois segundos
    // excederia a reserva disponível ou o teto de 4 MiB do experimento.
    pub(super) fn for_path(main: u32, light: u32, spare: u32) -> Option<Self> {
        let mid = 4500u32.saturating_sub(light).clamp(2500, 4000);
        if let Some(plan) = Self::new(main, light, spare).and_then(|p| p.screen_light(light)) {
            return Some(plan);
        }
        let target_kbps = main.checked_add(main.div_ceil(4))?;
        // Uma confirmação longa pode exceder o teto. Ainda exercitar, sob
        // o mesmo saldo e vigia de pressão, a oferta de um quadro normal.
        // Não chamar a triagem de confirmação ou saltar direto para a taxa.
        let extra_kbps = target_kbps.checked_sub(light)?.min(spare).min(main).min(20_000);
        if extra_kbps < 500 {
            return None;
        }
        let mut steps = vec![500];
        while let Some(&last) = steps.last().filter(|&&rate| rate < extra_kbps) {
            // A triagem parcial tem de observar o mesmo patamar intermediário
            // da confirmação. De ~3 Mbps, saltar para ~6 Mbps pode derrubar
            // o primeiro quadro leve antes de a sonda observar a perda.
            let ceiling = if last < mid {
                mid
            } else if last < 4000 {
                4000
            } else {
                u32::MAX
            };
            steps.push((last * 2).min(extra_kbps).min(ceiling));
        }
        let total_bytes = Self::ramp_bytes(&steps);
        Some(Self { full: false, target_kbps, extra_kbps, steps, total_bytes })
    }

    fn ramp_bytes(steps: &[u32]) -> u64 {
        steps.iter().map(|&rate| (u64::from(rate) * 100).div_ceil(8)).sum()
    }

    // Se a confirmação não cabe, preservar o degrau intermediário e
    // observar a pressão sobre o leve antes de liberar a sala. A primeira
    // triagem nunca aprova uma subida. A segunda ainda explora a taxa toda.
    pub(super) fn limit_first_screen(&mut self, unknowns: u8) {
        if self.full || unknowns != 0 || self.extra_kbps <= 4000 {
            return;
        }
        self.steps.retain(|&rate| rate <= 4000);
        self.extra_kbps = self.steps.last().copied().unwrap_or_default();
        self.total_bytes = Self::ramp_bytes(&self.steps);
    }

    // A sessão entrega janelas não sobrepostas da mesma tentativa, já
    // correlacionadas. A duração cobre inclusive o silêncio entre rajadas.
    pub(super) fn confirm(&self, windows: &[Window]) -> Decision {
        let max_probe = u64::from(self.extra_kbps) * 1000 / 8;
        if !self.full
            || windows.len() != 2
            || windows.iter().any(|w| w.ms != 1000 || u64::from(w.probe) > max_probe)
        {
            return Decision::Measure;
        }
        if windows.iter().any(|w| {
            let bytes = u64::from(w.video) + u64::from(w.probe);
            w.queue_grew || bytes * 8 * 100 < u64::from(self.target_kbps) * 1000 * 95
        }) {
            return Decision::Hold;
        }
        Decision::TryMain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Decision::*;
    use serde_json::json;

    const TICK: Duration = Duration::from_millis(500);

    fn sample(remote: &Value, sent: Instant) -> Sample<'_> {
        Sample { remote, sent, main_kbps: 12_000, main_since: None, queue_bytes: None }
    }

    #[test]
    fn fhd_capacity_standby_checks_both_copies_and_never_uses_a_stale_rtt() {
        let start = Instant::now();
        let mut meter = Capacity::default();
        let mut d = json!({"ms":500,"video":125000,"data":0,"loss":0,
            "audioLoss":0,"concealed":0,"rtt":104});
        meter.observe(sample(&d, start), start);
        assert!(meter.long_light(start));
        assert!(!meter.long_light(start + LEASE));
        assert!(!meter.healthy_standby(start));
        d["rtt"] = json!(8);
        let mut now = start + TICK;
        meter.observe(sample(&d, now), now);
        assert!(!meter.long_light(now));
        d["rtt"] = json!(101);
        d["data"] = json!(750000);
        now += TICK;
        meter.observe(Sample { main_since: Some(start), ..sample(&d, now) }, now);
        assert!(meter.healthy_standby(now));
        assert!(!meter.healthy_standby(now + LEASE));
        assert!(!meter.long_light(now));
        for (key, value) in [
            ("video", json!(0)),
            ("data", json!(0)),
            ("loss", json!(1)),
            ("audioLoss", json!(1)),
            ("concealed", json!(1)),
            ("rtt", Value::Null),
        ] {
            let mut bad = d.clone();
            bad[key] = value;
            now += TICK;
            meter.observe(Sample { main_since: Some(start), ..sample(&bad, now) }, now);
            assert!(!meter.healthy_standby(now), "{key}");
            assert_eq!(
                meter.standby_pressure(now),
                matches!(key, "loss" | "audioLoss" | "concealed")
            );
        }
    }

    #[test]
    fn fhd_capacity_startup_is_not_a_full_interval_of_main_data() {
        let start = Instant::now();
        let mut meter = Capacity::default();
        // 184 ms do primeiro intervalo de medição ainda eram só RTP.
        for (elapsed, ms, kbps, expected) in [
            (309, 493, 15_000, Measure),
            (802, 493, 18_806, Measure),
            (1322, 520, 18_625, Measure),
            (1822, 500, 18_625, ReturnLight),
        ] {
            let at = start + Duration::from_millis(elapsed);
            let d = json!({"ms": ms, "video": 90_000, "data": ms * kbps / 8, "rtt": 127,
                "loss":0, "audioLoss":0, "concealed":0});
            let row = Sample { main_kbps: 20_000, main_since: Some(start), ..sample(&d, at) };
            // O segundo retorno já tem idade aparente superior aos 986 ms
            // medidos. O tempo de volta não é tempo de vídeo transmitido.
            let received = at + Duration::from_millis(225);
            assert_eq!(meter.observe(row, received), expected, "{elapsed}");
            if elapsed >= 802 {
                assert_eq!(meter.healthy_standby(received), expected != ReturnLight);
            }
        }
        // Não há carência para perda, ocultação ou falta de dados.
        for field in ["audioLoss", "concealed", "loss"] {
            for ms in [490, 500] {
                let mut meter = Capacity::default();
                let mut d = json!({"ms":ms,"video":92000,"data":110000,"rtt":127,
                    "loss":0,"audioLoss":0,"concealed":0});
                d[field] = json!(1);
                let row = Sample { main_since: Some(start), ..sample(&d, start) };
                meter.observe(row, start);
                assert!(meter.standby_pressure(start), "{field}");
                assert!(!meter.healthy_standby(start));
            }
        }
    }

    #[test]
    fn fhd_capacity_light_is_only_a_lower_bound() {
        for hint in [None, Some(3500), Some(40_000)] {
            let mut meter = Capacity::default();
            let mut now = Instant::now();
            let mut light = json!({"ms":500,"video":125000,"data":0});
            if let Some(kbps) = hint {
                light["hint"] = json!(kbps);
            }
            for _ in 0..4 {
                assert_eq!(meter.observe(sample(&light, now), now), Measure);
                assert_eq!(meter.snapshot(now)["blockedBy"], "insufficient");
                now += TICK;
            }
        }
    }

    #[test]
    fn fhd_capacity_missing_stats_is_unknown() {
        let now = Instant::now();
        for unknown in [
            Value::Null,
            json!({}),
            json!([500, 125000, 0, 1, 0, 0, 100, 3500]),
            json!({"ms":500,"data":750000}),
            json!({"ms":500,"video":0}),
            json!({"ms":0,"video":0,"data":750000}),
            json!({"ms":1001,"video":0,"data":1500000}),
            json!({"ms":500,"video":-1,"data":750000}),
            json!({"ms":500,"video":0,"data":1.5}),
            json!({"ms":500,"video":0,"data":u64::MAX}),
        ] {
            let mut meter = Capacity::default();
            let failed = json!({"ms":500,"video":125000,"data":0,"audioLoss":1});
            assert_eq!(meter.observe(sample(&failed, now), now), Hold);
            let at = now + TICK;
            assert_eq!(meter.observe(sample(&unknown, at), at), Measure);
            assert_eq!(meter.snapshot(at)["blockedBy"], "insufficient");
        }
    }

    #[test]
    fn fhd_capacity_deficit_uses_data_only_and_distinguishes_preparation_from_playback() {
        for rtt in [60, 100] {
            let delta = json!({"ms":500,"video":750000,"data":218750,"rtt":rtt,"hint":40000});
            for (main_active, expected) in [(false, Hold), (true, ReturnLight)] {
                let mut meter = Capacity::default();
                let mut at = Instant::now();
                for want in [Measure, expected, expected] {
                    let row = Sample {
                        main_since: main_active.then_some(at - LEASE),
                        ..sample(&delta, at)
                    };
                    assert_eq!(meter.observe(row, at), want);
                    at += TICK;
                }
                assert_eq!(meter.snapshot(at)["blockedBy"], "bandwidth");
            }
        }
    }

    #[test]
    fn fhd_capacity_jitter_accumulates_short_intervals_without_extending_a_decision() {
        let mut meter = Capacity::default();
        let at = Instant::now();
        let short = json!({"ms":499,"video":124750,"data":218312,"rtt":60,"loss":0});
        let rest = json!({"ms":501,"video":125250,"data":219188,"rtt":61,"loss":0});
        let mut tick = at;
        for (d, want) in [(&short, Measure), (&rest, Measure), (&short, Measure), (&rest, Hold)] {
            let row = sample(d, tick);
            assert_eq!(meter.observe(row, tick), want);
            assert_eq!(meter.observe(row, tick), want);
            tick += TICK;
        }
        let report = meter.snapshot(tick);
        assert_eq!(report["dataKbps"], 3500);
        assert_eq!(report["lightKbps"], 2000);
        assert_eq!(report["rttMs"], 61);
        assert_eq!(meter.observe(sample(&short, tick), tick), Hold);
        assert_eq!(meter.decision(tick + TICK * 2), Measure);
    }

    #[test]
    fn fhd_capacity_short_deltas_cannot_bridge_gaps_or_hide_losses() {
        let mut meter = Capacity::default();
        let start = Instant::now();
        let short = json!({"ms":490,"video":125000,"data":0,"audioLoss":1});
        let tail = json!({"ms":490,"video":125000,"data":0,"audioLoss":0});
        assert_eq!(meter.observe(sample(&short, start), start), Hold);
        assert_eq!(meter.snapshot(start)["lightKbps"], Value::Null);
        let end = start + TICK;
        assert_eq!(meter.observe(sample(&tail, end), end), Hold);
        for (gap, delta) in [(TICK, json!({"ms":511,"video":125000,"data":0})), (TICK * 3, tail)] {
            meter = Capacity::default();
            assert_eq!(meter.observe(sample(&short, start), start), Hold);
            assert_eq!(meter.snapshot(start)["lightKbps"], Value::Null);
            let end = start + gap;
            assert_eq!(meter.observe(sample(&delta, end), end), Measure);
        }
        // O primeiro delta vence antes de se completarem os 500 ms úteis.
        meter = Capacity::default();
        for n in 0..5 {
            let now = start + TICK * n;
            let tiny = json!({"ms":100,"video":25000,"data":0,"loss":u32::from(n == 0)});
            // A perda positiva impede sondar de imediato. Os 100 ms ainda
            // não bastam para medir a taxa e a proteção expira com a prova.
            assert_eq!(meter.observe(sample(&tiny, now), now), if n < 3 { Hold } else { Measure });
        }
        assert_eq!(meter.snapshot(start + TICK * 4)["lightKbps"], Value::Null);
    }

    #[test]
    fn fhd_capacity_steady_main_does_not_need_entry_headroom() {
        for rtt in [None, Some(60), Some(100)] {
            let mut meter = Capacity::default();
            let mut at = Instant::now();
            let delta = json!({"ms":500,"video":0,"data":750000,"rtt":rtt,"hint":3500});
            for want in [Measure, TryMain, TryMain] {
                let row = Sample { main_since: Some(at - LEASE), ..sample(&delta, at) };
                assert_eq!(meter.observe(row, at), want);
                at += TICK;
            }
            assert_eq!(meter.snapshot(at)["blockedBy"], Value::Null);
        }
    }

    #[test]
    fn fhd_capacity_a_valid_zero_is_not_a_missing_sample() {
        let mut meter = Capacity::default();
        let mut at = Instant::now();
        let zero = json!({"ms":1000,"video":0,"data":0});
        let loss = json!({"ms":1000,"video":0,"data":0,"loss":1,"audioLoss":2,"concealed":1920});
        for (delta, want) in [(&zero, Measure), (&loss, ReturnLight)] {
            let row = Sample { main_since: Some(at - LEASE), ..sample(delta, at) };
            assert_eq!(meter.observe(row, at), want);
            at += TICK * 2;
        }
        let report = meter.snapshot(at);
        assert_eq!(report["videoLoss"], 1);
        assert_eq!(report["audioLoss"], 2);
        assert_eq!(report["concealed"], 1920);
        assert_eq!(report["dataKbps"], 0);
        assert_eq!(meter.observe(sample(&Value::Null, at), at), Measure);
        assert_eq!(meter.snapshot(at)["dataKbps"], Value::Null);
    }

    #[test]
    fn fhd_capacity_new_losses_protect_light_but_do_not_immediately_drop_main() {
        for (field, reason) in
            [("loss", "video_loss"), ("audioLoss", "audio"), ("concealed", "audio")]
        {
            let mut meter = Capacity::default();
            let mut at = Instant::now();
            let mut bad = json!({"ms":500,"video":125000,"data":750000});
            bad[field] = json!(1);
            assert_eq!(meter.observe(sample(&bad, at), at), Hold);
            assert_eq!(meter.snapshot(at)["blockedBy"], reason);
            for want in [Measure, ReturnLight] {
                at += TICK;
                let row = Sample { main_since: Some(at - LEASE), ..sample(&bad, at) };
                assert_eq!(meter.observe(row, at), want);
            }
        }
    }

    #[test]
    fn fhd_capacity_expiry_is_strict_and_duplicate_samples_cannot_extend_it() {
        let mut meter = Capacity::default();
        let sent = Instant::now();
        let bad = json!({"ms":500,"video":125000,"data":0,"loss":1});
        let row = sample(&bad, sent);
        let end = sent + TICK * 3;
        assert_eq!(meter.observe(row, sent + TICK), Hold);
        assert_eq!(meter.observe(sample(&Value::Null, sent), sent + TICK * 2), Hold);
        assert_eq!(meter.decision(end - Duration::from_millis(1)), Hold);
        assert_eq!(meter.decision(end), Measure);
        assert_eq!(meter.snapshot(end)["blockedBy"], "insufficient");
        assert_eq!(meter.observe(row, end), Measure);
        assert_eq!(Capacity::default().observe(row, end), Measure);
        assert_eq!(Capacity::default().observe(sample(&bad, end), sent), Measure);
    }

    #[test]
    fn fhd_capacity_discontinuity_discards_old_pair_and_sparse_evidence() {
        let mut meter = Capacity::default();
        let at = Instant::now();
        let low = json!({"ms":500,"video":0,"data":218750});
        assert_eq!(meter.observe(sample(&low, at), at), Measure);
        assert_eq!(meter.observe(sample(&low, at), at + TICK), Measure);
        let after = at + TICK * 3;
        assert_eq!(meter.observe(sample(&low, after), after), Measure);
        let next = after + TICK;
        assert_eq!(meter.observe(sample(&low, next), next), Hold);
        meter = Capacity::default();
        assert_eq!(meter.decision(next), Measure);
        assert_eq!(meter.observe(sample(&low, next), next), Measure);
    }

    #[test]
    fn fhd_capacity_defer_probes_only_while_repairing_recent_damage() {
        let mut meter = Capacity::default();
        let t = Instant::now();
        let damaged = json!({"ms":500,"video":125000,"data":0,"loss":0,"audioLoss":1});
        let ms = |n| t + Duration::from_millis(n);
        // Um NACK recuperado sozinho não indica dano nem prende o espectador.
        assert!(meter.ready_after_repair(t, Some(t)));
        meter.observe(sample(&damaged, t), t);
        assert!(!meter.ready_after_repair(ms(1999), None));
        assert!(meter.ready_after_repair(ms(2000), None));
        assert!(!meter.ready_after_repair(ms(2000), Some(ms(1900))));
        assert!(!meter.ready_after_repair(ms(2899), Some(ms(1900))));
        assert!(meter.ready_after_repair(ms(2900), Some(ms(1900))));
        assert!(!meter.ready_after_repair(ms(9999), Some(ms(9998))));
        assert!(meter.ready_after_repair(ms(10000), Some(ms(9999))));
        meter.observe(sample(&damaged, ms(10000)), ms(10000));
        assert!(!meter.ready_after_repair(ms(12000), Some(ms(11999))));
    }

    #[test]
    fn fhd_capacity_probes_wait_after_damage_to_light_only() {
        let t = Instant::now();
        let quiet = t + TICK * 4;
        let clean = json!({"ms":500,"video":125000,"data":0,"loss":0,"audioLoss":0,"concealed":0});
        for counter in ["loss", "audioLoss", "concealed"] {
            let mut damaged = clean.clone();
            damaged[counter] = json!(1);
            let mut meter = Capacity::default();
            assert!(meter.can_start_probe(t));
            assert_eq!(meter.observe(sample(&damaged, t), t + TICK), Hold);
            assert!(!meter.can_start_probe(t + TICK));
            let at = t + TICK * 2;
            assert_eq!(meter.observe(sample(&clean, at), at), Measure);
            assert!(meter.healthy_light(at));
            assert!(!meter.can_start_probe(quiet - Duration::from_millis(1)));
            assert!(meter.can_start_probe(quiet));
            let mut active = Capacity::default();
            active.observe(Sample { main_since: Some(t), ..sample(&damaged, t) }, t);
            assert!(active.can_start_probe(t));
        }
    }

    #[test]
    fn fhd_capacity_partial_damage_wait_survives_missing_data_and_counts_just_once() {
        let t = Instant::now();
        let bad = json!({"ms":499,"video":125000,"data":0,"audioLoss":1});
        let good = json!({"ms":501,"video":125000,"data":0,"audioLoss":0});
        for follow_up in [&good, &Value::Null] {
            let mut meter = Capacity::default();
            meter.observe(sample(&bad, t), t);
            assert!(!meter.can_start_probe(t));
            meter.observe(sample(follow_up, t + TICK), t + TICK);
            meter.observe(sample(&good, t + TICK * 2), t + TICK * 2);
            assert!(!meter.can_start_probe(t + TICK * 3));
            meter.observe(sample(&bad, t + TICK), t + TICK * 3);
            assert!(meter.can_start_probe(t + TICK * 4));
        }
    }

    #[test]
    fn fhd_capacity_only_a_new_valid_loss_can_restart_the_quiet_interval() {
        let t = Instant::now();
        let bad = json!({"ms":500,"video":125000,"data":0,"concealed":10});
        let mut meter = Capacity::default();
        meter.observe(sample(&bad, t), t);
        meter.observe(sample(&bad, t + TICK), t + TICK);
        assert!(!meter.can_start_probe(t + TICK * 4));
        let invalid = json!({"ms":1001,"video":125000,"data":0,"concealed":10});
        meter.observe(sample(&invalid, t + TICK * 4), t + TICK * 4);
        assert!(!meter.can_start_probe(t + TICK * 4));
        assert!(meter.can_start_probe(t + TICK * 5));
        meter.observe(sample(&bad, t + TICK * 5), t + TICK * 5 + LEASE);
        assert!(meter.can_start_probe(t + TICK * 5 + LEASE));
    }

    #[test]
    fn fhd_capacity_queue_and_rtt_growth_are_tracked_independently() {
        for reason in ["queue", "rtt"] {
            let mut meter = Capacity::default();
            let mut at = Instant::now();
            for (n, want) in [Measure, Measure, Hold, Measure].into_iter().enumerate() {
                let growth = n.min(2);
                let rtt = if reason == "rtt" { 60 + 20 * growth } else { 100 };
                let queue_bytes = (reason == "queue").then_some(growth * 65536);
                let light = json!({"ms":500,"video":125000,"data":0,"rtt":rtt});
                let row = Sample { queue_bytes, ..sample(&light, at) };
                assert_eq!(meter.observe(row, at), want);
                if want == Hold {
                    assert_eq!(meter.snapshot(at)["blockedBy"], reason);
                    assert!(meter.can_start_probe(at));
                }
                at += TICK;
            }
        }
    }

    #[test]
    fn fhd_capacity_snapshot_separates_rates_and_does_not_keep_expired_rtt() {
        let mut meter = Capacity::default();
        let at = Instant::now();
        let first = json!({"ms":500,"video":125000,"data":0,"rtt":60});
        meter.observe(sample(&first, at), at);
        let now = at + TICK;
        let next = json!({"ms":500,"video":125000,"data":50000,"rtt":100,"hint":3500});
        meter.observe(Sample { queue_bytes: Some(2048), ..sample(&next, now) }, now);
        let report = meter.snapshot(now);
        assert_eq!(report["lightKbps"], 2000);
        assert_eq!(report["dataKbps"], 800);
        assert_eq!(report["hintKbps"], 3500);
        assert_eq!(report["rttMs"], 100);
        assert_eq!(report["minRttMs"], 60);
        assert_eq!(report["queueBytes"], 2048);
        assert_eq!(report["decision"], "Measure");
        let stale = meter.snapshot(now + TICK * 3);
        assert_eq!(stale["minRttMs"], Value::Null);
        assert_eq!(stale["lightKbps"], Value::Null);
    }

    #[test]
    fn fhd_capacity_probe_cost_uses_generated_payload_not_the_configured_reservation() {
        let plan = ProbePlan::new(12_000, 2_000, 13_000).unwrap();
        assert_eq!(plan.target_kbps, 15_000);
        assert_eq!(plan.extra_kbps, 13_000);
        assert_eq!(plan.steps, [500, 1000, 2000, 4000, 8000, 13_000]);
        // 356250 de exploração e 3250000 de confirmação.
        assert_eq!(plan.total_bytes, 3_606_250);
        assert!(ProbePlan::new(12_000, 2_000, 12_999).is_none());
        // A confirmação isolada caberia nos 4 MiB, somando os passos não.
        assert!(ProbePlan::new(14_000, 2_000, 50_000).is_none());
        assert!(ProbePlan::new(20_000, 2_000, 50_000).is_none());
        assert!(ProbePlan::new(u32::MAX, 2_000, u32::MAX).is_none());
        assert!(ProbePlan::new(0, 2_000, 50_000).is_none());
        assert!(ProbePlan::new(12_000, 15_000, 50_000).is_none());
    }

    #[test]
    fn fhd_capacity_two_short_bursts_never_confirm_a_full_second() {
        let plan = ProbePlan::new(12_000, 2_000, 13_000).unwrap();
        let full = Window { ms: 1000, video: 250_000, probe: 1_625_000, queue_grew: false };
        // Duas rajadas de 100 ms, 14,25 Mbps extras. Média total de 4,85 Mbps.
        let bursts = Window { probe: 356_250, ..full };
        assert_eq!(plan.confirm(&[full, bursts]), Hold);
        assert_eq!(plan.confirm(&[bursts, full]), Hold);
        assert_eq!(plan.confirm(&[full]), Measure);
        assert_eq!(plan.confirm(&[Window { ms: 200, ..bursts }, full]), Measure);
        assert_eq!(plan.confirm(&[full, Window { ms: 999, ..full }]), Measure);
        assert_eq!(plan.confirm(&[full, Window { probe: u32::MAX, ..full }]), Measure);
        assert_eq!(plan.confirm(&[full, Window { queue_grew: true, ..full }]), Hold);
        assert_eq!(plan.confirm(&[full, full]), TryMain);
        // 95% de 15 Mbps em cada janela, inclusive no limite exato.
        assert_eq!(plan.confirm(&[full, Window { probe: 1_531_250, ..full }]), TryMain);
        assert_eq!(plan.confirm(&[full, Window { probe: 1_531_249, ..full }]), Hold);
    }
}
