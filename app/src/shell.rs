//! Integrações simples com o Windows.

use anyhow::{Result, bail};
use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::{HSTRING, w},
};

/// Abre um endereço no navegador padrão. Só `http(s)`: nada de executar arquivos.
pub fn open_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        bail!("endereço não permitido");
    }
    let result =
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    if result.0 as usize <= 32 {
        bail!("não foi possível abrir o navegador");
    }
    Ok(())
}
