//! Fontes de imagem: Windows.Graphics.Capture ou um padrão de teste.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use windows::{
    Foundation::{Metadata::ApiInformation, TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Graphics::{
            Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D},
            Dxgi::IDXGIDevice,
            Gdi::HMONITOR,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
    },
    core::{Interface, factory, h},
};

use super::{
    desktop::DesktopCapture,
    gpu::Gpu,
    sources::{Source, SourceId, hwnd},
};
use crate::config::MonitorCapture;

fn verified_item<T>(
    expected: Option<&Source>,
    is_current: impl Fn(&Source) -> bool,
    open: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let check = || -> Result<()> {
        ensure!(
            expected.is_none_or(&is_current),
            "a fonte mudou antes de iniciar a captura; confira a tela ou janela escolhida"
        );
        Ok(())
    };
    check()?;
    let item = open()?;
    check()?;
    Ok(item)
}

/// Um quadro novo. `width` e `height` são a área útil da textura. Converta e descarte
/// logo: enquanto existir, o Windows não pode reaproveitar a imagem.
pub struct Picture {
    pub texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    _frame: Option<FrameGuard>,
}

impl Picture {
    pub(super) fn desktop(texture: ID3D11Texture2D, (width, height): (u32, u32)) -> Self {
        Self { texture, width, height, _frame: None }
    }

    /// Uma imagem preta, para mostrar enquanto a fonte não entrega nenhuma.
    pub fn black(gpu: &Gpu) -> Result<Self> {
        const SIDE: u32 = 64;
        let texture = gpu.bgra_texture(SIDE, SIDE)?;
        let pixels = [0u8; (SIDE * SIDE * 4) as usize];
        unsafe {
            gpu.context.UpdateSubresource(&texture, 0, None, pixels.as_ptr().cast(), SIDE * 4, 0);
        }
        Ok(Self { texture, width: SIDE, height: SIDE, _frame: None })
    }
}

/// Devolve o quadro ao Windows.
struct FrameGuard(Direct3D11CaptureFrame);

impl Drop for FrameGuard {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

pub enum Grabber {
    Screen(Box<ScreenCapture>),
    Desktop(Rc<RefCell<DesktopCapture>>),
    Test(TestPattern),
}

/// Se a captura padrão consegue dispensar a borda amarela. O Windows 10 não consegue.
fn border_can_be_disabled() -> bool {
    static SUPPORTED: LazyLock<bool> = LazyLock::new(|| {
        ApiInformation::IsPropertyPresent(
            h!("Windows.Graphics.Capture.GraphicsCaptureSession"),
            h!("IsBorderRequired"),
        )
        // Sem resposta, fica a captura padrão.
        .unwrap_or(true)
    });
    *SUPPORTED
}

/// O método que o Automático usa para monitores neste computador.
pub fn automatic_method() -> MonitorCapture {
    if border_can_be_disabled() { MonitorCapture::Standard } else { MonitorCapture::Compatibility }
}

/// Se a fonte deve abrir pelo DXGI, e o que fazer quando ele não abre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopPlan {
    No,
    /// Pedido pela pessoa: a falha aparece, sem trocar de método.
    Required(isize),
    /// Escolhido pelo Automático: a falha leva à captura padrão.
    Preferred(isize),
}

fn desktop_plan(
    method: MonitorCapture,
    source: SourceId,
    border_can_be_disabled: bool,
) -> DesktopPlan {
    let SourceId::Monitor(monitor) = source else {
        return DesktopPlan::No;
    };
    match method {
        MonitorCapture::Compatibility => DesktopPlan::Required(monitor),
        MonitorCapture::Auto if !border_can_be_disabled => DesktopPlan::Preferred(monitor),
        MonitorCapture::Auto | MonitorCapture::Standard => DesktopPlan::No,
    }
}

