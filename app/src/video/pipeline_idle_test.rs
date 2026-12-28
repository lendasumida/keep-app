//! Bancada local: sem captura externa, sinalização ou transporte.
use super::*;
use crate::video::h264;
use std::{env, fs, path::PathBuf, process::Command};

struct Rig {
    gpu: Gpu,
    stage: Stage,
    light: LightProducer,
    frames: mpsc::Receiver<(Duration, VideoFrame)>,
    start: Instant,
    gate: KeyframeGate,
    wanted: AtomicBool,
    main_pts: Vec<Duration>,
    _com: ComGuard,
}

fn compatible(packet: &Packet) -> bool {
    packet.keyframe && h264::active_sps(&packet.data, 1920, 1080) == Some([0x42, 0xc0, 42])
}

impl Rig {
    fn open() -> Result<Self> {
        let com = ComGuard::new()?;
        encoder::startup()?;
        let gpu = Gpu::new_hardware()?;
        let settings = VideoSettings {
            resolution: Resolution::P1080,
            fps: 60,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        };
        let source = SourceId::TestPattern;
        let grabber = Grabber::open(&gpu, source)?;
        let mut stage = Stage::new(&gpu, source, grabber, settings, false, 8000, None)?;
        assert!(stage.encoder.is_hardware());
        assert_eq!(stage.fps, 60);
        let start = Instant::now();
        let probe = stage.probe_format(start, &AtomicBool::default(), &AtomicU32::default())?;
        assert!(compatible(&probe[0]));
        let control = Arc::new(LightControl::default());
        control.bitrate_kbps.store(1500, Ordering::Release);
        let (tx, frames) = mpsc::channel();
        let sink = move |frame: VideoFrame| {
            for _ in 0..4 {
                std::hint::black_box(frame.data.clone());
            }
            tx.send((start.elapsed(), frame)).is_ok()
        };
        let mut light =
            LightProducer::spawn(control, Box::new(sink), start, false, Arc::default()).unwrap();
        light.poll();
        Ok(Self {
            gpu,
            stage,
            light,
            frames,
            start,
            gate: KeyframeGate::default(),
            wanted: AtomicBool::default(),
            main_pts: probe.iter().map(|p| p.time).collect(),
            _com: com,
        })
    }

    fn tick(&mut self, idle: bool) -> Result<Vec<Packet>> {
        let picture = self.stage.update_picture(false)?;
        self.light.publish(&self.gpu, &self.stage, picture.is_some());
        drop(picture);
        if idle {
            return Ok(vec![]);
        }
        let packets = self.stage.encode_latest(
            || self.start.elapsed(),
            &mut self.gate,
            &self.wanted,
            Some(self.start),
        )?;
        self.main_pts.extend(packets.iter().map(|p| p.time));
        Ok(packets)
    }

    fn run(&mut self, ticks: u32, idle: bool) -> Result<()> {
        let start = Instant::now();
        for i in 1..=ticks {
            self.tick(idle)?;
            std::thread::sleep(
                (Duration::from_secs(i.into()) / 60).saturating_sub(start.elapsed()),
            );
        }
        Ok(())
    }

    fn resume(&mut self) -> Result<Duration> {
        let request = self.start.elapsed();
        self.wanted.store(true, Ordering::Release);
        while self.start.elapsed() - request < Duration::from_secs(2) {
            for packet in self.tick(false)? {
                if packet.time >= request {
                    let elapsed = self.start.elapsed() - request;
                    let first_main_is_compatible_idr = compatible(&packet);
                    assert!(first_main_is_compatible_idr);
                    assert!(self.main_pts.windows(2).all(|p| p[1] > p[0]));
                    return Ok(elapsed);
                }
            }
            std::thread::sleep(Duration::from_secs(1) / 60);
        }
        anyhow::bail!("sem saída principal após pedido")
    }
}

// Decodificar uma faixa do padrão; o marcador preto avança 6 px por entrada no leve.
fn markers(frames: &[VideoFrame]) -> Result<Vec<usize>> {
    assert_eq!(h264::active_sps(&frames[0].data, 960, 540), Some([0x42, 0xc0, 31]));
    let path = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap()).join(format!(
        "pattern-{}-{}.h264",
        std::process::id(),
        frames[0].time.as_nanos()
    ));
    let mut file = fs::File::create_new(&path)?;
    for frame in frames {
        use std::io::Write;
        file.write_all(&frame.data)?;
    }
    drop(file);
    let output = Command::new(env::var("KEEP_FFMPEG")?)
        .args(["-v", "error", "-f", "h264", "-i"])
        .arg(&path)
        .args(["-vf", "crop=960:2:0:270", "-pix_fmt", "gray", "-f", "rawvideo", "pipe:1"])
        .output()?;
    fs::remove_file(path)?;
    assert!(output.status.success() && output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(output.stdout.len(), frames.len() * 1920);
    Ok(output
        .stdout
        .as_chunks::<1920>()
        .0
        .iter()
        .map(|row| row[..960].iter().rposition(|&y| y < 30).expect("marcador"))
        .collect())
}

