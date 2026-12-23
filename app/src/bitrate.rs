//! Escolhe o bitrate de cada perfil e reparte a banda entre as cópias enviadas.

/// Banda de envio dividida entre os espectadores (mesmo valor da versão web).
pub const UPLOAD_BUDGET_KBPS: u32 = 50_000;
/// O menor total que quem transmite pode escolher para a sala.
pub const MIN_ROOM_KBPS: u32 = 5_000;
/// Abaixo disso a imagem deixa de ser útil; um espectador lento não derruba os outros além daqui.
pub const FLOOR_KBPS: u32 = 1_200;
/// Teto do vídeo enquanto alguém assiste por um relay TURN, que gasta a franquia da
/// Cloudflare. É o valor do vídeo: áudio, protocolos e reenvios vão além dele.
pub const RELAY_CEILING_KBPS: u32 = 11_000;
pub(crate) const LIGHT_START_KBPS: u32 = 1_500;
pub(crate) const LIGHT_CEILING_KBPS: u32 = 2_000;
/// Abaixo disso, dividir por igual deixa o 1080p de todos pior que alguns no leve.
const MIN_SHARE_KBPS: u32 = 3_500;
/// Perda numa janela de RTCP que o reenvio já não esconde.
pub(crate) const BAD_LOSS: f32 = 0.05;
/// Com a tela parada chegam poucos pacotes por relatório, e um só perdido passaria
/// de `BAD_LOSS`. Uma janela medida só conta com pelo menos este número de perdas.
pub(crate) const MIN_LOST_PACKETS: u32 = 10;
/// O principal só cai quando a perda se repete: uma rajada isolada (pico do encoder,
/// oscilação do Wi-Fi, queda de ~3 s) não prova que a internet de quem assiste é ruim,
/// e o REMB sobe devagar demais para servir de prova.
pub(crate) const BAD_WINDOWS: usize = 4;
/// Idade máxima de uma janela ruim no ciclo em que é avaliada (hora de chegada do RR,
/// limite incluído). Três intervalos de IDR (4 s) mais um ciclo de folga: um link que
/// só perde nos picos de cada IDR também conta.
pub(crate) const BAD_SPAN: std::time::Duration = std::time::Duration::from_secs(13);

/// Janelas ruins, de qualquer causa, que derrubam o principal. As que chegam junto de um
/// pico de quem transmite não contam em `BAD_WINDOWS`, mas perda sem trégua prejudica
/// quem assiste do mesmo jeito.
pub(crate) const ANY_BAD_WINDOWS: usize = 6;

/// Espera para voltar ao principal. Dobra a cada queda seguida, até o máximo.
const TRIAL_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_TRIAL_WAIT: std::time::Duration = std::time::Duration::from_secs(300);
/// Tempo no principal que prova o enlace e zera a contagem de quedas.
const PROVEN_MAIN: std::time::Duration = std::time::Duration::from_secs(60);
/// Tempo seguido e sadio no leve que torna as quedas antigas velhas demais. É o dobro da
/// maior espera, então quem segue caindo a cada volta nunca chega aqui.
const FORGET_FAILURES: std::time::Duration = std::time::Duration::from_secs(600);
/// Até esta fração do teto em que a pessoa caiu, o novo teto é outra prova. O envio pode
/// passar 1,2 vez do teto sem contar como pico; dividido por isso, nem essa folga chega à
/// taxa que falhou. Pega todos os degraus de resolução; o menor é 4K a 1440p60 (22 a 18 Mbps).
const LOWER_CEILING: f32 = 1.0 / 1.2;

/// Janela de RTCP com perda que o reenvio não esconde.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LossWindow {
    pub(crate) at: std::time::Instant,
    pub(crate) loss: f32,
    /// Pacotes perdidos no ciclo pelo contador acumulado do RR; `None` sem medição.
    pub(crate) lost: Option<u32>,
    /// Chegou junto de um pico do encoder acima do teto.
    pub(crate) burst: bool,
    /// Todas as cópias do principal perderam junto.
    pub(crate) shared: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VideoProfile {
    #[default]
    Main,
    Light,
}

impl VideoProfile {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Light => 1,
        }
    }
}

/// Quantas pessoas recebem imagem com `room_kbps` para a sala inteira.
pub fn viewers_with_video(room_kbps: u32) -> u32 {
    room_kbps / LIGHT_START_KBPS
}

/// O teto de cada cópia quando quem transmite escolheu um total menor para a sala: partes
/// iguais. Sem essa escolha, ou se a parte ficar pequena demais, quem decide é a política
/// da sala, que põe alguns no vídeo leve.
fn room_share(room_kbps: u32, viewers: u32) -> u32 {
    let share = room_kbps / viewers.max(1);
    if room_kbps >= UPLOAD_BUDGET_KBPS || share < MIN_SHARE_KBPS { u32::MAX } else { share }
}

/// O total da sala no envio. Diminuir durante a live só aperta quando o que já está no ar
/// couber: até o encoder confirmar o corte, recusar as cópias de antes pararia a imagem.
pub(crate) struct RoomBudget(u32);

impl RoomBudget {
    pub(crate) fn new(room_kbps: u32) -> Self {
        Self(room_kbps)
    }

    /// Uma vez por segundo, com o que a sala reservou na última leitura. Devolve o total que
    /// vale agora e o teto de cada cópia.
    pub(crate) fn update(&mut self, room_kbps: u32, viewers: u32, charged_kbps: u32) -> (u32, u32) {
        let share = room_share(room_kbps, viewers);
        // Sem a parte por pessoa, o corte só acontece com o total já apertado.
        let on_air = if share == u32::MAX { 0 } else { charged_kbps.min(self.0) };
        self.0 = room_kbps.max(on_air);
        (self.0, share)
    }
}

/// Controle histórico para os testes de comparação.
#[cfg(test)]
pub(crate) fn profile_ceilings(main: u32, light: u32) -> [u32; 2] {
    let fair = UPLOAD_BUDGET_KBPS / main.saturating_add(light).max(1);
    let light_ceiling = LIGHT_CEILING_KBPS.min(fair);
    let remaining = UPLOAD_BUDGET_KBPS - light_ceiling.saturating_mul(light);
    [remaining / main.max(1), light_ceiling]
}

