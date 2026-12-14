use super::{
    encoder::{Format, Packet},
    gpu::Gpu,
    h264,
};
use anyhow::{Result, ensure};
use std::{cell::Cell, env, ffi::c_void, ptr::null_mut, time::Duration};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        Graphics::{
            Direct3D11::ID3D11Texture2D,
            Dxgi::{Common::DXGI_FORMAT_NV12, IDXGIDevice},
        },
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{HSTRING, Interface, PCSTR, PCWSTR, s, w},
};

struct Library(HMODULE);
impl Library {
    fn load(path: PCWSTR) -> Result<Self> {
        Ok(Self(unsafe { LoadLibraryExW(path, None, LOAD_LIBRARY_SEARCH_SYSTEM32)? }))
    }
    fn symbol(&self, name: PCSTR) -> Result<*mut c_void> {
        unsafe { GetProcAddress(self.0, name) }
            .map(|p| p as *mut c_void)
            .ok_or_else(|| anyhow::anyhow!("símbolo NVENC ausente: {name:?}"))
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        if self.0.is_invalid() {
            return;
        }
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

type Ptr = *mut c_void;
#[repr(C)]
struct Options {
    device: Ptr,
    create: Ptr,
    fps: u32,
    kbps: u32,
    gop: u32,
    vbv: u32,
    vbr: u32,
    aq: u32,
}
const _: () = assert!(size_of::<Options>() == 40);
type Open = unsafe extern "C" fn(*mut Ptr, *const Options) -> i32;
type Close = unsafe extern "C" fn(Ptr) -> i32;
type Rate = unsafe extern "C" fn(Ptr, u32) -> i32;
type Frame = unsafe extern "C" fn(Ptr, Ptr, u64, i32, *mut u8, u32, *mut u32) -> i32;
type MaxVersion = unsafe extern "system" fn(*mut u32) -> i32;

pub(super) struct Nvenc {
    state: Ptr,
    close: Close,
    rate: Rate,
    frame: Frame,
    _shim: Library,
    _driver: Library,
    gpu: Gpu,
    kbps: u32,
    force: Cell<bool>,
    buffer: Vec<u8>,
}
impl Drop for Nvenc {
    fn drop(&mut self) {
        if !self.state.is_null() {
            let code = unsafe { (self.close)(self.state) };
            if code == -99 {
                // O driver não confirmou o encerramento. Manter a DLL carregada
                // com o estado e a textura retidos pelo shim até sair do teste.
                self._driver.0 = HMODULE::default();
            }
            if code != 0 {
                eprintln!("NVENC close: {code}");
            }
        }
    }
}
impl Nvenc {
    pub(super) fn open(gpu: &Gpu, format: Format) -> Result<Self> {
        ensure!((format.width, format.height) == (1920, 1080));
        let desc = unsafe { gpu.device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()? };
        ensure!(desc.VendorId == 0x10de);
        let mode = env::var("KEEP_NV")?;
        ensure!(matches!(mode.as_str(), "base" | "g2" | "g1" | "b250" | "b500" | "vbr" | "aq"));
        let path = std::path::PathBuf::from(env::var_os("KEEP_SHIM").unwrap_or_default());
        ensure!(path.is_absolute());
        let shim = Library::load(PCWSTR(HSTRING::from(path.as_os_str()).as_ptr()))?;
        let driver = Library::load(w!("nvEncodeAPI64.dll"))?;
        // Assinaturas x64 de nvenc.c e nvEncodeAPI.h; DLLs vivas até close.
        unsafe {
            use std::mem::transmute;
            let open = transmute::<Ptr, Open>(shim.symbol(s!("open_nv"))?);
            let mut n = Self {
                state: null_mut(),
                close: transmute::<Ptr, Close>(shim.symbol(s!("close_nv"))?),
                rate: transmute::<Ptr, Rate>(shim.symbol(s!("rate_nv"))?),
                frame: transmute::<Ptr, Frame>(shim.symbol(s!("frame_nv"))?),
                _shim: shim,
                _driver: driver,
                gpu: gpu.clone(),
                kbps: format.bitrate_kbps,
                force: Cell::new(false),
                buffer: vec![0; 8 << 20],
            };
            let opts = Options {
                device: gpu.device.as_raw(),
                create: n._driver.symbol(s!("NvEncodeAPICreateInstance"))?,
                fps: format.fps,
                kbps: n.kbps,
                gop: match mode.as_str() {
                    "g2" => 2,
                    "g1" => 1,
                    _ => 4,
                },
                vbv: match mode.as_str() {
                    "b250" => 250,
                    "b500" => 500,
                    _ => 0,
                },
                vbr: (mode == "vbr").into(),
                aq: (mode == "aq").into(),
            };
            probe(
                || {
                    let max = transmute::<Ptr, MaxVersion>(
                        n._driver.symbol(s!("NvEncodeAPIGetMaxSupportedVersion"))?,
                    );
                    let mut v = 0;
                    ensure!(max(&mut v) == 0);
                    eprintln!("max={v:#x} device={:x}", desc.DeviceId);
                    Ok(v)
                },
                || {
                    let code = open(&mut n.state, &opts);
                    ensure!(code == 0, "NVENC open {code}");
                    Ok(())
                },
            )?;
            Ok(n)
        }
    }
    pub(super) fn bitrate_kbps(&self) -> u32 {
        self.kbps
    }
    pub(super) fn set_bitrate(&mut self, kbps: u32) -> Result<()> {
        ensure!((1..=100000).contains(&kbps));
        ensure!(unsafe { (self.rate)(self.state, kbps) } == 0);
        self.kbps = kbps;
        Ok(())
    }
    pub(super) fn force_keyframe(&self) {
        self.force.set(true)
    }
    pub(super) fn encode(
        &mut self,
        texture: &ID3D11Texture2D,
        time: Duration,
    ) -> Result<Vec<Packet>> {
        let mut size = 0;
        unsafe {
            ensure!(texture.GetDevice()? == self.gpu.device);
            let mut d = Default::default();
            texture.GetDesc(&mut d);
            ensure!((d.Width, d.Height, d.Format) == (1920, 1080, DXGI_FORMAT_NV12));
            let code = (self.frame)(
                self.state,
                texture.as_raw(),
                time.as_nanos().try_into()?,
                self.force.replace(false).into(),
                self.buffer.as_mut_ptr(),
                self.buffer.len() as u32,
                &mut size,
            );
            ensure!(code == 0, "NVENC frame {code}");
        }
        let data = self.buffer[..size as usize].to_vec();
        let keyframe = h264::nal_types(&data).any(|t| t == 5);
        Ok(vec![Packet { data, time, keyframe }])
    }
}

#[test]
#[ignore = "requer shim experimental, KEEP_NV=base e GPU NVIDIA"]
fn nvenc_reconfigure() -> Result<()> {
    use windows::Win32::Graphics::Direct3D11::D3D11_USAGE_DEFAULT;
    let gpu = Gpu::new_hardware()?;
    let mut n =
        Nvenc::open(&gpu, Format { width: 1920, height: 1080, fps: 30, bitrate_kbps: 8000 })?;
    let tex = gpu.texture(1920, 1080, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, 0, 0)?;
    let gray = vec![128u8; 1920 * 1080 * 3 / 2];
    unsafe {
        gpu.context.UpdateSubresource(&tex, 0, None, gray.as_ptr().cast(), 1920, 0);
    }
    assert!(n.encode(&tex, Duration::ZERO)?[0].keyframe);
    assert!(!n.encode(&tex, Duration::from_millis(33))?[0].keyframe);
    n.set_bitrate(10000)?;
    assert_eq!(n.bitrate_kbps(), 10000);
    n.force_keyframe();
    assert!(n.encode(&tex, Duration::from_millis(67))?[0].keyframe);
    Ok(())
}

fn probe(load: impl FnOnce() -> Result<u32>, open: impl FnOnce() -> Result<()>) -> Result<()> {
    ensure!(load()? >= 0xd0, "API anterior a 13.0");
    open()
}

#[test]
fn nvenc_probe_unavailable() {
    let mut open_sessions = 0;
    let mut open = || {
        open_sessions += 1;
        Ok(())
    };
    let probe_missing = probe(|| anyhow::bail!("DLL ausente"), &mut open);
    let probe_old_api = probe(|| Ok(0xcf), &mut open);
    assert!(probe_missing.is_err());
    assert!(probe_old_api.is_err());
    assert_eq!(open_sessions, 0);
}
