//! A variante leve compartilha a captura, mas tem encoder e saída independentes.

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

use super::{
    FAILURE_LIMIT, KeyframeGate, LightControl, OUTPUT_LIMIT, RETRY_PAUSE, Stage, VideoFrame,
    contained, lock, yield_processor_to_games,
};
use crate::{
    com::ComGuard,
    video::{
        convert::Converter,
        encoder::{Encoder, Format},
        gpu::Gpu,
        h264,
    },
};

const SIZE: (u32, u32) = (960, 540);
const FPS: u32 = 30;
const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / FPS as u64);
const CLOCK_TOLERANCE: Duration = Duration::from_millis(5);
/// Três períodos do leve. Se o driver travar, a captura segue com o principal antigo.
const SWITCH_WAIT: Duration = Duration::from_millis(100);

#[cfg(test)]
#[path = "pipeline_switch_test.rs"]
mod switch_test;

pub(super) type LightSink = Box<dyn FnMut(VideoFrame) -> bool + Send>;

#[derive(Default)]
struct Shared {
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    #[cfg(test)]
    idle: Option<mpsc::Sender<()>>,
    failed: AtomicU64,
    pending: AtomicBool,
    slot: Mutex<EncoderSlot>,
    released: Condvar,
}

#[derive(Default)]
struct EncoderSlot {
    light: bool,
    switching: bool,
}

struct LightLease<'a>(&'a Shared);

impl Drop for LightLease<'_> {
    fn drop(&mut self) {
        lock(&self.0.slot).light = false;
        self.0.released.notify_one();
    }
}

struct LeasedEncoder<'a, T> {
    // A ordem importa: o destrutor do MFT termina antes de avisar a captura.
    encoder: T,
    _lease: LightLease<'a>,
}

impl Shared {
    fn open_light<T>(
        &self,
        open: impl FnOnce() -> Result<T>,
    ) -> Result<Option<LeasedEncoder<'_, T>>> {
        {
            let mut slot = lock(&self.slot);
            if slot.switching || slot.light {
                return Ok(None);
            }
            slot.light = true;
        }
        // A abertura em curso já ocupa a vaga, mesmo se o driver acabar recusando.
        let lease = LightLease(self);
        Ok(Some(LeasedEncoder { encoder: open()?, _lease: lease }))
    }

    fn yield_to_switch<T>(&self, encoding: &mut Option<LeasedEncoder<'_, T>>) -> bool {
        let switching = lock(&self.slot).switching;
        if switching {
            *encoding = None;
        }
        switching
    }
}

struct SwitchLease<'a>(&'a LightProducer);

impl Drop for SwitchLease<'_> {
    fn drop(&mut self) {
        let control = &self.0.control;
        if control.bitrate_kbps.load(Ordering::Acquire) != 0
            && !control.unavailable.load(Ordering::Acquire)
        {
            control.keyframe_wanted.store(true, Ordering::Release);
        }
        lock(&self.0.shared.slot).switching = false;
    }
}

/// A operação inclui descartar o antigo ou a candidata recusada antes de retomar o leve.
pub(super) fn with_encoder_slot<T>(
    light: Option<&LightProducer>,
    replace: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _lease = light.map(LightProducer::reserve_encoder).transpose()?;
    replace()
}

struct Image {
    generation: u64,
    gpu: Gpu,
    texture: ID3D11Texture2D,
}

pub(super) struct LightProducer {
    control: Arc<LightControl>,
    shared: Arc<Shared>,
    tx: mpsc::SyncSender<Image>,
    converter: Option<Converter>,
    next: Instant,
    dirty: bool,
    active: bool,
    blank: bool,
    conversion_failures: u32,
}