fn open_with_fallback<T>(
    plan: DesktopPlan,
    desktop: impl FnOnce(isize) -> Result<T>,
    standard: impl FnOnce() -> Result<T>,
) -> Result<T> {
    match plan {
        DesktopPlan::No => standard(),
        DesktopPlan::Required(monitor) => desktop(monitor),
        DesktopPlan::Preferred(monitor) => desktop(monitor).or_else(|error| {
            log::warn!("Compatibilidade indisponível; usando a captura padrão: {error:#}");
            standard()
        }),
    }
}

/// O método ao recriar a captura depois de perder o dispositivo. Quem estava em
/// Compatibilidade continua nela: uma falha passageira não pode trazer a borda de volta.
pub(super) fn rebuild_method(configured: MonitorCapture, was_desktop: bool) -> MonitorCapture {
    if was_desktop { MonitorCapture::Compatibility } else { configured }
}

impl Grabber {
    pub fn open(gpu: &Gpu, source: SourceId) -> Result<Self> {
        Self::open_verified(gpu, source, None, MonitorCapture::Standard)
    }

    pub(crate) fn open_verified(
        gpu: &Gpu,
        source: SourceId,
        expected: Option<&Source>,
        method: MonitorCapture,
    ) -> Result<Self> {
        open_with_fallback(
            desktop_plan(method, source, border_can_be_disabled()),
            |monitor| {
                let desktop = DesktopCapture::new(gpu, monitor, expected)?;
                Ok(Self::Desktop(Rc::new(RefCell::new(desktop))))
            },
            || {
                Ok(match source {
                    SourceId::TestPattern => Self::Test(TestPattern::new(gpu)?),
                    other => Self::Screen(Box::new(ScreenCapture::new(gpu, other, expected)?)),
                })
            },
        )
    }

    pub(crate) fn reopen(&self, gpu: &Gpu) -> Result<Self> {
        Ok(match self {
            Self::Screen(screen) => {
                Self::Screen(Box::new(ScreenCapture::from_target(gpu, screen.target.clone())?))
            }
            // DXGI não permite duas duplicações da mesma saída no processo.
            Self::Desktop(desktop) => Self::Desktop(desktop.clone()),
            Self::Test(_) => Self::Test(TestPattern::new(gpu)?),
        })
    }

    pub(super) fn reuse_desktop(
        &self,
        source: SourceId,
        expected: Option<&Source>,
    ) -> Option<Self> {
        let Self::Desktop(desktop) = self else {
            return None;
        };
        desktop.borrow().matches(source, expected).then(|| Self::Desktop(desktop.clone()))
    }

    pub(crate) fn is_closed(&self) -> bool {
        match self {
            Self::Screen(screen) => screen.target.closed.load(Ordering::Acquire),
            Self::Desktop(_) | Self::Test(_) => false,
        }
    }

    pub(crate) fn closed_signal(&self) -> Option<Arc<AtomicBool>> {
        match self {
            Self::Screen(screen) => Some(screen.target.closed.clone()),
            Self::Desktop(_) | Self::Test(_) => None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Screen(screen) => (screen.size.Width as u32, screen.size.Height as u32),
            Self::Desktop(desktop) => desktop.borrow().size(),
            Self::Test(_) => (TestPattern::WIDTH, TestPattern::HEIGHT),
        }
    }

    /// Pede ao Windows menos imagens do que a tela mostra: cada uma custa uma cópia na
    /// placa de vídeo. Só o Windows 11 24H2 ou mais novo atende; nos outros, nada muda.
    pub fn limit_rate(&self, fps: u32) {
        if let Self::Screen(screen) = self {
            let _ = screen.session.SetMinUpdateInterval(update_interval(fps));
        }
    }

    /// `None` enquanto a imagem não muda.
    pub fn picture(&mut self) -> Result<Option<Picture>> {
        match self {
            Self::Screen(screen) => screen.picture(),
            Self::Desktop(desktop) => desktop.borrow_mut().picture(),
            Self::Test(test) => Ok(Some(test.next())),
        }
    }

    pub(super) fn monitor_waiting(&self) -> bool {
        matches!(self, Self::Desktop(desktop) if desktop.borrow().waiting())
    }

