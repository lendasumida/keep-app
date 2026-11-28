//! Preferências salvas em `%APPDATA%\Keep\config.toml`.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Endereço do Worker, fixado na hora do build (`KEEP_SERVER_URL`).
pub const BUILD_SERVER_URL: Option<&str> = option_env!("KEEP_SERVER_URL");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    P720,
    #[default]
    P1080,
    Source,
}

impl Resolution {
    pub const ALL: [Self; 3] = [Self::P720, Self::P1080, Self::Source];

    pub fn label(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::Source => "Original",
        }
    }

    /// Caixa máxima do vídeo. A proporção da fonte é mantida dentro dela.
    pub fn bounds(self) -> (u32, u32) {
        match self {
            Self::P720 => (1280, 720),
            Self::P1080 => (1920, 1080),
            // Limite do H.264 aceito pelos navegadores.
            Self::Source => (3840, 2160),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioMode {
    /// Somente os apps marcados.
    #[default]
    Apps,
    /// Todo o sistema, menos um app.
    SystemExcept,
    /// Todo o sistema.
    System,
    /// Nada além do microfone (se marcado).
    Off,
}

pub const MAX_VOLUME: u32 = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSelection {
    pub mode: AudioMode,
    /// Nomes de executável em minúsculas, ex.: `chrome.exe`.
    pub apps: BTreeSet<String>,
    pub except: Option<String>,
    pub microphone: bool,
    /// Volume do que é transmitido, em porcentagem. Não muda o som local.
    pub volume: u32,
}

impl Default for AudioSelection {
    fn default() -> Self {
        Self {
            mode: AudioMode::default(),
            apps: BTreeSet::new(),
            except: None,
            microphone: false,
            volume: 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server_url: String,
    pub resolution: Resolution,
    pub fps: u32,
    /// Teto do vídeo por espectador.
    pub max_bitrate_kbps: u32,
    pub audio: AudioSelection,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: BUILD_SERVER_URL.unwrap_or_default().to_owned(),
            resolution: Resolution::default(),
            fps: 60,
            max_bitrate_kbps: 8_000,
            audio: AudioSelection::default(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let Ok(path) = data_dir().map(|dir| dir.join("config.toml")) else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        match toml::from_str::<Self>(&text) {
            Ok(mut config) => {
                config.sanitize();
                config
            }
            Err(error) => {
                log::warn!("config.toml inválido, usando o padrão: {error}");
                Self::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = data_dir()?.join("config.toml");
        fs::write(&path, toml::to_string_pretty(self)?)
            .with_context(|| format!("não foi possível salvar {}", path.display()))
    }

    fn sanitize(&mut self) {
        self.fps = if self.fps <= 30 { 30 } else { 60 };
        self.max_bitrate_kbps = self.max_bitrate_kbps.clamp(1_500, 20_000);
        self.audio.volume = self.audio.volume.min(MAX_VOLUME);
        if self.server_url.trim().is_empty() {
            self.server_url = BUILD_SERVER_URL.unwrap_or_default().to_owned();
        }
    }
}

/// Arquivo que, ao lado do executável, liga o modo portátil.
pub const PORTABLE_MARKER: &str = "portable.txt";

/// Onde ficam configuração, sessão e registro, criado se não existir. No modo portátil é
/// a pasta `data` ao lado do executável; se ela não aceitar gravação, `%APPDATA%\Keep`.
pub fn data_dir() -> Result<PathBuf> {
    static PORTABLE: OnceLock<Option<PathBuf>> = OnceLock::new();
    let portable = PORTABLE.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        portable_dir(exe.parent()?)
    });
    if let Some(dir) = portable {
        return Ok(dir.clone());
    }
    let base = std::env::var_os("APPDATA").context("variável APPDATA ausente")?;
    let dir = PathBuf::from(base).join("Keep");
    fs::create_dir_all(&dir)
        .with_context(|| format!("não foi possível criar {}", dir.display()))?;
    Ok(dir)
}

pub fn is_portable() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(PORTABLE_MARKER).is_file()))
        .unwrap_or(false)
}

/// `data` ao lado do programa, se ele estiver em modo portátil e a pasta aceitar gravação.
fn portable_dir(program_dir: &Path) -> Option<PathBuf> {
    if !program_dir.join(PORTABLE_MARKER).is_file() {
        return None;
    }
    let dir = program_dir.join("data");
    let probe = dir.join(".gravavel");
    let writable = fs::create_dir_all(&dir).is_ok() && fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    if !writable {
        log::warn!("{} não aceita gravação; usando %APPDATA%", dir.display());
    }
    writable.then_some(dir)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_mode_keeps_data_next_to_the_program() {
        let root = std::env::temp_dir().join(format!("keep-portable-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert_eq!(portable_dir(&root), None, "sem o marcador, modo normal");
        fs::write(root.join(PORTABLE_MARKER), "").unwrap();
        assert_eq!(portable_dir(&root), Some(root.join("data")));
        assert!(root.join("data").is_dir());
        assert!(!root.join("data").join(".gravavel").exists());
        // Sem como criar a pasta, volta ao modo normal.
        fs::remove_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data"), "arquivo, não pasta").unwrap();
        assert_eq!(portable_dir(&root), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn round_trips_through_toml() {
        let mut config = Config::default();
        config.audio.apps.insert("chrome.exe".into());
        config.audio.mode = AudioMode::SystemExcept;
        config.audio.except = Some("discord.exe".into());
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn missing_fields_use_defaults_and_values_are_clamped() {
        let mut config: Config = toml::from_str("fps = 144\nmax_bitrate_kbps = 1").unwrap();
        config.sanitize();
        assert_eq!(config.fps, 60);
        assert_eq!(config.max_bitrate_kbps, 1_500);
        assert_eq!(config.resolution, Resolution::P1080);
        assert_eq!(config.audio.volume, 100);
        let mut loud: Config = toml::from_str("[audio]\nvolume = 999").unwrap();
        loud.sanitize();
        assert_eq!(loud.audio.volume, MAX_VOLUME);
    }
}
