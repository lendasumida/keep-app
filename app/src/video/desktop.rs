//! Captura exclusiva de monitor pelo DXGI Desktop Duplication.

use std::{
    fmt,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{
        Foundation::E_ACCESSDENIED,
        Graphics::{
            Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D},
            Dxgi::{
                Common::{
                    DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
                    DXGI_MODE_ROTATION_ROTATE270,
                },
                DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED,
                DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_SESSION_DISCONNECTED,
                DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIDevice, IDXGIOutput1,
                IDXGIOutputDuplication, IDXGIResource,
            },
        },
    },
    core::{Error, Interface},
};

use super::{
    capture::Picture,
    desktop_composite::{Compositor, DesktopImage},
    desktop_cursor::DesktopCursor,
    gpu::Gpu,
    sources::{self, Source, SourceId},
};

const RETRY_DELAY: Duration = Duration::from_millis(500);
const RECOVERY_FRAME_WAIT: Duration = Duration::from_secs(2);
const RECOVERY_ATTEMPTS: u8 = 3;
const FIRST_FRAME_WAIT_MS: u32 = 250;
const OPEN_ERROR: &str =
    "não foi possível capturar este monitor em Compatibilidade; escolha Padrão nas Configurações";

pub(super) fn device_lost(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Error>().is_some_and(|error| {
        matches!(
            error.code(),
            DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DEVICE_HUNG
        )
    })
}

fn capture_transition(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Error>().is_some_and(|error| {
        matches!(
            error.code(),
            DXGI_ERROR_ACCESS_LOST | DXGI_ERROR_SESSION_DISCONNECTED | E_ACCESSDENIED
        )
    })
}

#[derive(Debug)]
pub(super) struct MonitorRecoveryExhausted;

impl fmt::Display for MonitorRecoveryExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a captura do monitor não retomou em Compatibilidade; escolha Padrão nas Configurações",
        )
    }
}

impl std::error::Error for MonitorRecoveryExhausted {}

struct Output {
    duplication: IDXGIOutputDuplication,
    rotation: DXGI_MODE_ROTATION,
    size: (u32, u32),
}

impl Output {
    fn open(gpu: &Gpu, monitor: isize) -> Result<Self> {
        let adapter = unsafe { gpu.device.cast::<IDXGIDevice>()?.GetAdapter()? };
        for index in 0.. {
            let output = match unsafe { adapter.EnumOutputs(index) } {
                Ok(output) => output,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error.into()),
            };
            let description = unsafe { output.GetDesc()? };
            if description.Monitor.0 as isize != monitor || !description.AttachedToDesktop.as_bool()
            {
                continue;
            }
            let rect = description.DesktopCoordinates;
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            ensure!(width > 0 && height > 0, "o monitor está sem uma área de captura");
            let output = output.cast::<IDXGIOutput1>()?;
            let duplication = unsafe { output.DuplicateOutput(&gpu.device)? };
            let rotation = unsafe { duplication.GetDesc() }.Rotation;
            return Ok(Self { duplication, rotation, size: (width as u32, height as u32) });
        }
        bail!("o monitor não é uma saída da placa de vídeo usada pelo Keep")
    }
}

struct DeskFrame {
    duplication: IDXGIOutputDuplication,
    resource: Option<IDXGIResource>,
    info: DXGI_OUTDUPL_FRAME_INFO,
    released: bool,
}

impl DeskFrame {
    fn acquire(duplication: &IDXGIOutputDuplication, wait_ms: u32) -> windows::core::Result<Self> {
        let mut resource = None;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        unsafe { duplication.AcquireNextFrame(wait_ms, &mut info, &mut resource)? };
        Ok(Self { duplication: duplication.clone(), resource, info, released: false })
    }

    fn release(&mut self) -> windows::core::Result<()> {
        if std::mem::replace(&mut self.released, true) {
            return Ok(());
        }
        drop(self.resource.take());
        unsafe { self.duplication.ReleaseFrame() }
    }
}

impl Drop for DeskFrame {
    fn drop(&mut self) {
        if let Err(error) = self.release() {
            log::warn!("falha ao liberar o quadro DXGI no descarte: {error}");
        }
    }
}

pub struct DesktopCapture {
    gpu: Gpu,
    monitor: Source,
    acquired: Option<DeskFrame>,
    output: Option<Output>,
    size: (u32, u32),
    desktop: Option<DesktopImage>,
    compositor: Option<Compositor>,
    cursor: DesktopCursor,
    /// Próxima abertura ou, com uma nova sessão aberta, prazo para seu primeiro quadro.
    retry_at: Instant,
    /// Limita falhas inesperadas até a nova duplicação entregar um quadro de verdade.
    recovery_attempts: Option<u8>,
    latest: Option<Picture>,
}

