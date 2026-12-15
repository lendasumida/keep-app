//! Ligação exclusiva da bancada Edge com o filho sintético. A sessão local
//! mantém os controles e as filas do produto. Não há seletor de fontes aqui.
//! Os tempos de origem e de captura só circulam pelos pipes locais do teste.

#![cfg(test)]

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    os::windows::{
        io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::{sync::mpsc as queues, task::JoinHandle};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_TIMEOUT},
    Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM},
    System::{
        JobObjects::*,
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        Threading::{CREATE_NO_WINDOW, GetProcessId, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId, IsIconic, IsWindowVisible},
};

use crate::{
    audio::{
        capture::{Capture, CaptureKind},
        engine::AudioEngine,
    },
    bitrate::{Controller, FrameRate, LIGHT_START_KBPS, UPLOAD_BUDGET_KBPS, VideoProfile},
    config::{MonitorCapture, Resolution},
    rtc::{Host, PolicyLimits, browser_test::feedback_inputs},
    session::{DropMeter, LightRecovery, VIDEO_QUEUE, dispatch_test_process, video_sink},
    video::{
        capture::{Picture, ReservedWindow},
        gpu::Gpu,
        pipeline::{LightControl, VideoPipeline, VideoSettings},
        sources::{SourceId, hwnd},
    },
};

const MAX_KBPS: u32 = 20_000;
const SECOND: u64 = 1_000_000;
const PREFIX: &str = "KEEP-AV ";

pub(super) fn qpc_us() -> Result<u64> {
    let (mut ticks, mut frequency) = (0, 0);
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
        QueryPerformanceCounter(&mut ticks)?;
    }
    ensure!(frequency > 0 && ticks >= 0);
    Ok(u64::try_from(ticks as u128 * u128::from(SECOND) / frequency as u128)?)
}

fn micros(row: &Value, key: &str) -> Result<u64> {
    let ms = row[key].as_f64().context("tempo de origem ausente")?;
    ensure!(ms.is_finite() && (0.0..9e12).contains(&ms));
    Ok((ms * 1000.).round() as u64)
}

pub(super) fn authorized(
    ignored: bool,
    av: bool,
    tones: bool,
    pilot: bool,
    external_stun: bool,
) -> bool {
    ignored && av && tones && pilot && !external_stun
}

fn single_child_job() -> Result<OwnedHandle> {
    // O loopback por processo também inclui os filhos dele. Antes de autorizar
    // a fonte, o job proíbe descendentes e encerra o único processo com o pai.
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        Ok(owned)
    }
}

struct Source {
    child: Child,
    input: Option<ChildStdin>,
    replies: mpsc::Receiver<Value>,
    job: OwnedHandle,
}