#[derive(Default)]
pub(crate) struct ProfileHealth {
    low_rate: u8,
    high_loss: u8,
    healthy: u8,
    next_trial: Option<std::time::Instant>,
    /// Quedas seguidas do principal pela rede de quem assiste. Dura a geração inteira.
    failures: u8,
    /// Teto do principal na última queda contada.
    failed_kbps: Option<u32>,
    last_estimate: Option<std::time::Instant>,
    last_loss: Option<(std::time::Instant, f32)>,
    light_estimate: Option<u32>,
    /// A amostra de perda deste ciclo chegou junto de um pico de quem transmite.
    burst: bool,
    /// Últimas janelas ruins, das mais antigas às novas.
    bad_windows: [Option<LossWindow>; ANY_BAD_WINDOWS],
}

impl ProfileHealth {
    /// Relatório sem contagem de pacotes: a fração decide sozinha.
    #[cfg(test)]
    pub(crate) fn report(
        &mut self,
        profile: VideoProfile,
        estimate: Option<u32>,
        loss: Option<f32>,
        offer_kbps: u32,
        now: std::time::Instant,
    ) -> Option<VideoProfile> {
        self.report_window(profile, estimate, loss, None, offer_kbps, now)
    }

    /// `lost` são os pacotes perdidos no ciclo da amostra de perda, quando medidos.
    pub(crate) fn report_window(
        &mut self,
        profile: VideoProfile,
        estimate: Option<u32>,
        loss: Option<f32>,
        lost: Option<u32>,
        offer_kbps: u32,
        now: std::time::Instant,
    ) -> Option<VideoProfile> {
        let expired = |at| now - at > std::time::Duration::from_secs(5);
        if self.last_estimate.is_some_and(expired) {
            self.low_rate = 0;
            self.light_estimate = None;
        }
        if self.last_loss.is_some_and(|(at, _)| expired(at)) {
            self.last_loss = None;
            self.high_loss = 0;
            self.healthy = 0;
        }
        // Sem carga leve, um REMB não mede capacidade e uma janela
        // sem perda não prova recuperação. Perdas reais continuam válidas.
        let silent = profile == VideoProfile::Light && offer_kbps == 0;
        if silent && estimate.is_some_and(|rate| rate < LIGHT_START_KBPS) {
            self.healthy = 0;
        }
        let estimate = estimate.filter(|_| !silent);
        let loss = loss.filter(|&value| !silent || value >= 0.02);
        if estimate.is_some() {
            self.last_estimate = Some(now);
        }
        for slot in &mut self.bad_windows {
            *slot = slot.filter(|w| now.saturating_duration_since(w.at) <= BAD_SPAN);
        }
        if let Some(value) = loss {
            self.last_loss = Some((now, value));
            if value >= BAD_LOSS && lost.is_none_or(|n| n >= MIN_LOST_PACKETS) {
                self.bad_windows.rotate_left(1);
                self.bad_windows[ANY_BAD_WINDOWS - 1] = Some(LossWindow {
                    at: now,
                    loss: value,
                    lost,
                    burst: self.burst,
                    shared: false,
                });
            }
        }
        let reference = match profile {
            VideoProfile::Main => offer_kbps,
            VideoProfile::Light => offer_kbps.min(LIGHT_START_KBPS),
        };
        let bad_rate = estimate.map(|kbps| u64::from(kbps) * 10 < u64::from(reference) * 7);
        let bad_loss = loss.map(|loss| loss > 0.10);
        if let Some(bad) = bad_rate {
            self.low_rate = if bad { self.low_rate.saturating_add(1) } else { 0 };
        }
        if let Some(bad) = bad_loss {
            self.high_loss = if bad { self.high_loss.saturating_add(1) } else { 0 };
        }
        if profile == VideoProfile::Light
            && let Some(kbps) = estimate
        {
            self.light_estimate = Some(kbps);
        }
        if self.low_rate > 0 || self.light_estimate.is_some_and(|kbps| kbps < LIGHT_START_KBPS) {
            self.healthy = 0;
        } else if let Some(loss) = loss {
            self.healthy = if loss < 0.02 { self.healthy.saturating_add(1) } else { 0 };
        }
        match profile {
            VideoProfile::Main => self.failed(profile).then_some(VideoProfile::Light),
            VideoProfile::Light => self.can_try_main(now).then_some(VideoProfile::Main),
        }
    }

    pub(crate) fn set_burst(&mut self, burst: bool) {
        self.burst = burst;
    }

    pub(crate) fn bad_windows(&self) -> impl Iterator<Item = &LossWindow> {
        self.bad_windows.iter().flatten()
    }

    /// Janelas ruins que não vieram de um pico de quem transmite.
    pub(crate) fn viewer_losses(&self) -> usize {
        self.bad_windows().filter(|w| !w.burst).count()
    }

    /// Todas as cópias do principal perderam junto nas janelas ruins dos últimos `span`.
    pub(crate) fn share_losses(&mut self, now: std::time::Instant, span: std::time::Duration) {
        for window in self.bad_windows.iter_mut().flatten() {
            window.shared |= now.saturating_duration_since(window.at) <= span;
        }
    }

    /// Janelas ruins que só a rede de quem assiste explica.
    pub(crate) fn own_losses(&self) -> usize {
        self.bad_windows().filter(|w| !w.burst && !w.shared).count()
    }

    pub(crate) fn degraded(&self) -> bool {
        self.low_rate != 0 || self.high_loss != 0
    }

    pub(crate) fn failed(&self, profile: VideoProfile) -> bool {
        match profile {
            VideoProfile::Main => {
                self.viewer_losses() >= BAD_WINDOWS || self.bad_windows().count() >= ANY_BAD_WINDOWS
            }
            // No leve, a taxa baixa impede a promoção, mas não pausa o envio.
            VideoProfile::Light => self.high_loss >= 3,
        }
    }

    pub(crate) fn stable(&self, now: std::time::Instant) -> bool {
        self.healthy >= 15
            && self.last_loss.is_some_and(|(at, _)| now - at <= std::time::Duration::from_secs(5))
    }

    pub(crate) fn can_try_main(&self, now: std::time::Instant) -> bool {
        self.stable(now) && self.next_trial.is_none_or(|at| now >= at)
    }

    pub(crate) fn retry_due(&self, now: std::time::Instant) -> bool {
        self.next_trial.is_some_and(|at| now >= at)
            && self.light_estimate.is_some_and(|rate| rate < LIGHT_START_KBPS)
    }

