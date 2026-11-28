//! Atualizações oficiais: manifesto assinado, download limitado e aplicação fora do processo.

use crate::{config, server::http_agent};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

const REPOSITORY: Option<&str> = option_env!("KEEP_GITHUB_REPOSITORY");
const PUBLIC_KEY: Option<&str> = option_env!("KEEP_UPDATE_PUBLIC_KEY");
const LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    #[serde(rename = "tag_name")]
    pub version: String,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    files: Vec<ManifestFile>,
}

#[derive(Deserialize)]
struct ManifestFile {
    name: String,
    sha256: String,
}

pub fn check() -> Result<Option<Release>> {
    let repository = REPOSITORY
        .filter(|r| !r.is_empty())
        .context("este build local não consulta atualizações")?;
    let mut response = http_agent()
        .get(format!("https://api.github.com/repos/{repository}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .call()?;
    let release: Release = response.body_mut().read_json()?;
    Ok(is_newer(release.version.trim_start_matches('v'), env!("CARGO_PKG_VERSION"))
        .then_some(release))
}

fn is_newer(candidate: &str, current: &str) -> bool {
    fn parse(version: &str) -> Option<[u64; 3]> {
        let mut parts = version.split('.').map(|p| p.parse().ok());
        let parsed = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(parsed)
    }
    matches!((parse(candidate), parse(current)), (Some(a), Some(b)) if a > b)
}

fn asset<'a>(release: &'a Release, name: &str) -> Result<&'a Asset> {
    let mut matches = release.assets.iter().filter(|a| a.name == name);
    let result =
        matches.next().context("a Release ainda não contém todos os arquivos de atualização")?;
    ensure!(matches.next().is_none(), "arquivo duplicado na Release");
    let repository = REPOSITORY.context("repositório não configurado")?;
    ensure!(
        result.browser_download_url.starts_with(&format!(
            "https://github.com/{repository}/releases/download/{}/",
            release.version
        )),
        "endereço de atualização não autorizado"
    );
    Ok(result)
}

fn download(asset: &Asset, limit: u64, mut progress: impl FnMut(u64)) -> Result<Vec<u8>> {
    let mut response = crate::server::http_agent_with_timeout(std::time::Duration::from_secs(600))
        .get(&asset.browser_download_url)
        .call()?;
    ensure!(response.status().is_success(), "o servidor recusou o download");
    let mut reader = response.body_mut().as_reader().take(limit + 1);
    let mut result = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        result.extend_from_slice(&buffer[..n]);
        ensure!(result.len() as u64 <= limit, "arquivo de atualização grande demais");
        progress(result.len() as u64);
    }
    Ok(result)
}

fn verify_manifest(bytes: &[u8], signature: &[u8], key: &str) -> Result<Manifest> {
    let key: [u8; 32] = STANDARD
        .decode(key.trim())?
        .try_into()
        .map_err(|_| anyhow::anyhow!("chave pública inválida"))?;
    let signature = Signature::from_slice(signature)?;
    VerifyingKey::from_bytes(&key)?
        .verify_strict(bytes, &signature)
        .context("a assinatura da atualização não confere")?;
    Ok(serde_json::from_slice(bytes)?)
}

/// Ao sair por erro, remove apenas os arquivos desta tentativa.
pub struct Prepared {
    stage: PathBuf,
    launched: bool,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.launched {
            let _ = fs::remove_dir_all(&self.stage);
        }
    }
}

#[derive(Serialize)]
struct Job {
    pid: u32,
    target: PathBuf,
    payload: PathBuf,
    portable: bool,
    hash: String,
}