impl Source {
    fn start() -> Result<(Self, Arc<Window>)> {
        let enabled = |key| std::env::var(key).as_deref() == Ok("1");
        ensure!(std::env::var_os("KEEP_AV_DEVICE_ID").is_none());
        ensure!(
            authorized(
                std::env::args_os().any(|arg| arg == "--ignored"),
                enabled("KEEP_TEST_AV"),
                enabled("KEEP_TEST_AV_TONES"),
                enabled("KEEP_TEST_AV_PILOT"),
                enabled("KEEP_TEST_STUN"),
            ),
            "bancada A/V sem autorização local"
        );
        let job = single_child_job()?;
        let nonce = format!("{:032x}", rand::random::<u128>());
        let child = Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "--exact",
                "rtc::quality_test::fhd_av_source::fhd_av_source_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("KEEP_AV_SOURCE_NONCE", &nonce)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (pipe, replies) = mpsc::sync_channel(192);
        let mut source = Self { child, input: None, replies, job };
        let process = source.child.as_handle().try_clone_to_owned()?;
        let pid = source.child.id();
        unsafe {
            let process = HANDLE(process.as_raw_handle());
            ensure!(GetProcessId(process) == pid && pid != std::process::id());
            let job = HANDLE(source.job.as_raw_handle());
            AssignProcessToJobObject(job, process)?;
            let mut member = windows::core::BOOL::default();
            IsProcessInJob(process, Some(job), &mut member)?;
            ensure!(member.as_bool());
        }
        let stdout = source.child.stdout.take().context("sem pipe de origem")?;
        source.input = source.child.stdin.take();
        thread::Builder::new().name("av-source".into()).spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Some(row) = line.strip_prefix(PREFIX) else { continue };
                let Ok(row) = serde_json::from_str(row) else { break };
                if pipe.try_send(row).is_err() {
                    break;
                }
            }
        })?;
        source.send(json!({"type":"open","nonce":nonce,"allowWindowAndTone":true,
            "allowContinuousPilot":true}))?;
        let boot = source.replies.recv_timeout(Duration::from_secs(10))?;
        ensure!(boot["type"] == "boot" && boot["pid"] == pid && boot["title"] == "Keep AV Lab");
        ensure!(boot["continuityPilot"] == "source");
        ensure!(micros(&boot, "qpcMs")?.abs_diff(qpc_us()?) < SECOND);
        let handle = isize::try_from(boot["hwnd"].as_i64().context("sem janela sintética")?)?;
        let owner = Arc::new(Window {
            process,
            pid,
            handle,
            valid: AtomicBool::new(true),
            frames: Mutex::default(),
        });
        ensure!(owner.permits(owner.id()), "vínculo com a janela recusado");
        Ok((source, owner))
    }

    fn send(&mut self, row: Value) -> Result<()> {
        let input = self.input.as_mut().context("origem encerrada")?;
        writeln!(input, "{PREFIX}{row}")?;
        input.flush()?;
        Ok(())
    }

    fn arm(&mut self, start: u64) -> Result<()> {
        for (i, first) in [1, 61, 121].into_iter().enumerate() {
            let at = start + i as u64 * 60 * SECOND;
            self.send(json!({"type":"block","startMs":at as f64 / 1000.,"firstId":first}))?;
            let ack = self.replies.recv_timeout(Duration::from_secs(1))?;
            ensure!(ack["type"] == "armed" && ack["firstId"] == first);
            ensure!(micros(&ack, "startMs")? == at);
        }
        Ok(())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // O fechamento do pipe também encerra um filho que ainda aguarda open.
        drop(self.input.take());
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        // O job privado também é fechado na saída, mesmo em caso de falha.
    }
}

struct Window {
    process: OwnedHandle,
    pid: u32,
    handle: isize,
    valid: AtomicBool,
    frames: Mutex<Frames>,
}

impl Window {
    fn id(&self) -> SourceId {
        SourceId::Window(self.handle)
    }

    fn owned(&self) -> bool {
        let process = HANDLE(self.process.as_raw_handle());
        let mut owner = 0;
        let window = hwnd(self.handle);
        let mut class = [0; 40];
        unsafe {
            self.handle != 0
                && WaitForSingleObject(process, 0) == WAIT_TIMEOUT
                && GetProcessId(process) == self.pid
                && GetWindowThreadProcessId(window, Some(&mut owner)) != 0
                && owner == self.pid
                && IsWindowVisible(window).as_bool()
                && !IsIconic(window).as_bool()
                && {
                    let n = GetClassNameW(window, &mut class).max(0) as usize;
                    class[..n].iter().copied().eq("KeepLocalAVSource".encode_utf16())
                }
        }
    }
}

impl ReservedWindow for Window {
    fn permits(&self, source: SourceId) -> bool {
        if source != self.id() || !self.valid.load(Ordering::Acquire) || !self.owned() {
            self.valid.store(false, Ordering::Release);
            return false;
        }
        true
    }

    fn picture(&self, gpu: &Gpu, picture: &Picture, ticks_100ns: i64) -> Result<()> {
        let result = self.frames.lock().unwrap().observe(gpu, picture, ticks_100ns);
        if result.is_err() {
            self.valid.store(false, Ordering::Release);
        }
        result
    }
}