    pub(crate) fn without_samples(&self) -> Self {
        Self {
            next_trial: self.next_trial,
            failures: self.failures,
            failed_kbps: self.failed_kbps,
            ..Self::default()
        }
    }

    /// Espera mínima, sem contar como queda. Nunca encurta a que já está correndo.
    pub(crate) fn defer_trial(&mut self, now: std::time::Instant) {
        self.wait_trial(now + TRIAL_WAIT);
    }

    fn wait_trial(&mut self, until: std::time::Instant) {
        self.next_trial = Some(self.next_trial.map_or(until, |at| at.max(until)));
    }

    /// Está no principal há `main_for`: depois de um minuto, as quedas antigas não contam.
    pub(crate) fn main_held(&mut self, main_for: std::time::Duration) {
        if main_for >= PROVEN_MAIN {
            self.failures = 0;
        }
    }

    /// Está no leve, sem sinal ruim, há `light_for`.
    pub(crate) fn light_held(&mut self, light_for: std::time::Duration) {
        if light_for >= FORGET_FAILURES {
            self.failures = 0;
        }
    }

    /// Com o teto do principal bem abaixo do da última queda, ela não diz mais nada: a
    /// contagem recomeça, e a espera em curso cai para a mínima. A subida não muda nada.
    pub(crate) fn ceiling_now(&mut self, now: std::time::Instant, kbps: u32) {
        if self.failed_kbps.is_some_and(|failed| kbps as f32 <= failed as f32 * LOWER_CEILING) {
            self.failures = 0;
            self.next_trial = self.next_trial.map(|at| at.min(now + TRIAL_WAIT));
        }
    }

    /// O principal, com teto de `kbps`, caiu pela rede de quem assiste depois de
    /// `main_for` nele.
    pub(crate) fn trial_failed(
        &mut self,
        now: std::time::Instant,
        main_for: std::time::Duration,
        kbps: u32,
    ) {
        self.main_held(main_for);
        // Com a espera ainda correndo não houve uma nova tentativa: o leve não chegou
        // a tempo, ou não havia leve, e o principal seguiu no ar.
        if self.next_trial.is_some_and(|at| now < at) {
            return self.defer_trial(now);
        }
        self.wait_trial(now + (TRIAL_WAIT * (1 << self.failures.min(4))).min(MAX_TRIAL_WAIT));
        self.failures = self.failures.saturating_add(1);
        self.failed_kbps = Some(kbps);
    }

    pub(crate) fn reset(&mut self, now: std::time::Instant) {
        *self = self.without_samples();
        self.defer_trial(now);
    }
}
pub(crate) const START_KBPS: u32 = 4_000;

/// Abaixo disto por alguns segundos, o vídeo passa para menos quadros.
const REDUCE_BELOW_KBPS: u32 = 2_000;
const REDUCE_AFTER_SECONDS: u32 = 5;
/// Só volta com folga e por mais tempo, para não ficar alternando.
const RESTORE_FROM_KBPS: u32 = 3_200;
const RESTORE_AFTER_SECONDS: u32 = 10;
const REDUCED_FPS: u32 = 30;

/// O que os espectadores relataram recentemente.
#[derive(Clone, Copy, Debug, Default)]
pub struct Feedback {
    pub viewers: u32,
    /// Novo teto de um navegador que percebeu congestionamento desde a última leitura.
    pub backoff_kbps: Option<u32>,
    /// Maior fração de pacotes perdidos desde a última leitura, de 0 a 1.
    pub loss: f32,
    /// Perda recente impede aumento, mas não justifica outro corte.
    pub hold_increase: bool,
    /// Fração dos quadros codificados que se perderam enquanto a fila de envio local
    /// estava cheia desde a última leitura. É o aviso mais direto de que o envio não
    /// está dando conta, mesmo sem perda na rede.
    pub sender_drops: f32,
    /// Algum espectador conectado recebe o vídeo por um relay TURN.
    pub relayed: bool,
}

pub(crate) const HOLD_LOSS: f32 = 0.02;

/// O recuo pedido por um espectador reduz no máximo até esta fração do alvo de uma vez.
const MAX_STEP_DOWN: f32 = 0.7;
/// Quanto da fração descartada vira corte de bitrate, com limites por segundo.
const DROP_STEP: f32 = 0.4;
const MIN_DROP_STEP: f32 = 0.01;
const MAX_DROP_STEP: f32 = 0.10;
/// Subida normal por segundo.
const CLIMB_STEP: f32 = 1.08;
/// Depois de um corte por perda ou descarte, a taxa anterior já se provou: voltar a
/// ela mais depressa. Um recuo do REMB mantém a subida normal.
const RECOVER_STEP: f32 = 1.25;

pub struct Controller {
    /// O limite escolhido por quem transmite; os tetos temporários não o alteram.
    max_kbps: u32,
    /// O teto da última leitura.
    ceiling: u32,
    current: f32,
    upload_ceiling: u32,
    /// Taxa de antes do último corte por perda, enquanto não for alcançada de novo.
    recover_to: Option<f32>,
}

impl Controller {
    pub fn new(max_kbps: u32) -> Self {
        Self {
            max_kbps,
            ceiling: max_kbps,
            current: max_kbps.min(START_KBPS) as f32,
            upload_ceiling: u32::MAX,
            recover_to: None,
        }
    }

    pub fn set_max_kbps(&mut self, max_kbps: u32) {
        self.max_kbps = max_kbps;
    }

    pub(crate) fn set_upload_ceiling(&mut self, ceiling: u32) {
        self.upload_ceiling = ceiling;
    }

