//! Preferências salvas em `%APPDATA%\Keep\config.toml`.

use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::hotkey::Hotkey;

/// Endereço do Worker, fixado na hora do build (`KEEP_SERVER_URL`).
pub const BUILD_SERVER_URL: Option<&str> = option_env!("KEEP_SERVER_URL");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorCapture {
    #[default]
    Standard,
    Compatibility,
}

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

/// A tela ou janela escolhida, descrita de um jeito que vale depois de reabrir: os
/// identificadores do Windows mudam a cada vez.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedSource {
    Monitor {
        /// Posição antiga, mantida para o nome no aviso e para ler as configurações anteriores.
        index: usize,
        /// Identificação do Windows. Só o índice não identifica a tela com segurança.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    /// Programa (nome do executável) e título da janela.
    Window { app: String, title: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server_url: String,
    pub resolution: Resolution,
    pub fps: u32,
    pub monitor_capture: MonitorCapture,
    /// Teto do vídeo por espectador.
    pub max_bitrate_kbps: u32,
    pub audio: AudioSelection,
    /// Estica imagens mais estreitas que 16:9 até preencher a tela.
    pub stretch: bool,
    /// Mostra a transmissão no perfil do Discord aberto neste computador.
    pub discord_status: bool,
    /// Põe no status um botão com o link da sala, visível a quem abrir o perfil.
    pub discord_watch_button: bool,
    /// Atalho global que inicia e para a transmissão.
    pub hotkey: bool,
    /// As teclas desse atalho.
    pub hotkey_keys: Hotkey,
    /// Minimizar tira a janela da barra de tarefas; o ícone da bandeja continua.
    pub minimize_to_tray: bool,
    /// Mostra a transmissão na lista de lives de quem está no mesmo servidor do Discord.
    pub list_me: bool,
    /// O bot avisa no canal do Discord quando a transmissão começa.
    pub announce: bool,
    /// Tamanho da interface, em porcentagem, somado à escala do Windows. Veja [`UI_SCALES`].
    pub ui_scale: u32,
    /// Última tela ou janela escolhida.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SavedSource>,
}

/// Os tamanhos de interface oferecidos; qualquer outro valor no arquivo vira o mais próximo.
pub const UI_SCALES: [u32; 4] = [90, 100, 125, 150];

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: BUILD_SERVER_URL.unwrap_or_default().to_owned(),
            resolution: Resolution::default(),
            fps: 60,
            monitor_capture: MonitorCapture::default(),
            max_bitrate_kbps: 8_000,
            audio: AudioSelection::default(),
            stretch: false,
            discord_status: true,
            discord_watch_button: false,
            hotkey: true,
            hotkey_keys: Hotkey::default(),
            minimize_to_tray: false,
            list_me: true,
            announce: true,
            ui_scale: 100,
            source: None,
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
        replace_file(&path, toml::to_string_pretty(self)?.as_bytes())
            .with_context(|| format!("não foi possível salvar {}", path.display()))
    }

    fn sanitize(&mut self) {
        self.fps = if self.fps <= 30 { 30 } else { 60 };
        self.max_bitrate_kbps = self.max_bitrate_kbps.clamp(1_500, 20_000);
        self.audio.volume = self.audio.volume.min(MAX_VOLUME);
        self.ui_scale =
            UI_SCALES.into_iter().min_by_key(|scale| scale.abs_diff(self.ui_scale)).unwrap_or(100);
        if self.server_url.trim().is_empty() {
            self.server_url = BUILD_SERVER_URL.unwrap_or_default().to_owned();
        }
    }
}

