//! Thread de vídeo: captura, converte e codifica no ritmo pedido.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

use super::{
    capture::Grabber,
    convert::Converter,
    encoder::{self, Encoder, Format, Packet},
    gpu::Gpu,
    layout::output_size,
    sources::SourceId,
};
use crate::{com::ComGuard, config::Resolution};

/// Intervalo mínimo entre quadros completos pedidos pelos espectadores.
const KEYFRAME_SPACING: Duration = Duration::from_millis(500);
/// Falhas seguidas antes de desistir do encoder da placa.
const FAILURE_LIMIT: u32 = 3;
const SOFTWARE_BOUNDS: (u32, u32) = (1280, 720);
const SOFTWARE_FPS: u32 = 30;
/// Depois da última mudança, continua codificando para a imagem ganhar nitidez.
const SETTLE: Duration = Duration::from_millis(250);
/// Com a imagem parada, um quadro de tempos em tempos.
const KEEPALIVE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug)]
pub struct VideoSettings {
    pub resolution: Resolution,
    pub fps: u32,
    /// Ignora o encoder da placa (diagnóstico).
    pub force_software: bool,
}

pub struct VideoFrame {
    pub data: Vec<u8>,
    /// Instante da captura, contado do início do vídeo. Os intervalos variam: com a
    /// tela parada quase nada é enviado.
    pub time: Duration,
    pub keyframe: bool,
}

#[derive(Clone, Debug, Default)]
pub struct VideoStatus {
    pub encoder: String,
    pub hardware: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    /// Aviso que não interrompe a transmissão.
    pub problem: Option<String>,
    /// O vídeo parou de vez.
    pub failure: Option<String>,
}

pub struct VideoControl {
    pub bitrate_kbps: AtomicU32,
    /// Teto temporário de quadros por segundo; 0 usa o configurado.
    pub fps_limit: AtomicU32,
    pub keyframe_wanted: Arc<AtomicBool>,
    source: Mutex<SourceId>,
    status: Mutex<VideoStatus>,
}

impl VideoControl {
    pub fn set_source(&self, source: SourceId) {
        *lock(&self.source) = source;
    }