pub fn prepare(release: &Release, progress: impl FnMut(u64)) -> Result<Prepared> {
    let key = PUBLIC_KEY
        .context("este build não tem a chave de atualização; instale uma versão oficial")?;
    let bytes = download(asset(release, "update.json")?, 64 * 1024, |_| {})?;
    let signature = download(asset(release, "update.sig")?, 64, |_| {})?;
    let manifest = verify_manifest(&bytes, &signature, key)?;
    let version = release.version.trim_start_matches('v');
    ensure!(manifest.version == version, "versão do manifesto incorreta");
    let portable = config::is_portable();
    let name = if portable {
        format!("Keep-{version}-portatil.zip")
    } else {
        format!("Keep-Setup-{version}.exe")
    };
    let entry =
        manifest.files.iter().find(|f| f.name == name).context("pacote ausente no manifesto")?;
    let target = std::env::current_exe()?;
    let stage = target.parent().context("pasta do app ausente")?.join(".keep-update");
    fs::create_dir(&stage).context("não é possível preparar a atualização nesta pasta; confira as permissões ou uma atualização já pendente")?;
    let prepared = Prepared { stage: stage.clone(), launched: false };
    let package = download(asset(release, &name)?, LIMIT, progress)?;
    ensure!(format!("{:x}", Sha256::digest(&package)) == entry.sha256, "o pacote está corrompido");
    let payload = stage.join("payload.exe");
    if portable {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package))?;
        let exe = archive.by_name("keep.exe")?;
        ensure!(exe.size() <= LIMIT, "executável grande demais");
        let mut out = fs::File::create(&payload)?;
        let copied = std::io::copy(&mut exe.take(LIMIT + 1), &mut out)?;
        ensure!(copied <= LIMIT, "executável grande demais");
        out.sync_all()?;
    } else {
        let mut out = fs::File::create(&payload)?;
        out.write_all(&package)?;
        out.sync_all()?;
    }
    let hash = format!("{:x}", Sha256::digest(fs::read(&payload)?));
    let job = Job { pid: std::process::id(), target, payload, portable, hash };
    fs::write(stage.join("job.json"), serde_json::to_vec(&job)?)?;
    // Windows PowerShell 5 usa a página de código local quando não há BOM.
    fs::write(stage.join("apply.ps1"), format!("\u{feff}{}", include_str!("update.ps1")))?;
    Ok(prepared)
}

impl Prepared {
    /// Só fechar a janela após criar o processo auxiliar com sucesso.
    pub fn launch(mut self) -> Result<()> {
        use std::os::windows::process::CommandExt;
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(self.stage.join("apply.ps1"))
            .creation_flags(0x08000000)
            .spawn()
            .context("não foi possível iniciar o atualizador")?;
        self.launched = true;
        Ok(())
    }
}

/// Chamado depois de criar a interface, não apenas depois de iniciar o processo.
pub fn acknowledge() {
    let mut args = std::env::args_os();
    if args.nth(1).as_deref() == Some(std::ffi::OsStr::new("--keep-update-ack"))
        && let Some(path) = args.next()
    {
        let path = Path::new(&path);
        if let Ok(exe) = std::env::current_exe()
            && path == exe.parent().unwrap_or(Path::new("")).join(".keep-update/ready")
        {
            let _ = fs::write(path, b"ready");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_numerically() {
        assert!(is_newer("0.10.0", "0.9.5"));
        for v in ["0.1.0", "0.0.9", "1.0.0-beta", "1.0"] {
            assert!(!is_newer(v, "0.1.0"));
        }
    }
    #[test]
    fn rejects_unsigned_manifest() {
        assert!(verify_manifest(b"{}", &[0; 64], &STANDARD.encode([1; 32])).is_err());
    }

    #[test]
    fn accepts_signed_manifest_and_rejects_tampering() {
        use ed25519_dalek::{Signer, SigningKey};
        let key = SigningKey::from_bytes(&[7; 32]);
        let bytes = br#"{"version":"0.1.4","files":[]}"#;
        let signature = key.sign(bytes).to_bytes();
        let public = STANDARD.encode(key.verifying_key().to_bytes());
        assert_eq!(verify_manifest(bytes, &signature, &public).unwrap().version, "0.1.4");
        assert!(verify_manifest(b"changed", &signature, &public).is_err());
        assert!(verify_manifest(bytes, &signature[..63], &public).is_err());
    }
}
