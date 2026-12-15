//! Vídeo: escolher a fonte, capturar e codificar em H.264.

#[cfg(test)]
mod bench;
pub mod black;
pub mod capture;
pub mod convert;
mod desktop;
mod desktop_composite;
mod desktop_cursor;
pub mod encoder;
pub mod gpu;
pub mod h264;
pub mod layout;
#[cfg(all(test, target_arch = "x86_64"))]
mod nvenc;
pub mod pipeline;
pub mod sources;

#[cfg(test)]
fn skip_warning(test: &str, reason: &str) -> String {
    let reason = reason.replace('%', "%25").replace(['\r', '\n'], " ");
    format!("::warning title=Teste pulado::{test}: {reason}")
}

/// Um teste que desiste ainda conta como aprovado. A escrita direta aparece no CI.
#[cfg(test)]
fn skipped(test: &str, reason: impl std::fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "\n{}", skip_warning(test, &reason.to_string()));
}