impl DesktopCapture {
    pub(super) fn new(gpu: &Gpu, monitor: isize, expected: Option<&Source>) -> Result<Self> {
        let id = SourceId::Monitor(monitor);
        let target = match expected {
            Some(expected) => expected.clone(),
            None => sources::monitors()
                .into_iter()
                .find(|source| source.id == id)
                .context("o monitor escolhido não está mais disponível")?,
        };
        ensure!(
            target.id == id && target.has_same_monitor_identity(&sources::monitors()),
            "não foi possível confirmar a identidade do monitor; confira a tela ou escolha Padrão nas Configurações"
        );
        let output = Output::open(gpu, monitor).context(OPEN_ERROR)?;
        let first =
            DeskFrame::acquire(&output.duplication, FIRST_FRAME_WAIT_MS).context(OPEN_ERROR)?;
        let rotation = output.rotation;
        let mut capture = Self {
            gpu: gpu.clone(),
            monitor: target,
            acquired: None,
            size: output.size,
            output: Some(output),
            desktop: None,
            compositor: None,
            cursor: DesktopCursor::default(),
            retry_at: Instant::now(),
            recovery_attempts: None,
            latest: None,
        };
        capture.latest = Some(capture.compose(&first, rotation).context(OPEN_ERROR)?);
        capture.acquired = Some(first);
        ensure!(
            capture.monitor.has_same_monitor_identity(&sources::monitors()),
            "o monitor mudou; confira a tela escolhida"
        );
        log::info!("captura de monitor iniciada em Compatibilidade (DXGI)");
        Ok(capture)
    }

    pub(super) fn size(&self) -> (u32, u32) {
        self.size
    }

    pub(super) fn waiting(&self) -> bool {
        self.desktop.is_none()
    }

    pub(super) fn matches(&self, id: SourceId, expected: Option<&Source>) -> bool {
        self.monitor.id == id
            && expected.is_none_or(|expected| self.monitor.matches_capture(expected))
            && self.monitor.has_same_monitor_identity(&sources::monitors())
    }

    pub(super) fn cached_picture(&self) -> Option<Picture> {
        let picture = self.latest.as_ref()?;
        Some(Picture::desktop(picture.texture.clone(), (picture.width, picture.height)))
    }

