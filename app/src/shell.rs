//! Integrações simples com o Windows.

use std::path::Path;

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

/// Abre uma pasta no Explorador de Arquivos.
pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        bail!("a pasta não existe");
    }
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
    let result =
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
    if result.0 as usize <= 32 {
        bail!("não foi possível abrir {}", path.display());
    }
    Ok(())
}
