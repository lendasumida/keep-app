//! Integrações simples com o Windows.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use windows::{
    Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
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

/// COM na thread que chama o Shell. Se a thread já tem outro modelo de apartamento
/// (`RPC_E_CHANGED_MODE`), nada é iniciado e, portanto, nada é desfeito.
struct ComScope(bool);

impl ComScope {
    fn enter() -> Self {
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        // `S_FALSE` também conta: já estava iniciado e pede o mesmo `CoUninitialize`.
        Self(result.is_ok())
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Só endereços `http(s)` simples chegam ao Shell: sem caracteres de controle, espaços,
/// aspas nem barras invertidas, que ele poderia ler como outra coisa.
pub(crate) fn validate_url(url: &str) -> Result<()> {
    if url.is_empty()
        || url.contains(|c: char| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\'))
    {
        bail!("endereço não permitido");
    }
    let uri: ureq::http::Uri = url.parse().map_err(|_| anyhow!("endereço não permitido"))?;
    let web = matches!(uri.scheme_str(), Some("https" | "http"));
    if !web || uri.host().is_none_or(str::is_empty) {
        bail!("endereço não permitido");
    }
    Ok(())
}

/// Abre um endereço no navegador padrão. Só `http(s)`: nada de executar arquivos.
pub fn open_url(url: &str) -> Result<()> {
    validate_url(url)?;
    let _com = ComScope::enter();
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
    let _com = ComScope::enter();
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
    if path.extension().and_then(|e| e.to_str()) != Some("txt") {
        bail!("arquivo não permitido");
    }
    let _com = ComScope::enter();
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
    fn only_plain_web_addresses_reach_the_shell() {
        for valid in [
            "https://keep.example.dev/privacidade",
            "http://localhost:3000/",
            "https://discord.com/oauth2/authorize?response_type=code&scope=identify%20guilds&state=a1",
            // O endereço que instala o bot num servidor, como o Worker o monta.
            "https://discord.com/oauth2/authorize?client_id=100000000000000001&scope=bot+applications.commands&permissions=19456&guild_id=300000000000000004&disable_guild_select=true",
        ] {
            assert!(validate_url(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "",
            "file:///C:/Windows/System32/calc.exe",
            "ftp://keep.example",
            "javascript:alert(1)",
            "https://",
            "https:// keep.example",
            "https://keep.example/\"&calc",
            "https://keep.example/a\\b",
            "https://keep.example/\n",
            "https://keep.example/\u{7f}",
            "HTTPS-not-a-scheme://keep.example",
        ] {
            assert!(validate_url(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn local_time_shows_day_and_hour() {
        // Meio-dia de 15 de junho de 2026 (UTC): o mesmo dia ou o vizinho em qualquer fuso.
        let shown = local_time(1_781_524_800_000).unwrap();
        assert!(shown.starts_with("15/06 ") || shown.starts_with("16/06 "), "{shown}");
        assert_eq!(shown.len(), 11);
        assert_eq!(local_time(u64::MAX), None);
    }
}