/// Troca o conteúdo de um arquivo de uma vez: grava ao lado e renomeia por cima. Uma
/// interrupção no meio deixa o conteúdo antigo inteiro.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // `create_new`: nunca escreve por cima de um temporário que já exista.
    let mut temp = temp_path(path);
    let mut created = create_new(&temp);
    for _ in 0..4 {
        if !matches!(&created, Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists) {
            break;
        }
        temp = temp_path(path);
        created = create_new(&temp);
    }
    let written = created
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| rename_with_retry(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

fn create_new(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// Arquivo ao lado do destino, de nome único: `<nome>.<processo>-<sequência>.tmp`. O número
/// do processo separa duas cópias abertas do Keep; a sequência, duas gravações do mesmo
/// processo (ou destinos que só diferem na extensão). `account::remove_session` conhece
/// este formato.
fn temp_path(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("{}-{sequence}.tmp", std::process::id()))
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    retry_transient(8, std::time::Duration::from_millis(30), || fs::rename(from, to))
}

/// Repete `operation` até `attempts` vezes quando o Windows nega acesso ou acusa
/// compartilhamento (antivírus e o Explorer seguram arquivos por instantes). Qualquer
/// outro erro, e o último desses, é devolvido sem esperar mais.
pub(crate) fn retry_transient(
    attempts: u32,
    pause: std::time::Duration,
    mut operation: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut attempt = 1;
    loop {
        match operation() {
            Err(error) if attempt < attempts && is_transient(&error) => {
                attempt += 1;
                std::thread::sleep(pause);
            }
            result => return result,
        }
    }
}

/// `ERROR_ACCESS_DENIED` (5) e `ERROR_SHARING_VIOLATION` (32).
fn is_transient(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5 | 32))
}

/// Onde ficam configuração, sessão e registro (`%APPDATA%\Keep`), criada se não existir.
pub fn data_dir() -> Result<PathBuf> {
    let base = std::env::var_os("APPDATA").context("variável APPDATA ausente")?;
    let dir = PathBuf::from(base).join("Keep");
    fs::create_dir_all(&dir)
        .with_context(|| format!("não foi possível criar {}", dir.display()))?;
    Ok(dir)
}