impl LightProducer {
    fn reserve_encoder(&self) -> Result<SwitchLease<'_>> {
        let mut slot = lock(&self.shared.slot);
        anyhow::ensure!(!slot.switching, "já há uma troca de encoder em andamento");
        slot.switching = true;
        let (mut slot, timeout) = self
            .shared
            .released
            .wait_timeout_while(slot, SWITCH_WAIT, |slot| slot.light)
            .unwrap_or_else(|e| e.into_inner());
        if timeout.timed_out() || slot.light {
            slot.switching = false;
            anyhow::bail!("o encoder leve não foi liberado a tempo");
        }
        Ok(SwitchLease(self))
    }

    pub(super) fn spawn(
        control: Arc<LightControl>,
        sink: LightSink,
        started: Instant,
        force_software: bool,
        stop: Arc<AtomicBool>,
    ) -> Option<Self> {
        control.unavailable.store(force_software, Ordering::Release);
        if force_software {
            return None;
        }
        let shared =
            Arc::new(Shared { generation: control.generation.clone(), stop, ..Shared::default() });
        shared.generation.store(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new().name("vídeo leve".into()).spawn({
            let control = control.clone();
            let shared = shared.clone();
            move || match ComGuard::new() {
                Ok(_com) => work(&control, || run(&control, &shared, rx, sink, started)),
                Err(error) => {
                    log::warn!("sem COM para o vídeo leve: {error:#}");
                    control.unavailable.store(true, Ordering::Release);
                }
            }
        });
        if let Err(error) = thread {
            log::warn!("não foi possível iniciar a thread do vídeo leve: {error:#}");
            control.unavailable.store(true, Ordering::Release);
            return None;
        }
        // O encerramento do produtor desconecta a fila, sem esperar pelo driver.
        Some(Self {
            control,
            shared,
            tx,
            converter: None,
            next: started,
            dirty: true,
            active: false,
            blank: false,
            conversion_failures: 0,
        })
    }

    pub(super) fn revoke(&self) {
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn reset_image(&mut self) {
        self.converter = None;
        self.next = Instant::now();
        self.dirty = true;
        self.blank = false;
        self.conversion_failures = 0;
    }

    fn invalidate(&mut self) {
        self.revoke();
        self.reset_image();
    }

    pub(super) fn device_lost(&mut self) {
        self.invalidate();
    }

    pub(super) fn image_changed(&mut self) {
        self.dirty = true;
    }

    pub(super) fn poll(&mut self) {
        let generation = self.shared.generation.load(Ordering::Acquire);
        if self.shared.failed.load(Ordering::Acquire) == generation {
            self.control.suspend();
        }
        if self.control.unavailable.load(Ordering::Acquire) {
            if self.active {
                self.reset_image();
                self.active = false;
            }
            return;
        }
        let demand = self.control.bitrate_kbps.load(Ordering::Acquire) != 0;
        if self.active && !demand {
            self.control.deactivate();
            self.reset_image();
        }
        self.active = demand;
    }

    pub(super) fn publish(&mut self, gpu: &Gpu, stage: &Stage, new_picture: bool) {
        let blank = stage.black_on_air || stage.grabber.monitor_waiting();
        if blank && !self.blank {
            // Uma interrupção da captura não pode continuar mostrando a imagem anterior.
            self.invalidate();
        }
        self.blank = blank;
        self.dirty |= new_picture;
        let now = Instant::now();
        if !self.active
            || !self.dirty
            || !publication_due(&self.control, self.next, now)
            || self.control.bitrate_kbps.load(Ordering::Acquire) == 0
            || self.control.unavailable.load(Ordering::Acquire)
            || self.shared.pending.load(Ordering::Acquire)
        {
            return;
        }
        let Some(latest) = &stage.latest else { return };
        self.next = next_tick(self.next, now);
        // A mesma entrada evita um novo enquadramento ao passar de movimento a imagem parada.
        let result = self.convert(gpu, latest, stage.size);
        let texture = match result {
            Ok(texture) => texture,
            Err(error) => {
                self.conversion_failures += 1;
                log::warn!("falha ao converter o vídeo leve: {error:#}");
                if self.conversion_failures >= FAILURE_LIMIT {
                    self.control.suspend();
                    self.converter = None;
                }
                return;
            }
        };
        self.conversion_failures = 0;
        self.shared.pending.store(true, Ordering::Release);
        let image = Image {
            generation: self.shared.generation.load(Ordering::Acquire),
            gpu: gpu.clone(),
            texture,
        };
        match self.tx.try_send(image) {
            Ok(()) => {
                self.dirty = false;
                #[cfg(test)]
                if self.control.pattern_paced {
                    self.control.published.fetch_add(1, Ordering::Relaxed);
                }
            }
            Err(error) => {
                self.shared.pending.store(false, Ordering::Release);
                if matches!(error, mpsc::TrySendError::Disconnected(_)) {
                    self.control.retryable.store(false, Ordering::Release);
                    self.control.suspend();
                    self.converter = None;
                }
            }
        }
    }

    fn convert(
        &mut self,
        gpu: &Gpu,
        input: &ID3D11Texture2D,
        area: (u32, u32),
    ) -> Result<ID3D11Texture2D> {
        if self.converter.is_none() {
            self.converter = Some(Converter::new_owned(gpu, SIZE.0, SIZE.1, false)?);
        }
        self.converter.as_mut().expect("criado acima").convert_owned(input, area)
    }
}

impl Drop for LightProducer {
    fn drop(&mut self) {
        // Invalida inclusive um quadro feito por um worker ainda dentro do MFT.
        self.revoke();
    }
}

fn work(control: &LightControl, run: impl FnOnce()) {
    control.retryable.store(true, Ordering::Release);
    let ended = contained(|| {
        run();
        Ok(())
    });
    control.retryable.store(false, Ordering::Release);
    if let Err(error) = ended {
        log::error!("vídeo leve interrompido: {error:#}");
        control.suspend();
    }
}

struct Encoding {
    encoder: Encoder,
    keyframes: KeyframeGate,
    last_output: Instant,
    has_idr: bool,
}

impl Encoding {
    fn open(gpu: &Gpu, bitrate_kbps: u32) -> Result<Self> {
        let encoder = Encoder::hardware(
            gpu,
            Format { width: SIZE.0, height: SIZE.1, fps: FPS, bitrate_kbps },
        )?;
        Ok(Self {
            encoder,
            keyframes: KeyframeGate { recovering: true, ..Default::default() },
            last_output: Instant::now(),
            has_idr: false,
        })
    }

    fn encode(
        &mut self,
        control: &LightControl,
        image: &Image,
        time: Duration,
        bitrate: u32,
        shared: &Shared,
        sink: &mut LightSink,
    ) -> Result<bool> {
        if self.encoder.bitrate_kbps() != bitrate {
            self.encoder.set_bitrate(bitrate)?;
        }
        if self.keyframes.take_light(
            Instant::now(),
            &control.keyframe_wanted,
            &control.repair,
            image.generation,
        ) {
            log::debug!("Light: pedido de IDR ao encoder");
            self.encoder.force_keyframe();
        }
        let packets = self.encoder.encode(&image.texture, time)?;
        let mut produced = false;
        for packet in packets {
            if !current(control, shared, image.generation) {
                break;
            }
            let idr = packet.keyframe && h264::can_start_track(&packet.data);
            #[cfg(test)]
            if control.pattern_paced {
                control.encoded.fetch_add(1, Ordering::Relaxed);
                if !idr && (!self.has_idr || self.keyframes.recovering) {
                    control.suppressed.fetch_add(1, Ordering::Relaxed);
                }
            }
            if idr {
                log::debug!("Light: IDR emitido em {:?}", packet.time);
            }
            if !self.has_idr && !idr {
                continue;
            }
            self.has_idr = true;
            produced = true;
            if self.keyframes.recovering && !idr {
                continue;
            }
            self.keyframes.recovering = !sink(VideoFrame {
                encoder_format: Some(self.encoder.format()),
                data: packet.data,
                time: packet.time,
                keyframe: packet.keyframe,
                light_generation: Some(image.generation),
                bitrate_kbps: bitrate,
            });
            #[cfg(test)]
            if control.pattern_paced && self.keyframes.recovering {
                control.queue_refused.fetch_add(1, Ordering::Relaxed);
            }
        }
        if produced {
            self.last_output = Instant::now();
        }
        anyhow::ensure!(
            self.last_output.elapsed() < OUTPUT_LIMIT,
            "o encoder leve parou de produzir vídeo"
        );
        Ok(produced)
    }
}

fn current(control: &LightControl, shared: &Shared, generation: u64) -> bool {
    !shared.stop.load(Ordering::Acquire)
        && control.bitrate_kbps.load(Ordering::Acquire) != 0
        && !control.unavailable.load(Ordering::Acquire)
        && shared.generation.load(Ordering::Acquire) == generation
}

fn run(
    control: &LightControl,
    shared: &Shared,
    rx: mpsc::Receiver<Image>,
    mut sink: LightSink,
    started: Instant,
) {
    yield_processor_to_games();
    let mut latest: Option<Image> = None;
    let mut encoding = None;
    let mut generation = 0;
    let mut failures = 0;
    let mut retry_at = started;
    let mut next = started;
    #[cfg(test)]
    let paced = control.pattern_paced;
    #[cfg(not(test))]
    let paced = false;

    while !shared.stop.load(Ordering::Acquire) {
        // No padrão animado da T9 a captura já marca os slots de 30 Hz.
        // Uma segunda agenda independente pode recodificar a última textura
        // logo antes da nova chegar. Aceitar uma vez cada imagem publicada.
        if paced {
            latest = None;
        }
        let received = if paced && encoding.is_some() {
            rx.recv_timeout(PERIOD)
        } else if latest.is_some() || encoding.is_some() {
            rx.recv_timeout(next.saturating_duration_since(Instant::now()))
        } else {
            // A captura presa no driver ainda segura a fila. Observe também a parada
            // da sessão mesmo quando nunca chegou uma imagem.
            #[cfg(test)]
            if let Some(idle) = &shared.idle {
                let _ = idle.send(());
            }
            rx.recv_timeout(Duration::from_millis(500))
        };
        match received {
            Ok(image) => {
                shared.pending.store(false, Ordering::Release);
                if current(control, shared, image.generation) {
                    latest = Some(image);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if paced && latest.is_some() {
            let left = next.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                std::thread::sleep(left);
            }
        }
        let now = Instant::now();
        if now < next {
            continue;
        }
        if !paced {
            next = next_tick(next, now);
        }

        let active = shared.generation.load(Ordering::Acquire);
        if generation != active || !current(control, shared, active) {
            encoding = None;
            failures = 0;
            retry_at = now;
            generation = active;
        }
        // Mesmo sem imagem nova, ceder a vaga. A pausa conserva a última textura
        // para que uma fonte parada possa voltar a produzir na mesma geração.
        if shared.yield_to_switch(&mut encoding) {
            continue;
        }
        let Some(image) = &latest else { continue };
        if !current(control, shared, image.generation) {
            latest = None;
            continue;
        }
        if now < retry_at || shared.failed.load(Ordering::Acquire) == generation {
            continue;
        }

        let bitrate = control.bitrate_kbps.load(Ordering::Acquire);
        if bitrate == 0 {
            continue;
        }
        let result = (|| {
            if encoding.is_none() {
                encoding = shared.open_light(|| Encoding::open(&image.gpu, bitrate))?;
            }
            let Some(leased) = &mut encoding else { return Ok(false) };
            if !current(control, shared, image.generation) {
                return Ok(false);
            }
            if paced {
                next = Instant::now() + PERIOD - CLOCK_TOLERANCE;
            }
            leased.encoder.encode(control, image, started.elapsed(), bitrate, shared, &mut sink)
        })();
        match result {
            Ok(true) => failures = 0,
            Ok(false) => {}
            Err(error) => {
                failures += 1;
                log::warn!("falha no encoder leve ({failures}): {error:#}");
                if failures >= FAILURE_LIMIT {
                    shared.failed.store(generation, Ordering::Release);
                }
                encoding = None;
                retry_at = Instant::now() + RETRY_PAUSE;
            }
        }
    }
}

fn next_tick(scheduled: Instant, now: Instant) -> Instant {
    // Compensa pequenos atrasos do timer, sem disparar quadros em rajada.
    (scheduled + PERIOD).max(now + PERIOD - CLOCK_TOLERANCE)
}

fn publication_due(_control: &LightControl, scheduled: Instant, now: Instant) -> bool {
    // Uma leitura ligeiramente adiantada não precisa esperar o próximo
    // quadro da origem (16,7 ms). O worker continua limitando rajadas.
    #[cfg(test)]
    if _control.pattern_paced {
        return now + CLOCK_TOLERANCE >= scheduled;
    }
    now >= scheduled
}

#[cfg(test)]
#[test]
fn fhd_remote_light_cadence_keeps_distinct_images_despite_timer_jitter() {
    let control = LightControl { pattern_paced: true, ..LightControl::default() };
    let start = Instant::now();
    let mut next = start;
    let mut pictures = 0;
    // Captura a 60 Hz. Um desvio de até 6 ms não deve custar um novo
    // período inteiro quando uma imagem chega pouco antes do prazo.
    for i in 0..3600u64 {
        let now = start
            + Duration::from_nanos(i * 1_000_000_000 / 60)
            + Duration::from_micros((i * 7 % 11) * 600);
        if publication_due(&control, next, now) {
            pictures += 1;
            next = next_tick(next, now);
        }
    }
    assert!((1710..=1801).contains(&pictures), "{pictures} imagens em um minuto");
    assert!(!publication_due(&LightControl::default(), start + Duration::from_millis(1), start));
}

#[cfg(test)]
#[test]
fn stopping_the_main_pipeline_releases_the_idle_light_worker_even_with_the_sender_alive() {
    let control = LightControl::default();
    control.bitrate_kbps.store(900, Ordering::Release);
    let (idle, waiting) = mpsc::channel();
    let shared = Shared { idle: Some(idle), ..Default::default() };
    let (tx, rx) = mpsc::sync_channel(1);
    let (done, finished) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            run(&control, &shared, rx, Box::new(|_| true), Instant::now());
            done.send(()).unwrap();
        });
        waiting.recv_timeout(Duration::from_secs(2)).expect("o perfil leve não chegou à espera");
        shared.stop.store(true, Ordering::Release);
        let result = finished.recv_timeout(Duration::from_secs(2));
        // A captura presa ainda tem o emissor. Liberá-lo mesmo se o teste falhar.
        drop(tx);
        result.expect("o perfil leve ficou preso esperando a captura");
        assert!(!current(&control, &shared, 0), "um quadro atrasado ainda iria ao ar");
    });
}

