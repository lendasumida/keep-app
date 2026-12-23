//! Mede o custo do vídeo (e opcionalmente do áudio) sem rede.
//!
//! ```text
//! cargo run --release --example video_bench -- still   # janela de teste parada
//! cargo run --release --example video_bench -- moving  # janela de teste animada
//! cargo run --release --example video_bench -- busy    # ruído em movimento (pior caso)
//! cargo run --release --example video_bench -- soft    # gradiente com pouco ruído
//! cargo run --release --example video_bench -- cuts    # tela parada com trocas completas
//! cargo run --release --example video_bench -- action  # 3 s calma e 1 s de ruído, como num jogo
//! cargo run --release --example video_bench -- test    # padrão gerado pelo app
//! cargo run --release --example video_bench -- resize  # janela que muda de tamanho
//! cargo run --release --example video_bench -- --paint=pulse  # só a janela de teste
//! opções: --seconds=15 --software --fps=60 --limit=30 --bitrate=8000 --audio
//!         --size=2560x1440 (janela de teste) --resolution=720p|1080p|1440p|4k
//!         --idr-every=1000 (pede um quadro completo a cada N ms, como um PLI)
//!         --swing=7700 (alterna o alvo entre 7700 e --bitrate a cada segundo)
//!         --peaks (taxa máxima em 1 s e em 250 ms, e tamanho dos quadros completos)
//!         --threads (custo de cada thread)
//!         --restarts=40 (troca de fonte repetidas vezes, para achar vazamentos)
//! `-- watch --pid=1234` mostra o custo das threads de um processo já aberto.
//! ```
//!
//! A janela de teste roda em outro processo, para o custo dela não entrar na conta.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use keep::{
    audio::{engine::AudioEngine, opus::OpusEncoder},
    config::{AudioMode, AudioSelection, Resolution},
    video::{
        pipeline::{VideoPipeline, VideoSettings},
        sources::SourceId,
    },
};
use windows::{
    Win32::{
        Foundation::{COLORREF, CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            LibraryLoader::GetModuleHandleW,
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{
                GetCurrentProcess, GetThreadDescription, OpenThread,
                THREAD_QUERY_LIMITED_INFORMATION,
            },
            WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime},
        },
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

/// Tamanho da janela de teste; pode passar do monitor.
static SIZE: std::sync::OnceLock<(i32, i32)> = std::sync::OnceLock::new();

fn size() -> (i32, i32) {
    *SIZE.get().unwrap_or(&(1920, 1080))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(text) = args.iter().find_map(|a| a.strip_prefix("--size=")) {
        let (width, height) = text.split_once('x').context("use --size=2560x1440")?;
        let _ = SIZE.set((width.parse()?, height.parse()?));
    }
    let mode = args.first().map(String::as_str).unwrap_or("moving");
    if let Some(kind) = mode.strip_prefix("--paint=") {
        return paint(kind);
    }
    let option = |name: &str| args.iter().find_map(|a| a.strip_prefix(name));
    let seconds: u64 = option("--seconds=").map_or(Ok(15), str::parse)?;
    if mode == "watch" {
        let pid = option("--pid=").context("falta --pid=")?.parse()?;
        let before = thread_cycles(pid);
        std::thread::sleep(Duration::from_secs(seconds));
        print_threads(&before, &thread_cycles(pid), seconds);
        return Ok(());
    }
    let fps: u32 = option("--fps=").map_or(Ok(60), str::parse)?;

    let mut window = None;
    let source = if mode == "test" {
        SourceId::TestPattern
    } else {
        let (child, handle) = spawn_window(mode)?;
        window = Some(child);
        SourceId::Window(handle)
    };

    let bytes = Arc::new(AtomicU64::new(0));
    let frames = Arc::new(AtomicU64::new(0));
    let (sink_bytes, sink_frames) = (bytes.clone(), frames.clone());
    // (instante do quadro, bytes, completo), para medir os picos de saída.
    let samples = Arc::new(Mutex::new(Vec::<(Duration, usize, bool)>::new()));
    let sink_samples = samples.clone();
    let settings = VideoSettings {
        resolution: match option("--resolution=") {
            Some("720p") => Resolution::P720,
            Some("1440p") => Resolution::P1440,
            Some("4k") => Resolution::P2160,
            _ => Resolution::P1080,
        },
        fps,
        monitor_capture: Default::default(),
        stretch: args.iter().any(|a| a == "--stretch"),
        force_software: args.iter().any(|a| a == "--software"),
    };
    let bitrate: u32 = option("--bitrate=").map_or(Ok(8_000), str::parse)?;
    let video = VideoPipeline::start(settings, source, bitrate, move |frame| {
        sink_bytes.fetch_add(frame.data.len() as u64, Ordering::Relaxed);
        sink_frames.fetch_add(1, Ordering::Relaxed);
        sink_samples.lock().unwrap().push((frame.time, frame.data.len(), frame.keyframe));
        true
    })?;
    let limit: u32 = option("--limit=").map_or(Ok(0), str::parse)?;
    video.control.fps_limit.store(limit, Ordering::Relaxed);
    let _audio = if args.iter().any(|a| a == "--audio") {
        let selection = AudioSelection { mode: AudioMode::System, ..Default::default() };
        let mut opus = OpusEncoder::new()?;
        Some(AudioEngine::start(Arc::new(Mutex::new(selection)), move |samples| {
            let _ = std::hint::black_box(opus.encode(samples));
        })?)
    } else {
        None
    };

    std::thread::sleep(Duration::from_secs(3));
    samples.lock().unwrap().clear();
    let idr_every: Option<u64> = option("--idr-every=").map(str::parse).transpose()?;
    let keyframes = idr_every.map(|ms| {
        let wanted = video.control.keyframe_wanted.clone();
        std::thread::spawn(move || {
            for _ in 0..(seconds * 1000 / ms.max(1)) {
                std::thread::sleep(Duration::from_millis(ms));
                wanted.store(true, Ordering::Release);
            }
        })
    });
    // Alterna o alvo a cada segundo, como o controlador cortando e voltando.
    let swing: Option<u32> = option("--swing=").map(str::parse).transpose()?;
    let swinging = swing.map(|low| {
        let control = video.control.clone();
        std::thread::spawn(move || {
            for turn in 0..seconds {
                std::thread::sleep(Duration::from_secs(1));
                let kbps = if turn % 2 == 0 { low } else { bitrate };
                control.bitrate_kbps.store(kbps, Ordering::Relaxed);
            }
        })
    });
    let (cycles_before, bytes_before, frames_before, started) =
        (cycles(), bytes.load(Ordering::Relaxed), frames.load(Ordering::Relaxed), Instant::now());
    let threads_before = thread_cycles(std::process::id());
    println!("medindo pid={}", std::process::id());
    if let Some(count) = option("--restarts=").map(str::parse::<u32>).transpose()? {
        // Cada troca recria captura, conversor e encoder.
        let before = private_megabytes();
        for turn in 0..count {
            video.control.set_source(if turn % 2 == 0 { SourceId::TestPattern } else { source });
            std::thread::sleep(Duration::from_millis(700));
            if turn % 10 == 9 {
                let status = video.control.status();
                println!(
                    "trocas={} memoria={} MB (inicio {before} MB) placa={} falha={:?} aviso={:?}",
                    turn + 1,
                    private_megabytes(),
                    status.hardware,
                    status.failure,
                    status.problem,
                );
            }
        }
    }
    std::thread::sleep(Duration::from_secs(seconds));
    if args.iter().any(|a| a == "--threads") {
        print_threads(&threads_before, &thread_cycles(std::process::id()), seconds);
    }
    let elapsed = started.elapsed().as_secs_f64();
    let status = video.control.status();
    if args.iter().any(|a| a == "--peaks") {
        print_peaks(&samples.lock().unwrap(), bitrate);
    }
    drop(keyframes);
    drop(swinging);
    println!(
        "resultado cpu={:.0}Mciclos/s fps={:.1} kbps={:.0} saida={}x{} encoder=\"{}\" falha={:?}",
        (cycles() - cycles_before) as f64 / elapsed / 1e6,
        (frames.load(Ordering::Relaxed) - frames_before) as f64 / elapsed,
        (bytes.load(Ordering::Relaxed) - bytes_before) as f64 * 8.0 / 1000.0 / elapsed,
        status.width,
        status.height,
        status.encoder,
        status.failure,
    );
    drop(video);
    if let Some(mut child) = window {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

/// Ciclos de processador gastos por este processo. Mais preciso que o tempo de CPU,
/// que o Windows conta em fatias de 15 ms.
fn cycles() -> u64 {
    let mut total = 0;
    let _ = unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut total) };
    total
}
type Threads = HashMap<u32, (u64, String)>;

fn print_threads(before: &Threads, after: &Threads, seconds: u64) {
    let mut costs: Vec<(u64, &str)> = after
        .iter()
        .map(|(id, (total, name))| {
            (total.saturating_sub(before.get(id).map_or(0, |t| t.0)), name.as_str())
        })
        .collect();
    costs.sort_unstable_by(|a, b| b.cmp(a));
    let sum: u64 = costs.iter().map(|c| c.0).sum();
    println!("total  {:>7.1} Mciclos/s", sum as f64 / seconds as f64 / 1e6);
    for (total, name) in costs.into_iter().take(14) {
        println!("thread {:>7.1} Mciclos/s  {name}", total as f64 / seconds as f64 / 1e6);
    }
}

/// Ciclos e nome de cada thread de um processo.
fn thread_cycles(pid: u32) -> Threads {
    let mut threads = HashMap::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return threads;
        };
        let mut entry =
            THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == pid
                && let Ok(thread) =
                    OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID)
            {
                let mut total = 0;
                let _ = QueryThreadCycleTime(thread, &mut total);
                let name = GetThreadDescription(thread)
                    .ok()
                    .and_then(|n| n.to_string().ok())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "(sistema/driver)".to_owned());
                threads.insert(entry.th32ThreadID, (total, name));
                let _ = CloseHandle(thread);
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    threads
}

