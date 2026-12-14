//! Captura WASAPI: áudio de um processo, do sistema inteiro ou do microfone.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Media::Audio::*,
        System::{
            Com::{
                BLOB, CLSCTX_ALL, CoCreateInstance, CoTaskMemFree,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
            },
            Threading::{CreateEventW, WaitForSingleObject},
            Variant::VT_BLOB,
        },
    },
    core::{Interface, Ref, implement},
};

use super::{CHANNELS, SAMPLE_RATE, mixer::SourceBuffer};
use crate::com::ComGuard;

/// Quanto parar uma captura espera pela thread dela antes de deixá-la solta.
const STOP_WAIT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureKind {
    /// Som de um processo e dos filhos dele.
    Process(u32),
    /// Som do sistema, menos o de um processo e dos filhos dele.
    AllExcept(u32),
    /// Som da saída padrão.
    System,
    /// Entrada padrão.
    Microphone,
}

/// Uma captura em andamento. Parar é largar o valor.
pub struct Capture {
    pub buffer: Arc<SourceBuffer>,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    /// Dispositivo padrão em uso, para perceber quando o usuário troca de fone.
    pub device_id: Option<String>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn start(kind: CaptureKind) -> Result<Self> {
        spawn_capture(
            format!("{kind:?}"),
            Duration::from_secs(5),
            move |buffer, stop, ready, started| run(kind, buffer, stop, ready, started),
        )
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

/// Inicia `work` numa thread própria e espera até `wait` por ela dizer que abriu. Se a
/// thread não responde (um driver preso numa chamada do WASAPI), ela é deixada solta,
/// já sinalizada para parar: esperar por ela travaria quem chamou, e depois o `Drop`.
fn spawn_capture<F>(name: String, wait: Duration, work: F) -> Result<Capture>
where
    F: FnOnce(
            &SourceBuffer,
            &AtomicBool,
            &mpsc::Sender<Result<Option<String>>>,
            &mut bool,
        ) -> Result<()>
        + Send
        + 'static,
{
    let buffer = Arc::new(SourceBuffer::default());
    let stop = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicBool::new(true));
    let (ready_tx, ready_rx) = mpsc::channel();
    let thread = {
        let (buffer, stop, alive) = (buffer.clone(), stop.clone(), alive.clone());
        let log_name = name.clone();
        std::thread::Builder::new().name(format!("audio-{name}")).spawn(move || {
            let _ended = Ended(alive);
            let mut started = false;
            if let Err(error) = work(&buffer, &stop, &ready_tx, &mut started) {
                // Uma falha ao abrir é registrada por quem pediu a captura.
                if started {
                    log::warn!("captura {log_name} encerrada: {error:#}");
                }
                let _ = ready_tx.send(Err(error));
            }
        })?
    };
    let mut capture = Capture { buffer, stop, alive, device_id: None, thread: Some(thread) };
    match ready_rx.recv_timeout(wait) {
        Ok(Ok(id)) => {
            capture.device_id = id;
            Ok(capture)
        }
        // A thread já terminou ou está terminando: esperar por ela é seguro.
        Ok(Err(error)) => Err(error),
        Err(_) => {
            // `Drop` sinaliza a parada; sem a thread guardada, não há `join`.
            drop(capture.thread.take());
            Err(anyhow!("a captura de áudio não respondeu"))
        }
    }
}

/// Marca a captura como encerrada ao ser largado, mesmo que a thread entre em pânico.
struct Ended(Arc<AtomicBool>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let limit = Instant::now() + STOP_WAIT;
        while !thread.is_finished() {
            if Instant::now() >= limit {
                // Sem `join`: um driver preso não pode travar quem está parando a captura.
                let name = thread.thread().name().unwrap_or("audio");
                log::warn!("a thread {name} não parou a tempo e foi deixada solta");
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = thread.join();
    }
}

/// `false` em versões do Windows sem captura por processo.
pub fn process_loopback_supported() -> bool {
    Capture::start(CaptureKind::Process(std::process::id()))
        .inspect_err(|error| log::warn!("sem captura por programa: {error:#}"))
        .is_ok()
}

/// Identificador da saída ou entrada padrão no momento.
pub fn default_device_id(kind: CaptureKind) -> Option<String> {
    let flow = match kind {
        CaptureKind::System => eRender,
        CaptureKind::Microphone => eCapture,
        _ => return None,
    };
    let _com = ComGuard::new().ok()?;
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole).ok()?;
        device_id(&device)
    }
}