    pub(super) fn picture(&mut self) -> Result<Option<Picture>> {
        if self.output.is_none() {
            self.retry()?;
        }
        // Segura o quadro até a próxima leitura para evitar cópias extras no Windows.
        if let Some(mut frame) = self.acquired.take()
            && let Err(error) = frame.release()
        {
            return self.interrupt(
                anyhow::Error::from(error).context("não foi possível liberar o quadro do monitor"),
            );
        }
        let Some(output) = &self.output else {
            return Ok(None);
        };
        let rotation = output.rotation;
        let frame = match DeskFrame::acquire(&output.duplication, 0) {
            Ok(frame) => frame,
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                if self.recovery_attempts.is_some() && Instant::now() >= self.retry_at {
                    return self.interrupt(
                        anyhow::Error::from(error).context("a nova captura não entregou imagem"),
                    );
                }
                return Ok(None);
            }
            Err(error) => {
                return self.interrupt(
                    anyhow::Error::from(error).context("não foi possível ler a imagem do monitor"),
                );
            }
        };
        let first_after_reopen = self.waiting();
        let picture = self.compose(&frame, rotation);
        self.acquired = Some(frame);
        self.accept_picture(picture, first_after_reopen)
    }

    fn accept_picture(
        &mut self,
        picture: Result<Picture>,
        first_after_reopen: bool,
    ) -> Result<Option<Picture>> {
        let picture = match picture {
            Err(error) if first_after_reopen => {
                return self.interrupt(error.context(
                    "não foi possível preparar a primeira imagem após reabrir o monitor",
                ));
            }
            result => result?,
        };
        if self.recovery_attempts.take().is_some() {
            log::info!("o monitor voltou a entregar quadros");
        }
        Ok(Some(self.cache_picture(picture)))
    }

    fn interrupt(&mut self, error: anyhow::Error) -> Result<Option<Picture>> {
        if device_lost(&error) {
            return Err(error);
        }
        log::warn!("a duplicação do monitor foi interrompida: {error:#}");
        // Trocas normais de modo e bloqueio podem demorar até o monitor voltar.
        if capture_transition(&error) {
            self.recovery_attempts = None;
        } else {
            self.recovery_attempts.get_or_insert(RECOVERY_ATTEMPTS);
        }
        self.acquired = None;
        self.output = None;
        self.desktop = None;
        self.compositor = None;
        self.cursor = DesktopCursor::default();
        self.retry_at = Instant::now() + RETRY_DELAY;
        // Durante a espera a imagem anterior não continua sendo enviada.
        self.latest = None;
        let black = Picture::black(&self.gpu)?;
        Ok(Some(self.cache_picture(black)))
    }

    fn cache_picture(&mut self, picture: Picture) -> Picture {
        let current = Picture::desktop(picture.texture.clone(), (picture.width, picture.height));
        self.latest = Some(picture);
        current
    }

    fn retry(&mut self) -> Result<()> {
        if Instant::now() < self.retry_at {
            return Ok(());
        }
        self.retry_at = Instant::now() + RETRY_DELAY;
        unsafe { self.gpu.device.GetDeviceRemovedReason()? };
        if self.recovery_attempts == Some(0) {
            return Err(MonitorRecoveryExhausted.into());
        }
        // Depois de uma troca de modo, o handle sozinho não prova que é o monitor original.
        if !self.monitor.has_same_monitor_identity(&sources::monitors()) {
            return Ok(());
        }
        let SourceId::Monitor(monitor) = self.monitor.id else {
            unreachable!("validado ao abrir");
        };
        let output = match Output::open(&self.gpu, monitor) {
            Ok(output) if self.monitor.has_same_monitor_identity(&sources::monitors()) => {
                Some(output)
            }
            Ok(_) => return Ok(()),
            Err(error) if device_lost(&error) => return Err(error),
            Err(error) if capture_transition(&error) => return Ok(()),
            Err(error) => {
                if self.recovery_attempts.is_some() {
                    log::warn!("não foi possível reabrir a duplicação do monitor: {error:#}");
                }
                None
            }
        };
        if let Some(attempts) = &mut self.recovery_attempts {
            *attempts -= 1;
        }
        if let Some(output) = output {
            self.size = output.size;
            self.output = Some(output);
            if self.recovery_attempts.is_some() {
                self.retry_at = Instant::now() + RECOVERY_FRAME_WAIT;
            }
            log::info!("a duplicação do monitor foi reaberta");
        }
        Ok(())
    }

    fn compose(&mut self, frame: &DeskFrame, rotation: DXGI_MODE_ROTATION) -> Result<Picture> {
        let source: ID3D11Texture2D =
            frame.resource.as_ref().context("quadro DXGI vazio")?.cast()?;
        let mut description = D3D11_TEXTURE2D_DESC::default();
        unsafe { source.GetDesc(&mut description) };
        let input = (description.Width, description.Height);
        let size = match rotation {
            DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270 => (input.1, input.0),
            _ => input,
        };

        let initialize = self.desktop.as_ref().is_none_or(|image| image.size != input);
        if initialize {
            self.desktop = Some(DesktopImage::new(&self.gpu, input)?);
        }
        let desktop = self.desktop.as_ref().expect("a textura foi criada acima");
        if initialize || frame.info.LastPresentTime != 0 {
            unsafe { self.gpu.context.CopyResource(&desktop.texture, &source) };
        }
        self.cursor.update(&self.gpu, &frame.duplication, &frame.info);
        let pointer = self.cursor.image();
        let rotated = matches!(
            rotation,
            DXGI_MODE_ROTATION_ROTATE90
                | DXGI_MODE_ROTATION_ROTATE180
                | DXGI_MODE_ROTATION_ROTATE270
        );
        let texture = if pointer.is_some() || rotated {
            if self.compositor.is_none() || self.size != size {
                self.compositor = Some(Compositor::new(&self.gpu, size)?);
            }
            self.compositor
                .as_ref()
                .expect("a composição foi criada acima")
                .draw(&self.gpu, desktop, rotation, pointer)
        } else {
            if self.size != size {
                self.compositor = None;
            }
            desktop.texture.clone()
        };
        self.size = size;
        Ok(Picture::desktop(texture, size))
    }
}

