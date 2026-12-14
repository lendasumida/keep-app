#[test]
fn audio_window_shortage_after_prime_and_mute() {
    use crate::audio::{FRAME_LEN, mixer::SourceBuffer};
    let source = SourceBuffer::default();
    let p = std::sync::Arc::new(AudioProbe::new());
    assert!(source.probe.set(p.clone()).is_ok());
    let mut out = [0.; FRAME_LEN];
    source.push_silence(FRAME_LEN * 3 / 2);
    source.mix_into(&mut out);
    source.mix_into(&mut out);
    source.clear();
    source.mix_into(&mut out);
    let snapshot = p.snapshot().unwrap();
    assert_eq!(snapshot.0[AudioStage::Shortage as usize].count, 1);
    assert_eq!(snapshot.0[AudioStage::Trim as usize].count, 0);
    assert_eq!(p.snapshot().unwrap().0[AudioStage::Shortage as usize].count, 0);
}

#[tokio::test]
async fn audio_window_slow_consumer() {
    use crate::audio::FRAME_DURATION;
    use std::sync::Arc;
    let probe = Arc::new(AudioProbe::new());
    let (control, input) = tokio::sync::mpsc::channel(25);
    for i in 0..7 {
        control.try_send((vec![i], None)).unwrap();
    }
    drop(control);
    let mut delivered = Vec::new();
    let faults = crate::session::AudioFaults::default();
    crate::session::consume_audio(input, None, &faults, |data| {
        delivered.push(data[0]);
        std::future::ready(true)
    })
    .await;
    let (tx, rx) = tokio::sync::mpsc::channel(25);
    let (entered, start) = tokio::sync::oneshot::channel();
    let (release, resume) = tokio::sync::oneshot::channel();
    let mut gate = Some((entered, resume));
    let healthy = std::cell::RefCell::new(Vec::new());
    let consumer = crate::session::consume_audio(rx, Some(probe.clone()), &faults, |data| {
        let healthy = &healthy;
        let block = (data[0] == 1).then(|| gate.take().unwrap());
        async move {
            if let Some((entered, resume)) = block {
                entered.send(()).unwrap();
                resume.await.unwrap();
            }
            healthy.borrow_mut().push(data[0]);
            data[0] != 6
        }
    });
    let producer = async {
        let send = |i| tx.try_send((vec![i], Some(Instant::now()))).unwrap();
        send(0);
        send(1);
        start.await.unwrap();
        let at = tokio::time::Instant::now();
        for i in 1..=5 {
            tokio::time::sleep_until(at + FRAME_DURATION * i).await;
            send(i as u8 + 1);
        }
        assert_eq!(*healthy.borrow(), [0]);
        assert_eq!(tx.capacity(), 20);
        release.send(()).unwrap();
        drop(tx);
    };
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(producer, consumer);
    })
    .await
    .unwrap();
    assert_eq!(*healthy.borrow(), [0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(*healthy.borrow(), delivered);
    let snapshot = probe.snapshot().unwrap();
    let wait = &snapshot.0[AudioStage::Wait as usize];
    let write = &snapshot.0[AudioStage::Write as usize];
    assert_eq!(write.drops, 1);
    eprintln!("wait={wait:?} write={write:?}");
}

#[test]
fn audio_window_isolated_load_models() {
    use crate::audio::{FRAME_DURATION, FRAME_LEN, mixer::SourceBuffer};
    for (cpu_pause, gpu_pause, expected_gap, cuts) in [(0, 0, 1, 0), (6, 0, 7, 1), (0, 6, 1, 0)] {
        let source = SourceBuffer::default();
        let p = std::sync::Arc::new(AudioProbe::new());
        assert!(source.probe.set(p.clone()).is_ok());
        let mut mixer = AudioWindow::default();
        let mut video = AudioWindow::default();
        let mut frame = [0.; FRAME_LEN];
        for tick in 0..12 {
            source.push_silence(FRAME_LEN);
            if !(2..2 + gpu_pause).contains(&tick) {
                video.record(AudioStage::Queue, FRAME_DURATION * tick, false);
            }
            if !(2..2 + cpu_pause).contains(&tick) {
                mixer.record(AudioStage::Mixer, FRAME_DURATION * tick, false);
                source.mix_into(&mut frame);
            }
        }
        assert_eq!(video.max_gap, FRAME_DURATION * (gpu_pause + 1));
        assert_eq!(mixer.max_gap, FRAME_DURATION * expected_gap);
        assert_eq!(p.snapshot().unwrap().0[AudioStage::Trim as usize].count, cuts);
    }
}

#[test]
fn audio_window_detects_stall() {
    use crate::audio::FRAME_DURATION;
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let mut window = AudioWindow::default();
    for at in [std::time::Duration::ZERO, 3 * FRAME_DURATION] {
        window.record(AudioStage::Queue, at, tx.try_send(()).is_err());
    }
    assert_eq!(window.drops, 1);
    assert_eq!(window.max_gap, 3 * FRAME_DURATION);
}

use std::{
    sync::mpsc::{SyncSender, sync_channel},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    bitrate::{Feedback, VideoProfile},
    video::pipeline::VideoStatus,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum AudioStage {
    Capture,
    Mixer,
    Opus,
    Queue,
    Wait,
    Write,
    Shortage,
    Trim,
    Closed,
}

#[derive(Default, Debug)]
pub(crate) struct AudioWindow {
    count: u64,
    drops: u64,
    max_gap: Duration,
    max_duration: Duration,
    last: Option<Duration>,
    first_deviation: Option<Duration>,
    uncertain: bool,
    missed: u64,
}

impl AudioWindow {
    fn invalidate(&mut self, missed: u64) {
        if missed != 0 {
            self.missed += missed;
            self.uncertain = true;
            self.last = None;
        }
    }

    fn record(&mut self, stage: AudioStage, at: Duration, dropped: bool) {
        self.count += 1;
        self.drops += u64::from(dropped);
        if dropped {
            self.first_deviation.get_or_insert(at);
        }
        // Capturas concorrentes: o intervalo vem de cada fonte, nunca entre fontes.
        if !matches!(stage, AudioStage::Capture)
            && let Some(last) = self.last.replace(at)
        {
            self.gap(at, at.saturating_sub(last));
        }
    }

    fn gap(&mut self, at: Duration, gap: Duration) {
        self.max_gap = self.max_gap.max(gap);
        if gap > crate::audio::FRAME_DURATION * 3 / 2 {
            self.first_deviation.get_or_insert(at);
        }
    }
}

pub(crate) struct AudioProbe {
    origin: Instant,
    windows: std::sync::Mutex<[AudioWindow; 9]>,
    missed: [std::sync::atomic::AtomicU64; 9],
}

impl AudioProbe {
    pub(crate) fn new() -> Self {
        Self { origin: Instant::now(), windows: Default::default(), missed: Default::default() }
    }

    pub(crate) fn observe(&self, stage: AudioStage, duration: Duration, dropped: bool) {
        self.observe_at(stage, self.origin.elapsed(), duration, dropped);
    }

    fn observe_at(&self, stage: AudioStage, at: Duration, duration: Duration, dropped: bool) {
        let missed = &self.missed[stage as usize];
        let Ok(mut windows) = self.windows.try_lock() else {
            missed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        let w = &mut windows[stage as usize];
        w.invalidate(missed.swap(0, std::sync::atomic::Ordering::Relaxed));
        w.record(stage, at, dropped);
        if matches!(stage, AudioStage::Capture) {
            // O relógio local da fonte avança inclusive quando a sonda perde a amostra.
            w.gap(at, duration);
        } else {
            w.max_duration = w.max_duration.max(duration);
            if duration > crate::audio::FRAME_DURATION {
                w.first_deviation.get_or_insert(at);
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Option<Box<AudioSnapshot>> {
        let mut windows = self.windows.try_lock().ok()?;
        let mut old = std::mem::take(&mut *windows);
        let mut total = 0;
        for ((next, prev), missed) in windows.iter_mut().zip(&mut old).zip(&self.missed) {
            prev.invalidate(missed.swap(0, std::sync::atomic::Ordering::Relaxed));
            total += prev.missed;
            next.last = prev.last;
        }
        drop(windows);
        Some(Box::new((old, total)))
    }
}

type AudioSnapshot = ([AudioWindow; 9], u64);

pub(crate) fn video_rate(bytes: u64, elapsed_ms: u64) -> Option<u64> {
    u64::try_from((u128::from(bytes) * 8).checked_div(elapsed_ms.into())?).ok()
}

pub(crate) fn limits(config: u32, copies: u32, relay: bool) -> (u32, &'static str) {
    let cap = config.min(copies);
    let turn = crate::bitrate::RELAY_CEILING_KBPS;
    if relay && turn < cap {
        return (turn, "TURN");
    }
    let reason = match (copies.cmp(&config), relay && turn == cap) {
        (std::cmp::Ordering::Less, false) => "copies",
        (std::cmp::Ordering::Less, true) => "copies+TURN",
        (std::cmp::Ordering::Equal, false) => "config+copies",
        (std::cmp::Ordering::Equal, true) => "config+copies+TURN",
        (_, true) => "config+TURN",
        (_, false) => "config",
    };
    (cap, reason)
}

#[derive(Default)]
pub(crate) struct CopyWindow {
    pub generation: u64,
    pub paused: bool,
    pub reserved_kbps: u32,
    pub loan_kbps: u32,
    pub loan_left_ms: Option<u128>,
    pub reason: &'static str,
    pub main_block: Option<&'static str>,
    pub probe_block: Option<&'static str>,
    pub probe: &'static str,
    pub target: Option<usize>,
    pub ceiling_kbps: u32,
    pub api_frame_kbps: [u32; 2],
    pub awaiting_api_rate: bool,
    pub api_rate_return_ms: Option<u128>,
    pub audio_packets: u64,
    pub relay: Option<bool>,
    pub profile: usize,
    pub pending: Option<usize>,
    pub loss: Option<f32>,
    pub estimate: Option<u32>,
    pub queue: (usize, usize, bool),
    pub api_bytes: [u64; 2],
    pub switches: u64,
    pub expired: u64,
    pub rtcp: u64,
    pub failures: u64,
}

#[derive(Default)]
pub(crate) struct Summary {
    pub charged_kbps: u32,
    pub audio: Option<Box<AudioSnapshot>>,
    pub copies: Vec<CopyWindow>,
    pub encoded_bytes: [Option<u64>; 2],
    pub upload: [u32; 2],
    pub requested: u32,
    pub media: crate::rtc::MediaTotals,
    pub feedback: Feedback,
    pub ceiling: u32,
    pub target: u32,
    pub limit: u32,
    pub elapsed_ms: u128,
    pub encoded: u64,
    pub discarded: u64,
    pub full_drops: u64,
    pub sent: u64,
    pub light_feedback: Feedback,
    pub light_target: u32,
    pub light_full: u64,
}

struct Batch {
    utc_ms: u128,
    at: u64,
    generations: [u64; 2],
    windows: [Option<(u64, u64)>; 2],
    format: (u32, u32, u32, bool),
    bitrate: u32,
    summary: Summary,
}

impl Batch {
    fn log(self) {
        for profile in [VideoProfile::Main, VideoProfile::Light] {
            let i = profile.index();
            if let Some((ms, frames)) = self.windows[i] {
                log::debug!(target: "keep::video_diagnostics",
                    "utc_ref_ms={} mono_ms={} janela_ms={ms} perfil={profile:?} geracao={} etapa=encoder quadros={frames}",
                    self.utc_ms, self.at, self.generations[i]);
            }
        }
        let (width, height, fps, hardware) = self.format;
        let Summary {
            charged_kbps,
            audio,
            encoded_bytes,
            copies,
            upload,
            requested,
            media,
            feedback,
            ceiling,
            target,
            limit,
            elapsed_ms,
            encoded,
            discarded,
            full_drops,
            sent,
            light_feedback,
            light_target,
            light_full,
        } = self.summary;
        if let Some(audio) = audio {
            log::debug!(target: "keep::video_diagnostics",
                "mono_ms={} audio=captura,mixer,opus,fila,espera,escrita,falta,corte,fechada {:?} observacoes_perdidas={}",
                self.at, audio.0, audio.1);
        }
        let ms = elapsed_ms as u64;
        let hard = limits(ceiling, upload[0], feedback.relayed);
        log::debug!(target: "keep::video_diagnostics",
            "mono_ms={} teto_copias={upload:?} reserva_sala_kbps={charged_kbps} limite_main={hard:?} pedido={requested} aceito={} bytes_encoder={encoded_bytes:?} bytes_rtc={:?} kbps_rtc={:?} idr={:?} kbps_quadro={:?}",
            self.at, self.bitrate, media.bytes, media.bytes.map(|n| video_rate(n, ms)), media.idr, media.accepted);
        for c in copies {
            log::debug!(target: "keep::video_diagnostics",
                "mono_ms={} copia={} relay={:?} perfil={} pendente={:?} perda={:?} estimativa={:?} fila_livre_total_cheia={:?} bytes_aceitos_api={:?} kbps_aceitos_api={:?} trocas={} expiradas={} rtcp={} falhas={} \
                 pausa={} motivo={} veto_main={:?} veto_sondagem={:?} destino={:?} teto_kbps={} reserva_kbps={} emprestimo_kbps={} prazo_ms={:?} sondagem={} quadro_aceito_api_kbps={:?} aguarda_taxa_api={} retorno_taxa_api_ms={:?} opus_rtp_bytes_positivos={}",
                self.at,c.generation,c.relay,c.profile,c.pending,c.loss,c.estimate,c.queue,c.api_bytes,
                c.api_bytes.map(|n| video_rate(n,ms)),c.switches,c.expired,c.rtcp,c.failures,
                c.paused,c.reason,c.main_block,c.probe_block,c.target,c.ceiling_kbps,c.reserved_kbps,c.loan_kbps,c.loan_left_ms,c.probe,c.api_frame_kbps,c.awaiting_api_rate,c.api_rate_return_ms,c.audio_packets);
        }
        log::debug!(target: "keep::video_diagnostics",
            "rede={feedback:?} teto={ceiling} alvo={target} encoder={} kbps; \
             {width}x{height} fps={fps} limite_fps={limit} hardware={hardware} \
             janela_ms={elapsed_ms} codificados={encoded} descartados={discarded} perdidos_fila={full_drops} \
             bytes_enfileirados={sent} leve={light_feedback:?} \
             alvo_leve={light_target} perdidos_fila_leve={light_full}", self.bitrate);
    }
}

#[derive(Default)]
pub(crate) struct Delta(Option<(u64, u64, u64)>);

impl Delta {
    pub(crate) fn observe(
        &mut self,
        generation: u64,
        at_ms: u64,
        total: u64,
    ) -> Option<(u64, u64)> {
        let (previous, at, count) = self.0.replace((generation, at_ms, total))?;
        if generation != previous || at_ms <= at {
            return None;
        }
        Some((at_ms - at, total.checked_sub(count)?))
    }
}

pub(crate) struct Diagnostics {
    origin: Instant,
    utc_ms: u128,
    frames: [Delta; 2],
    format: Option<(u32, u32, u32, bool)>,
    generation: u64,
    output: SyncSender<Batch>,
}

impl Diagnostics {
    pub(crate) fn requested() -> bool {
        std::env::var_os("KEEP_VIDEO_DIAGNOSTICS").as_deref() == Some("1".as_ref())
    }

    pub(crate) fn enabled() -> Option<Self> {
        if !Self::requested() {
            return None;
        }
        // O logger escreve em disco. Descartar uma amostra é preferível a atrasar a sessão.
        let (output, batches) = sync_channel::<Batch>(8);
        std::thread::Builder::new()
            .name("video-log".into())
            .spawn(move || {
                for batch in batches {
                    batch.log();
                }
            })
            .ok()?;
        Some(Self::new(output))
    }

    fn new(output: SyncSender<Batch>) -> Self {
        Self {
            origin: Instant::now(),
            utc_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            frames: Default::default(),
            format: None,
            generation: 0,
            output,
        }
    }

    pub(crate) fn sample(
        &mut self,
        now: Instant,
        video: &VideoStatus,
        light_generation: u64,
        light_frames: u64,
        summary: Summary,
    ) {
        let format = (video.width, video.height, video.fps, video.hardware);
        if self.format.replace(format) != Some(format) {
            self.generation += 1;
        }
        let at = now.duration_since(self.origin).as_millis() as u64;
        let _ = self.output.try_send(Batch {
            utc_ms: self.utc_ms,
            at,
            format,
            bitrate: video.bitrate_kbps,
            generations: [self.generation, light_generation],
            windows: [
                self.frames[0].observe(self.generation, at, video.frames),
                self.frames[1].observe(light_generation, at, light_frames),
            ],
            summary,
        });
    }
}

#[test]
fn diagnostics_batch() {
    let (output, input) = sync_channel(1);
    let mut d = Diagnostics::new(output);
    let mut video = VideoStatus { frames: 100, ..Default::default() };
    let start = d.origin;
    d.sample(start, &video, 1, 10, Summary::default());
    assert_eq!(input.try_recv().unwrap().windows, [None, None]);
    video.frames += 60;
    d.sample(
        start + std::time::Duration::from_secs(1),
        &video,
        1,
        40,
        Summary { sent: 321, ..Default::default() },
    );
    let batch = input.try_recv().unwrap();
    assert_eq!(batch.windows, [Some((1000, 60)), Some((1000, 30))]);
    assert_eq!(batch.summary.sent, 321);
    assert!(input.try_recv().is_err());
}

#[test]
fn diagnostics_reset() {
    let mut d = Delta::default();
    assert_eq!(d.observe(1, 0, 100), None);
    assert_eq!(d.observe(1, 1000, 140), Some((1000, 40)));
    assert_eq!(d.observe(2, 2000, 5), None);
    assert_eq!(d.observe(2, 3000, 1), None);
    assert_eq!(d.observe(2, 4200, 4), Some((1200, 3)));
    assert_eq!(d.observe(3, 5000, 8), None);
    assert_eq!(d.observe(3, 5000, 9), None);
}

#[test]
#[ignore = "60 s de vídeo sintético local no Windows; executar isoladamente"]
fn diagnostics_pattern() {
    use crate::{
        config::{MonitorCapture, Resolution},
        video::{
            pipeline::{VideoPipeline, VideoSettings},
            sources::SourceId,
        },
    };
    use std::time::Duration;

    struct Sink(std::sync::Mutex<std::fs::File>);
    impl log::Log for Sink {
        fn enabled(&self, meta: &log::Metadata<'_>) -> bool {
            meta.target() == "keep::video_diagnostics"
        }
        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                use std::io::Write;
                writeln!(self.0.lock().unwrap(), "{}", record.args()).unwrap();
            }
        }
        fn flush(&self) {}
    }
    let path = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join(format!("keep-pattern-{}.log", std::process::id()));
    let file = std::fs::File::create_new(path).unwrap();
    log::set_boxed_logger(Box::new(Sink(std::sync::Mutex::new(file)))).unwrap();
    log::set_max_level(log::LevelFilter::Debug);
    let (tx, rx) = sync_channel(4096);
    let video = VideoPipeline::start(
        VideoSettings {
            resolution: Resolution::P1080,
            fps: 60,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        },
        SourceId::TestPattern,
        8000,
        move |_| tx.try_send(Instant::now()).is_ok(),
    )
    .unwrap();
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    rx.try_iter().for_each(drop);
    let mut diag = Diagnostics::enabled();
    let initial = video.control.status();
    let start = Instant::now();
    let mut status = initial.clone();
    for second in 0..=60 {
        std::thread::sleep(
            (start + Duration::from_secs(second)).saturating_duration_since(Instant::now()),
        );
        status = video.control.status();
        assert!(status.failure.is_none());
        if let Some(d) = &mut diag {
            d.sample(Instant::now(), &status, 0, 0, Summary::default());
        }
    }
    let end = Instant::now();
    let times: Vec<_> = rx.try_iter().filter(|t| *t >= start && *t < end).collect();
    let mut gaps: Vec<_> = times.windows(2).map(|w| (w[1] - w[0]).as_micros()).collect();
    gaps.sort_unstable();
    let seconds = (end - start).as_secs_f64();
    println!(
        "diag={} hw={} {}x{} fps_limit={} seconds={seconds:.4} frames={} fps={:.4} drops={} p95_us={}",
        diag.is_some(),
        status.hardware,
        status.width,
        status.height,
        status.fps,
        times.len(),
        times.len() as f64 / seconds,
        status.dropped_frames - initial.dropped_frames,
        gaps[(95 * gaps.len()).div_ceil(100) - 1]
    );
}

#[test]
#[ignore = "matriz GPU local; um cenário por processo"]
fn diagnostics_gpu_matrix() {
    use crate::{
        config::{MonitorCapture, Resolution},
        video::{
            capture::Grabber,
            gpu::Gpu,
            pipeline::{LightControl, VideoPipeline, VideoSettings},
            sources::SourceId,
        },
    };
    use std::{
        sync::{Arc, atomic::Ordering},
        time::{Duration, SystemTime},
    };
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    let mode = std::env::var("KEEP_GPU_CASE").unwrap();
    let (tx, rx) = sync_channel(8192);
    let main = move |_| tx.try_send(("main", Instant::now())).is_ok();
    let (lt, lr) = sync_channel(4096);
    let settings = VideoSettings {
        resolution: Resolution::P1080,
        fps: 60,
        monitor_capture: MonitorCapture::Standard,
        stretch: false,
        force_software: false,
    };
    let source = SourceId::TestPattern;
    let mut grab = None;
    let video = match mode.as_str() {
        "idle" => None,
        "source" => {
            grab = Some(Grabber::open(&Gpu::new().unwrap(), source).unwrap());
            None
        }
        "main" => Some(VideoPipeline::start(settings, source, 8000, main).unwrap()),
        "dual" => {
            let light = Arc::new(LightControl::default());
            light.bitrate_kbps.store(1500, Ordering::Release);
            Some(
                VideoPipeline::start_with_light(
                    settings,
                    source,
                    None,
                    8000,
                    8000,
                    main,
                    light,
                    move |_| lt.try_send(("light", Instant::now())).is_ok(),
                )
                .unwrap(),
            )
        }
        _ => panic!("cenário inválido"),
    };
    if let Some(v) = &video {
        assert!(v.control.status().hardware);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if mode == "dual" {
            lr.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    }
    let epoch = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_micros();
    let start = Instant::now();
    let mut frames = Vec::with_capacity(8192);
    for tick in 0..=68 * 60 {
        std::thread::sleep(
            (start + Duration::from_secs_f64(f64::from(tick) / 60.0))
                .saturating_duration_since(Instant::now()),
        );
        if tick == 300 {
            std::fs::write(dir.join("ready"), std::process::id().to_string()).unwrap();
        }
        if let Some(g) = &mut grab {
            g.picture().unwrap().unwrap();
            frames.push(("source", Instant::now()));
        } else if tick == 300 {
            std::thread::sleep(Duration::from_secs(63));
            break;
        }
    }
    if let Some(v) = &video {
        assert!(v.control.status().failure.is_none());
    }
    frames.extend(rx.try_iter().chain(lr.try_iter()));
    let mut csv = String::from("profile,utc_us\n");
    for (profile, time) in frames {
        use std::fmt::Write;
        writeln!(csv, "{profile},{}", epoch + time.duration_since(start).as_micros()).unwrap();
    }
    std::fs::write(dir.join("frames.csv"), csv).unwrap();
}
#[test]
fn audio_window_first_deviation_and_contention() {
    use AudioStage::*;
    let p = AudioProbe::new();
    let ms = Duration::from_millis;
    p.observe_at(Mixer, ms(0), ms(0), false);
    p.observe_at(Mixer, ms(60), ms(0), false);
    p.observe_at(Mixer, ms(180), ms(0), false);
    p.observe_at(Opus, ms(205), ms(25), false);
    p.observe_at(Queue, ms(206), ms(0), true);
    let snapshot = p.snapshot().unwrap();
    assert_eq!(snapshot.0[Mixer as usize].first_deviation, Some(ms(60)));
    assert_eq!(snapshot.0[Opus as usize].first_deviation, Some(ms(205)));
    assert_eq!(snapshot.0[Queue as usize].first_deviation, Some(ms(206)));
    let guard = p.windows.lock().unwrap();
    p.observe_at(Mixer, ms(200), ms(0), false);
    drop(guard);
    p.observe_at(Mixer, ms(220), ms(0), false);
    let snapshot = p.snapshot().unwrap();
    let mixer = &snapshot.0[Mixer as usize];
    assert!(mixer.uncertain);
    assert_eq!(mixer.max_gap, Duration::ZERO);
    assert_eq!(mixer.first_deviation, None);
    p.observe_at(Mixer, ms(240), ms(0), false);
    assert_eq!(p.snapshot().unwrap().0[Mixer as usize].max_gap, ms(20));
}