    /// Chamado uma vez por segundo.
    pub fn update(&mut self, feedback: Feedback) -> u32 {
        let relay = if feedback.relayed { RELAY_CEILING_KBPS } else { u32::MAX };
        let ceiling = self.max_kbps.min(UPLOAD_BUDGET_KBPS / feedback.viewers.max(1)).min(relay);
        let floor = FLOOR_KBPS.min(self.max_kbps).min(self.upload_ceiling);
        self.ceiling = ceiling.max(floor).min(self.upload_ceiling);
        let ceiling = self.ceiling as f32;
        // Um teto mais baixo que a taxa de antes do corte torna a meta inútil.
        self.recover_to = self.recover_to.filter(|&to| to <= ceiling);

        let limit = feedback.backoff_kbps.map(|kbps| kbps as f32).filter(|&l| l < self.current);
        let drops = feedback.sender_drops.clamp(0.0, 1.0);
        let loss_cut = if feedback.loss > 0.10 { 0.5 * feedback.loss.min(1.0) } else { 0.0 };
        let drop_cut =
            if drops > 0.0 { (drops * DROP_STEP).clamp(MIN_DROP_STEP, MAX_DROP_STEP) } else { 0.0 };
        // Os dois sinais descrevem o mesmo congestionamento: vale o corte maior, uma vez.
        let cut = loss_cut.max(drop_cut);
        if cut > 0.0 {
            // Uma perda durante a volta mostra que a taxa anterior era alta demais.
            // O descarte local não: um IDR grande enche a fila até na taxa baixa,
            // e baixar a meta por ele trocaria a volta rápida pela subida normal.
            let before = match self.recover_to {
                Some(to) if loss_cut > 0.0 => to.min(self.current),
                Some(to) => to,
                None => self.current,
            };
            self.recover_to = Some(before);
            self.current *= 1.0 - cut;
        } else if !feedback.hold_increase && feedback.loss < HOLD_LOSS && limit.is_none() {
            match self.recover_to.filter(|&to| self.current < to) {
                Some(to) => self.current = (self.current * RECOVER_STEP).min(to),
                None => self.current *= CLIMB_STEP,
            }
            if self.recover_to.is_some_and(|to| self.current >= to) {
                self.recover_to = None;
            }
        }
        if let Some(limit) = limit {
            self.current = self.current.min(limit.max(self.current * MAX_STEP_DOWN));
            // O navegador avisou congestionamento: a taxa anterior não vale mais.
            self.recover_to = None;
        }
        self.current = self.current.clamp(floor as f32, ceiling);
        self.current as u32
    }

    /// O valor que um encoder em `encoder_kbps` deve passar a usar, se valer o ajuste.
    /// Pequenas oscilações não valem, mas passar do teto ou chegar nele vale sempre.
    pub fn adjustment(&self, encoder_kbps: u32) -> Option<u32> {
        let target = self.current as u32;
        let worth = encoder_kbps > self.ceiling
            || (target == self.ceiling && target != encoder_kbps)
            || target.abs_diff(encoder_kbps) * 20 > encoder_kbps;
        worth.then_some(target)
    }
}

/// Com pouca banda, menos quadros deixam cada um mais nítido e poupam trabalho dos
/// dois lados.
#[derive(Default)]
pub struct FrameRate {
    format: (u32, u32, u32),
    reduced: bool,
    streak: u32,
}

impl FrameRate {
    pub(crate) fn probe_floor(&self, width: u32, height: u32, fps: u32) -> u32 {
        if self.probe_safe(FLOOR_KBPS, width, height, fps) { FLOOR_KBPS } else { REDUCE_BELOW_KBPS }
    }
    pub(crate) fn probe_safe(&self, kbps: u32, width: u32, height: u32, fps: u32) -> bool {
        kbps >= FLOOR_KBPS
            && (fps <= REDUCED_FPS
                || kbps >= REDUCE_BELOW_KBPS
                || (self.format == (width, height, fps) && self.reduced))
    }

    /// Chamado uma vez por segundo. Devolve o teto de quadros por segundo; 0 usa o
    /// configurado.
    pub fn limit(&mut self, kbps: u32, width: u32, height: u32, configured_fps: u32) -> u32 {
        let format = (width, height, configured_fps);
        if self.format != format {
            *self = Self { format, ..Self::default() };
        }
        if configured_fps <= REDUCED_FPS {
            return 0;
        }
        let (crossed, needed) = if self.reduced {
            (kbps >= RESTORE_FROM_KBPS, RESTORE_AFTER_SECONDS)
        } else {
            (kbps < REDUCE_BELOW_KBPS, REDUCE_AFTER_SECONDS)
        };
        self.streak = if crossed { self.streak + 1 } else { 0 };
        if self.streak >= needed {
            self.reduced = !self.reduced;
            self.streak = 0;
        }
        if self.reduced { REDUCED_FPS } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_room_total_is_shared_equally_while_the_share_is_worth_it() {
        assert_eq!(room_share(30_000, 0), 30_000);
        assert_eq!(room_share(30_000, 3), 10_000);
        assert_eq!(room_share(30_000, 8), 3_750);
        // Partes pequenas demais, ou o total automático: decide a política da sala.
        assert_eq!(room_share(30_000, 9), u32::MAX);
        assert_eq!(room_share(UPLOAD_BUDGET_KBPS, 5), u32::MAX);
        assert_eq!(viewers_with_video(MIN_ROOM_KBPS), 3);
    }

    #[test]
    fn a_lower_room_total_waits_for_the_copies_on_air_to_shrink() {
        let mut room = RoomBudget::new(UPLOAD_BUDGET_KBPS);
        assert_eq!(room.update(UPLOAD_BUDGET_KBPS, 3, 33_000), (UPLOAD_BUDGET_KBPS, u32::MAX));
        assert_eq!(room.update(30_000, 3, 33_000), (33_000, 10_000));
        assert_eq!(room.update(30_000, 3, 30_000), (30_000, 10_000));
        // Já apertado, não volta a passar do total.
        assert_eq!(room.update(30_000, 4, 33_000), (30_000, 7_500));
        // Sem divisão por igual não há corte a esperar.
        assert_eq!(room.update(10_000, 4, 30_000), (10_000, u32::MAX));
        assert_eq!(room.update(40_000, 1, 10_000), (40_000, 40_000));
    }

    #[test]
    fn a_full_room_fits_in_fifteen_megabits() {
        assert_eq!(viewers_with_video(15_000), 10);
    }

    #[test]
    fn profile_budget_accounts_for_copies_without_exceeding_the_upload() {
        assert_eq!(profile_ceilings(3, 1), [16_000, 2_000]);
        assert_eq!(profile_ceilings(3, 0), [16_666, 2_000]);
        for main in 0..=50 {
            for light in 0..=50 {
                let [high, low] = profile_ceilings(main, light);
                assert!(high * main + low * light <= UPLOAD_BUDGET_KBPS);
            }
        }
    }

    #[test]
    fn main_low_remb_without_loss_keeps_main() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        for second in 1..=10 {
            let at = start + Duration::from_secs(second);
            assert_eq!(health.report(VideoProfile::Main, Some(1_500), Some(0.0), 11_000, at), None);
        }
    }