/// Maior taxa em janelas deslizantes de 1 s e 250 ms, pelo instante dos quadros.
fn print_peaks(samples: &[(Duration, usize, bool)], target_kbps: u32) {
    let window_peak = |window: Duration| {
        let (mut start, mut sum, mut peak) = (0, 0usize, 0usize);
        for &(time, size, _) in samples {
            sum += size;
            while time.saturating_sub(samples[start].0) >= window {
                sum -= samples[start].1;
                start += 1;
            }
            peak = peak.max(sum);
        }
        peak as f64 * 8.0 / 1000.0 / window.as_secs_f64()
    };
    let keys: Vec<usize> = samples.iter().filter(|s| s.2).map(|s| s.1).collect();
    let key_max = keys.iter().max().copied().unwrap_or(0);
    let key_avg = keys.iter().sum::<usize>().checked_div(keys.len()).unwrap_or(0);
    println!(
        "picos alvo={target_kbps} kbps max_1s={:.0} kbps max_250ms={:.0} kbps completos={}          completo_medio={} KB completo_max={} KB",
        window_peak(Duration::from_secs(1)),
        window_peak(Duration::from_millis(250)),
        keys.len(),
        key_avg / 1024,
        key_max / 1024,
    );
}

fn private_megabytes() -> usize {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    counters.PagefileUsage / (1024 * 1024)
}