// Uma linha de 1.920 pixels no centro das células. Não copiar a janela
// inteira para a CPU. Recusar limiares ambíguos, bordas ou CRC incorretos.
fn decode(row: &[u8]) -> Option<(u16, u32)> {
    let mut bits = 0_u64;
    for i in 0..60 {
        let offset = 4 * (16 + 32 * i);
        let rgb = row.get(offset..offset + 3)?;
        let high = rgb.iter().all(|v| *v >= 192);
        if !high && rgb.iter().any(|v| *v > 63) {
            return None;
        }
        bits = bits << 1 | u64::from(high);
    }
    if bits >> 52 != 0xa6 || bits & 31 != 0b10101 {
        return None;
    }
    let mut word = ((bits >> 37) & 0x7fff) as u16;
    let id = word >> 6;
    for bit in (0..9).rev() {
        if word & (64 << bit) != 0 {
            word ^= 0x43 << bit;
        }
    }
    (word == 0).then_some((id, (bits >> 5) as u32))
}

fn scheduled(start: u64, id: u16) -> u64 {
    start + SECOND / 2 + (u64::from(id) - 1) * SECOND
}

#[derive(Default)]
struct Frames {
    start: Option<u64>,
    latest: Option<u64>,
    pending: VecDeque<(u64, ID3D11Texture2D)>,
    free: Vec<ID3D11Texture2D>,
    captured: Vec<(u16, u32, u64)>,
    clock_error: bool,
    uncertain: u32,
    gaps: u32,
    max_gap: u64,
}

impl Frames {
    fn mark(&mut self, at: u64, header: Option<(u16, u32)>) {
        let Some((id, seq)) = header else {
            self.uncertain += 1;
            return;
        };
        if id == 0 {
            return;
        }
        let Some(start) = self.start else { return };
        if id > 180 || seq == 0 {
            self.uncertain += 1;
            return;
        }
        let target = scheduled(start, id);
        if at < target || at >= target + 500_000 {
            self.clock_error = true;
            return;
        }
        if let Some(&(last_id, last_seq, last_at)) = self.captured.last() {
            // WGC pode entregar novamente a mesma imagem da origem. Reter o
            // primeiro carimbo, sem multiplicar os candidatos do receptor.
            if (id, seq) == (last_id, last_seq) {
                return;
            }
            if id < last_id || seq <= last_seq || at <= last_at {
                self.uncertain += 1;
                return;
            }
        }
        self.captured.push((id, seq, at));
    }

    fn drain(&mut self, gpu: &Gpu) -> Result<()> {
        while let Some((at, texture)) = self.pending.pop_front() {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                if let Err(error) = gpu.context.Map(
                    &texture,
                    0,
                    D3D11_MAP_READ,
                    D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                    Some(&mut map),
                ) {
                    if error.code() == windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING
                    {
                        self.pending.push_front((at, texture));
                        break;
                    }
                    return Err(error.into());
                }
                let header = if !map.pData.is_null() && map.RowPitch >= 1920 * 4 {
                    decode(std::slice::from_raw_parts(map.pData.cast::<u8>(), 1920 * 4))
                } else {
                    None
                };
                gpu.context.Unmap(&texture, 0);
                self.mark(at, header);
            }
            self.free.push(texture);
        }
        Ok(())
    }

    fn observe(&mut self, gpu: &Gpu, picture: &Picture, ticks_100ns: i64) -> Result<()> {
        ensure!((picture.width, picture.height) == (1920, 1080));
        self.drain(gpu)?;
        let Some(start) = self.start else { return Ok(()) };
        let now = qpc_us()?;
        let at = u64::try_from(ticks_100ns)? / 10;
        if at == 0 || at > now || now - at > SECOND || self.latest.is_some_and(|last| at < last) {
            self.clock_error = true;
            return Ok(());
        }
        if at < start || at >= start + 180 * SECOND {
            return Ok(());
        }
        let gap = at - self.latest.replace(at).unwrap_or(start);
        self.gaps += u32::from(gap >= 250_000);
        self.max_gap = self.max_gap.max(gap);
        // O flash dura 100 ms. A margem cobre a apresentação do gerador
        // sem substituir um quadro perdido por um vizinho em outro ciclo.
        if !(500_000..750_000).contains(&((at - start) % SECOND)) {
            return Ok(());
        }
        if self.pending.len() >= 4 {
            self.uncertain += 1;
            return Ok(());
        }
        let staging = match self.free.pop() {
            Some(texture) => texture,
            None => gpu.texture(
                1920,
                1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_USAGE_STAGING,
                0,
                D3D11_CPU_ACCESS_READ.0 as u32,
            )?,
        };
        let area = D3D11_BOX { left: 0, top: 32, front: 0, right: 1920, bottom: 33, back: 1 };
        unsafe {
            gpu.context.CopySubresourceRegion(
                &staging,
                0,
                0,
                0,
                0,
                &picture.texture,
                0,
                Some(&area),
            );
        }
        self.pending.push_back((at, staging));
        Ok(())
    }
}

