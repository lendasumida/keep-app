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
            Direct3D11::{D3D11_BOX, D3D11_TEXTURE2D_DESC, ID3D11Texture2D},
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

/// A validação da bancada consulta exclusivamente o filho já criado.
#[cfg(test)]
pub(crate) trait ReservedWindow: Send + Sync {
    fn permits(&self, source: SourceId) -> bool;
    fn picture(&self, gpu: &Gpu, picture: &Picture, ticks_100ns: i64) -> Result<()>;
}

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
    #[cfg(test)]
    pub(super) fn capture_ticks(&self) -> Result<i64> {
        Ok(self._frame.as_ref().context("quadro sem origem WGC")?.0.SystemRelativeTime()?.duration)
    }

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
    #[cfg(test)]
    Fhd(FhdPattern),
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
    #[cfg(test)]
    pub(super) fn open_reserved(
        gpu: &Gpu,
        source: SourceId,
        guard: Arc<dyn ReservedWindow>,
    ) -> Result<Self> {
        ensure!(matches!(source, SourceId::Window(_)) && guard.permits(source));
        // Sem Source::is_current, que listaria títulos de outras janelas.
        Ok(Self::Screen(Box::new(ScreenCapture::new(gpu, source, None, Some(guard))?)))
    }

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
                    #[cfg(test)]
                    SourceId::FhdPattern => Self::Fhd(FhdPattern::new(gpu)?),
                    other => Self::Screen(Box::new(ScreenCapture::new(
                        gpu,
                        other,
                        expected,
                        #[cfg(test)]
                        None,
                    )?)),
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
            #[cfg(not(test))]
            Self::Test(_) => Self::Test(TestPattern::new(gpu)?),
            #[cfg(test)]
            Self::Test(test) => {
                let broken = test.broken.map(|(shows, _)| (shows, 0));
                Self::Test(TestPattern { paused: test.paused, broken, ..TestPattern::new(gpu)? })
            }
            #[cfg(test)]
            Self::Fhd(_) => Self::Fhd(FhdPattern::new(gpu)?),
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
            #[cfg(test)]
            Self::Fhd(_) => false,
        }
    }

    pub(crate) fn closed_signal(&self) -> Option<Arc<AtomicBool>> {
        match self {
            Self::Screen(screen) => Some(screen.target.closed.clone()),
            Self::Desktop(_) | Self::Test(_) => None,
            #[cfg(test)]
            Self::Fhd(_) => None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Screen(screen) => (screen.size.Width as u32, screen.size.Height as u32),
            Self::Desktop(desktop) => desktop.borrow().size(),
            Self::Test(_) => (TestPattern::WIDTH, TestPattern::HEIGHT),
            #[cfg(test)]
            Self::Fhd(_) => (FhdPattern::WIDTH, FhdPattern::HEIGHT),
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
            #[cfg(test)]
            Self::Test(test) if test.paused => Ok(None),
            #[cfg(test)]
            Self::Test(test) if test.broken.is_some() => {
                let (shows, reads) = test.broken.as_mut().expect("conferido acima");
                *reads += 1;
                anyhow::ensure!(*reads == 1, "a captura falhou de propósito");
                Ok(shows.then(|| test.next()))
            }
            #[cfg(test)]
            Self::Fhd(test) => Ok(Some(test.next())),
            Self::Test(test) => Ok(Some(test.next())),
        }
    }

    #[cfg(test)]
    pub(super) fn last_fhd_flash(&self) -> Option<u32> {
        let Self::Fhd(test) = self else { return None };
        let seq = test.sequence.wrapping_sub(1);
        seq.is_multiple_of(60).then_some(seq)
    }

    #[cfg(test)]
    pub(super) fn synthetic_input(
        &self,
        picture: &Picture,
    ) -> Result<Option<(SourceId, u32, u32)>> {
        let source = match self {
            Self::Fhd(_) => SourceId::FhdPattern,
            Self::Test(_) => SourceId::TestPattern,
            _ => return Ok(None),
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { picture.texture.GetDesc(&mut desc) };
        let size = (desc.Width, desc.Height);
        ensure!(
            size == self.size() && size == (picture.width, picture.height),
            "textura sintética divergente antes da conversão"
        );
        Ok(Some((source, desc.Width, desc.Height)))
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
    TimeSpan { duration: 4_500_000 / i64::from(fps.max(1)) }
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
    #[cfg(test)]
    reserved: Option<(SourceId, Arc<dyn ReservedWindow>)>,
}

impl Drop for CaptureTarget {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.subscription);
    }
}