unsafe fn device_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let raw = device.GetId().ok()?;
        let id = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        id
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn run(
    kind: CaptureKind,
    buffer: &SourceBuffer,
    stop: &AtomicBool,
    ready: &mpsc::Sender<Result<Option<String>>>,
    started: &mut bool,
) -> Result<()> {
    let _com = ComGuard::new()?;
    unsafe {
        let (client, id) = match kind {
            CaptureKind::Process(pid) => (
                activate_process_loopback(pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)?,
                None,
            ),
            CaptureKind::AllExcept(pid) => (
                activate_process_loopback(pid, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)?,
                None,
            ),
            CaptureKind::System | CaptureKind::Microphone => {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let flow = if kind == CaptureKind::System { eRender } else { eCapture };
                let device = enumerator
                    .GetDefaultAudioEndpoint(flow, eConsole)
                    .context("nenhum dispositivo de áudio padrão")?;
                (device.Activate::<IAudioClient>(CLSCTX_ALL, None)?, device_id(&device))
            }
        };

        const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
        let block = (CHANNELS * size_of::<f32>()) as u16;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if kind != CaptureKind::Microphone {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        // 200 ms em unidades de 100 ns.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
        let event = Event(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(event.0)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        // Para o cliente em qualquer saída, inclusive por erro, antes de `event` ser fechado
        // (as variáveis são largadas na ordem inversa da criação).
        let _running = StartedClient(&client);
        *started = true;
        let _ = ready.send(Ok(id));

        let mut samples = Vec::<f32>::new();
        let mut previous = None;
        while !stop.load(Ordering::Acquire) {
            WaitForSingleObject(event.0, 20);
            while capture.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut packet_flags = 0u32;
                capture.GetBuffer(&mut data, &mut frames, &mut packet_flags, None, None)?;
                if let Some(p) = buffer.probe.get() {
                    let now = std::time::Instant::now();
                    let gap = previous.replace(now).map(|last| now.duration_since(last));
                    p.observe(
                        crate::diagnostics::AudioStage::Capture,
                        gap.unwrap_or_default(),
                        false,
                    );
                }
                let len = frames as usize * CHANNELS;
                if packet_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    buffer.push_silence(len);
                } else {
                    // O WASAPI não garante alinhamento de f32.
                    samples.resize(len, 0.0);
                    std::ptr::copy_nonoverlapping(data, samples.as_mut_ptr().cast::<u8>(), len * 4);
                    buffer.push(&samples);
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
    }
    Ok(())
}

/// Chama `Stop` ao ser largado.
struct StartedClient<'a>(&'a IAudioClient);

impl Drop for StartedClient<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_capture_that_never_answers_does_not_block_the_caller_or_its_drop() {
        let (release, released) = mpsc::channel::<()>();
        let started = Instant::now();
        let result =
            spawn_capture("teste".to_owned(), Duration::from_millis(100), move |_, _, _, _| {
                // Como um driver preso numa chamada do WASAPI.
                let _ = released.recv();
                Ok(())
            });
        assert!(result.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "esperou a thread travada: {:?}",
            started.elapsed()
        );
        let _ = release.send(());
    }

    #[test]
    fn a_capture_that_starts_reports_its_device_and_stops_when_dropped() {
        let capture =
            spawn_capture("teste".to_owned(), Duration::from_secs(5), |_, stop, ready, started| {
                *started = true;
                let _ = ready.send(Ok(Some("fone".to_owned())));
                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(capture.device_id.as_deref(), Some("fone"));
        assert!(capture.is_alive());
        let started = Instant::now();
        drop(capture);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_capture_that_panics_is_no_longer_alive() {
        let capture =
            spawn_capture("teste".to_owned(), Duration::from_secs(5), |_, _, ready, started| {
                *started = true;
                let _ = ready.send(Ok(None));
                panic!("pânico esperado pelo teste");
            })
            .unwrap();
        let limit = Instant::now() + Duration::from_secs(2);
        while capture.is_alive() {
            assert!(Instant::now() < limit, "a captura continuou viva depois do pânico");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn dropping_a_capture_stuck_while_stopping_gives_up() {
        let (release, released) = mpsc::channel::<()>();
        let capture = spawn_capture(
            "teste".to_owned(),
            Duration::from_secs(5),
            move |_, _, ready, started| {
                *started = true;
                let _ = ready.send(Ok(None));
                // Ignora `stop`, como um driver que não volta. O limite só evita que uma
                // regressão pendure os testes para sempre.
                let _ = released.recv_timeout(Duration::from_secs(10));
                Ok(())
            },
        )
        .unwrap();
        let started = Instant::now();
        drop(capture);
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(3), "esperou a thread travada: {elapsed:?}");
        assert!(elapsed >= STOP_WAIT, "desistiu cedo demais: {elapsed:?}");
        let _ = release.send(());
    }

    #[test]
    fn a_capture_that_fails_to_open_returns_the_reason() {
        let result = spawn_capture("teste".to_owned(), Duration::from_secs(5), |_, _, _, _| {
            Err(anyhow!("sem dispositivo"))
        });
        assert!(result.err().is_some_and(|error| error.to_string().contains("sem dispositivo")));
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completion(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

unsafe fn activate_process_loopback(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: mode,
            },
        },
    };
    // `ManuallyDrop`: o destrutor do PROPVARIANT tentaria liberar um ponteiro que está na pilha.
    let prop = std::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&raw mut params).cast(),
                    },
                },
            }),
        },
    });

    let (done_tx, done_rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Completion(done_tx).into();
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop),
            &handler,
        )?;
        done_rx
            .recv_timeout(Duration::from_secs(3))
            .context("o Windows não ativou a captura por processo")?;
        let mut status = windows::core::HRESULT(0);
        let mut interface = None;
        operation.GetActivateResult(&mut status, &mut interface)?;
        status.ok().context("captura por processo recusada pelo Windows")?;
        Ok(interface.context("o Windows não devolveu o cliente de áudio")?.cast()?)
    }
}