struct Feedback {
    main: Controller,
    low: Controller,
    recovery: LightRecovery,
    rate: FrameRate,
    demand: Option<Instant>,
    last: Instant,
    bytes: u64,
    encoded: u64,
    meter: DropMeter,
    target: u32,
}

pub(super) struct TestCapture {
    // Encerrar o gerador e seu job antes de aguardar drivers de captura.
    source: Source,
    host: Arc<Host>,
    workers: [JoinHandle<()>; 3],
    mixer: AudioEngine,
    loopback: Capture,
    video: VideoPipeline,
    light: Arc<LightControl>,
    light_frames: Arc<AtomicU64>,
    drops: [Arc<AtomicU64>; 2],
    feedback: Feedback,
    window: Arc<Window>,
    start: Option<u64>,
    markers: Vec<Value>,
}

impl TestCapture {
    pub(super) fn start(host: &mut Arc<Host>) -> Result<Self> {
        // Nenhum clone ou Weak pode preceder esta ligação. A bancada cria um
        // Host privado e só oferece A e B depois de todas as verificações.
        let sole = Arc::get_mut(host).context("o Host já está em uso")?;
        ensure!(
            sole.room_id.is_empty()
                && sole.room_token.is_empty()
                && sole.server.url() == "http://localhost:9"
                && sole.lock().is_empty()
        );
        ensure!(!sole.remote_lab && !sole.t7 && sole.adaptive_delivery);
        let (source, window) = Source::start()?;
        let light = Arc::new(LightControl { reserved: Some(window.clone()), ..Default::default() });
        let light_frames = Arc::<AtomicU64>::default();
        let drops: [Arc<AtomicU64>; 2] = Default::default();
        let (tx, mut main_rx) = queues::channel(VIDEO_QUEUE);
        let (low_tx, mut low_rx) = queues::channel(VIDEO_QUEUE);
        let mut low_sink = video_sink(low_tx, drops[1].clone(), None);
        let frames = light_frames.clone();
        let valid = window.clone();
        let target = Controller::new(MAX_KBPS).update(Default::default());
        let video = VideoPipeline::start_with_light(
            VideoSettings {
                resolution: Resolution::P1080,
                fps: 60,
                monitor_capture: MonitorCapture::Standard,
                stretch: true,
                force_software: false,
            },
            window.id(),
            None,
            target,
            MAX_KBPS,
            video_sink(tx, drops[0].clone(), None),
            light.clone(),
            move |frame| {
                if !frame
                    .encoder_format
                    .is_some_and(|f| (f.width, f.height, f.fps) == (960, 540, 30))
                {
                    valid.valid.store(false, Ordering::Release);
                    return false;
                }
                frames.fetch_add(1, Ordering::Relaxed);
                low_sink(frame)
            },
        )?;
        video.control.freeze_switches();
        let status = video.control.status();
        ensure!(status.hardware && (status.width, status.height, status.fps) == (1920, 1080, 60));
        ensure!(window.permits(video.control.active_source().0));
        let loopback = Capture::start(CaptureKind::Process(window.pid))?;
        ensure!(window.permits(window.id()) && loopback.is_alive() && loopback.device_id.is_none());
        let (mixer, audio_rx) = dispatch_test_process(sole, window.pid, &loopback)?;
        sole.keyframes[VideoProfile::Main.index()] = video.control.keyframe_wanted.clone();
        sole.set_light_control(&light);

        let main_host = Arc::downgrade(host);
        let low_host = Arc::downgrade(host);
        let workers = [
            tokio::spawn(async move {
                while let Some(frame) = main_rx.recv().await {
                    let Some(host) = main_host.upgrade() else { break };
                    host.send_video(VideoProfile::Main, frame);
                }
            }),
            tokio::spawn(async move {
                while let Some(frame) = low_rx.recv().await {
                    let Some(host) = low_host.upgrade() else { break };
                    host.send_video(VideoProfile::Light, frame);
                }
            }),
            tokio::spawn(host.clone().dispatch_audio(audio_rx)),
        ];
        let feedback = Feedback {
            main: Controller::new(MAX_KBPS),
            low: Controller::new(LIGHT_START_KBPS),
            recovery: LightRecovery::default(),
            rate: FrameRate::default(),
            demand: None,
            last: Instant::now(),
            bytes: status.enqueued_bytes,
            encoded: status.frames,
            meter: DropMeter::default(),
            target,
        };
        Ok(Self {
            host: host.clone(),
            workers,
            mixer,
            loopback,
            video,
            light,
            light_frames,
            drops,
            feedback,
            window,
            source,
            start: None,
            markers: Vec::new(),
        })
    }