impl ScreenCapture {
    fn new(
        gpu: &Gpu,
        source: SourceId,
        expected: Option<&Source>,
        #[cfg(test)] reserved: Option<Arc<dyn ReservedWindow>>,
    ) -> Result<Self> {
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
                    #[cfg(test)]
                    SourceId::FhdPattern => unreachable!("tratado por Grabber::open"),
                }
            }
            .context("não foi possível capturar essa tela ou janela")?;
            let closed = Arc::new(AtomicBool::new(false));
            let signal = closed.clone();
            let subscription = item.Closed(&TypedEventHandler::new(move |_, _| {
                signal.store(true, Ordering::Release);
                Ok(())
            }))?;
            Ok(Rc::new(CaptureTarget {
                item,
                closed,
                subscription,
                #[cfg(test)]
                reserved: reserved.map(|guard| (source, guard)),
            }))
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
        let cursor = true;
        #[cfg(test)]
        let cursor = cursor && target.reserved.is_none();
        if let Err(error) = session.SetIsCursorCaptureEnabled(cursor) {
            #[cfg(test)]
            if !cursor {
                return Err(error.into());
            }
            log::debug!("a captura padrão não aceitou a opção de cursor: {error}");
        }
        if let Err(error) = session.SetIsBorderRequired(false) {
            log::debug!("a captura padrão não aceitou a opção de borda: {error}");
        }
        #[cfg(test)]
        if let Some((source, guard)) = &target.reserved {
            ensure!(guard.permits(*source) && !session.IsCursorCaptureEnabled()?);
            ensure!(size.Width == 1920 && size.Height == 1080);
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
        owner: Some((1, 1)),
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

#[cfg(test)]
#[test]
fn a_recovered_window_with_a_new_title_is_still_the_expected_one() {
    let expected = Source {
        id: SourceId::Window(42),
        title: "Jogo".to_owned(),
        app: "jogo.exe".to_owned(),
        monitor_device: None,
        owner: Some((1, 1)),
    };
    let listed = [Source { title: "Jogo - fase 2".to_owned(), ..expected.clone() }];
    let reopened = verified_item(
        Some(&expected),
        |expected| listed.iter().any(|source| expected.matches_capture(source)),
        || Ok(()),
    );
    assert!(reopened.is_ok(), "{reopened:?}");
}

/// Barras coloridas com um marcador em movimento.
pub struct TestPattern {
    gpu: Gpu,
    texture: ID3D11Texture2D,
    palette: ID3D11Texture2D,
    marker: Option<u32>,
    #[cfg(test)]
    pub(super) paused: bool,
    /// Uma fonte com defeito: se a primeira leitura traz imagem, e quantas já houve. As
    /// seguintes falham.
    #[cfg(test)]
    pub(super) broken: Option<(bool, u32)>,
}

impl TestPattern {
    pub const WIDTH: u32 = 1280;
    pub const HEIGHT: u32 = 720;

    fn new(gpu: &Gpu) -> Result<Self> {
        const BARS: [[u8; 4]; 6] = [
            [40, 40, 220, 255],
            [40, 200, 40, 255],
            [220, 80, 40, 255],
            [40, 200, 220, 255],
            [200, 60, 200, 255],
            [210, 210, 210, 255],
        ];
        // As barras e uma faixa preta à direita ficam na GPU. Enviar o padrão
        // inteiro a cada quadro custaria quase 2 GB/s em 4K a 60 fps.
        let width = Self::WIDTH + 48;
        let palette = gpu.bgra_texture(width, Self::HEIGHT)?;
        let mut pixels = vec![[0, 0, 0, 255]; (width * Self::HEIGHT) as usize];
        let (row, rest) = pixels.split_at_mut(width as usize);
        for (x, pixel) in row[..Self::WIDTH as usize].iter_mut().enumerate() {
            *pixel = BARS[x * BARS.len() / Self::WIDTH as usize];
        }
        for line in rest.chunks_exact_mut(row.len()) {
            line.copy_from_slice(row);
        }
        unsafe {
            gpu.context.UpdateSubresource(&palette, 0, None, pixels.as_ptr().cast(), width * 4, 0);
        }
        let pattern = Self {
            gpu: gpu.clone(),
            texture: gpu.bgra_texture(Self::WIDTH, Self::HEIGHT)?,
            palette,
            marker: None,
            #[cfg(test)]
            paused: false,
            #[cfg(test)]
            broken: None,
        };
        pattern.copy_strip(0, 0, Self::WIDTH);
        Ok(pattern)
    }

    fn copy_strip(&self, dest: u32, left: u32, width: u32) {
        let area = D3D11_BOX {
            left,
            top: 0,
            front: 0,
            right: left + width,
            bottom: Self::HEIGHT,
            back: 1,
        };
        unsafe {
            self.gpu.context.CopySubresourceRegion(
                &self.texture,
                0,
                dest,
                0,
                0,
                &self.palette,
                0,
                Some(&area),
            );
        }
    }

    fn next(&mut self) -> Picture {
        // O marcador cobre os pixels a uma distância estritamente menor que 24.
        let strip = |x: u32| x.saturating_sub(23)..(x + 24).min(Self::WIDTH);
        let x = if let Some(last) = self.marker {
            let old = strip(last);
            self.copy_strip(old.start, old.start, old.end - old.start);
            (last + 8) % Self::WIDTH
        } else {
            0
        };
        let new = strip(x);
        self.copy_strip(new.start, Self::WIDTH, new.end - new.start);
        self.marker = Some(x);
        Picture {
            texture: self.texture.clone(),
            width: Self::WIDTH,
            height: Self::HEIGHT,
            _frame: None,
        }
    }
}

/// Cena da bancada. O topo identifica o quadro mesmo depois da compressão;
/// as últimas 64 linhas exercitam detalhe de um pixel sem ampliação.
#[cfg(test)]
pub struct FhdPattern {
    gpu: Gpu,
    texture: ID3D11Texture2D,
    pixels: Vec<u32>,
    sequence: u32,
    flash_frames: u32,
}

#[cfg(test)]
impl FhdPattern {
    const WIDTH: u32 = 1920;
    const HEIGHT: u32 = 1080;
    const BLACK: u32 = 0xff000000;
    const WHITE: u32 = 0xffffffff;

    fn new(gpu: &Gpu) -> Result<Self> {
        let mut pixels = vec![Self::BLACK; (Self::WIDTH * Self::HEIGHT) as usize];
        let detail = &mut pixels[((Self::HEIGHT - 64) * Self::WIDTH) as usize..];
        for pair in detail.as_chunks_mut::<2>().0 {
            pair[1] = Self::WHITE;
        }
        Ok(Self {
            gpu: gpu.clone(),
            texture: gpu.bgra_texture(Self::WIDTH, Self::HEIGHT)?,
            pixels,
            sequence: 0,
            flash_frames: if std::env::var("KEEP_FHD_MODE").as_deref() == Ok("dual") {
                6
            } else {
                1
            },
        })
    }

    fn next(&mut self) -> Picture {
        let seq = self.sequence;
        let width = Self::WIDTH as usize;
        // Flash 64×64 a cada 60 quadros e 32 bits em blocos de 32 px, LSB primeiro.
        let mut header = [Self::BLACK; Self::WIDTH as usize];
        if seq % 60 < self.flash_frames {
            header[..64].fill(Self::WHITE);
        }
        for bit in 0..32 {
            if seq & (1 << bit) != 0 {
                header[64 + bit * 32..96 + bit * 32].fill(Self::WHITE);
            }
        }
        let mut motion = [Self::BLACK; Self::WIDTH as usize];
        let marker = seq as usize * 8 % width;
        for (x, pixel) in motion.iter_mut().enumerate() {
            let distance = (x + width - marker) % width;
            *pixel = match distance {
                0..48 => Self::WHITE,
                _ if distance % 128 < 64 => 0xff184470,
                _ => 0xffba7000,
            };
        }
        for (y, row) in
            self.pixels.chunks_exact_mut(width).take(Self::HEIGHT as usize - 64).enumerate()
        {
            row.copy_from_slice(if y < 64 { &header } else { &motion });
        }
        self.sequence = seq.wrapping_add(1);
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
    fn test_pattern_restores_the_bars_across_edges_and_wrap() -> Result<()> {
        use windows::Win32::Graphics::{
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_USAGE_STAGING,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        };
        let gpu = Gpu::new()?;
        let mut source = TestPattern::new(&gpu)?;
        let (w, h) = (TestPattern::WIDTH, TestPattern::HEIGHT);
        let staging = gpu.texture(
            w,
            h,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_READ.0 as u32,
        )?;
        for frame in 0..=w / 8 {
            let picture = source.next();
            let marker = frame * 8 % w;
            if !matches!(marker, 0 | 8 | 24 | 216 | 248) && marker < w - 24 {
                continue;
            }
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            let row = unsafe {
                gpu.context.CopyResource(&staging, &picture.texture);
                gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                let last =
                    mapped.pData.cast::<u8>().add((h - 1) as usize * mapped.RowPitch as usize);
                let row = std::slice::from_raw_parts(last.cast::<[u8; 4]>(), w as usize).to_vec();
                gpu.context.Unmap(&staging, 0);
                row
            };
            for (x, pixel) in row.into_iter().enumerate() {
                let x = x as u32;
                let blue = if x.abs_diff(marker) < 24 {
                    0
                } else {
                    [40, 40, 220, 40, 200, 210][(x * 6 / w) as usize]
                };
                assert_eq!((pixel[0], pixel[3]), (blue, 255), "quadro {frame}, x={x}");
            }
        }
        Ok(())
    }

    #[test]
    fn fhd_native_source() -> Result<()> {
        use windows::Win32::Graphics::{
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_USAGE_STAGING,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        };
        let gpu = Gpu::new()?;
        let mut source = Grabber::open(&gpu, SourceId::FhdPattern)?;
        let staging = gpu.texture(
            1920,
            1080,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_READ.0 as u32,
        )?;
        let sample = |source: &mut Grabber| -> Result<_> {
            let picture = source.picture()?.unwrap();
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                picture.texture.GetDesc(&mut desc);
                assert_eq!((desc.Width, desc.Height), (1920, 1080));
                assert_eq!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
                assert_eq!((picture.width, picture.height), source.size());
                assert_eq!(source.size(), (1920, 1080));
                gpu.context.CopyResource(&staging, &picture.texture);
                gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                let pixel = |x: usize, y: usize| {
                    *mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize + 4 * x)
                };
                let values = [
                    pixel(16, 16),
                    pixel(80, 16),
                    pixel(112, 16),
                    pixel(4, 500),
                    pixel(1918, 1079),
                    pixel(1919, 1079),
                ];
                gpu.context.Unmap(&staging, 0);
                Ok(values)
            }
        };
        // Flash, dois bits da sequência, barra móvel e detalhe de um pixel.
        assert_eq!(sample(&mut source)?, [255, 0, 0, 255, 0, 255]);
        assert_eq!(sample(&mut source)?, [0, 255, 0, 0, 0, 255]);
        assert_eq!(sample(&mut source)?, [0, 0, 255, 0, 0, 255]);
        assert_eq!(sample(&mut source.reopen(&gpu)?)?, [255, 0, 0, 255, 0, 255]);
        let mut control = Grabber::open(&gpu, SourceId::TestPattern)?;
        let original = control.picture()?.unwrap();
        assert_eq!((original.width, original.height), (1280, 720));
        assert_eq!(control.synthetic_input(&original)?, Some((SourceId::TestPattern, 1280, 720)));
        assert!(source.synthetic_input(&original).is_err());
        Ok(())
    }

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
            let interval = update_interval(fps).duration;
            assert!(interval * 2 < frame && interval * 3 > frame, "{fps} fps: {interval}");
        }
    }
}