fn spawn_window(mode: &str) -> Result<(Child, isize)> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg(format!("--paint={mode}"))
        .arg(format!("--size={}x{}", size().0, size().1))
        .stdout(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().context("sem saída")?).read_line(&mut line)?;
    let handle = line.trim().parse().context("a janela de teste não abriu")?;
    std::thread::sleep(Duration::from_millis(500));
    Ok((child, handle))
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_PAINT {
            let mut paint = PAINTSTRUCT::default();
            let context = BeginPaint(window, &mut paint);
            draw(context, 0);
            let _ = EndPaint(window, &paint);
            return LRESULT(0);
        }
        DefWindowProcW(window, message, w, l)
    }
}

/// Faixas coloridas com um bloco que se move.
unsafe fn draw(context: HDC, frame: i32) {
    unsafe {
        let brush = GetStockObject(DC_BRUSH);
        for stripe in 0..48 {
            let shade = ((stripe * 37) % 200) as u32;
            SetDCBrushColor(context, COLORREF(shade | ((255 - shade) << 8) | (120 << 16)));
            let left = (stripe * size().0 / 48 + frame * 7) % size().0;
            let area = RECT { left, top: 0, right: left + size().0 / 48, bottom: size().1 };
            FillRect(context, &area, HBRUSH(brush.0));
        }
        SetDCBrushColor(context, COLORREF(0x00FF_FFFF));
        let x = (frame * 13) % (size().0 - 300);
        let y = (frame * 9) % (size().1 - 300);
        FillRect(
            context,
            &RECT { left: x, top: y, right: x + 300, bottom: y + 300 },
            HBRUSH(brush.0),
        );
    }
}