    pub(super) fn cached_desktop_picture(&self) -> Option<Picture> {
        match self {
            Self::Desktop(desktop) => desktop.borrow().cached_picture(),
            _ => None,
        }
    }

    pub(super) fn is_desktop(&self) -> bool {
        matches!(self, Self::Desktop(_))
    }
}

/// Um pouco menos que meio quadro do vídeo: há sempre uma imagem recente para cada
/// quadro, mesmo sem a tela e o vídeo andarem no mesmo compasso.
fn update_interval(fps: u32) -> TimeSpan {
    // Em unidades de 100 ns.
    TimeSpan { Duration: 4_500_000 / i64::from(fps.max(1)) }
}

pub struct ScreenCapture {
    target: Rc<CaptureTarget>,
    device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    /// A fonte mudou de tamanho; o reservatório é refeito na próxima leitura.
    resized: bool,
}

struct CaptureTarget {
    item: GraphicsCaptureItem,
    closed: Arc<AtomicBool>,
    subscription: i64,
}

impl Drop for CaptureTarget {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.subscription);
    }
}

impl ScreenCapture {
    fn new(gpu: &Gpu, source: SourceId, expected: Option<&Source>) -> Result<Self> {
        ensure!(
            expected.is_none_or(|expected| expected.id == source),
            "fonte de captura incorreta"
        );
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .context("este Windows não tem captura de tela moderna")?;
        let target = verified_item(expected, Source::is_current, || {
            let item: GraphicsCaptureItem = unsafe {
                match source {
                    SourceId::Monitor(handle) => {
                        interop.CreateForMonitor(HMONITOR(handle as *mut _))
                    }
                    SourceId::Window(handle) => interop.CreateForWindow(hwnd(handle)),
                    SourceId::TestPattern => unreachable!("tratado por Grabber::open"),
                }
            }
            .context("não foi possível capturar essa tela ou janela")?;
            let closed = Arc::new(AtomicBool::new(false));
            let signal = closed.clone();
            let subscription = item.Closed(&TypedEventHandler::new(move |_, _| {
                signal.store(true, Ordering::Release);
                Ok(())
            }))?;
            Ok(Rc::new(CaptureTarget { item, closed, subscription }))
        })?;
        Self::from_target(gpu, target)
    }

    fn from_target(gpu: &Gpu, target: Rc<CaptureTarget>) -> Result<Self> {
        ensure!(!target.closed.load(Ordering::Acquire), "a tela ou janela foi fechada");
        let dxgi: IDXGIDevice = gpu.device.cast()?;
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let size = target.item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&target.item)?;
        // Opcionais: versões antigas do Windows não têm essas opções.
        if let Err(error) = session.SetIsCursorCaptureEnabled(true) {
            log::debug!("a captura padrão não aceitou a opção de cursor: {error}");
        }
        if let Err(error) = session.SetIsBorderRequired(false) {
            log::debug!("a captura padrão não aceitou a opção de borda: {error}");
        }
        session.StartCapture()?;
        Ok(Self { target, device, pool, session, size, resized: false })
    }

    fn picture(&mut self) -> Result<Option<Picture>> {
        if self.resized {
            // Só agora o quadro anterior já foi devolvido. O sinal só é limpo se a recriação
            // deu certo: se falhar, a próxima leitura tenta de novo em vez de ficar para
            // sempre no tamanho antigo.
            self.pool.Recreate(
                &self.device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                self.size,
            )?;
            self.resized = false;
        }
        let mut newest = None;
        // Só o quadro mais novo interessa. Sem quadro, a chamada devolve erro.
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(FrameGuard(frame));
        }
        let Some(frame) = newest else {
            return Ok(None);
        };
        let content = frame.0.ContentSize()?;
        let access: IDirect3DDxgiInterfaceAccess = frame.0.Surface()?.cast()?;
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut description = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut description) };
        if content != self.size && content.Width > 0 && content.Height > 0 {
            self.size = content;
            self.resized = true;
        }
        Ok(Some(Picture {
            texture,
            width: (content.Width.max(1) as u32).min(description.Width),
            height: (content.Height.max(1) as u32).min(description.Height),
            _frame: Some(frame),
        }))
    }
}
impl Drop for ScreenCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
#[test]
fn compatibility_applies_only_to_monitors() {
    use crate::config::MonitorCapture;

    let compatibility = MonitorCapture::Compatibility;
    for border in [false, true] {
        let plan = |method, source| desktop_plan(method, source, border);
        assert_eq!(plan(compatibility, SourceId::Monitor(1)), DesktopPlan::Required(1));
        assert_eq!(plan(compatibility, SourceId::Window(1)), DesktopPlan::No);
        assert_eq!(plan(compatibility, SourceId::TestPattern), DesktopPlan::No);
        assert_eq!(plan(MonitorCapture::Standard, SourceId::Monitor(1)), DesktopPlan::No);
    }
}

