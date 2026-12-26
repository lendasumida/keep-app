//! Preferências salvas em `%APPDATA%\Keep\config.toml`.

use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    audio::sessions::WEBVIEW_HOST,
    bitrate::{MIN_ROOM_KBPS, UPLOAD_BUDGET_KBPS},
    hotkey::Hotkey,
};

/// Endereço do Worker, fixado na hora do build (`KEEP_SERVER_URL`).
pub const BUILD_SERVER_URL: Option<&str> = option_env!("KEEP_SERVER_URL");

/// Nome, ao lado do `config.toml`, onde fica guardado o último arquivo que não era válido.
const INVALID_NAME: &str = "config.invalid.toml";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorCapture {
    /// O Keep escolhe pelo que o Windows oferece (veja `video::capture::automatic_method`).
    #[default]
    Auto,
    Standard,
    Compatibility,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    P720,
    #[default]
    P1080,
    /// A antiga opção "Original" vira esta: mantém os 60 fps de quem a usava.
    #[serde(alias = "source")]
    P1440,
    P2160,
}

impl Resolution {
    pub const ALL: [Self; 4] = [Self::P720, Self::P1080, Self::P1440, Self::P2160];

    pub fn label(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::P2160 => "4K",
        }
    }

    /// Caixa máxima do vídeo.
    pub fn bounds(self) -> (u32, u32) {
        match self {
            Self::P720 => (1280, 720),
            Self::P1080 => (1920, 1080),
            Self::P1440 => (2560, 1440),
            // Limite do H.264 aceito pelos navegadores.
            Self::P2160 => (3840, 2160),
        }
    }

    /// Em 4K, 60 fps pediria mais banda por pessoa do que a sala comporta.
    pub fn max_fps(self) -> u32 {
        if self == Self::P2160 { 30 } else { 60 }
    }

    /// Teto automático do vídeo: a banda em que a imagem continua nítida em movimento.
    pub fn ceiling_kbps(self, fps: u32) -> u32 {
        match (self, fps > 30) {
            (Self::P720, false) => 3_500,
            (Self::P720, true) => 6_000,
            (Self::P1080, false) => 7_000,
            (Self::P1080, true) | (Self::P1440, false) => STEP_KBPS,
            (Self::P1440, true) => 18_000,
            (Self::P2160, _) => MAX_BITRATE_KBPS,
        }
    }

    /// A menor opção que comporta um vídeo deste tamanho, em pé ou deitado.
    pub fn containing(width: u32, height: u32) -> Self {
        let fits = |option: &Self| {
            let (w, h) = option.bounds();
            u64::from(width) * u64::from(height) <= u64::from(w) * u64::from(h)
        };
        Self::ALL.into_iter().find(fits).unwrap_or(Self::P2160)
    }

    /// O que enviar com `kbps` disponíveis. As opções acima de [`STEP_KBPS`] descem um
    /// degrau, na mesma fluidez, quando a banda não passa dele: 1440p60 vira 1080p60 e
    /// 4K30 vira 1440p30.
    pub fn fitting(self, fps: u32, kbps: u32) -> Self {
        if kbps > STEP_KBPS || self.ceiling_kbps(fps) <= STEP_KBPS {
            return self;
        }
        if self == Self::P2160 { Self::P1440 } else { Self::P1080 }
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
/// O maior limite de vídeo por espectador. Como preferência, é o padrão e quer dizer que só
/// vale o teto automático da qualidade escolhida.
pub const MAX_BITRATE_KBPS: u32 = 22_000;
/// Até aqui o vídeo cabe na retransmissão. As qualidades acima descem um degrau quando a
/// sala ou o limite não as comporta.
pub const STEP_KBPS: u32 = crate::bitrate::RELAY_CEILING_KBPS;
/// O limite padrão das versões anteriores, gravado mesmo sem escolha.
const LEGACY_LIMIT_KBPS: u32 = 11_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredAudioSelection")]
pub struct AudioSelection {
    pub mode: AudioMode,
    /// Nomes de executável em minúsculas, ex.: `chrome.exe`.
    pub apps: BTreeSet<String>,
    pub except: Option<String>,
    pub microphone: bool,
    /// Volume dos programas na transmissão, em porcentagem. Não muda o som local.
    pub volume: u32,
    pub microphone_volume: u32,
    /// Silencia os programas sem esquecer o volume ou a seleção de fontes.
    pub programs_muted: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredAudioSelection {
    mode: AudioMode,
    apps: BTreeSet<String>,
    except: Option<String>,
    microphone: bool,
    volume: Option<u32>,
    microphone_volume: Option<u32>,
    programs_muted: bool,
}

impl From<StoredAudioSelection> for AudioSelection {
    fn from(stored: StoredAudioSelection) -> Self {
        let volume = stored.volume.unwrap_or(100);
        // O volume antigo também afetava a voz. Não aumente nem desmute o microfone
        // de quem o tinha ligado quando a última preferência foi gravada.
        let microphone_volume =
            stored.microphone_volume.unwrap_or(if stored.microphone { volume } else { 100 });
        Self {
            mode: stored.mode,
            apps: stored.apps,
            except: stored.except,
            microphone: stored.microphone,
            volume,
            microphone_volume,
            programs_muted: stored.programs_muted,
        }
    }
}

/// O motivo de não transmitir o som do computador sem um app a deixar de fora.
pub const EXCEPT_REQUIRED: &str = "Escolha qual app fica de fora. O som do computador só volta a ser transmitido depois dessa escolha.";

impl AudioSelection {
    /// O app a deixar de fora, quando há um nome de verdade: ausente ou em branco não vale.
    /// O nome comum do WebView2, gravado por versões anteriores, também não: ele não diz qual
    /// app deve ficar de fora, e tratá-lo como um app fechado transmitiria tudo.
    pub fn valid_exception(&self) -> Option<&str> {
        self.except.as_deref().filter(|s| {
            let name = s.trim();
            !name.is_empty() && !name.eq_ignore_ascii_case(WEBVIEW_HOST)
        })
    }
}

impl Default for AudioSelection {
    fn default() -> Self {
        Self {
            mode: AudioMode::default(),
            apps: BTreeSet::new(),
            except: None,
            microphone: false,
            volume: 100,
            microphone_volume: 100,
            programs_muted: false,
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

/// Retorno local ao mudar o estado do mic. Não altera o áudio enviado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MicrophoneSound {
    #[default]
    Pixel,
    Voice,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server_url: String,
    /// Servidor do Discord escolhido para transmitir.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<String>,
    pub resolution: Resolution,
    /// A fluidez preferida; a enviada é [`Config::sent_fps`].
    pub fps: u32,
    #[serde(rename = "capture_method")]
    pub monitor_capture: MonitorCapture,
    /// A chave das versões anteriores: só é lida, e some em [`Config::sanitize`].
    #[serde(rename = "monitor_capture", skip_serializing)]
    pub legacy_capture: Option<MonitorCapture>,
    /// Limite pessoal do vídeo por espectador, abaixo do teto automático da qualidade.
    #[serde(rename = "video_limit_kbps")]
    pub max_bitrate_kbps: u32,
    /// Limite pessoal do vídeo somado de todos os espectadores. Não vale no modo VPS, que
    /// envia uma cópia só.
    pub room_limit_kbps: u32,
    /// A chave das versões anteriores: só é lida, e some em [`Config::sanitize`].
    #[serde(rename = "max_bitrate_kbps", skip_serializing)]
    pub legacy_limit: Option<u32>,
    pub audio: AudioSelection,
    /// Mostra a transmissão no perfil do Discord aberto neste computador.
    pub discord_status: bool,
    /// Põe no status um botão com o link da sala, visível a quem abrir o perfil.
    pub discord_watch_button: bool,
    /// Atalho global que inicia e para a transmissão.
    pub hotkey: bool,
    /// As teclas desse atalho.
    pub hotkey_keys: Hotkey,
    /// Atalho global que alterna o envio do microfone.
    pub microphone_hotkey: bool,
    #[serde(deserialize_with = "Hotkey::deserialize_microphone")]
    pub microphone_hotkey_keys: Hotkey,
    /// Fechar recolhe a janela sem sair do Keep. A chave antiga do TOML continua valendo.
    pub minimize_to_tray: bool,
    /// Chave geral dos sons do Keep.
    pub sounds: bool,
    /// Som curto quando alguém entra para assistir. Depende de `sounds`.
    pub join_sound: bool,
    /// Retorno ao alternar o mic: Pixel, Voz original ou nada. Depende de `sounds`.
    pub microphone_sound: MicrophoneSound,
    /// Mostra a transmissão na lista de lives de quem está no mesmo servidor do Discord.
    pub list_me: bool,
    /// O bot avisa no canal do Discord quando a transmissão começa.
    pub announce: bool,
    /// Tamanho da interface, em porcentagem, somado à escala do Windows. Veja [`UI_SCALES`].
    pub ui_scale: u32,
    /// Última tela ou janela escolhida.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SavedSource>,
    /// Último tamanho da janela, em pixels lógicos do Windows (sem o tamanho da interface).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[u32; 2]>,
}

/// O menor tamanho em que a interface cabe.
pub const MIN_WINDOW: [u32; 2] = [440, 560];
/// Teto para um valor absurdo escrito à mão no arquivo.
const MAX_WINDOW: u32 = 16_384;

/// Os tamanhos de interface oferecidos; qualquer outro valor no arquivo vira o mais próximo.
pub const UI_SCALES: [u32; 4] = [90, 100, 125, 150];

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: BUILD_SERVER_URL.unwrap_or_default().to_owned(),
            guild_id: None,
            resolution: Resolution::default(),
            fps: 60,
            monitor_capture: MonitorCapture::default(),
            legacy_capture: None,
            max_bitrate_kbps: MAX_BITRATE_KBPS,
            room_limit_kbps: UPLOAD_BUDGET_KBPS,
            legacy_limit: None,
            audio: AudioSelection::default(),
            discord_status: true,
            discord_watch_button: false,
            hotkey: true,
            hotkey_keys: Hotkey::default(),
            microphone_hotkey: true,
            microphone_hotkey_keys: Hotkey::microphone_default(),
            minimize_to_tray: false,
            sounds: true,
            join_sound: true,
            microphone_sound: MicrophoneSound::default(),
            list_me: true,
            announce: true,
            ui_scale: 100,
            source: None,
            window_size: None,
        }
    }
}

impl Config {
    /// As preferências salvas, ou o padrão se ainda não houver. O erro é de preferências que
    /// podem existir e não foram lidas: gravar por cima as apagaria.
    pub fn load() -> Result<Self> {
        Self::load_in(data_dir())
    }

    fn load_in(dir: Result<PathBuf>) -> Result<Self> {
        let path = dir?.join("config.toml");
        Self::load_from(&path, |path| fs::read(path))
            .with_context(|| format!("não foi possível ler {}", path.display()))
    }

    /// Lê `path` com `read`, insistindo se outro programa o segura por um instante. Um arquivo
    /// inválido não é apagado: vai para `config.invalid.toml` na mesma pasta (substituindo um
    /// anterior) e o padrão é usado.
    fn load_from(
        path: &Path,
        mut read: impl FnMut(&Path) -> std::io::Result<Vec<u8>>,
    ) -> std::io::Result<Self> {
        let bytes = match retry_transient(FILE_ATTEMPTS, FILE_PAUSE, || read(path)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            read => read?,
        };
        let parsed = String::from_utf8(bytes)
            .map_err(|error| error.to_string())
            .and_then(|text| toml::from_str::<Self>(&text).map_err(|error| error.to_string()));
        match parsed {
            Ok(mut config) => {
                config.sanitize();
                Ok(config)
            }
            Err(error) => {
                keep_aside(path, &error)?;
                Ok(Self::default())
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = data_dir()?.join("config.toml");
        replace_file(&path, toml::to_string_pretty(self)?.as_bytes())
            .with_context(|| format!("não foi possível salvar {}", path.display()))
    }

    /// A fluidez que a resolução escolhida permite. A preferência fica guardada para quando
    /// a pessoa sair do 4K.
    pub fn sent_fps(&self) -> u32 {
        self.fps.min(self.resolution.max_fps())
    }

    /// O teto do vídeo com a qualidade escolhida.
    pub fn sent_limit_kbps(&self) -> u32 {
        self.max_bitrate_kbps.min(self.resolution.ceiling_kbps(self.sent_fps()))
    }

    fn sanitize(&mut self) {
        // O "standard" antigo era gravado mesmo sem escolha; só a Compatibilidade foi pedida.
        if self.legacy_capture.take() == Some(MonitorCapture::Compatibility)
            && self.monitor_capture == MonitorCapture::Auto
        {
            self.monitor_capture = MonitorCapture::Compatibility;
        }
        self.fps = if self.fps <= 30 { 30 } else { 60 };
        // O padrão antigo era gravado sem escolha; só um limite menor foi pedido.
        if let Some(limit) = self.legacy_limit.take()
            && limit < LEGACY_LIMIT_KBPS
            && self.max_bitrate_kbps == MAX_BITRATE_KBPS
        {
            self.max_bitrate_kbps = limit;
        }
        self.max_bitrate_kbps = self.max_bitrate_kbps.clamp(1_500, MAX_BITRATE_KBPS);
        self.room_limit_kbps = self.room_limit_kbps.clamp(MIN_ROOM_KBPS, UPLOAD_BUDGET_KBPS);
        // Os processos são comparados em minúsculas: escrito de outro jeito à mão, um app
        // aberto pareceria fechado, e "tudo, menos um app" transmitiria o som dele.
        let executable = |name: String| name.trim().to_lowercase();
        self.audio.except = self.audio.except.take().map(executable);
        self.audio.apps =
            std::mem::take(&mut self.audio.apps).into_iter().map(executable).collect();
        self.audio.volume = self.audio.volume.min(MAX_VOLUME);
        self.audio.microphone_volume = self.audio.microphone_volume.min(MAX_VOLUME);
        self.ui_scale =
            UI_SCALES.into_iter().min_by_key(|scale| scale.abs_diff(self.ui_scale)).unwrap_or(100);
        if let Some([width, height]) = &mut self.window_size {
            *width = (*width).clamp(MIN_WINDOW[0], MAX_WINDOW);
            *height = (*height).clamp(MIN_WINDOW[1], MAX_WINDOW);
        }
        if self.server_url.trim().is_empty() {
            self.server_url = BUILD_SERVER_URL.unwrap_or_default().to_owned();
        }
    }
}

/// Move o `config.toml` inválido para `config.invalid.toml`, ao lado dele.
fn keep_aside(path: &Path, error: &str) -> std::io::Result<()> {
    let aside = path.with_file_name(INVALID_NAME);
    let kept = rename_with_retry(path, &aside);
    match &kept {
        Ok(()) => log::warn!(
            "config.toml inválido, guardado em {}; usando o padrão: {error}",
            aside.display()
        ),
        Err(_) => log::warn!("config.toml inválido, e não foi possível guardá-lo: {error}"),
    }
    kept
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

/// Quanto insistir num arquivo que outro programa segura.
const FILE_ATTEMPTS: u32 = 8;
const FILE_PAUSE: std::time::Duration = std::time::Duration::from_millis(30);

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    retry_transient(FILE_ATTEMPTS, FILE_PAUSE, || fs::rename(from, to))
}

/// Repete `operation` até `attempts` vezes quando o Windows nega acesso ou acusa
/// compartilhamento (antivírus e o Explorer seguram arquivos por instantes). Qualquer
/// outro erro, e o último desses, é devolvido sem esperar mais.
pub(crate) fn retry_transient<T>(
    attempts: u32,
    pause: std::time::Duration,
    mut operation: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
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

/// `ERROR_ACCESS_DENIED` (5), `ERROR_SHARING_VIOLATION` (32) e `ERROR_LOCK_VIOLATION` (33).
fn is_transient(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5 | 32 | 33))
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

        // O arquivo inteiro em uso, ou só um trecho dele travado.
        for code in [32, 33] {
            let mut calls = 0;
            let result = retry_transient(5, pause, || {
                calls += 1;
                Err::<(), _>(Error::from_raw_os_error(code))
            });
            assert_eq!(result.unwrap_err().raw_os_error(), Some(code));
            assert_eq!(calls, 5, "tenta o número combinado de vezes e devolve o erro");
        }

        let mut calls = 0;
        let result = retry_transient(5, pause, || {
            calls += 1;
            Err::<(), _>(Error::from(ErrorKind::NotFound))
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

    /// Pasta vazia e única por teste, apagada pelo próprio teste ao fim.
    fn fresh_dir(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("keep-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn load(path: &Path) -> Config {
        Config::load_from(path, |path| fs::read(path)).unwrap()
    }

    /// Segura o arquivo como um antivírus ou um programa de cópia: os outros só podem fazer
    /// o que `share` permite (0, nada; 1, ler).
    fn hold(path: &Path, share: u32) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(share).open(path).unwrap()
    }

    #[test]
    fn a_config_held_for_an_instant_is_still_read() {
        let root = fresh_dir("held-config");
        let path = root.join("config.toml");
        let saved = Config { fps: 30, sounds: false, ..Default::default() };
        fs::write(&path, toml::to_string_pretty(&saved).unwrap()).unwrap();
        let mut held = Some(hold(&path, 0));
        let mut attempts = 0;
        let config = Config::load_from(&path, |path| {
            attempts += 1;
            if attempts == 3 {
                held = None;
            }
            fs::read(path)
        });
        assert_eq!(config.unwrap(), saved);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_config_that_stays_held_is_an_error_not_the_default() {
        let root = fresh_dir("stuck-config");
        let path = root.join("config.toml");
        fs::write(&path, "fps = 30").unwrap();
        let held = hold(&path, 0);
        assert!(Config::load_from(&path, |path| fs::read(path)).is_err());
        drop(held);
        assert_eq!(load(&path).fps, 30, "volta sozinha na próxima abertura");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn preferences_out_of_reach_are_never_taken_for_the_default() {
        assert!(Config::load_in(Err(anyhow::anyhow!("sem APPDATA"))).is_err());
        let root = fresh_dir("out-of-reach");
        assert_eq!(Config::load_in(Ok(root.clone())).unwrap(), Config::default(), "sem arquivo");
        fs::write(root.join("config.toml"), "fps = 30").unwrap();
        let held = hold(&root.join("config.toml"), 0);
        assert!(Config::load_in(Ok(root.clone())).is_err());
        drop(held);
        assert_eq!(Config::load_in(Ok(root.clone())).unwrap().fps, 30);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_invalid_config_that_could_not_be_kept_aside_is_an_error_too() {
        let root = fresh_dir("stuck-invalid");
        let path = root.join("config.toml");
        fs::write(&path, "fps = [").unwrap();
        // Dá para ler, mas não para trocar de nome.
        let held = hold(&path, 1);
        assert!(Config::load_from(&path, |path| fs::read(path)).is_err());
        drop(held);
        assert_eq!(fs::read_to_string(&path).unwrap(), "fps = [");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_invalid_config_is_kept_aside_not_erased() {
        let root = fresh_dir("invalid-config");
        let path = root.join("config.toml");
        fs::write(&path, "fps = \"rápido\"").unwrap();
        assert_eq!(load(&path), Config::default());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(root.join(INVALID_NAME)).unwrap(), "fps = \"rápido\"");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_variant_that_does_not_exist_is_kept_aside_too() {
        let root = fresh_dir("invalid-variant");
        let path = root.join("config.toml");
        fs::write(&path, "resolution = \"8k\"\nfps = 30").unwrap();
        assert_eq!(load(&path), Config::default());
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(root.join(INVALID_NAME)).unwrap(),
            "resolution = \"8k\"\nfps = 30"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_broken_toml_is_kept_aside_too() {
        let root = fresh_dir("broken-toml");
        let path = root.join("config.toml");
        fs::write(&path, "fps = [").unwrap();
        assert_eq!(load(&path), Config::default());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(root.join(INVALID_NAME)).unwrap(), "fps = [");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_kept_aside_too() {
        let root = fresh_dir("not-utf8");
        let path = root.join("config.toml");
        // "fps = 30" em UTF-16 com BOM, como o Bloco de Notas pode salvar.
        let bytes: Vec<u8> = [0xFEFF_u16]
            .into_iter()
            .chain("fps = 30".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(load(&path), Config::default());
        assert!(!path.exists());
        assert_eq!(fs::read(root.join(INVALID_NAME)).unwrap(), bytes);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_valid_config_is_left_alone() {
        let root = fresh_dir("valid-config");
        let path = root.join("config.toml");
        let saved = Config { fps: 30, sounds: false, ..Default::default() };
        fs::write(&path, toml::to_string_pretty(&saved).unwrap()).unwrap();
        assert_eq!(load(&path), saved);
        assert!(path.exists());
        assert!(!root.join(INVALID_NAME).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_stretch_is_ignored_and_not_saved_again() {
        let preferences =
            "resolution = 'source'\nfps = 30\nmax_bitrate_kbps = 7500\n[audio]\nvolume = 175";
        for field in ["stretch = false", "stretch = true", ""] {
            let root = fresh_dir("legacy-stretch");
            let path = root.join("config.toml");
            fs::write(&path, format!("{field}\n{preferences}")).unwrap();
            let config = load(&path);
            assert!(!root.join(INVALID_NAME).exists());
            let _ = fs::remove_dir_all(&root);
            assert_eq!((config.resolution, config.fps), (Resolution::P1440, 30));
            assert_eq!((config.max_bitrate_kbps, config.audio.volume), (7_500, 175));
            let saved = toml::to_string_pretty(&config).unwrap();
            let fields: toml::Table = toml::from_str(&saved).unwrap();
            assert!(!fields.contains_key("stretch"), "{field}");
            assert_eq!(toml::from_str::<Config>(&saved).unwrap(), config);
        }
    }

    #[test]
    fn a_missing_config_gives_the_default_and_creates_nothing() {
        let root = fresh_dir("missing-config");
        assert_eq!(load(&root.join("config.toml")), Config::default());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_invalid_file_replaces_the_first_one() {
        let root = fresh_dir("second-invalid");
        let path = root.join("config.toml");
        fs::write(&path, "fps = \"primeiro\"").unwrap();
        load(&path);
        fs::write(&path, "fps = \"segundo\"").unwrap();
        assert_eq!(load(&path), Config::default());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(root.join(INVALID_NAME)).unwrap(), "fps = \"segundo\"");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_chosen_discord_server_is_saved_only_when_there_is_one() {
        let mut config = Config::default();
        assert!(!toml::to_string_pretty(&config).unwrap().contains("guild_id"));
        config.guild_id = Some("300000000000000003".into());
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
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
    fn the_capture_method_saved_by_older_versions_is_carried_over() {
        let root = fresh_dir("capture-method");
        let path = root.join("config.toml");
        let load = |text: &str| {
            fs::write(&path, text).unwrap();
            load(&path)
        };
        // "standard" era gravado mesmo sem ninguém escolher.
        let old = load("monitor_capture = \"standard\"");
        assert_eq!(old.monitor_capture, MonitorCapture::Auto);
        let chosen = load("monitor_capture = \"compatibility\"");
        assert_eq!(
            chosen,
            Config { monitor_capture: MonitorCapture::Compatibility, ..Default::default() }
        );
        // A escolha nova vale mais que a chave antiga.
        let newer = load("capture_method = \"standard\"\nmonitor_capture = \"compatibility\"");
        assert_eq!(newer.monitor_capture, MonitorCapture::Standard);
        // Só a chave nova é gravada: uma versão antiga não recusa o arquivo.
        let text = toml::to_string_pretty(&chosen).unwrap();
        assert!(text.contains("capture_method = \"compatibility\""), "{text}");
        assert!(!text.contains("monitor_capture"), "{text}");
        let _ = fs::remove_dir_all(&root);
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
        let mut above: Config = toml::from_str("max_bitrate_kbps = 20000").unwrap();
        above.sanitize();
        assert_eq!(above.max_bitrate_kbps, MAX_BITRATE_KBPS);
        assert_eq!(config.resolution, Resolution::P1080);
        assert_eq!(config.monitor_capture, MonitorCapture::Auto);
        assert_eq!(config.audio.volume, 100);
        // Quem atualiza continua com o aviso ligado.
        assert!(config.announce);
        let mut loud: Config = toml::from_str("[audio]\nvolume = 999").unwrap();
        loud.sanitize();
        assert_eq!(loud.audio.volume, MAX_VOLUME);
    }

    #[test]
    fn app_names_typed_by_hand_match_the_running_programs() {
        let mut config: Config = toml::from_str(
            "[audio]\nmode = \"system_except\"\nexcept = \" WhatsApp.Root.exe \"\n\
             apps = [\"Chrome.exe\", \" chrome.exe\", \"jogo.exe\"]",
        )
        .unwrap();
        config.sanitize();
        assert_eq!(config.audio.except.as_deref(), Some("whatsapp.root.exe"));
        assert_eq!(Vec::from_iter(&config.audio.apps), ["chrome.exe", "jogo.exe"]);
    }

    #[test]
    fn each_quality_has_its_own_ceiling() {
        use Resolution::*;
        let scale = [
            (P720, 30, 3_500),
            (P720, 60, 6_000),
            (P1080, 30, 7_000),
            (P1080, 60, 11_000),
            (P1440, 30, 11_000),
            (P1440, 60, 18_000),
            (P2160, 30, 22_000),
        ];
        for (resolution, fps, kbps) in scale {
            assert_eq!(resolution.ceiling_kbps(fps), kbps, "{resolution:?} {fps}");
            let (width, height) = resolution.bounds();
            assert_eq!(Resolution::containing(width, height), resolution);
            assert_eq!(Resolution::containing(height, width), resolution);
        }
        assert_eq!(Resolution::containing(640, 360), P720);
        assert_eq!(Resolution::containing(2560, 1072), P1440);
        assert_eq!(Resolution::containing(3440, 1440), P2160);
    }

    #[test]
    fn only_the_heavy_qualities_step_down_and_always_to_the_same_rate() {
        use Resolution::*;
        assert_eq!(P1440.fitting(60, 11_000), P1080);
        assert_eq!(P2160.fitting(30, 11_000), P1440);
        assert_eq!(P1440.fitting(60, 11_500), P1440);
        assert_eq!(P2160.fitting(30, 22_000), P2160);
        for resolution in Resolution::ALL {
            for fps in [30, resolution.max_fps()] {
                let sent = resolution.fitting(fps, 1_500);
                assert!(sent.ceiling_kbps(fps) <= STEP_KBPS, "{resolution:?} {fps}");
                if resolution.ceiling_kbps(fps) <= STEP_KBPS {
                    assert_eq!(sent, resolution);
                }
            }
        }
    }

    #[test]
    fn four_k_sends_30_fps_and_remembers_the_preference() {
        let mut config = Config { resolution: Resolution::P2160, ..Default::default() };
        assert_eq!((config.sent_fps(), config.fps), (30, 60));
        assert_eq!(config.sent_limit_kbps(), 22_000);
        config.resolution = Resolution::P1440;
        assert_eq!((config.sent_fps(), config.sent_limit_kbps()), (60, 18_000));
        config.max_bitrate_kbps = 5_000;
        assert_eq!(config.sent_limit_kbps(), 5_000);
    }

    #[test]
    fn the_room_limit_starts_at_the_maximum_and_is_kept_in_range() {
        let load = |text: &str| {
            let mut config: Config = toml::from_str(text).unwrap();
            config.sanitize();
            config
        };
        assert_eq!(load("fps = 60").room_limit_kbps, UPLOAD_BUDGET_KBPS);
        assert_eq!(load("room_limit_kbps = 1").room_limit_kbps, MIN_ROOM_KBPS);
        assert_eq!(load("room_limit_kbps = 900000").room_limit_kbps, UPLOAD_BUDGET_KBPS);
        let chosen = Config { room_limit_kbps: 20_000, ..Default::default() };
        assert_eq!(load(&toml::to_string_pretty(&chosen).unwrap()), chosen);
    }

    #[test]
    fn the_old_default_limit_becomes_automatic_and_a_lower_one_is_kept() {
        let load = |text: &str| {
            let mut config: Config = toml::from_str(text).unwrap();
            config.sanitize();
            config
        };
        assert_eq!(load("max_bitrate_kbps = 11000").max_bitrate_kbps, MAX_BITRATE_KBPS);
        let lower = load("max_bitrate_kbps = 7500");
        assert_eq!(lower.max_bitrate_kbps, 7_500);
        // 11 Mbps escolhidos nesta versão continuam valendo depois de reabrir.
        let chosen = Config { max_bitrate_kbps: 11_000, ..Default::default() };
        let text = toml::to_string_pretty(&chosen).unwrap();
        assert_eq!(load(&text), chosen);
        assert!(!toml::to_string_pretty(&lower).unwrap().contains("max_bitrate_kbps"));
    }

    #[test]
    fn old_audio_settings_keep_the_volume_of_both_active_sources() {
        let mut config: Config =
            toml::from_str("[audio]\nmode = 'system'\nmicrophone = true\nvolume = 175").unwrap();
        config.sanitize();
        assert_eq!(config.audio.mode, AudioMode::System);
        assert!(config.audio.microphone);
        assert_eq!(config.audio.volume, 175);

        let saved = toml::to_string_pretty(&config.audio).unwrap();
        let fields: toml::Table = toml::from_str(&saved).unwrap();
        assert_eq!(fields.get("microphone_volume").and_then(toml::Value::as_integer), Some(175));
        assert_eq!(fields.get("programs_muted").and_then(toml::Value::as_bool), Some(false));
        let fresh: Config = toml::from_str("[audio]\nvolume = 175").unwrap();
        assert_eq!(fresh.audio.microphone_volume, 100);
    }

    #[test]
    fn a_previously_silent_microphone_stays_silent_after_the_update() {
        let config: Config = toml::from_str("[audio]\nvolume = 0\nmicrophone = true").unwrap();
        assert!(config.audio.microphone);
        assert_eq!(config.audio.microphone_volume, 0);
    }

    #[test]
    fn microphone_volume_is_clamped_and_muting_keeps_the_saved_program_volume() {
        let mut config: Config =
            toml::from_str("[audio]\nvolume = 225\nmicrophone_volume = 999\nprograms_muted = true")
                .unwrap();
        config.sanitize();
        let saved = toml::to_string_pretty(&config).unwrap();
        let saved: toml::Table = toml::from_str(&saved).unwrap();
        let audio = saved["audio"].as_table().unwrap();
        assert_eq!(audio["volume"].as_integer(), Some(225));
        assert_eq!(audio.get("microphone_volume").and_then(toml::Value::as_integer), Some(300));
        assert_eq!(audio.get("programs_muted").and_then(toml::Value::as_bool), Some(true));
    }

    #[test]
    fn a_saved_window_size_is_read_back_and_kept_above_the_minimum() {
        let root = fresh_dir("window-size");
        let path = root.join("config.toml");
        fs::write(&path, "window_size = [300, 900]\n").unwrap();
        assert_eq!(load(&path).window_size, Some([440, 900]));
        assert_eq!(Config::default().window_size, None);
        let _ = fs::remove_dir_all(&root);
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
