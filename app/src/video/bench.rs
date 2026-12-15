use super::{
    encoder::{self, Encoder, Format},
    gpu::Gpu,
    h264,
};
use anyhow::{Result, ensure};
use std::{
    env,
    fs::File,
    io::{BufWriter, Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::Win32::Graphics::{Direct3D11::D3D11_USAGE_DEFAULT, Dxgi::Common::DXGI_FORMAT_NV12};

#[test]
#[ignore = "ensaio local via scripts/keep-video.mjs"]
fn bench_motion_recovery() -> Result<()> {
    let fps: u32 = env::var("KEEP_FPS")?.parse()?;
    ensure!(matches!(fps, 30 | 60));
    let dir = std::path::PathBuf::from(env::var("KEEP_PASS")?);
    let args: Vec<String> = serde_json::from_str(&env::var("KEEP_SOURCE")?)?;
    encoder::startup()?;
    let gpu = Gpu::new_hardware()?;
    let bitrate_kbps = env::var("KEEP_BENCH_KBPS").unwrap_or_else(|_| "8000".into()).parse()?;
    ensure!(matches!(bitrate_kbps, 8000 | 10000 | 15000 | 20000));
    let format = Format { width: 1920, height: 1080, fps, bitrate_kbps };
    let mut data = BufWriter::new(File::create(dir.join("out.h264"))?);
    let mut log = BufWriter::new(File::create(dir.join("frames.csv"))?);
    type Encode = Box<
        dyn FnMut(
            &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
            Duration,
        ) -> Result<Vec<encoder::Packet>>,
    >;
    let mut encode: Encode = if let Ok(mode) = env::var("KEEP_NV") {
        #[cfg(not(target_arch = "x86_64"))]
        anyhow::bail!("NVENC {mode} exige x64");
        #[cfg(target_arch = "x86_64")]
        {
            let mut n = super::nvenc::Nvenc::open(&gpu, format)?;
            writeln!(log, "NVENC-{mode},{}", n.bitrate_kbps())?;
            Box::new(move |t, p| n.encode(t, p))
        }
    } else {
        let mut encoder = Encoder::hardware(&gpu, format)?;
        writeln!(log, "{},{}", encoder.name, encoder.bitrate_kbps())?;
        Box::new(move |t, p| encoder.encode(t, p))
    };
    let mut source = Command::new(env::var("KEEP_FFMPEG")?)
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = source.stdout.take().unwrap();
    let mut pixels = vec![0u8; 1920 * 1080 * 3 / 2];
    let mut submitted = Vec::new();
    let mut origin = None;
    for i in 0..60 * fps {
        input.read_exact(&mut pixels)?;
        // A MFT pode reter a textura depois do retorno.
        let texture = gpu.texture(1920, 1080, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, 0, 0)?;
        unsafe {
            gpu.context.UpdateSubresource(&texture, 0, None, pixels.as_ptr().cast(), 1920, 0);
        }
        let pts = Duration::from_secs(i.into()) / fps;
        let start = *origin.get_or_insert_with(Instant::now);
        std::thread::sleep(pts.saturating_sub(start.elapsed()));
        let entry = start.elapsed();
        submitted.push(entry);
        let packets = encode(&texture, pts)?;
        let exit = start.elapsed();
        writeln!(log, "in,{i},{}", entry.as_micros())?;
        for p in packets {
            let index = (p.time.as_secs_f64() * f64::from(fps)).round() as usize;
            ensure!(index < submitted.len());
            let latency = exit - submitted[index];
            writeln!(
                log,
                "out,{index},{},{},{},{}",
                p.time.as_nanos(),
                p.data.len(),
                h264::nal_types(&p.data).any(|t| t == 5),
                latency.as_micros()
            )?;
            data.write_all(&p.data)?;
        }
    }
    ensure!(source.wait()?.success());
    data.flush()?;
    log.flush()?;
    Ok(())
}
