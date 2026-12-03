//! Integrações simples com o Windows.

use std::path::Path;

use anyhow::{Result, bail};
use windows::{
    Win32::{
        Foundation::{FILETIME, RPC_E_CHANGED_MODE, SYSTEMTIME},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, w},
};

/// Inicializa COM STA quando necessário antes de `ShellExecuteW` (obrigatório em threads
/// secundárias como a de login).
struct StaComGuard(bool);

impl StaComGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            Self(true)
        } else {
            // `RPC_E_CHANGED_MODE` indica que a thread já tem outro apartamento (ex.: MTA);
            // não devemos chamar `CoUninitialize`.
            let _ = hr == RPC_E_CHANGED_MODE;
            Self(false)
        }
    }
}

impl Drop for StaComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Dia e hora no fuso deste computador, como "29/11 22:45", a partir de milissegundos
/// desde 1970.
pub fn local_time(unix_ms: u64) -> Option<String> {
    // O Windows conta intervalos de 100 ns desde 1601.
    const UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    let ticks = unix_ms.checked_mul(10_000)?.checked_add(UNIX_EPOCH)?;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(format!("{:02}/{:02} {:02}:{:02}", local.wDay, local.wMonth, local.wHour, local.wMinute))
}

fn validate_url(url: &str) -> Result<()> {
    if url.is_empty()
        || url.bytes().any(|b| b < 0x20 || b == 0x7f)
        || url.contains(char::is_whitespace)
        || url.contains('"')
        || url.contains('\\')
    {
        bail!("endereço não permitido");
    }
    let uri: ureq::http::Uri =
        url.parse().map_err(|_| anyhow::anyhow!("endereço não permitido"))?;
    let scheme_ok = matches!(uri.scheme_str(), Some("https" | "http"));
    let host_ok = uri.host().is_some_and(|h| !h.is_empty());
    if !scheme_ok || !host_ok {
        bail!("endereço não permitido");
    }
    Ok(())
}

/// Abre um endereço no navegador padrão. Só `http(s)`: nada de executar arquivos.
pub fn open_url(url: &str) -> Result<()> {
    validate_url(url)?;
    let _com = StaComGuard::enter();
    let result =
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    if result.0 as usize <= 32 {
        bail!("não foi possível abrir o navegador");
    }
    Ok(())
}

/// Abre uma pasta no Explorador de Arquivos.
pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        bail!("a pasta não existe");
    }
    let _com = StaComGuard::enter();
    let result = unsafe {
        ShellExecuteW(None, w!("explore"), &HSTRING::from(path), None, None, SW_SHOWNORMAL)
    };
    if result.0 as usize <= 32 {
        bail!("não foi possível abrir {}", path.display());
    }
    Ok(())
}

/// Abre um arquivo de texto no programa padrão do Windows.
pub fn open_text_file(path: &Path) -> Result<()> {
    let is_txt =
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if !is_txt || !path.is_file() {
        bail!("arquivo não permitido");
    }
    let _com = StaComGuard::enter();
    let result =
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
    if result.0 as usize <= 32 {
        bail!("não foi possível abrir {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_shows_day_and_hour() {
        // Meio-dia de 15 de junho de 2026 (UTC): o mesmo dia ou o vizinho em qualquer fuso.
        let shown = local_time(1_781_524_800_000).unwrap();
        assert!(shown.starts_with("15/06 ") || shown.starts_with("16/06 "), "{shown}");
        assert_eq!(shown.len(), 11);
        assert_eq!(local_time(u64::MAX), None);
    }

    #[test]
    fn validates_urls_strictly_for_shell_execute() {
        assert!(validate_url("https://keep.exemplo.workers.dev/sala/123?a=1").is_ok());
        assert!(validate_url("http://127.0.0.1:8787/").is_ok());
        for bad in [
            "",
            "file:///C:/Windows/notepad.exe",
            "javascript:alert(1)",
            "https://",
            "https://keep.exemplo.dev/a b",
            "https://keep.exemplo.dev/\"cmd\"",
            "https://keep.exemplo.dev\\share",
            "https://keep.exemplo.dev/\n",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
    }
}