#[test]
#[ignore = "dois MFTs de hardware e KEEP_FFMPEG local"]
fn idle_main_keeps_light_current() -> Result<()> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let hash = |x: usize| {
        let mut h = DefaultHasher::new();
        x.hash(&mut h);
        h.finish()
    };
    let mut rig = Rig::open()?;
    let count = rig.main_pts.len();
    rig.run(60, true)?;
    let Grabber::Test(pattern) = &mut rig.stage.grabber else { unreachable!() };
    pattern.paused = true;
    let rest = rig.start.elapsed();
    rig.run(60, true)?;
    rig.light.revoke();
    let old: Vec<_> = rig.frames.try_iter().map(|(_, f)| f).collect();
    let positions = markers(&old)?;
    let first_hash = hash(positions[0]);
    let moving_hash = hash(*positions.last().unwrap());
    assert_ne!(first_hash, moving_hash);
    let still = old.partition_point(|f| f.time < rest + Duration::from_millis(150));
    assert!(positions.len() - still >= 20);
    assert!(positions[0] < 120 && positions[still] > 330);
    assert!(positions[still..].iter().all(|x| x.abs_diff(positions[still]) <= 2));

    rig.light.reset_image();
    rig.stage.grabber = Grabber::open(&rig.gpu, SourceId::TestPattern)?;
    rig.stage.latest = None;
    rig.run(30, true)?;
    assert_eq!(rig.main_pts.len(), count);
    let new: Vec<_> = rig.frames.try_iter().map(|(_, f)| f).collect();
    assert!(new.len() >= 10);
    let next = markers(&new)?;
    let stale_frames = new
        .iter()
        .zip(&next)
        .filter(|(f, x)| f.light_generation == old[0].light_generation || **x > 200)
        .count();
    assert_eq!(stale_frames, 0);
    assert!(next.last().unwrap() > &120);
    let pts: Vec<_> = old.iter().chain(&new).map(|f| f.time).collect();
    assert!(pts.windows(2).all(|p| p[1] > p[0]));
    println!("marker={positions:?} new={next:?} stale={stale_frames} resume={:?}", rig.resume()?);
    Ok(())
}

#[test]
#[ignore = "T7: um processo isolado por janela, KEEP_GPU_CASE=A ou B"]
fn idle_main_gpu_window() -> Result<()> {
    use std::io::Write;
    let mode = env::var("KEEP_GPU_CASE")?;
    assert!(matches!(mode.as_str(), "A" | "B"));
    let dir = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap());
    let mut rig = Rig::open()?;
    rig.run(300, false)?;
    let (_, first) = rig.frames.try_recv()?;
    assert_eq!(h264::active_sps(&first.data, 960, 540), Some([0x42, 0xc0, 31]));
    rig.frames.try_iter().for_each(drop);
    let before = rig.main_pts.len();
    let idle = mode == "B";
    rig.run(60, idle)?;
    let begin = rig.start.elapsed();
    let pid = std::process::id();
    write!(fs::File::create_new(dir.join("ready"))?, "{pid}")?;
    rig.run(60 * 65, idle)?;
    let end = rig.start.elapsed();
    let main = &rig.main_pts[before..];
    assert_eq!(main.is_empty(), idle);
    let frames: Vec<_> = rig
        .frames
        .try_iter()
        .filter(|(t, _)| *t >= begin && *t < begin + Duration::from_secs(60))
        .collect();
    assert!(frames.windows(2).all(|w| w[1].1.time > w[0].1.time));
    let mut gaps: Vec<_> = frames.windows(2).map(|w| (w[1].0 - w[0].0).as_micros()).collect();
    let mut delay: Vec<_> = frames.iter().map(|(t, f)| (*t - f.time).as_micros()).collect();
    let count = main.iter().filter(|&&t| t >= begin && t < begin + Duration::from_secs(60)).count();
    let resume = rig.resume()?;
    let mut csv = fs::File::create_new(dir.join("light.csv"))?;
    writeln!(csv, "pts_us,receipt_us")?;
    for (t, f) in &frames {
        writeln!(csv, "{},{}", f.time.as_micros(), t.as_micros())?;
    }
    let p95 = |v: &mut Vec<u128>| {
        v.sort_unstable();
        v[(95 * v.len()).div_ceil(100) - 1]
    };
    println!(
        "T7 pid={pid} mode={mode} span={:?} main={count} light={} gap95_us={} gap_max_us={} delay95_us={} resume_us={}",
        end - begin,
        frames.len(),
        p95(&mut gaps),
        gaps.last().unwrap(),
        p95(&mut delay),
        resume.as_micros()
    );
    Ok(())
}