    pub fn status(&self) -> VideoStatus {
        lock(&self.status).clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct VideoPipeline {
    pub control: Arc<VideoControl>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl VideoPipeline {
    /// Só retorna depois que captura e encoder estão prontos. `sink` devolve `false`
    /// quando precisou descartar o quadro.
    pub fn start(
        settings: VideoSettings,
        source: SourceId,
        bitrate_kbps: u32,
        sink: impl FnMut(VideoFrame) -> bool + Send + 'static,
    ) -> Result<Self> {
        let control = Arc::new(VideoControl {
            bitrate_kbps: AtomicU32::new(bitrate_kbps),
            fps_limit: AtomicU32::new(0),
            keyframe_wanted: Arc::default(),
            source: Mutex::new(source),
            status: Mutex::default(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = {
            let (control, stop) = (control.clone(), stop.clone());
            std::thread::Builder::new().name("video".into()).spawn(move || {
                if let Err(error) = run(settings, &control, &stop, sink, &ready_tx) {
                    log::error!("vídeo interrompido: {error:#}");
                    lock(&control.status).failure = Some(format!("{error:#}"));
                    let _ = ready_tx.send(Err(error));
                }
            })?
        };
        ready_rx
            .recv_timeout(Duration::from_secs(20))
            .map_err(|_| anyhow!("o vídeo não iniciou a tempo"))??;
        Ok(Self { control, stop, thread: Some(thread) })
    }
}

impl Drop for VideoPipeline {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Tudo que depende da fonte e do tamanho do vídeo.
struct Stage {
    source: SourceId,
    grabber: Grabber,
    converter: Converter,
    encoder: Encoder,
    fps: u32,
    /// Última imagem convertida, para repetir quando preciso.
    latest: Option<ID3D11Texture2D>,
    cadence: Cadence,
}

/// Decide quando vale a pena codificar.
#[derive(Default)]
struct Cadence {
    changed: Option<Instant>,
    encoded: Option<Instant>,
}

impl Cadence {
    fn due(&mut self, now: Instant, changed: bool, forced: bool) -> bool {
        if changed {
            self.changed = Some(now);
        }
        let settling = self.changed.is_some_and(|at| now.duration_since(at) < SETTLE);
        let stale = self.encoded.is_none_or(|at| now.duration_since(at) >= KEEPALIVE);
        let due = changed || forced || settling || stale;
        if due {
            self.encoded = Some(now);
        }
        due
    }
}

/// Atende pedidos de quadro completo, sem exagerar.
#[derive(Default)]
struct KeyframeGate(Option<Instant>);

impl KeyframeGate {
    fn take(&mut self, wanted: &AtomicBool) -> bool {
        let allowed = self.0.is_none_or(|at| at.elapsed() >= KEYFRAME_SPACING)
            && wanted.swap(false, Ordering::AcqRel);
        if allowed {
            self.0 = Some(Instant::now());
        }
        allowed
    }
}

impl Stage {
    fn new(
        gpu: &Gpu,
        source: SourceId,
        settings: VideoSettings,
        software: bool,
        bitrate_kbps: u32,
        control: &VideoControl,
    ) -> Result<Self> {
        let grabber = Grabber::open(gpu, source)?;
        let format = |bounds: (u32, u32), fps| {
            let (width, height) = output_size(grabber.size(), bounds);
            Format { width, height, fps, bitrate_kbps }
        };
        let hardware = (!software && !settings.force_software)
            .then(|| {
                let format = format(settings.resolution.bounds(), settings.fps);
                Encoder::hardware(gpu, format).map(|encoder| (encoder, format))
            })
            .and_then(|result| {
                result.inspect_err(|error| log::warn!("sem encoder na placa: {error:#}")).ok()
            });
        let (encoder, format) = match hardware {
            Some(ready) => ready,
            None => {
                // No processador, limita o custo.
                let bounds = settings.resolution.bounds();
                let bounds = (bounds.0.min(SOFTWARE_BOUNDS.0), bounds.1.min(SOFTWARE_BOUNDS.1));
                let format = format(bounds, settings.fps.min(SOFTWARE_FPS));
                (Encoder::software(gpu, format)?, format)
            }
        };
        let converter = Converter::new(gpu, format.width, format.height)?;
        {
            let mut status = lock(&control.status);
            status.encoder = encoder.name.clone();
            status.hardware = encoder.is_hardware();
            status.width = format.width;
            status.height = format.height;
            status.fps = format.fps;
            status.problem = None;
        }
        Ok(Self {
            source,
            grabber,
            converter,
            encoder,
            fps: format.fps,
            latest: None,
            cadence: Cadence::default(),
        })
    }

    /// O encoder reparte o bitrate pelos quadros por segundo com que foi aberto. Com menos
    /// quadros que isso, cada um recebe proporcionalmente mais.
    fn set_rate(&mut self, bitrate_kbps: u32, fps: u32) {
        let wanted = bitrate_kbps.saturating_mul(self.fps) / fps.max(1);
        if wanted != self.encoder.bitrate_kbps() {
            self.encoder.set_bitrate(wanted);
        }
    }

    /// Um passo do vídeo. Não devolve nada se não houver o que enviar.
    fn step(
        &mut self,
        time: Duration,
        keyframes: &mut KeyframeGate,
        wanted: &AtomicBool,
    ) -> Result<Vec<Packet>> {
        let changed = match self.grabber.picture()? {
            Some(picture) => {
                self.latest = Some(self.converter.convert(&picture)?);
                true
            }
            None => false,
        };
        let Some(image) = &self.latest else {
            return Ok(Vec::new());
        };
        let keyframe = keyframes.take(wanted);
        if !self.cadence.due(Instant::now(), changed, keyframe) {
            return Ok(Vec::new());
        }
        if keyframe {
            self.encoder.force_keyframe();
        }
        self.encoder.encode(image, time)
    }
}

fn run(
    settings: VideoSettings,
    control: &VideoControl,
    stop: &AtomicBool,
    mut sink: impl FnMut(VideoFrame) -> bool,
    ready: &mpsc::Sender<Result<()>>,
) -> Result<()> {
    let _com = ComGuard::new()?;
    encoder::startup()?;
    let gpu = Gpu::new()?;
    let mut bitrate = control.bitrate_kbps.load(Ordering::Relaxed);
    let mut source = *lock(&control.source);
    let mut software = false;
    let mut stage = Stage::new(&gpu, source, settings, software, bitrate, control)?;
    let _ = ready.send(Ok(()));

    let started = Instant::now();
    let mut next = started;
    let mut keyframes = KeyframeGate::default();
    let mut checked = started;
    let mut failures = 0;

    while !stop.load(Ordering::Acquire) {
        let limit = control.fps_limit.load(Ordering::Relaxed);
        let fps = if limit == 0 { stage.fps } else { stage.fps.min(limit) };
        next += Duration::from_secs(1) / fps;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            // Atrasado: pula quadros em vez de tentar recuperar.
            next = now;
        }

        let wanted = *lock(&control.source);
        if wanted != source {
            source = wanted;
            match Stage::new(&gpu, source, settings, software, bitrate, control) {
                Ok(new) => stage = new,
                Err(error) => {
                    log::warn!("troca de fonte falhou: {error:#}");
                    lock(&control.status).problem =
                        Some("Não foi possível trocar a fonte. A anterior continua.".to_owned());
                }
            }
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if stage.source == source && source.is_gone() {
                lock(&control.status).problem =
                    Some("A tela ou janela compartilhada foi fechada. Escolha outra.".to_owned());
            }
        }

        bitrate = control.bitrate_kbps.load(Ordering::Relaxed);
        stage.set_rate(bitrate, fps);
        lock(&control.status).fps = fps;

        match stage.step(started.elapsed(), &mut keyframes, &control.keyframe_wanted) {
            Ok(packets) => {
                for packet in packets {
                    failures = 0;
                    lock(&control.status).frames += 1;
                    let frame = VideoFrame {
                        data: packet.data,
                        time: packet.time,
                        keyframe: packet.keyframe,
                    };
                    if !sink(frame) {
                        control.keyframe_wanted.store(true, Ordering::Release);
                    }
                }
            }
            Err(error) => {
                failures += 1;
                log::warn!("falha ao codificar ({failures}): {error:#}");
                if failures >= FAILURE_LIMIT {
                    if software {
                        return Err(error);
                    }
                    log::warn!("trocando para o encoder por software");
                    software = true;
                    failures = 0;
                    stage = Stage::new(&gpu, stage.source, settings, software, bitrate, control)?;
                } else {
                    // Recomeça o encoder: erros de driver costumam ser passageiros.
                    stage = Stage::new(&gpu, stage.source, settings, software, bitrate, control)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_picture_is_encoded_only_to_settle_and_keep_alive() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut cadence = Cadence::default();
        assert!(cadence.due(at(0), true, false));
        assert!(cadence.due(at(100), false, false), "ganhando nitidez");
        assert!(!cadence.due(at(300), false, false));
        assert!(!cadence.due(at(1000), false, false));
        assert!(cadence.due(at(1100), false, false), "um quadro por segundo");
        assert!(!cadence.due(at(1200), false, false));
        assert!(cadence.due(at(1300), false, true), "espectador novo");
        assert!(cadence.due(at(1400), true, false), "a tela mudou");
        assert!(cadence.due(at(1600), false, false));
    }

    #[test]
    fn keyframes_are_spaced() {
        let wanted = AtomicBool::new(false);
        let mut gate = KeyframeGate::default();
        assert!(!gate.take(&wanted));
        wanted.store(true, Ordering::Release);
        assert!(gate.take(&wanted));
        wanted.store(true, Ordering::Release);
        assert!(!gate.take(&wanted));
        assert!(wanted.load(Ordering::Acquire), "o pedido continua pendente");
    }
}