const LIGHT_GRAIN: u32 = 0x0F_0F0F;

/// Ruído colorido deslocado e renovado em parte a cada quadro: o encoder não consegue
/// representar tudo na taxa pedida, como num jogo com muito movimento.
unsafe fn draw_busy(
    context: HDC,
    frame: i32,
    noise: &mut [u32],
    seed: &mut u32,
    grain: Option<u32>,
) {
    const W: i32 = 480;
    const H: i32 = 270;
    let part = noise.len() / 8;
    let start = (frame as usize % 8) * part;
    for (index, pixel) in noise[start..start + part].iter_mut().enumerate() {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *pixel = if let Some(grain) = grain {
            // Gradiente com pouco ruído: o encoder ainda tem o que economizar.
            let base = (((start + index) % W as usize) * 255 / W as usize) as u32;
            (base | (base << 8) | ((255 - base) << 16)) ^ ((*seed >> 8) & grain)
        } else {
            *seed >> 8
        };
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: W,
            biHeight: -H,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let shift = (frame * 12) % size().0;
    for left in [-shift, size().0 - shift] {
        unsafe {
            StretchDIBits(
                context,
                left,
                0,
                size().0,
                size().1,
                0,
                0,
                W,
                H,
                Some(noise.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
}

/// Processo da janela de teste. Não rouba o foco; a animada fica atrás das outras.
fn paint(kind: &str) -> Result<()> {
    // "pulse" alterna 4 s animada e 4 s parada.
    let pulse = kind == "pulse";
    let resize = kind == "resize";
    let cuts = kind == "cuts";
    let soft = cuts || kind == "soft";
    let busy = soft || kind == "busy";
    let action = kind == "action";
    let moving = pulse || resize || busy || action || kind == "moving";
    // Em "action", ruído bastante para o encoder querer passar do alvo, sem saturar.
    let grain = if action { Some(0x3F_3F3F) } else { soft.then_some(LIGHT_GRAIN) };
    let mut noise = vec![0u32; 480 * 270];
    let mut last_cut = u128::MAX;
    let mut seed = 1u32;
    let mut step = 0;
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: w!("KeepBench"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("KeepBench"),
            w!("Keep: janela de teste"),
            WS_POPUP,
            // Parada: quase toda fora da tela, para o mouse não passar por cima e gerar
            // quadros. Animada: na tela, pois o Windows não desenha o que está fora dela.
            if moving { 0 } else { 2 - size().0 },
            0,
            size().0,
            size().1,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        SetWindowPos(
            window,
            Some(if moving { HWND_BOTTOM } else { HWND_TOPMOST }),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )?;
        println!("{}", window.0 as isize);
        // Se quem mede morrer, a janela não fica para trás.
        let started = Instant::now();
        let mut message = MSG::default();
        let mut frame = 0;
        while started.elapsed() < Duration::from_secs(120) {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if resize && started.elapsed().as_secs() / 2 != step {
                step = started.elapsed().as_secs() / 2;
                let shrink = (step % 3) as i32 * 300;
                let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(window, None, 0, 0, size().0 - shrink, size().1 - shrink / 2, flags)?;
            }
            if moving && !(pulse && started.elapsed().as_secs() % 8 >= 4) {
                frame += 1;
                let context = GetDC(Some(window));
                if cuts {
                    // Tela quase parada com uma troca completa a cada 2 s, como
                    // mudar de janela ou um corte de cena.
                    let index = started.elapsed().as_millis() / 2000;
                    if index != last_cut {
                        last_cut = index;
                        for step in 0..8 {
                            draw_busy(context, step, &mut noise, &mut seed, Some(LIGHT_GRAIN));
                        }
                    }
                } else if busy || (action && started.elapsed().as_millis() % 4000 >= 3000) {
                    draw_busy(context, frame, &mut noise, &mut seed, grain);
                } else {
                    draw(context, frame);
                }
                ReleaseDC(Some(window), context);
                std::thread::sleep(Duration::from_millis(3));
            } else {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    Ok(())
}