/// Bytes ocupados pelos arquivos de uma pasta e das subpastas. Atalhos não são seguidos.
pub fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            // Consultar o arquivo dá o tamanho atual mesmo com ele aberto, como o registro.
            match fs::symlink_metadata(entry.path()) {
                Ok(data) if data.is_dir() => dir_size(&entry.path()),
                Ok(data) if data.is_file() => data.len(),
                _ => 0,
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_size_includes_subfolders() {
        let root = std::env::temp_dir().join(format!("keep-size-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        assert_eq!(dir_size(&root), 0, "pasta ausente");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a"), [0; 10]).unwrap();
        fs::write(root.join("sub").join("b"), [0; 5]).unwrap();
        assert_eq!(dir_size(&root), 15);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn temporary_names_are_never_reused_inside_one_process() {
        let path = Path::new(r"C:\Keep\session.bin");
        let (first, second) = (temp_path(path), temp_path(path));
        assert_ne!(first, second);
        // Destinos diferentes que só mudam a extensão não podem dividir o temporário.
        assert_ne!(temp_path(Path::new("a.one")), temp_path(Path::new("a.two")));
        let name = first.file_name().unwrap().to_str().unwrap();
        let middle = name.strip_prefix("session.").and_then(|rest| rest.strip_suffix(".tmp"));
        let (process, sequence) = middle.and_then(|part| part.split_once('-')).unwrap();
        assert_eq!(process, std::process::id().to_string());
        assert!(!sequence.is_empty() && sequence.bytes().all(|b| b.is_ascii_digit()));
    }

    #[test]
    fn only_sharing_violations_are_retried() {
        use std::io::{Error, ErrorKind};
        let pause = std::time::Duration::ZERO;
        let mut calls = 0;
        let result = retry_transient(5, pause, || {
            calls += 1;
            if calls < 3 { Err(Error::from(ErrorKind::PermissionDenied)) } else { Ok(()) }
        });
        assert!(result.is_ok());
        assert_eq!(calls, 3);

        let mut calls = 0;
        let result = retry_transient(5, pause, || {
            calls += 1;
            Err(Error::from_raw_os_error(32))
        });
        assert_eq!(result.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(calls, 5, "tenta o número combinado de vezes e devolve o erro");

        let mut calls = 0;
        let result = retry_transient(5, pause, || {
            calls += 1;
            Err(Error::from(ErrorKind::NotFound))
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(calls, 1, "outros erros não se resolvem esperando");
    }

    #[test]
    fn simultaneous_writers_leave_one_complete_file_and_no_temporaries() {
        let root = std::env::temp_dir().join(format!("keep-writers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("config.toml");
        let contents = [vec![b'a'; 64 * 1024], vec![b'b'; 64 * 1024]];
        std::thread::scope(|scope| {
            for content in &contents {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        // Perder a disputa é aceitável; deixar o arquivo pela metade, não.
                        let _ = replace_file(path, content);
                    }
                });
            }
        });
        let written = fs::read(&path).unwrap();
        assert!(contents.contains(&written));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1, "sobrou arquivo temporário");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_is_replaced_whole_and_never_rewritten_in_place() {
        let root = std::env::temp_dir().join(format!("keep-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let (path, old) = (root.join("config.toml"), root.join("antigo"));
        replace_file(&path, b"primeiro").unwrap();
        // Um segundo nome para o mesmo conteúdo: gravar por cima mudaria os dois, e uma
        // interrupção no meio deixaria o arquivo pela metade.
        fs::hard_link(&path, &old).unwrap();
        replace_file(&path, b"segundo").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"segundo");
        assert_eq!(fs::read(&old).unwrap(), b"primeiro");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2, "sobrou arquivo temporário");

        // Sem conseguir trocar, o erro aparece e nada fica para trás.
        let blocked = root.join("pasta");
        fs::create_dir_all(blocked.join("ocupada")).unwrap();
        assert!(replace_file(&blocked, b"x").is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn round_trips_through_toml() {
        let mut config =
            Config { monitor_capture: MonitorCapture::Compatibility, ..Default::default() };
        config.audio.apps.insert("chrome.exe".into());
        config.audio.mode = AudioMode::SystemExcept;
        config.audio.except = Some("discord.exe".into());
        for source in [
            None,
            Some(SavedSource::Monitor { index: 1, device: None }),
            Some(SavedSource::Monitor { index: 1, device: Some("monitor-b".to_owned()) }),
            Some(SavedSource::Window { app: "cs2.exe".into(), title: "Counter-Strike 2".into() }),
        ] {
            config.source = source;
            let text = toml::to_string_pretty(&config).unwrap();
            assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
        }
    }

    #[test]
    fn an_invalid_shortcut_keeps_the_other_settings() {
        let saved: Config = toml::from_str("hotkey_keys = \"Ctrl+Alt+F8\"\nfps = 30").unwrap();
        assert_eq!(saved.hotkey_keys.to_string(), "Ctrl+Alt+F8");
        let broken: Config = toml::from_str("hotkey_keys = \"K\"\nfps = 30").unwrap();
        assert_eq!((broken.hotkey_keys, broken.fps), (Hotkey::default(), 30));
    }

    #[test]
    fn missing_fields_use_defaults_and_values_are_clamped() {
        let mut config: Config = toml::from_str("fps = 144\nmax_bitrate_kbps = 1").unwrap();
        config.sanitize();
        assert_eq!(config.fps, 60);
        assert_eq!(config.max_bitrate_kbps, 1_500);
        assert_eq!(config.resolution, Resolution::P1080);
        assert_eq!(config.monitor_capture, MonitorCapture::Standard);
        assert_eq!(config.audio.volume, 100);
        // Quem atualiza continua com o aviso ligado.
        assert!(config.announce);
        let mut loud: Config = toml::from_str("[audio]\nvolume = 999").unwrap();
        loud.sanitize();
        assert_eq!(loud.audio.volume, MAX_VOLUME);
    }

    #[test]
    fn the_interface_size_is_one_of_the_offered_sizes() {
        // Quem atualiza sem o campo fica no tamanho normal.
        assert_eq!(Config::default().ui_scale, 100);
        let scale = |text: &str| {
            let mut config: Config = toml::from_str(text).unwrap();
            config.sanitize();
            config.ui_scale
        };
        assert_eq!(scale("fps = 60"), 100);
        assert_eq!(scale("ui_scale = 125"), 125);
        assert_eq!(scale("ui_scale = 130"), 125);
        assert_eq!(scale("ui_scale = 5"), 90);
        assert_eq!(scale("ui_scale = 9000"), 150);
    }
}