#[cfg(test)]
#[test]
fn light_retry_forced_software_cannot_spawn_a_worker() {
    let control = Arc::new(LightControl::default());
    assert!(
        LightProducer::spawn(
            control.clone(),
            Box::new(|_| true),
            Instant::now(),
            true,
            Arc::default()
        )
        .is_none()
    );
    assert!(!control.retryable.load(Ordering::Acquire));
    let mut recovery = crate::session::LightRecovery::default();
    let t = Instant::now();
    for second in 0..=60 {
        recovery.update(&control, t + Duration::from_secs(second), true, 0);
        assert!(control.unavailable.load(Ordering::Acquire));
        assert_eq!(control.bitrate_kbps.load(Ordering::Acquire), 0);
    }
}

#[cfg(test)]
#[test]
fn light_failure_revokes_once_even_before_session_stops_demand() {
    let control = Arc::new(LightControl::default());
    let mut producer = LightProducer::spawn(
        control.clone(),
        Box::new(|_| true),
        Instant::now(),
        false,
        Arc::default(),
    )
    .unwrap();
    control.bitrate_kbps.store(1500, Ordering::Release);
    producer.poll();
    let old = control.generation.load(Ordering::Acquire);
    producer.shared.failed.store(old, Ordering::Release);
    producer.poll();
    assert!(control.unavailable.load(Ordering::Acquire));
    assert_ne!(control.generation.load(Ordering::Acquire), old);
    let revoked = control.generation.load(Ordering::Acquire);
    producer.poll();
    producer.poll();
    assert_eq!(control.generation.load(Ordering::Acquire), revoked);
    assert!(!producer.active);
    producer.device_lost();
    assert!(control.unavailable.load(Ordering::Acquire));
}

#[cfg(test)]
#[test]
fn a_light_worker_that_panics_is_suspended_and_never_retried() {
    let control = LightControl::default();
    control.bitrate_kbps.store(1500, Ordering::Release);
    work(&control, || panic!("de propósito"));
    assert!(control.unavailable.load(Ordering::Acquire));
    assert!(!control.retryable.load(Ordering::Acquire), "não há mais quem tente de novo");

    let control = LightControl::default();
    work(&control, || {});
    assert!(!control.unavailable.load(Ordering::Acquire), "encerrar é normal");
}

#[cfg(test)]
#[test]
fn a_late_light_tick_does_not_catch_up_with_a_burst() {
    let scheduled = Instant::now();
    assert_eq!(next_tick(scheduled, scheduled + Duration::from_millis(2)), scheduled + PERIOD);
    let late = scheduled + Duration::from_millis(30);
    assert_eq!(next_tick(scheduled, late), late + PERIOD - CLOCK_TOLERANCE);
}