#[cfg(test)]
pub(super) fn monitor_test_guard() -> std::sync::MutexGuard<'static, ()> {
    // O DXGI só permite uma duplicação da mesma saída por processo.
    static MONITOR_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
    MONITOR_TEST.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    #[ignore = "precisa de um monitor local; não grava nem envia a imagem"]
    fn invalid_call_reopens_the_same_monitor_duplication() {
        let _monitor = monitor_test_guard();
        let gpu = Gpu::new().unwrap();
        let monitor = sources::monitors().into_iter().next().unwrap();
        let SourceId::Monitor(id) = monitor.id else { unreachable!() };
        let mut desktop = DesktopCapture::new(&gpu, id, Some(&monitor)).unwrap();

        // Mantém um quadro adquirido para o próprio DXGI recusar a próxima aquisição.
        let held_frame = desktop.acquired.take().unwrap();
        let interrupted = desktop.picture();
        drop(held_frame);
        let black = interrupted.expect("a captura deve se recuperar de DXGI_ERROR_INVALID_CALL");
        assert!(black.is_some());
        assert!(desktop.waiting());
        assert!(desktop.output.is_none(), "a sessão antiga precisa ser descartada");
        assert_eq!(desktop.recovery_attempts, Some(RECOVERY_ATTEMPTS));

        desktop.retry_at = Instant::now();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(picture) = desktop.picture().unwrap() {
                assert_eq!((picture.width, picture.height), desktop.size());
                assert!(!desktop.waiting());
                assert!(desktop.matches(monitor.id, Some(&monitor)));
                break;
            }
            assert!(Instant::now() < deadline, "a sessão não voltou a entregar quadros");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn lost_devices_are_distinguished_from_temporary_capture_errors() {
        let removed = anyhow::Error::from(Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED))
            .context("falha de duplicação");
        assert!(device_lost(&removed));
        let unavailable = anyhow::Error::from(Error::from_hresult(DXGI_ERROR_ACCESS_LOST));
        assert!(!device_lost(&unavailable));
    }

    #[test]
    fn a_rebuilt_stage_can_use_the_cached_frame_when_no_new_frame_arrives() {
        let gpu = Gpu::new().unwrap();
        let picture = Picture::black(&gpu).unwrap();
        let texture = picture.texture.clone();
        let mut desktop = waiting_desktop(gpu);
        desktop.latest = Some(picture);
        assert!(desktop.picture().unwrap().is_none());
        let replayed = desktop.cached_picture().unwrap();
        assert_eq!(replayed.texture, texture);
        assert_eq!((replayed.width, replayed.height), (64, 64));
        assert!(desktop.picture().unwrap().is_none());
    }

    #[test]
    fn exhausted_recovery_returns_a_capture_error_before_reopening() {
        let mut desktop = waiting_desktop(Gpu::new().unwrap());
        desktop.recovery_attempts = Some(0);
        desktop.retry_at = Instant::now();
        let error = desktop.picture().err().expect("a captura esgotada precisa parar");
        assert!(error.is::<MonitorRecoveryExhausted>());
        assert!(desktop.output.is_none());
    }

    #[test]
    fn a_normal_transition_does_not_exhaust_an_invalid_session_recovery() {
        let mut desktop = waiting_desktop(Gpu::new().unwrap());
        desktop.recovery_attempts = Some(0);
        desktop.interrupt(Error::from_hresult(DXGI_ERROR_ACCESS_LOST).into()).unwrap();
        assert_eq!(desktop.recovery_attempts, None);
        desktop.retry_at = Instant::now();
        assert!(desktop.picture().unwrap().is_none());
    }

    #[test]
    fn a_failed_first_picture_is_retried_in_capture() {
        let mut desktop = waiting_desktop(Gpu::new().unwrap());
        desktop.recovery_attempts = Some(2);
        let picture = desktop
            .accept_picture(Err(anyhow::anyhow!("primeiro quadro inválido")), true)
            .unwrap()
            .unwrap();
        assert_eq!((picture.width, picture.height), (64, 64));
        assert_eq!(desktop.recovery_attempts, Some(2));
        assert!(desktop.waiting());
    }

    fn waiting_desktop(gpu: Gpu) -> DesktopCapture {
        DesktopCapture {
            gpu,
            monitor: Source {
                id: SourceId::Monitor(1),
                title: "Monitor escolhido".to_owned(),
                app: String::new(),
                monitor_device: None,
                owner: None,
            },
            acquired: None,
            output: None,
            size: (1920, 1080),
            desktop: None,
            compositor: None,
            cursor: DesktopCursor::default(),
            retry_at: Instant::now() + Duration::from_secs(60),
            recovery_attempts: None,
            latest: None,
        }
    }

    pub(in crate::video) fn interrupted_desktop(gpu: Gpu) -> DesktopCapture {
        let mut desktop = waiting_desktop(gpu);
        assert!(desktop.interrupt(anyhow::anyhow!("interrupção simulada")).unwrap().is_some());
        desktop.retry_at = Instant::now() + Duration::from_secs(60);
        desktop
    }
}
