//! Captura WASAPI: áudio de um processo, do sistema inteiro ou do microfone.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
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
        let buffer = Arc::new(SourceBuffer::default());
        let stop = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = {
            let (buffer, stop, alive) = (buffer.clone(), stop.clone(), alive.clone());
            std::thread::Builder::new().name(format!("audio-{kind:?}")).spawn(move || {
                let mut started = false;
                if let Err(error) = run(kind, &buffer, &stop, &ready_tx, &mut started) {
                    // Uma falha ao abrir é registrada por quem pediu a captura.
                    if started {
                        log::warn!("captura {kind:?} encerrada: {error:#}");
                    }
                    let _ = ready_tx.send(Err(error));
                }
                alive.store(false, Ordering::Release);
            })?
        };
        // Espera a inicialização antes de prender a thread ao `Capture`: se um driver travar
        // numa chamada bloqueante do WASAPI, `Drop` não pode travar em `thread.join()`.
        let device_id = match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(id)) => id,
            Ok(Err(error)) => {
                stop.store(true, Ordering::Release);
                return Err(error);
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                return Err(anyhow!("a captura de áudio não respondeu"));
            }
        };
        Ok(Self { buffer, stop, alive, device_id, thread: Some(thread) })
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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

struct StartedClient<'a>(&'a IAudioClient);

impl Drop for StartedClient<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Stop();
        }
    }
}

struct MixFormat(*mut WAVEFORMATEX);

impl Drop for MixFormat {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0.cast()));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Float32,
    Pcm16,
}