#[cfg(test)]
#[test]
fn automatic_uses_compatibility_only_where_the_border_cannot_be_turned_off() {
    let monitor = SourceId::Monitor(1);
    let auto = MonitorCapture::Auto;
    assert_eq!(desktop_plan(auto, monitor, false), DesktopPlan::Preferred(1));
    assert_eq!(desktop_plan(auto, monitor, true), DesktopPlan::No);
    assert_eq!(desktop_plan(auto, SourceId::Window(1), false), DesktopPlan::No);
    assert_eq!(desktop_plan(auto, SourceId::TestPattern, false), DesktopPlan::No);
}

#[cfg(test)]
#[test]
fn only_the_automatic_choice_falls_back_to_the_standard_capture() {
    use anyhow::bail;
    let open = |plan| {
        open_with_fallback(plan, |_| -> Result<&str> { bail!("sem saída") }, || Ok("padrão"))
    };
    assert_eq!(open(DesktopPlan::Preferred(1)).unwrap(), "padrão");
    assert!(open(DesktopPlan::Required(1)).is_err());
    assert_eq!(open(DesktopPlan::No).unwrap(), "padrão");
    let desktop = open_with_fallback(DesktopPlan::Preferred(1), |_| Ok("dxgi"), || Ok("padrão"));
    assert_eq!(desktop.unwrap(), "dxgi");
}

#[cfg(test)]
#[test]
fn a_lost_compatibility_stream_comes_back_in_compatibility() {
    use MonitorCapture::{Auto, Compatibility, Standard};
    assert_eq!(rebuild_method(Auto, true), Compatibility);
    assert_eq!(rebuild_method(Auto, false), Auto);
    assert_eq!(rebuild_method(Standard, false), Standard);
    assert_eq!(rebuild_method(Compatibility, true), Compatibility);
}

#[cfg(test)]
#[test]
fn a_capture_item_for_a_reused_window_handle_is_discarded() {
    let source = Source {
        id: SourceId::Window(42),
        title: "Janela escolhida".to_owned(),
        app: "jogo.exe".to_owned(),
        monitor_device: None,
    };
    let same_window = std::cell::Cell::new(true);
    let opening = verified_item(
        Some(&source),
        |_| same_window.get(),
        || {
            same_window.set(false);
            Ok(())
        },
    );
    assert!(opening.is_err());
}

/// Barras coloridas com um marcador em movimento.
pub struct TestPattern {
    gpu: Gpu,
    texture: ID3D11Texture2D,
    pixels: Vec<u8>,
    frame: u32,
}

impl TestPattern {
    pub const WIDTH: u32 = 1280;
    pub const HEIGHT: u32 = 720;

    fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self {
            gpu: gpu.clone(),
            texture: gpu.bgra_texture(Self::WIDTH, Self::HEIGHT)?,
            pixels: vec![0; (Self::WIDTH * Self::HEIGHT * 4) as usize],
            frame: 0,
        })
    }

    fn next(&mut self) -> Picture {
        const BARS: [[u8; 3]; 6] = [
            [40, 40, 220],
            [40, 200, 40],
            [220, 80, 40],
            [40, 200, 220],
            [200, 60, 200],
            [210, 210, 210],
        ];
        let marker = (self.frame * 8) % Self::WIDTH;
        for (index, pixel) in self.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = index as u32 % Self::WIDTH;
            let color = if x.abs_diff(marker) < 24 {
                [0, 0, 0]
            } else {
                BARS[(x * BARS.len() as u32 / Self::WIDTH) as usize]
            };
            *pixel = [color[0], color[1], color[2], 255];
        }
        self.frame = self.frame.wrapping_add(1);
        unsafe {
            self.gpu.context.UpdateSubresource(
                &self.texture,
                0,
                None,
                self.pixels.as_ptr().cast(),
                Self::WIDTH * 4,
                0,
            );
        }
        Picture {
            texture: self.texture.clone(),
            width: Self::WIDTH,
            height: Self::HEIGHT,
            _frame: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{skip_warning, skipped};

    #[test]
    fn the_picture_shown_while_waiting_is_black() {
        use crate::video::convert::Converter;
        use windows::Win32::Graphics::{
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_USAGE_STAGING,
            },
            Dxgi::Common::DXGI_FORMAT_NV12,
        };

        const WIDTH: u32 = 640;
        const HEIGHT: u32 = 360;
        // Alguns servidores sem placa não oferecem dispositivo ou processamento de vídeo:
        // lá não há o que conferir.
        const NAME: &str = "the_picture_shown_while_waiting_is_black";
        let gpu = match Gpu::new() {
            Ok(gpu) => gpu,
            Err(error) => return skipped(NAME, format!("sem dispositivo de vídeo: {error:#}")),
        };
        let mut converter = match Converter::new(&gpu, WIDTH, HEIGHT, false) {
            Ok(converter) => converter,
            Err(error) => return skipped(NAME, format!("sem conversor de vídeo: {error:#}")),
        };
        let image = match converter.convert(&Picture::black(&gpu).unwrap()) {
            Ok(image) => image,
            Err(error) => return skipped(NAME, format!("a conversão falhou: {error:#}")),
        };
        let staging = gpu
            .texture(
                WIDTH,
                HEIGHT,
                DXGI_FORMAT_NV12,
                D3D11_USAGE_STAGING,
                0,
                D3D11_CPU_ACCESS_READ.0 as u32,
            )
            .unwrap();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let (mut brightest, mut tint) = (0, 0);
        unsafe {
            gpu.context.CopyResource(&staging, &image);
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            let pitch = mapped.RowPitch as usize;
            let data = mapped.pData.cast::<u8>();
            for row in 0..HEIGHT as usize {
                let line = std::slice::from_raw_parts(data.add(row * pitch), WIDTH as usize);
                brightest = brightest.max(*line.iter().max().unwrap());
            }
            // Depois do brilho vêm as cores, com metade das linhas.
            for row in HEIGHT as usize..HEIGHT as usize * 3 / 2 {
                let line = std::slice::from_raw_parts(data.add(row * pitch), WIDTH as usize);
                tint = tint.max(line.iter().map(|value| value.abs_diff(128)).max().unwrap());
            }
            gpu.context.Unmap(&staging, 0);
        }
        // Na faixa de TV, preto é 16, sem cor (128).
        assert!(brightest <= 20, "brilho {brightest}");
        assert!(tint <= 3, "cor {tint}");
    }

    #[test]
    fn a_skipped_test_warning_fits_in_one_line() {
        assert_eq!(
            skip_warning("tela_preta", "100% sem placa\r\nde vídeo"),
            "::warning title=Teste pulado::tela_preta: 100%25 sem placa  de vídeo"
        );
    }

    #[test]
    fn asks_for_at_least_two_pictures_per_video_frame() {
        for (fps, frame) in [(30, 333_333), (60, 166_666)] {
            let interval = update_interval(fps).Duration;
            assert!(interval * 2 < frame && interval * 3 > frame, "{fps} fps: {interval}");
        }
    }
}