    #[test]
    fn main_persistent_loss_switches_on_the_fourth_bad_window() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        for second in 1..=4 {
            let at = start + Duration::from_secs(second);
            let target = health.report(VideoProfile::Main, Some(1_500), Some(0.05), 11_000, at);
            assert_eq!(target, (second == 4).then_some(VideoProfile::Light));
        }
    }

    #[test]
    fn main_measured_windows_need_ten_lost_packets() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        // (pacotes perdidos em cada janela, cai na quarta)
        for (lost, fails) in [(Some(9), false), (Some(10), true), (None, true), (Some(0), false)] {
            let mut health = ProfileHealth::default();
            for second in 1..=4 {
                // Tela parada: 1 pacote perdido em 12 já dá 8%.
                let target = health.report_window(
                    VideoProfile::Main,
                    None,
                    Some(0.08),
                    lost,
                    11_000,
                    at(second),
                );
                assert_eq!(
                    target,
                    (fails && second == 4).then_some(VideoProfile::Light),
                    "{lost:?}"
                );
            }
            let windows: Vec<_> = health.bad_windows().copied().collect();
            assert_eq!(windows.len(), if fails { 4 } else { 0 });
            assert!(windows.iter().all(|w| w.lost == lost && w.loss == 0.08));
        }
    }

    #[test]
    fn main_loss_on_every_idr_switches() {
        use std::time::{Duration, Instant};
        // A média cabe no link, mas o pico de cada IDR (a cada 4 s) não.
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        for second in 0..=12 {
            let loss = if second % 4 == 0 { 0.2 } else { 0.0 };
            let at = start + Duration::from_secs(second);
            let target =
                health.report_window(VideoProfile::Main, None, Some(loss), Some(200), 11_000, at);
            assert_eq!(target, (second == 12).then_some(VideoProfile::Light), "segundo {second}");
        }
    }

    #[test]
    fn main_three_second_outage_keeps_main() {
        use std::time::{Duration, Instant};
        // Live de 17/12, 168–170 s e 610–613 s: ~3 s de perda alta que continuou
        // mesmo no 540p. O leve não ajudaria.
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        for (second, loss) in [(0, 0.45), (1, 0.79), (2, 0.46), (3, 0.0), (4, 0.0)] {
            assert_eq!(
                health.report_window(
                    VideoProfile::Main,
                    None,
                    Some(loss),
                    Some(400),
                    11_000,
                    at(second)
                ),
                None
            );
        }
    }

    #[test]
    fn main_bad_windows_need_not_be_consecutive_within_the_span() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        for (second, loss) in [(0, 0.3), (1, 0.0), (4, 0.2), (5, 0.0), (6, 0.06), (8, 0.0)] {
            assert_eq!(
                health.report(VideoProfile::Main, None, Some(loss), 11_000, at(second)),
                None
            );
        }
        assert_eq!(
            health.report(VideoProfile::Main, None, Some(0.08), 11_000, at(9)),
            Some(VideoProfile::Light)
        );
    }

    #[test]
    fn main_isolated_bursts_keep_main() {
        use std::time::{Duration, Instant};
        // Live de 17/12: cada queda para 540p veio de uma só janela com perda
        // (2,7%, 45%, 39%) enquanto o REMB ainda subia.
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        for second in 0..120 {
            let loss = match second {
                10 => 0.453,
                // Uma rajada pode cair em dois relatórios seguidos.
                40 | 41 => 0.39,
                70 => 0.027,
                100 => 1.0,
                _ => 0.0,
            };
            let remb = 800 + 80 * second as u32;
            assert_eq!(
                health.report(VideoProfile::Main, Some(remb), Some(loss), 11_000, at(second)),
                None,
                "segundo {second}"
            );
        }
    }

    #[test]
    fn main_small_or_old_loss_keeps_main() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        // Abaixo de 5% o reenvio ainda recupera a imagem.
        for second in 0..20 {
            assert_eq!(
                health.report(VideoProfile::Main, Some(1_000), Some(0.049), 11_000, at(second)),
                None
            );
        }
        // Rajadas a cada 6 s: nunca quatro dentro de 13 s.
        for second in [20, 26, 32, 38] {
            assert_eq!(
                health.report(VideoProfile::Main, None, Some(0.5), 11_000, at(second)),
                None
            );
        }
    }

    #[test]
    fn main_low_remb_alone_never_leaves_main() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let now = Instant::now();
        let at = |second| now + Duration::from_secs(second);
        assert_eq!(health.report(VideoProfile::Main, Some(1_000), None, 8_000, at(0)), None);
        assert_eq!(health.report(VideoProfile::Main, None, Some(HOLD_LOSS), 8_000, at(1)), None);
        for second in 2..10 {
            assert_eq!(
                health.report(VideoProfile::Main, Some(1_000), None, 8_000, at(second)),
                None
            );
        }
    }

    #[test]
    fn fresh_bandwidth_reports_do_not_keep_old_loss_evidence_alive() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let now = Instant::now();
        assert_eq!(health.report(VideoProfile::Main, None, Some(0.2), 8_000, now), None);
        for second in 1..12 {
            let at = now + Duration::from_secs(second);
            assert_eq!(health.report(VideoProfile::Main, Some(8_000), None, 8_000, at), None);
        }
        assert_eq!(
            health.report(
                VideoProfile::Main,
                None,
                Some(0.2),
                8_000,
                now + Duration::from_secs(12)
            ),
            None
        );
    }

    #[test]
    fn a_light_viewer_can_try_main_without_reporting_main_bandwidth() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let now = Instant::now();
        health.reset(now);
        for second in 1..30 {
            assert_eq!(
                health.report(
                    VideoProfile::Light,
                    Some(1_500),
                    Some(0.0),
                    10_000,
                    now + Duration::from_secs(second),
                ),
                None
            );
        }
        assert_eq!(
            health.report(
                VideoProfile::Light,
                Some(1_500),
                Some(0.0),
                10_000,
                now + Duration::from_secs(30),
            ),
            Some(VideoProfile::Main)
        );
    }

    /// Segundos até a próxima tentativa, com relatórios bons desde `from`.
    fn trial_after(health: &mut ProfileHealth, from: std::time::Instant) -> u64 {
        (1..)
            .find(|&second| {
                let at = from + std::time::Duration::from_secs(second);
                let report = health.report(VideoProfile::Light, Some(1_500), Some(0.0), 10_000, at);
                report == Some(VideoProfile::Main)
            })
            .unwrap()
    }

    #[test]
    fn repeated_main_failures_wait_longer_up_to_five_minutes() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let mut now = Instant::now();
        // (segundos no principal antes da queda, espera)
        for (main, wait) in [
            (4, 30),
            (4, 60),
            (4, 120),
            (59, 240),
            (4, 300),
            (4, 300),
            // Um minuto no principal prova o enlace, e a contagem recomeça.
            (90, 30),
            (4, 60),
            (60, 30),
        ] {
            now += Duration::from_secs(main);
            health.trial_failed(now, Duration::from_secs(main), 11_000);
            health = health.without_samples();
            assert_eq!(trial_after(&mut health, now), wait, "{main} s no principal");
            now += Duration::from_secs(wait);
            // A promoção apaga as amostras, nunca a contagem.
            health = health.without_samples();
        }
    }

    #[test]
    fn a_cancelled_promotion_waits_thirty_seconds_without_forgetting_the_failures() {
        use std::time::{Duration, Instant};
        let mut health = ProfileHealth::default();
        let at = |second, start: Instant| start + Duration::from_secs(second);
        let start = Instant::now();
        let brief = Duration::from_secs(4);
        health.trial_failed(start, brief, 11_000);
        health.trial_failed(at(30, start), brief, 11_000);
        // O leve também falhou: a espera de 60 s em curso não encurta.
        health.reset(at(40, start));
        assert_eq!(trial_after(&mut health, at(40, start)), 50);
        // O planejador cancelou a promoção: 30 s, sem contar como queda.
        health.reset(at(90, start));
        assert_eq!(trial_after(&mut health, at(90, start)), 30);
        health.trial_failed(at(124, start), brief, 11_000);
        // Sem uma volta de verdade, repetir a falha não aumenta a espera.
        health.trial_failed(at(133, start), brief, 11_000);
        health = health.without_samples();
        assert_eq!(trial_after(&mut health, at(124, start)), 120);
    }

    #[test]
    fn a_clearly_lower_ceiling_forgets_the_failures_and_shortens_the_wait() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        let brief = Duration::from_secs(4);
        // Três quedas a 22 Mbps: a última, aos 90 s, pede 120 s de espera.
        let fallen = || {
            let mut health = ProfileHealth::default();
            for second in [0, 30, 90] {
                health.ceiling_now(at(second), 22_000);
                health.trial_failed(at(second), brief, 22_000);
                health = health.without_samples();
            }
            health
        };
        for (kbps, wait) in [
            // A subida e um ajuste pequeno não mudam nada.
            (30_000, 120),
            (22_000, 120),
            (19_000, 120),
            // Degrau da sala, 1440p60 e uma qualidade menor escolhida à mão.
            (18_000, 10 + 30),
            (11_000, 10 + 30),
            (3_500, 10 + 30),
        ] {
            let mut health = fallen();
            // O teto vale a cada ciclo: repeti-lo não renova a espera.
            for second in 100..=110 {
                health.ceiling_now(at(second), kbps);
            }
            assert_eq!(trial_after(&mut health, at(90)), wait, "{kbps} kbps");
            // Uma nova queda recomeça a contagem no teto novo, ou soma à antiga.
            health.trial_failed(at(300), brief, kbps);
            health = health.without_samples();
            let next = if wait == 120 { 240 } else { 30 };
            assert_eq!(trial_after(&mut health, at(300)), next, "{kbps} kbps");
        }
        // Uma espera que já ia acabar antes não aumenta.
        let mut health = fallen();
        health.ceiling_now(at(200), 11_000);
        assert_eq!(trial_after(&mut health, at(90)), 120);
        // Vários cortes pequenos contam juntos, sempre contra o teto da queda.
        let mut health = fallen();
        health.ceiling_now(at(100), 20_000);
        health.ceiling_now(at(100), 18_000);
        assert_eq!(trial_after(&mut health, at(90)), 40);
    }

    #[test]
    fn ten_healthy_minutes_on_light_forget_the_failures() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        for (light, wait) in [(599, 60), (600, 30)] {
            let mut health = ProfileHealth::default();
            health.trial_failed(start, Duration::from_secs(4), 11_000);
            health.light_held(Duration::from_secs(light));
            let now = start + Duration::from_secs(700);
            health.trial_failed(now, Duration::from_secs(4), 11_000);
            health = health.without_samples();
            assert_eq!(trial_after(&mut health, now), wait, "{light} s no leve");
        }
    }

    fn run(controller: &mut Controller, feedback: Feedback, seconds: u32) -> u32 {
        (0..seconds).map(|_| controller.update(feedback)).last().unwrap()
    }

    #[test]
    fn fewer_frames_only_after_a_lasting_drop() {
        let mut rate = FrameRate::default();
        let mut feed =
            |kbps, seconds| (0..seconds).map(|_| rate.limit(kbps, 1280, 720, 60)).last().unwrap();
        assert_eq!(feed(1_500, 4), 0);
        assert_eq!(feed(5_000, 1), 0, "uma melhora zera a contagem");
        assert_eq!(feed(1_500, 5), 30);
        // Entre os dois limites, nada muda.
        assert_eq!(feed(2_500, 60), 30);
        assert_eq!(feed(4_000, 9), 30);
        assert_eq!(feed(4_000, 1), 0);
    }

    #[test]
    fn film_rate_hysteresis() {
        let mut rate = FrameRate::default();
        let (down, up) = (2_000, 3_200);
        for _ in 0..4 {
            assert_eq!(rate.limit(down - 1, 1920, 1080, 60), 0);
        }
        assert_eq!(rate.limit(down, 1920, 1080, 60), 0);
        for _ in 0..4 {
            assert_eq!(rate.limit(down - 1, 1920, 1080, 60), 0);
        }
        assert_eq!(rate.limit(down - 1, 1920, 1080, 60), 30);
        for _ in 0..9 {
            assert_eq!(rate.limit(up, 1920, 1080, 60), 30);
        }
        assert_eq!(rate.limit(up - 1, 1920, 1080, 60), 30);
        for _ in 0..9 {
            assert_eq!(rate.limit(up, 1920, 1080, 60), 30);
        }
        assert_eq!(rate.limit(up, 1920, 1080, 60), 0);
    }

    #[test]
    fn manual_rate_change_resets_history() {
        let mut rate = FrameRate::default();
        for _ in 0..5 {
            rate.limit(1200, 1920, 1080, 60);
        }
        for _ in 0..9 {
            assert_eq!(rate.limit(4000, 1920, 1080, 60), 30);
        }
        for _ in 0..6 {
            assert_eq!(rate.limit(1200, 1920, 1080, 30), 0);
        }
        for _ in 0..4 {
            assert_eq!(rate.limit(1200, 1920, 1080, 60), 0);
        }
        assert_eq!(rate.limit(1200, 1920, 1080, 60), 30);
    }

    #[test]
    fn rate_window_belongs_to_the_active_format() {
        let mut rate = FrameRate::default();
        for (w, h, fps) in [(1920, 1080, 60), (1280, 1080, 60), (1280, 720, 60), (1280, 720, 50)] {
            for _ in 0..4 {
                assert_eq!(rate.limit(1200, w, h, fps), 0);
            }
            assert_eq!(rate.limit(1200, w, h, fps), 30);
        }
    }

    #[test]
    fn climbs_to_the_maximum_on_a_clean_network() {
        let mut c = Controller::new(8_000);
        let clean = Feedback { viewers: 2, ..Default::default() };
        assert!(c.update(clean) < 8_000);
        assert_eq!(run(&mut c, clean, 30), 8_000);
    }

    #[test]
    fn shares_the_upload_budget() {
        let mut c = Controller::new(20_000);
        for (viewers, kbps) in [(4, 12_500), (7, 7_142), (10, 5_000), (2, 20_000)] {
            assert_eq!(run(&mut c, Feedback { viewers, ..DIRECT }, 40), kbps);
        }
    }

    #[test]
    fn backs_off_on_loss_but_keeps_a_floor() {
        let mut c = Controller::new(8_000);
        run(&mut c, Feedback { viewers: 1, ..Default::default() }, 30);
        let lossy = Feedback { viewers: 1, loss: 0.3, ..Default::default() };
        assert!(c.update(lossy) < 7_000);
        assert_eq!(run(&mut c, lossy, 60), FLOOR_KBPS);
    }

    #[test]
    fn steps_down_gradually_when_a_browser_sees_congestion() {
        let clean = Feedback { viewers: 1, ..Default::default() };
        let mut c = Controller::new(8_000);
        run(&mut c, clean, 30);
        let congested = Feedback { backoff_kbps: Some(100), ..clean };
        assert_eq!(c.update(congested), 5_600);
        // E volta a subir quando o aviso para.
        assert!(c.update(clean) > 5_600);
        assert_eq!(run(&mut c, clean, 30), 8_000);
    }

    #[test]
    fn returns_quickly_to_the_rate_before_an_isolated_loss() {
        let clean = Feedback { viewers: 1, ..DIRECT };
        let mut c = Controller::new(11_000);
        assert_eq!(run(&mut c, clean, 30), 11_000);
        // Uma rajada isolada de 50% corta 25%.
        assert_eq!(c.update(Feedback { loss: 0.5, ..clean }), 8_250);
        let climb: Vec<u32> = (0..3).map(|_| c.update(clean)).collect();
        assert_eq!(climb, [10_312, 11_000, 11_000], "+25%/s até a taxa anterior");
        // Acima dela, a subida volta ao passo normal.
        let mut c = Controller::new(20_000);
        run(&mut c, clean, 40);
        assert_eq!(c.update(Feedback { loss: 0.5, ..clean }), 15_000);
        c.set_max_kbps(40_000);
        let climb: Vec<u32> = (0..3).map(|_| c.update(clean)).collect();
        assert_eq!(climb, [18_750, 20_000, 21_600]);
    }

    #[test]
    fn a_lower_ceiling_drops_the_recovery_target() {
        let clean = Feedback { viewers: 1, ..DIRECT };
        let mut c = Controller::new(20_000);
        run(&mut c, clean, 40);
        c.update(Feedback { loss: 0.5, ..clean });
        // Um relay entra: o teto cai para 11 Mbps e a meta de 20 Mbps deixa de valer.
        assert_eq!(c.update(Feedback { relayed: true, ..clean }), RELAY_CEILING_KBPS);
        assert_eq!(c.update(clean), 11_880, "sem relay, sobe no passo normal");
    }

    #[test]
    fn repeated_loss_lowers_the_recovery_target() {
        let clean = Feedback { viewers: 1, ..DIRECT };
        let mut c = Controller::new(11_000);
        run(&mut c, clean, 30);
        c.update(Feedback { loss: 0.5, ..clean });
        assert_eq!(c.update(clean), 10_312);
        // Nova perda no meio da volta: a meta passa a ser a taxa daquele momento.
        assert_eq!(c.update(Feedback { loss: 0.2, ..clean }), 9_281);
        assert_eq!(c.update(clean), 10_312, "volta rápido só até a taxa da segunda perda");
        assert_eq!(c.update(clean), 11_000, "depois, passo normal até o teto");
    }

    #[test]
    fn a_local_drop_during_the_recovery_keeps_the_target() {
        let clean = Feedback { viewers: 1, ..DIRECT };
        let mut c = Controller::new(11_000);
        run(&mut c, clean, 30);
        // Como na live naebm37fha: perda e, na volta, a fila cheia por um IDR.
        assert_eq!(c.update(Feedback { loss: 0.5, ..clean }), 8_250);
        assert_eq!(c.update(Feedback { sender_drops: 0.025, ..clean }), 8_167);
        let climb: Vec<u32> = (0..2).map(|_| c.update(clean)).collect();
        assert_eq!(climb, [10_209, 11_000], "o descarte não baixa a meta");
        // No topo, o descarte ainda cria a meta de antes do corte.
        assert_eq!(c.update(Feedback { sender_drops: 0.025, ..clean }), 10_890);
        assert_eq!(c.update(clean), 11_000);
    }

    #[test]
    fn a_browser_backoff_keeps_the_normal_climb() {
        let clean = Feedback { viewers: 1, ..DIRECT };
        let mut c = Controller::new(11_000);
        run(&mut c, clean, 30);
        c.update(Feedback { loss: 0.5, ..clean });
        // O REMB caiu durante a volta: sem atalho até a taxa de antes.
        assert_eq!(c.update(Feedback { backoff_kbps: Some(5_000), ..clean }), 5_775);
        assert_eq!(c.update(clean), 6_237);
    }

    #[test]
    fn an_estimate_above_the_current_rate_changes_nothing() {
        let mut c = Controller::new(8_000);
        let feedback = Feedback { viewers: 1, backoff_kbps: Some(50_000), ..Default::default() };
        assert_eq!(run(&mut c, feedback, 30), 8_000);
    }

    const DIRECT: Feedback = Feedback {
        viewers: 1,
        backoff_kbps: None,
        loss: 0.0,
        hold_increase: false,
        sender_drops: 0.0,
        relayed: false,
    };
    const RELAYED: Feedback = Feedback { relayed: true, ..DIRECT };

    #[test]
    fn direct_viewers_get_the_chosen_limit() {
        let mut c = Controller::new(20_000);
        assert_eq!(run(&mut c, DIRECT, 40), 20_000);
    }

    #[test]
    fn a_relay_caps_the_video_at_once_and_its_end_releases_it_gradually() {
        let mut c = Controller::new(20_000);
        run(&mut c, DIRECT, 40);
        assert_eq!(c.update(RELAYED), RELAY_CEILING_KBPS);
        assert_eq!(run(&mut c, RELAYED, 60), RELAY_CEILING_KBPS);
        // Sem relay, sobe um passo por segundo até o limite escolhido, que não mudou.
        assert_eq!(c.update(DIRECT), 11_880);
        assert_eq!(run(&mut c, DIRECT, 40), 20_000);
    }

    #[test]
    fn a_limit_below_the_relay_ceiling_stays() {
        let mut c = Controller::new(5_000);
        assert_eq!(run(&mut c, RELAYED, 30), 5_000);
        assert_eq!(run(&mut c, DIRECT, 30), 5_000);
    }

    #[test]
    fn a_new_limit_keeps_relay_and_does_not_restart_the_rate_controller() {
        let mut c = Controller::new(12_000);
        run(&mut c, RELAYED, 40);
        c.set_max_kbps(7_000);
        assert_eq!(c.update(RELAYED), 7_000);
        assert_eq!(c.adjustment(8_000), Some(7_000));
        c.set_max_kbps(20_000);
        let first = c.update(RELAYED);
        assert!(first > 7_000 && first < RELAY_CEILING_KBPS);
        assert_eq!(run(&mut c, RELAYED, 30), RELAY_CEILING_KBPS);
    }

    #[test]
    fn congestion_and_the_upload_budget_still_apply_through_a_relay() {
        let mut c = Controller::new(20_000);
        let crowd = Feedback { viewers: 10, ..RELAYED };
        assert_eq!(run(&mut c, crowd, 30), 5_000);
        run(&mut c, RELAYED, 40);
        assert!(c.update(Feedback { loss: 0.3, ..RELAYED }) < 10_000);
        run(&mut c, RELAYED, 40);
        assert_eq!(c.update(Feedback { backoff_kbps: Some(100), ..RELAYED }), 7_700);
    }

    #[test]
    fn local_send_drops_lower_the_rate_and_hold_the_climb() {
        let mut c = Controller::new(20_000);
        let clean = Feedback { viewers: 1, ..Default::default() };
        assert_eq!(run(&mut c, clean, 40), 20_000);
        let dropping = Feedback { viewers: 1, sender_drops: 0.5, ..Default::default() };
        let first = c.update(dropping);
        assert_eq!(first, 18_000, "meio descarte corta o máximo de 10%, sem subir antes");
        let second = c.update(dropping);
        assert_eq!(second, 16_200, "enquanto a fila descarta, continua descendo");
        assert!(c.update(clean) > second, "sem descarte, volta a subir");
    }

    #[test]
    fn loss_and_local_drops_use_the_stronger_cut_once() {
        let mut c = Controller::new(20_000);
        let clean = Feedback { viewers: 1, ..Default::default() };
        assert_eq!(run(&mut c, clean, 40), 20_000);
        let both = Feedback { viewers: 1, loss: 0.11, sender_drops: 1.0, ..Default::default() };
        assert_eq!(c.update(both), 18_000, "o descarte local era maior que a perda");
    }

    #[test]
    fn a_single_discarded_frame_cuts_little() {
        let mut c = Controller::new(20_000);
        let clean = Feedback { viewers: 1, ..Default::default() };
        assert_eq!(run(&mut c, clean, 40), 20_000);
        let single = Feedback { viewers: 1, sender_drops: 1.0 / 60.0, ..Default::default() };
        let after = c.update(single);
        assert_eq!(after, 19_800, "um quadro descartado corta o mínimo de 1%");
    }

    #[test]
    fn local_send_drops_respect_the_floor() {
        let mut c = Controller::new(20_000);
        let dropping = Feedback { viewers: 1, sender_drops: 1.0, ..Default::default() };
        assert_eq!(run(&mut c, dropping, 60), FLOOR_KBPS);
    }

    #[test]
    fn small_changes_wait_but_the_ceiling_is_always_applied() {
        let mut c = Controller::new(15_000);
        run(&mut c, DIRECT, 40);
        // No topo, o encoder chega ao limite mesmo estando perto dele.
        assert_eq!(c.adjustment(14_600), Some(15_000));
        assert_eq!(c.adjustment(15_000), None);
        c.update(RELAYED);
        // Pouco acima do teto: menos de 5% de diferença, mas precisa baixar.
        assert_eq!(c.adjustment(11_300), Some(11_000));
        assert_eq!(c.adjustment(11_000), None);
        // Abaixo do teto, uma oscilação pequena não mexe no encoder.
        c.update(Feedback { loss: 0.11, ..RELAYED });
        let target = c.update(Feedback { loss: 0.05, ..RELAYED });
        assert!(target < 11_000);
        assert_eq!(c.adjustment(target + target / 50), None);
        assert_eq!(c.adjustment(target * 2 / 3), Some(target));
    }
}