impl Encoding {
    fn sample_bytes(self) -> usize {
        match self {
            Self::Float32 => 4,
            Self::Pcm16 => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeFormat {
    encoding: Encoding,
    channels: usize,
    sample_rate: u32,
}

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_PCM: windows::core::GUID =
    windows::core::GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_IEEE_FLOAT: windows::core::GUID =
    windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

unsafe fn parse_mix_format(ptr: *const WAVEFORMATEX) -> Option<NativeFormat> {
    if ptr.is_null() {
        return None;
    }
    let fmt = unsafe { std::ptr::read_unaligned(ptr) };
    let channels = usize::from(fmt.nChannels);
    let sample_rate = fmt.nSamplesPerSec;
    if channels == 0 || sample_rate == 0 {
        return None;
    }
    let encoding = match (fmt.wFormatTag, fmt.wBitsPerSample) {
        (WAVE_FORMAT_IEEE_FLOAT, 32) => Encoding::Float32,
        (WAVE_FORMAT_PCM, 16) => Encoding::Pcm16,
        (WAVE_FORMAT_EXTENSIBLE, bits)
            if usize::from(fmt.cbSize)
                >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>() =>
        {
            let ext = unsafe { std::ptr::read_unaligned(ptr.cast::<WAVEFORMATEXTENSIBLE>()) };
            let sub = ext.SubFormat;
            match (sub, bits) {
                (s, 32) if s == SUBTYPE_IEEE_FLOAT => Encoding::Float32,
                (s, 16) if s == SUBTYPE_PCM => Encoding::Pcm16,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(NativeFormat { encoding, channels, sample_rate })
}

/// Converte amostras nativas (mono/estéreo/multicanal, float32/PCM16, qualquer taxa)
/// para estéreo 48 kHz `f32` sem depender de `AUTOCONVERTPCM`.
struct AudioConverter {
    format: NativeFormat,
    stereo: Vec<f32>,
    prev: [f32; 2],
    has_prev: bool,
    phase: f64,
}

impl AudioConverter {
    fn new(format: NativeFormat) -> Self {
        Self { format, stereo: Vec::new(), prev: [0.0, 0.0], has_prev: false, phase: 0.0 }
    }

    fn convert(&mut self, bytes: &[u8], frames: usize, out: &mut Vec<f32>) {
        out.clear();
        if frames == 0 {
            return;
        }
        let channels = self.format.channels;
        let frame_bytes = channels * self.format.encoding.sample_bytes();
        let usable = frames.min(bytes.len() / frame_bytes);
        if usable == 0 {
            return;
        }

        let target: &mut Vec<f32> =
            if self.format.sample_rate == SAMPLE_RATE { &mut *out } else { &mut self.stereo };
        target.clear();
        target.reserve(usable * CHANNELS);

        match self.format.encoding {
            Encoding::Float32 => {
                for f in 0..usable {
                    let base = f * frame_bytes;
                    let left = f32::from_le_bytes(bytes[base..base + 4].try_into().unwrap());
                    let right = if channels == 1 {
                        left
                    } else {
                        f32::from_le_bytes(bytes[base + 4..base + 8].try_into().unwrap())
                    };
                    target.push(left);
                    target.push(right);
                }
            }
            Encoding::Pcm16 => {
                for f in 0..usable {
                    let base = f * frame_bytes;
                    let left =
                        f32::from(i16::from_le_bytes(bytes[base..base + 2].try_into().unwrap()))
                            / 32768.0;
                    let right = if channels == 1 {
                        left
                    } else {
                        f32::from(i16::from_le_bytes(bytes[base + 2..base + 4].try_into().unwrap()))
                            / 32768.0
                    };
                    target.push(left);
                    target.push(right);
                }
            }
        }

        if self.format.sample_rate == SAMPLE_RATE {
            return;
        }

        let step = f64::from(self.format.sample_rate) / f64::from(SAMPLE_RATE);
        let in_frames = self.stereo.len() / CHANNELS;
        let sample_at = |stereo: &[f32], prev: [f32; 2], idx: isize| -> [f32; 2] {
            if idx < 0 {
                prev
            } else {
                let i = (idx as usize).min(in_frames - 1) * CHANNELS;
                [stereo[i], stereo[i + 1]]
            }
        };
        if !self.has_prev {
            self.prev = [self.stereo[0], self.stereo[1]];
            self.has_prev = true;
        }
        while self.phase < in_frames as f64 {
            let idx = self.phase.floor() as isize;
            let frac = (self.phase - idx as f64) as f32;
            let a = sample_at(&self.stereo, self.prev, idx - 1);
            let b = sample_at(&self.stereo, self.prev, idx);
            out.push(a[0] + (b[0] - a[0]) * frac);
            out.push(a[1] + (b[1] - a[1]) * frac);
            self.phase += step;
        }
        self.phase -= in_frames as f64;
        self.prev =
            [self.stereo[(in_frames - 1) * CHANNELS], self.stereo[in_frames * CHANNELS - 1]];
    }

    fn silent_output_samples(&self, input_frames: usize) -> usize {
        if self.format.sample_rate == SAMPLE_RATE {
            input_frames * CHANNELS
        } else {
            let out_frames = ((input_frames as u64 * u64::from(SAMPLE_RATE))
                / u64::from(self.format.sample_rate)) as usize;
            out_frames * CHANNELS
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
        // Declarado antes do `IAudioClient` para que o evento só seja fechado depois que
        // `client` for parado e liberado (ordem reversa de `Drop`).
        let event = Event(CreateEventW(None, false, false, None)?);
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

        let mut converter = None;
        if kind == CaptureKind::Microphone
            && let Ok(mix_ptr) = client.GetMixFormat()
        {
            let mix = MixFormat(mix_ptr);
            if let Some(native) = parse_mix_format(mix.0) {
                // Evita `AUTOCONVERTPCM` no microfone (no Windows 11 24H2 headsets USB
                // de classe Communications entregam silêncio com essa flag).
                if client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                        2_000_000,
                        0,
                        mix.0,
                        None,
                    )
                    .is_ok()
                {
                    converter = Some(AudioConverter::new(native));
                }
            }
        }

        if converter.is_none() {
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
        }

        client.SetEventHandle(event.0)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        client.Start()?;
        let _running = StartedClient(&client);
        *started = true;
        let _ = ready.send(Ok(id));

        let mut samples = Vec::<f32>::new();
        while !stop.load(Ordering::Acquire) {
            WaitForSingleObject(event.0, 20);
            while capture.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut packet_flags = 0u32;
                capture.GetBuffer(&mut data, &mut frames, &mut packet_flags, None, None)?;
                if frames == 0 {
                    break;
                }
                let silent =
                    packet_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                if let Some(conv) = &mut converter {
                    if silent {
                        buffer.push_silence(conv.silent_output_samples(frames as usize));
                    } else {
                        let byte_len = frames as usize
                            * conv.format.channels
                            * conv.format.encoding.sample_bytes();
                        let raw = std::slice::from_raw_parts(data, byte_len);
                        conv.convert(raw, frames as usize, &mut samples);
                        buffer.push(&samples);
                    }
                } else {
                    let len = frames as usize * CHANNELS;
                    if silent {
                        buffer.push_silence(len);
                    } else {
                        // O WASAPI não garante alinhamento de f32.
                        samples.resize(len, 0.0);
                        std::ptr::copy_nonoverlapping(
                            data,
                            samples.as_mut_ptr().cast::<u8>(),
                            len * 4,
                        );
                        buffer.push(&samples);
                    }
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_mono_float_and_pcm16_native_mic_formats() {
        let mut conv = AudioConverter::new(NativeFormat {
            encoding: Encoding::Float32,
            channels: 1,
            sample_rate: SAMPLE_RATE,
        });
        let raw: Vec<u8> = [0.25f32, -0.5f32].iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        conv.convert(&raw, 2, &mut out);
        assert_eq!(out, vec![0.25, 0.25, -0.5, -0.5]);

        let mut pcm = AudioConverter::new(NativeFormat {
            encoding: Encoding::Pcm16,
            channels: 1,
            sample_rate: 24_000,
        });
        let raw: Vec<u8> = [16_384i16, 16_384i16].iter().flat_map(|s| s.to_le_bytes()).collect();
        pcm.convert(&raw, 2, &mut out);
        assert_eq!(out.len(), 4 * CHANNELS);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 0.001), "{out:?}");
    }
}