    pub(super) fn boot(&self) -> Value {
        let status = self.video.control.status();
        json!({"type":"boot","hardware":status.hardware,"width":status.width,"height":status.height,
            "fps":status.fps,"light":[960,540,30],"audioRate":48000,"channels":2})
    }

    pub(super) fn arm(&mut self, start_qpc_us: u64) -> Result<()> {
        self.check()?;
        ensure!(self.start.is_none() && self.host.connected() == 2);
        let now = qpc_us()?;
        ensure!((now + SECOND..=now + 420 * SECOND).contains(&start_qpc_us));
        // Os três comandos usam ms inteiros exatos, para que o fim de cada
        // bloco coincida com o início do próximo até após a leitura do JSON.
        let start_qpc_us = start_qpc_us.div_ceil(1000) * 1000;
        self.window.frames.lock().unwrap().start = Some(start_qpc_us);
        if let Err(error) = self.source.arm(start_qpc_us) {
            drop(self.source.input.take());
            return Err(error);
        }
        self.start = Some(start_qpc_us);
        Ok(())
    }

    pub(super) fn check(&mut self) -> Result<()> {
        let result = self.health();
        if result.is_err() {
            drop(self.source.input.take());
        }
        result
    }

    fn health(&mut self) -> Result<()> {
        let status = self.video.control.status();
        ensure!(
            self.source.child.try_wait()?.is_none() && self.window.permits(self.window.id()),
            "origem privada indisponível"
        );
        ensure!(self.video.control.active_source().0 == self.window.id());
        ensure!(
            status.hardware
                && (status.width, status.height) == (1920, 1080)
                && status.failure.is_none()
                && status.problem.is_none(),
            "captura WGC interrompida"
        );
        ensure!(
            self.loopback.is_alive()
                && self.mixer.problem().is_none()
                && self.workers.iter().all(|w| !w.is_finished()),
            "envio de mídia interrompido"
        );
        ensure!(self.host.lock().keys().all(|name| name == "A" || name == "B"));
        loop {
            match self.source.replies.try_recv() {
                Ok(row) => {
                    let start = self.start.context("marcador não programado")?;
                    let marker = source_marker(start, self.markers.len(), &row)?;
                    self.markers.push(marker);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => bail!("pipe de origem interrompido"),
            }
        }
        Ok(())
    }

    /// Mesmo ciclo de um segundo do Driver local. Os encoders só recebem
    /// alterações de taxa quando o controlador de produção as solicita.
    pub(super) async fn feedback(&mut self) -> Result<u32> {
        self.check()?;
        let f = &mut self.feedback;
        let control = &self.video.control;
        let status = control.status();
        let now = Instant::now();
        let frames = self.light_frames.load(Ordering::Relaxed);
        f.recovery.watch(&self.light, now, frames);
        let available = !self.light.unavailable.load(Ordering::Acquire);
        let (target, offer) = feedback_inputs(
            f.target,
            status.bitrate_kbps,
            status.enqueued_bytes.saturating_sub(f.bytes),
            now - f.last,
        );
        f.last = now;
        f.bytes = status.enqueued_bytes;
        let [main, low] = self.drops.each_ref().map(|counter| counter.swap(0, Ordering::Relaxed));
        f.meter.publish(&self.host, status.frames.saturating_sub(f.encoded), main, low);
        f.encoded = status.frames;
        let q = self
            .host
            .quality_feedback(
                target,
                offer,
                available,
                PolicyLimits {
                    configured: MAX_KBPS,
                    common: UPLOAD_BUDGET_KBPS,
                    light_rate: self.host.light_rate(),
                    min_main_for_fps: f.rate.probe_floor(status.width, status.height, 60),
                },
            )
            .await;
        f.recovery.update(&self.light, now, q.light_demand, frames);
        f.main.set_upload_ceiling(if q.ceilings[0] == 0 { MAX_KBPS } else { q.ceilings[0] });
        f.target = f.main.update(q.profiles[0]);
        if let Some(rate) = f.main.adjustment(control.bitrate_kbps.load(Ordering::Relaxed)) {
            control.bitrate_kbps.store(rate, Ordering::Relaxed);
        }
        control
            .fps_limit
            .store(f.rate.limit(f.target, status.width, status.height, 60), Ordering::Relaxed);
        if !available || self.light.unavailable.load(Ordering::Acquire) {
            f.demand = None;
        } else if q.wants_light {
            f.demand = Some(now);
        }
        let light_target = if f.demand.is_some_and(|at| now - at < Duration::from_secs(30)) {
            let ceiling = q.ceilings[1].max(LIGHT_START_KBPS);
            f.low.set_max_kbps(ceiling);
            f.low.set_upload_ceiling(ceiling);
            if self.light.bitrate_kbps.load(Ordering::Relaxed) == 0 {
                LIGHT_START_KBPS
            } else {
                f.low.update(q.profiles[1]).max(LIGHT_START_KBPS)
            }
        } else {
            f.low = Controller::new(LIGHT_START_KBPS);
            0
        };
        self.light.bitrate_kbps.store(light_target, Ordering::Relaxed);
        Ok(q.charged_kbps)
    }

    pub(super) fn report(&mut self) -> Result<Value> {
        self.check()?;
        let start = self.start.context("bancada sem programação")?;
        let boundaries = [0, 60, 120, 180].map(|n| start + n * SECOND);
        let frames = self.window.frames.lock().unwrap();
        let tail = boundaries[3].saturating_sub(frames.latest.unwrap_or(start));
        let gaps = frames.gaps + u32::from(tail >= 250_000);
        let clock_valid =
            !frames.clock_error && frames.latest.is_some() && qpc_us()? >= boundaries[3];
        let captures: Vec<_> = frames
            .captured
            .iter()
            .filter(|_| clock_valid)
            .map(|&(id, seq, at)| json!({"id":id,"seq":seq,"captureQpcUs":at}))
            .collect();
        let (expired, failed) = self.host.audio_faults.delivery_losses();
        Ok(json!({
            "references":[[1,60],[61,120],[121,180]],"boundariesQpcUs":boundaries,
            "continuityPilot":"source","pilotHz":375,"pilotDurationMs":180000,
            "markers":self.markers,"captures":captures,"clockValid":clock_valid,
            "captureGaps":gaps,"maxCaptureGapUs":frames.max_gap.max(tail),
            "uncertainHeaders":frames.uncertain,"pendingHeaders":frames.pending.len(),
            "mainFrames":self.video.control.status().frames,
            "lightFrames":self.light_frames.load(Ordering::Relaxed),
            "expiredAudio":expired,"failedAudio":failed,
        }))
    }
}

impl Drop for TestCapture {
    fn drop(&mut self) {
        drop(self.source.input.take());
        for worker in &self.workers {
            worker.abort();
        }
    }
}

fn source_marker(start: u64, index: usize, row: &Value) -> Result<Value> {
    ensure!(index < 180 && row["type"] == "marker");
    let id = index as u16 + 1;
    let seq = row["seq"].as_u64().context("sequência de origem ausente")?;
    ensure!(row["id"] == id && (1..=u64::from(u32::MAX)).contains(&seq));
    let at = micros(row, "scheduledMs")?;
    let draw = micros(row, "drawMs")?;
    let audio = micros(row, "audioMs")?;
    ensure!(at == scheduled(start, id) && (at..at + 500_000).contains(&draw));
    ensure!(at.abs_diff(audio) < 500_000);
    Ok(json!({"id":id,"seq":seq,"atQpcUs":at,"scheduledQpcUs":at,
        "drawQpcUs":draw,"audioQpcUs":audio}))
}

#[test]
fn fhd_av_capture_needs_three_opt_ins_ignored_and_local_only() {
    for mask in 0..32 {
        assert_eq!(
            authorized(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0, mask & 16 != 0),
            mask == 15
        );
    }
}

#[test]
fn fhd_av_capture_reads_only_unambiguous_valid_flash_headers() {
    // ID 1 codificado com x^6 + x + 1. Verificar também a ordem dos bits
    // de uma sequência com o primeiro e o último ligados.
    let seq = 0x8001347b;
    let bits: u64 = (0xa6 << 52) | (0x43 << 37) | (u64::from(seq) << 5) | 0b10101;
    let mut row = [0; 1920 * 4];
    for i in 0..60 {
        let at = 4 * (i * 32 + 16);
        if bits & (1 << (59 - i)) != 0 {
            row[at..at + 3].fill(255);
        }
    }
    assert_eq!(decode(&row), Some((1, seq)));
    assert_eq!(decode(&row[..1000]), None);
    for cell in [0, 8, 15, 22, 59] {
        let mut changed = row;
        let at = 4 * (cell * 32 + 16);
        for v in &mut changed[at..at + 3] {
            *v = !*v;
        }
        assert_eq!(decode(&changed), None);
    }
    row[4 * (30 * 32 + 16)] = 128;
    assert_eq!(decode(&row), None);
}

#[test]
fn fhd_av_capture_rejects_early_or_regressive_frames_and_deduplicates() {
    let mut frames = Frames { start: Some(SECOND), ..Default::default() };
    frames.mark(1_499_999, Some((1, 28)));
    assert!(frames.captured.is_empty() && frames.clock_error);
    frames.mark(1_500_010, Some((1, 29)));
    frames.mark(1_516_677, Some((1, 29)));
    frames.mark(1_533_344, Some((1, 31)));
    frames.mark(1_550_011, Some((1, 30)));
    frames.mark(1_566_678, Some((0, 32)));
    assert_eq!(frames.uncertain, 1);
    assert_eq!(frames.captured, [(1, 29, 1_500_010), (1, 31, 1_533_344)]);
}

#[test]
fn fhd_av_capture_keeps_all_180_scheduled_times_separate_from_output() {
    let start = 123_456_789_000u64;
    for index in 0..180 {
        let at = start + 500_000 + index as u64 * SECOND;
        let row = json!({"type":"marker","id":index+1,"seq":60*index+31,
            "scheduledMs":at as f64/1000., "drawMs":(at+17_045) as f64/1000.,
            "audioMs":(at-1_001) as f64/1000.});
        let parsed = source_marker(start, index, &row).unwrap();
        assert_eq!(parsed["atQpcUs"], at);
        assert_eq!(parsed["audioQpcUs"], at - 1_001);
        assert_eq!(parsed["drawQpcUs"], at + 17_045);
        assert!(source_marker(start, index + 1, &row).is_err());
        assert!(source_marker(start + 1, index, &row).is_err());
    }
}
