//! Origem A/V do ensaio local. O pai inicia o próprio libtest em processo
//! separado, com `--ignored --exact rtc::quality_test::fhd_av_source::fhd_av_source_child`,
//! `--nocapture --test-threads=1` e pipes privados para stdin e stdout.
//! Gerar 128 bits aleatórios novos por filho, em 32 dígitos hexadecimais
//! minúsculos, e passar KEEP_AV_SOURCE_NONCE apenas ao filho sintético.
//! Os três consentimentos são verificados de novo neste processo.
//!
//! Uma linha por mensagem, prefixo literal `KEEP-AV ` e JSON seguido de LF.
//! Ignorar linhas sem o prefixo na saída do libtest. O pai envia em até 10 s
//! `{"type":"open","nonce":"…","allowWindowAndTone":true,"allowContinuousPilot":true}`.
//! O único dispositivo de áudio usado pelo gerador é a saída
//! padrão compartilhada eRender, sem opção de dispositivo ou de volume.
//! Ao longo dos 180 s, o piloto de 375 Hz com pico de 0,003 acompanha os
//! pulsos de 72 ms com pico de 0,025. Silêncio antes e depois da série.
//! O retorno `boot` traz pid, hwnd, title e qpcMs. Conferir o filho e o dono
//! da janela antes de abrir a captura. Não persistir esses dados ou a mídia.
//!
//! Antes da medição, enviar três `{"type":"block","startMs":…,"firstId":…}`
//! consecutivos (+60.000 ms e +60 IDs), com antecedência mínima de 500 ms
//! e IDs de 1 a 180. Aguardar `armed` para cada bloco. Cada `marker`
//! identifica id, scheduledMs, seq do primeiro desenho, drawMs após GdiFlush
//! e audioMs estimado pelo relógio WASAPI. Todos os tempos são ms absolutos
//! de QPC. Medir a captura WGC e a apresentação no receptor separadamente.
//! Encerrar com `{"type":"stop"}` ou EOF e aguardar o filho com prazo.
//! Fechar a janela também interrompe o gerador. O teto local é de 620 s.

#![cfg(test)]

use std::{
    collections::VecDeque,
    io::{self, BufRead, IsTerminal, Read, Write},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            LibraryLoader::GetModuleHandleW,
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{Interface, w},
};

const PREFIX: &str = "KEEP-AV ";
const LIMIT_MS: f64 = 620_000.;
const BLOCK_MS: f64 = 60_000.;
const RATE: u64 = 48_000;
const BLOCK_FRAMES: u64 = RATE * 60;
const PILOT_PERIOD: u64 = RATE / 375;
const PILOT_PEAK: f32 = 0.003;
const WIDTH: i32 = 1920;
const HEIGHT: i32 = 1080;

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Command {
    Open { nonce: String, allow_window_and_tone: bool, allow_continuous_pilot: bool },
    Block { start_ms: f64, first_id: u16 },
    Stop {},
}

fn command(line: &[u8]) -> Option<Command> {
    let json = line.strip_prefix(PREFIX.as_bytes())?.strip_suffix(b"\n")?;
    serde_json::from_slice(json).ok()
}

fn authorize(expected: &str, request: Command) -> Result<()> {
    let Command::Open { nonce, allow_window_and_tone: true, allow_continuous_pilot: true } =
        request
    else {
        bail!("abertura da origem não autorizada")
    };
    ensure!(
        expected.len() == 32
            && expected.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && expected.bytes().any(|b| b != b'0')
            && nonce == expected,
        "nonce de abertura inválido"
    );
    Ok(())
}

// Nenhum pipe pode travar a janela ou manter o som ligado ao perder o pai.
// EOF, linha longa, JSON inválido e excesso de comandos fecham a entrada.
fn pipes() -> (Receiver<Command>, SyncSender<Value>) {
    let (tx, commands) = mpsc::sync_channel(16);
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut line = Vec::new();
            if input.by_ref().take(1024).read_until(b'\n', &mut line).is_err() {
                break;
            }
            let Some(request) = command(&line) else { break };
            if tx.try_send(request).is_err() {
                break;
            }
        }
    });
    let (reports, rx) = mpsc::sync_channel::<Value>(16);
    thread::spawn(move || {
        for row in rx {
            // A primeira linha pode começar após "test <nome> ..." do libtest.
            let mut out = io::stdout().lock();
            if writeln!(out, "\n{PREFIX}{row}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    });
    (commands, reports)
}

struct Qpc(f64);

impl Qpc {
    fn new() -> Result<Self> {
        let mut frequency = 0;
        unsafe { QueryPerformanceFrequency(&mut frequency)? };
        ensure!(frequency > 0);
        Ok(Self(1000. / frequency as f64))
    }

    fn ms(&self) -> Result<f64> {
        let mut ticks = 0;
        unsafe { QueryPerformanceCounter(&mut ticks)? };
        Ok(ticks as f64 * self.0)
    }
}

// Mesma palavra do pulso da T7, com CRC-6 (x^6 + x + 1).
fn word(id: u16) -> u16 {
    let mut crc = id << 6;
    for bit in (0..9).rev() {
        if crc & (64 << bit) != 0 {
            crc ^= 0x43 << bit;
        }
    }
    (id << 6) | crc
}

// 60 células de 32×64 px em 1080p ou 16×32 px em 540p, MSB primeiro.
// O preâmbulo e o sufixo continuam presentes no intervalo sem marcador.
fn header(id: u16, seq: u32) -> u64 {
    (0xa6 << 52) | (u64::from(word(id)) << 37) | (u64::from(seq) << 5) | 0b10101
}

#[derive(Clone, Copy)]
struct Block {
    start_ms: f64,
    first_id: u16,
    first_frame: u64,
}

impl Block {
    fn id_at(self, ms: f64) -> Option<u16> {
        let elapsed = ms - self.start_ms - 500.;
        ((0.0..BLOCK_MS - 500.).contains(&elapsed) && elapsed % 1000. < 100.)
            .then(|| self.first_id + (elapsed / 1000.) as u16)
    }

    fn fill(self, first: u64, stereo: &mut [f32]) {
        use std::f32::consts::TAU;
        let begin = self.first_frame.saturating_sub(first) as usize;
        let end = ((self.first_frame + BLOCK_FRAMES).saturating_sub(first) as usize)
            .min(stereo.len() / 2);
        if begin >= end {
            return;
        }
        for (i, pair) in stereo[begin * 2..end * 2].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let frame = first + (begin + i) as u64 - self.first_frame;
            let offset = frame % RATE;
            let sample = if (RATE / 2..RATE / 2 + 6 * 576).contains(&offset) {
                let age = offset - RATE / 2;
                let symbol = age / 576;
                let hz = if symbol == 0 {
                    1000.
                } else {
                    let bits = word(self.first_id + (frame / RATE) as u16);
                    1500. + 500. * f32::from((bits >> ((5 - symbol) * 3)) & 7)
                };
                0.025 * (TAU * hz * age as f32 / RATE as f32).sin()
            } else {
                0.
            };
            pair.fill(sample);
        }
    }
}

// GetPosition devolve a posição do dispositivo, cuja frequência pode ser
// diferente de 48 kHz, e a leitura correspondente de QPC em unidades de 100 ns.
#[derive(Clone, Copy)]
struct Position {
    played: f64,
    ms: f64,
}

impl Position {
    fn ms_at(self, frame: u64) -> f64 {
        self.ms + (frame as f64 - self.played) / 48.
    }

    fn frame_at(self, ms: f64) -> u64 {
        (self.played + (ms - self.ms) * 48.).round() as u64
    }
}

struct Marker {
    id: u16,
    scheduled_ms: f64,
    frame: u64,
    visual: Option<(u32, f64)>,
}

#[derive(Default)]
struct Plan {
    blocks: Vec<Block>,
    pending: VecDeque<Marker>,
}

impl Plan {
    fn arm(
        &mut self,
        start_ms: f64,
        first_id: u16,
        now: f64,
        deadline: f64,
        position: Position,
    ) -> Result<()> {
        ensure!(start_ms.is_finite() && start_ms >= now + 500. && start_ms + BLOCK_MS <= deadline);
        ensure!([1, 61, 121].get(self.blocks.len()) == Some(&first_id));
        let first_frame = if let Some(last) = self.blocks.last() {
            ensure!(start_ms == last.start_ms + BLOCK_MS);
            last.first_frame + BLOCK_FRAMES
        } else {
            position.frame_at(start_ms)
        };
        self.blocks.push(Block { start_ms, first_id, first_frame });
        self.pending.extend((0..60).map(|n| Marker {
            id: first_id + n,
            scheduled_ms: start_ms + 500. + f64::from(n) * 1000.,
            frame: first_frame + RATE / 2 + u64::from(n) * RATE,
            visual: None,
        }));
        Ok(())
    }

    fn fill(&self, first: u64, samples: &mut [f32]) {
        samples.fill(0.);
        // Uma programação incompleta não autoriza nem piloto nem pulsos.
        let [head, _, tail] = self.blocks.as_slice() else { return };
        let begin = head.first_frame.saturating_sub(first) as usize;
        let end = ((tail.first_frame + BLOCK_FRAMES).saturating_sub(first) as usize)
            .min(samples.len() / 2);
        if begin >= end {
            return;
        }
        for block in &self.blocks {
            block.fill(first, samples);
        }
        // Uma única fase em toda a série. O mixer recebe o áudio já pronto.
        let mut phase = (first + begin as u64 - head.first_frame) % PILOT_PERIOD;
        for pair in samples[begin * 2..end * 2].as_chunks_mut::<2>().0 {
            let pilot =
                PILOT_PEAK * (std::f32::consts::TAU * phase as f32 / PILOT_PERIOD as f32).sin();
            pair[0] += pilot;
            pair[1] += pilot;
            phase = (phase + 1) % PILOT_PERIOD;
        }
    }

    fn observe_draw(&mut self, id: u16, seq: u32, drawn_ms: f64) {
        if let Some(m) = self.pending.front_mut()
            && m.id == id
        {
            m.visual.get_or_insert((seq, drawn_ms));
        }
    }

    fn report(&mut self, position: Position, now: f64) -> Result<Option<Value>> {
        let Some(m) = self.pending.front() else { return Ok(None) };
        ensure!(now < m.scheduled_ms + 500., "marcador de origem incompleto");
        let Some((seq, draw_ms)) = m.visual else { return Ok(None) };
        if position.played < m.frame as f64 {
            return Ok(None);
        }
        let row = json!({"type":"marker","id":m.id,"seq":seq,"scheduledMs":m.scheduled_ms,
                         "drawMs":draw_ms,"audioMs":position.ms_at(m.frame)});
        self.pending.pop_front();
        Ok(Some(row))
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    frequency: u64,
    capacity: u32,
    written: u64,
    samples: Vec<f32>,
    previous: Option<Position>,
}

impl Output {
    fn open() -> Result<Self> {
        // Apenas eRender padrão, em modo compartilhado, sem selecionar IDs.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            ensure!(device.cast::<IMMEndpoint>()?.GetDataFlow()? == eRender);
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                    | AUDCLNT_STREAMFLAGS_NOPERSIST,
                800_000,
                0,
                &format,
                None,
            )?;
            let capacity = client.GetBufferSize()?;
            ensure!((1..=12_000).contains(&capacity));
            let render: IAudioRenderClient = client.GetService()?;
            let clock: IAudioClock = client.GetService()?;
            let frequency = clock.GetFrequency()?;
            ensure!(frequency > 0);
            render.GetBuffer(capacity)?;
            render.ReleaseBuffer(capacity, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            client.Start()?;
            Ok(Self {
                client,
                render,
                clock,
                frequency,
                capacity,
                written: capacity.into(),
                samples: vec![0.; capacity as usize * 2],
                previous: None,
            })
        }
    }

    fn update(&mut self, plan: &Plan, qpc: &Qpc) -> Result<Option<Position>> {
        unsafe {
            let (mut ticks, mut stamp) = (0, 0);
            self.clock.GetPosition(&mut ticks, Some(&mut stamp))?;
            let padding = self.client.GetCurrentPadding()?;
            ensure!(padding > 0 && padding <= self.capacity, "saída sem amostras");
            if ticks > 0 && stamp > 0 {
                let position = Position {
                    played: ticks as f64 * RATE as f64 / self.frequency as f64,
                    ms: stamp as f64 / 10_000.,
                };
                ensure!((qpc.ms()? - position.ms).abs() <= 100., "QPC de saída obsoleto");
                ensure!(
                    self.previous
                        .is_none_or(|p| { position.played >= p.played && position.ms >= p.ms })
                );
                self.previous = Some(position);
            } else {
                ensure!(self.previous.is_none());
            }
            let count = self.capacity - padding;
            if count > 0 {
                let samples = &mut self.samples[..count as usize * 2];
                plan.fill(self.written, samples);
                // O WASAPI não garante alinhamento de f32 no buffer de destino.
                let dest = self.render.GetBuffer(count)?;
                std::ptr::copy_nonoverlapping(
                    samples.as_ptr().cast::<u8>(),
                    dest,
                    size_of_val(samples),
                );
                self.render.ReleaseBuffer(count, 0)?;
                self.written += u64::from(count);
            }
            Ok(self.previous)
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = self.client.Reset();
        }
    }
}

#[derive(Default)]
struct Scene {
    hwnd: HWND,
    screen: HDC,
    back: HDC,
    bitmap: HBITMAP,
    font: HFONT,
    dpi: DPI_AWARENESS_CONTEXT,
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Scene {
    fn open() -> Result<Self> {
        unsafe {
            let mut scene = Self {
                dpi: SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2),
                ..Self::default()
            };
            // -1 é DPI_AWARENESS_CONTEXT_UNAWARE válido. Só NULL sinaliza erro.
            ensure!(!scene.dpi.0.is_null());
            let instance = HINSTANCE::from(GetModuleHandleW(None)?);
            let class = w!("KeepLocalAVSource");
            let atom = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            ensure!(atom != 0);
            scene.hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE,
                class,
                w!("Keep AV Lab"),
                WS_POPUP,
                0,
                0,
                WIDTH,
                HEIGHT,
                None,
                None,
                Some(instance),
                None,
            )?;
            let mut pid = 0;
            ensure!(GetWindowThreadProcessId(scene.hwnd, Some(&mut pid)) != 0);
            ensure!(pid == std::process::id());
            scene.screen = GetDC(Some(scene.hwnd));
            ensure!(!scene.screen.is_invalid());
            scene.back = CreateCompatibleDC(Some(scene.screen));
            ensure!(!scene.back.is_invalid());
            scene.bitmap = CreateCompatibleBitmap(scene.screen, WIDTH, HEIGHT);
            ensure!(!scene.bitmap.is_invalid());
            ensure!(!SelectObject(scene.back, scene.bitmap.into()).is_invalid());
            scene.font = CreateFontW(
                -46,
                0,
                0,
                0,
                FW_MEDIUM.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            );
            ensure!(!scene.font.is_invalid());
            ensure!(!SelectObject(scene.back, scene.font.into()).is_invalid());
            SetBkMode(scene.back, TRANSPARENT);
            SetTextColor(scene.back, COLORREF(0xffffff));
            SetWindowPos(
                scene.hwnd,
                Some(HWND_BOTTOM),
                0,
                0,
                WIDTH,
                HEIGHT,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            )?;
            let mut rect = RECT::default();
            GetClientRect(scene.hwnd, &mut rect)?;
            ensure!(rect.right == WIDTH && rect.bottom == HEIGHT);
            Ok(scene)
        }
    }

    fn alive(&self) -> bool {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT || msg.message == WM_CLOSE {
                    return false;
                }
                if msg.hwnd == self.hwnd && msg.message == WM_LBUTTONUP {
                    let x = msg.lParam.0 & 0xffff;
                    let y = (msg.lParam.0 >> 16) & 0xffff;
                    if (1670..1890).contains(&x) && (88..164).contains(&y) {
                        return false;
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            IsWindow(Some(self.hwnd)).as_bool()
                && IsWindowVisible(self.hwnd).as_bool()
                && !IsIconic(self.hwnd).as_bool()
        }
    }

    fn draw(&self, seq: u32, id: u16) -> Result<()> {
        // Uma única cópia para a janela por imagem, sem leitura da tela.
        let dc = self.back;
        let rect = |left, top, right, bottom, color| -> Result<()> {
            unsafe {
                let area = RECT { left, top, right, bottom };
                SetDCBrushColor(dc, COLORREF(color));
                ensure!(FillRect(dc, &area, HBRUSH(GetStockObject(DC_BRUSH).0)) != 0);
            }
            Ok(())
        };
        let text = |x, y, value: &str| -> Result<()> {
            let value = value.encode_utf16().collect::<Vec<_>>();
            unsafe { TextOutW(dc, x, y, &value).ok()? };
            Ok(())
        };
        rect(0, 0, WIDTH, 64, 0)?;
        let bits = header(id, seq);
        for i in 0..60 {
            if bits & (1 << (59 - i)) != 0 {
                rect(i * 32, 0, (i + 1) * 32, 64, 0xffffff)?;
            }
        }
        rect(0, 64, WIDTH, HEIGHT, 0x302216)?;
        text(48, 96, "KEEP    /    Teste local de imagem e som")?;
        rect(1670, 88, 1890, 164, 0x644c37)?;
        text(1700, 98, "FECHAR")?;
        for row in 0..4 {
            let phase = (seq as i32 * (4 + row * 3)) % 240;
            let top = 200 + row * 160;
            for stripe in -1..8 {
                let x = stripe * 240 + phase;
                rect(x, top, x + 118, top + 152, 0xbb7841)?;
                rect(x + 122, top, x + 236, top + 152, 0x4692d9)?;
            }
        }
        text(48, 872, &format!("1920 × 1080     /     Quadro {seq:06}     /     Marca {id:03}"))?;
        text(48, 960, "Movimento e leitura     Aa Bb Cc 0123456789     Á É Í Ó Ú Ç")?;
        unsafe {
            BitBlt(self.screen, 0, 0, WIDTH, HEIGHT, Some(dc), 0, 0, SRCCOPY)?;
            GdiFlush().ok()?;
        }
        Ok(())
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        unsafe {
            if !self.back.is_invalid() {
                let _ = DeleteDC(self.back);
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.screen.is_invalid() {
                ReleaseDC(Some(self.hwnd), self.screen);
            }
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
            if !self.dpi.0.is_null() {
                SetThreadDpiAwarenessContext(self.dpi);
            }
        }
    }
}

fn source_allowed(args: &[&str], grants: [bool; 4]) -> bool {
    let [av, tones, pilot, stun] = grants;
    args.contains(&"--exact")
        && args.contains(&"rtc::quality_test::fhd_av_source::fhd_av_source_child")
        && super::fhd_av_capture::authorized(args.contains(&"--ignored"), av, tones, pilot, stun)
}

#[test]
#[ignore = "filho privado da bancada AV, requer opt-in e nonce pelo pipe"]
fn fhd_av_source_child() -> Result<()> {
    ensure!(!io::stdin().is_terminal() && !io::stdout().is_terminal());
    let argv: Vec<_> = std::env::args().skip(1).collect();
    let grants = ["KEEP_TEST_AV", "KEEP_TEST_AV_TONES", "KEEP_TEST_AV_PILOT", "KEEP_TEST_STUN"]
        .map(|key| std::env::var(key).as_deref() == Ok("1"));
    ensure!(source_allowed(&argv.iter().map(String::as_str).collect::<Vec<_>>(), grants));
    ensure!(std::env::var_os("KEEP_AV_DEVICE_ID").is_none());
    let expected = std::env::var("KEEP_AV_SOURCE_NONCE")?;
    let (commands, reports) = pipes();
    let open = commands.recv_timeout(Duration::from_secs(10))?;
    authorize(&expected, open)?;
    let _com = crate::com::ComGuard::new()?;
    let qpc = Qpc::new()?;
    let mut plan = Plan::default();
    let scene = Scene::open()?;
    scene.draw(0, 0)?;
    let mut audio = Output::open()?;
    let epoch = qpc.ms()?;
    let deadline = epoch + LIMIT_MS;
    let mut booted = false;
    let mut last_seq = 0;
    let mut advanced = Instant::now();
    let mut previous = 0.;
    loop {
        // Fechar a janela, perder o pipe ou atingir o limite solta Output antes
        // da janela, mesmo se o pai deixou de consumir stdout ou enviar comandos.
        if !scene.alive() {
            return Ok(());
        }
        let now = qpc.ms()?;
        ensure!(now < deadline && advanced.elapsed() < Duration::from_secs(3));
        let position = audio.update(&plan, &qpc)?;
        if let Some(position) = position {
            if position.played > previous {
                previous = position.played;
                advanced = Instant::now();
            }
            if !booted {
                let hwnd = scene.hwnd.0 as isize;
                reports.try_send(
                    json!({"type":"boot","pid":std::process::id(),"continuityPilot":"source",
                    "hwnd":hwnd,"title":"Keep AV Lab","qpcMs":qpc.ms()?}),
                )?;
                booted = true;
            }
        }
        loop {
            match commands.try_recv() {
                Ok(Command::Stop {}) | Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
                Ok(Command::Open { .. }) => bail!("abertura repetida"),
                Ok(Command::Block { start_ms, first_id }) => {
                    let Some(position) = position else { bail!("relógio indisponível") };
                    plan.arm(start_ms, first_id, now, deadline, position)?;
                    reports
                        .try_send(json!({"type":"armed","firstId":first_id,"startMs":start_ms}))?;
                }
            }
        }
        let now = qpc.ms()?;
        let seq = ((now - epoch) * 0.06) as u32;
        if seq > last_seq {
            let id = plan.blocks.iter().find_map(|b| b.id_at(now)).unwrap_or(0);
            scene.draw(seq, id)?;
            plan.observe_draw(id, seq, qpc.ms()?);
            last_seq = seq;
        }
        if let Some(position) = position
            && let Some(row) = plan.report(position, qpc.ms()?)?
        {
            reports.try_send(row)?;
        }
        let until_next = epoch + f64::from(last_seq + 1) / 0.06 - qpc.ms()?;
        thread::sleep(Duration::from_secs_f64(until_next.clamp(0., 4.) / 1000.));
    }
}

#[test]
fn fhd_av_source_rejects_endpoint_overrides() {
    for value in [json!("other"), Value::Null] {
        let row = json!({"type":"open","nonce":"0123456789abcdef0123456789abcdef",
            "allowWindowAndTone":true,"allowContinuousPilot":true,"deviceId":value});
        assert!(command(format!("{PREFIX}{row}\n").as_bytes()).is_none());
    }
}

#[test]
fn fhd_av_source_fsk_component_has_only_180_short_pulses() {
    let mut stereo = vec![0.; RATE as usize * 2];
    for minute in 0..3 {
        let block = Block { start_ms: 0., first_id: 1 + minute * 60, first_frame: 0 };
        for second in 0..60 {
            stereo.fill(0.);
            block.fill(second * RATE, &mut stereo);
            let (before, rest) = stereo.split_at(RATE as usize);
            let (pulse, after) = rest.split_at(2 * 72 * 48);
            assert!(before.iter().chain(after).all(|x| *x == 0.));
            assert!(pulse.iter().all(|s| s.abs() <= 0.025));
            assert!(
                pulse
                    .as_chunks::<{ 2 * 576 }>()
                    .0
                    .iter()
                    .all(|part| part.iter().any(|x| x.abs() > 0.024))
            );
        }
    }
}

#[test]
fn fhd_av_source_adds_one_pilot_only_during_the_authorized_180_seconds() {
    let mut plan = Plan::default();
    let position = Position { played: 0., ms: 0. };
    for block in 0..3 {
        plan.arm(1000. + f64::from(block) * BLOCK_MS, 1 + block * 60, 0., 190_000., position)
            .unwrap();
    }
    let start = RATE;
    let end = start + 180 * RATE;
    let mut boundary = [1.; 512];
    plan.fill(start - 128, &mut boundary);
    assert_eq!(boundary[..256], [0.; 256]);
    assert!(boundary[256..].iter().any(|s| s.abs() >= 0.0029));
    plan.fill(end - 128, &mut boundary);
    assert!(boundary[..256].iter().any(|s| s.abs() >= 0.0029));
    assert_eq!(boundary[256..], [0.; 256]);
    let sine = std::array::from_fn::<_, 128, _>(|n| {
        0.003 * (std::f64::consts::TAU * 375. * n as f64 / 48_000.).sin() as f32
    });
    let mut stereo = vec![0.; RATE as usize * 2];
    let mut pulses = stereo.clone();
    for second in 0..180 {
        let first = start + second * RATE;
        plan.fill(first, &mut stereo);
        pulses.fill(0.);
        plan.blocks[(second / 60) as usize].fill(first, &mut pulses);
        for (i, pair) in stereo.as_chunks::<2>().0.iter().enumerate() {
            let delta = pair[0] - pulses[i * 2];
            assert_eq!(pair[0], pair[1]);
            assert!(pair[0].abs() <= 0.028);
            assert!((delta - sine[i % 128]).abs() < 1e-7);
        }
    }
}

#[test]
fn fhd_av_source_enforces_all_consents_and_its_own_exact_filter() {
    let child = "rtc::quality_test::fhd_av_source::fhd_av_source_child";
    for mask in 0..16 {
        let grants = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0];
        assert_eq!(source_allowed(&["--ignored", "--exact", child], grants), mask == 7);
    }
    for args in [
        vec!["--exact", child],
        vec!["--ignored", child],
        vec!["--ignored", "--exact", "fhd_av_source_child"],
    ] {
        assert!(!source_allowed(&args, [true, true, true, false]));
    }
}

#[test]
fn fhd_av_source_requires_nonce_opt_in_and_strict_lines() {
    let nonce = "0123456789abcdef0123456789abcdef";
    let open = |key: &str, allowed| {
        let row = json!({"type":"open","nonce":key,"allowWindowAndTone":allowed,
            "allowContinuousPilot":true});
        command(format!("{PREFIX}{row}\r\n").as_bytes()).unwrap()
    };
    assert!(authorize(nonce, open(nonce, true)).is_ok());
    for wrong in
        ["", "1234", "00000000000000000000000000000000", "G123456789abcdef0123456789abcdef"]
    {
        assert!(authorize(wrong, open(wrong, true)).is_err());
    }
    assert!(authorize(nonce, open("outro", true)).is_err());
    assert!(authorize(nonce, open(nonce, false)).is_err());
    let mut missing = json!({"type":"open","nonce":nonce,"allowWindowAndTone":true});
    assert!(command(format!("{PREFIX}{missing}\n").as_bytes()).is_none());
    missing["allowContinuousPilot"] = json!(false);
    let denied = command(format!("{PREFIX}{missing}\n").as_bytes()).unwrap();
    assert!(authorize(nonce, denied).is_err());
    assert!(authorize(nonce, Command::Stop {}).is_err());
    assert!(matches!(command(b"KEEP-AV {\"type\":\"stop\"}\n"), Some(Command::Stop {})));
    assert!(command(b"{\"type\":\"stop\"}\n").is_none());
    assert!(command(b"KEEP-AV {\"type\":\"stop\"}").is_none());
    assert!(command(b"KEEP-AV {\"type\":\"stop\",\"extra\":1}\n").is_none());
    assert!(matches!(
        command(b"KEEP-AV {\"type\":\"block\",\"startMs\":1000,\"firstId\":1}\n"),
        Some(Command::Block { first_id: 1, .. })
    ));
}

#[test]
fn fhd_av_source_pins_three_windows_before_measurement() {
    let mut plan = Plan::default();
    let position = Position { played: 48_000., ms: 1000. };
    let arm = |plan: &mut Plan, ms, id| plan.arm(ms, id, 1000., 200_000., position);
    for start in [1499., f64::NAN, f64::INFINITY, 140_001.] {
        assert!(arm(&mut plan, start, 1).is_err());
    }
    for invalid in [0, 2, 453, u16::MAX] {
        assert!(arm(&mut plan, 2000., invalid).is_err());
    }
    arm(&mut plan, 2000., 1).unwrap();
    assert!(arm(&mut plan, 61_999., 61).is_err());
    assert!(arm(&mut plan, 62_001., 61).is_err());
    assert!(arm(&mut plan, 62_000., 1).is_err());
    arm(&mut plan, 62_000., 61).unwrap();
    let mut samples = [1.; 256];
    plan.fill(position.frame_at(2500.), &mut samples);
    assert_eq!(samples, [0.; 256]);
    arm(&mut plan, 122_000., 121).unwrap();
    plan.fill(position.frame_at(2500.), &mut samples);
    assert!(samples.iter().any(|x| *x != 0.));
    assert!(plan.arm(182_000., 181, 1000., 300_000., position).is_err());
    assert_eq!(plan.pending.len(), 180);
    for (i, marker) in plan.pending.iter().enumerate() {
        assert_eq!(marker.scheduled_ms, 2500. + i as f64 * 1000.);
        assert_eq!(position.ms_at(marker.frame), marker.scheduled_ms);
        let block = plan.blocks[i / 60];
        assert_eq!(block.id_at(marker.scheduled_ms - 0.001), None);
        assert_eq!(block.id_at(marker.scheduled_ms), Some(marker.id));
        assert_eq!(block.id_at(marker.scheduled_ms + 99.999), Some(marker.id));
        assert_eq!(block.id_at(marker.scheduled_ms + 100.), None);
    }
    plan.observe_draw(1, 150, 2501.);
    plan.observe_draw(1, 151, 2518.);
    assert!(plan.report(position, 2518.).unwrap().is_none());
    let played = Position { ms: 2521., played: 2520. * 48. };
    let row = plan.report(played, 2522.).unwrap().unwrap();
    assert_eq!(row["seq"], 150);
    assert_eq!(row["drawMs"], 2501.);
    assert_eq!(row["audioMs"], 2501.);
    assert_eq!(plan.pending.len(), 179);
    assert!(plan.report(played, 4000.).is_err());
}

#[test]
fn fhd_av_source_header_and_fsk_are_identifiable_in_memory() {
    for id in 0..=511 {
        let seq = 0xabcd0123;
        let h = header(id, seq);
        assert_eq!(h >> 52, 0xa6);
        assert_eq!(h & 31, 0b10101);
        assert_eq!((h >> 5) as u32, seq);
        let mut bits = ((h >> 37) & 0x7fff) as u16;
        assert_eq!(bits >> 6, id);
        for bit in (0..9).rev() {
            if bits & (64 << bit) != 0 {
                bits ^= 0x43 << bit;
            }
        }
        assert_eq!(bits, 0);
    }
    let block = Block { start_ms: 1000., first_id: 31, first_frame: RATE };
    let mut silence = [0.; 512];
    block.fill(0, &mut silence);
    block.fill(RATE + BLOCK_FRAMES, &mut silence);
    assert_eq!(silence, [0.; 512]);
    let mut pulse = vec![0.; 2 * 6 * 576];
    block.fill(RATE + RATE / 2, &mut pulse);
    assert!(pulse.as_chunks::<2>().0.iter().all(|p| p[0] == p[1] && p[0].abs() <= 0.025));
    let mut decoded = 0;
    for (i, symbol) in pulse.as_chunks::<{ 2 * 576 }>().0.iter().enumerate() {
        let peak = (0..9)
            .max_by_key(|tone| {
                let hz = 1000. + *tone as f32 * 500.;
                let theta = std::f32::consts::TAU * hz / RATE as f32;
                let score: f32 = (96..480).map(|n| symbol[2 * n] * (theta * n as f32).sin()).sum();
                (score.abs() * 1000.) as u32
            })
            .unwrap();
        if i == 0 {
            assert_eq!(peak, 0);
        } else {
            assert!(peak > 0);
            decoded = decoded * 8 + peak - 1;
        }
    }
    assert_eq!(decoded, word(31));
}
