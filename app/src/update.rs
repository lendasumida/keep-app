//! Atualizações oficiais: manifesto assinado, download limitado e troca do executável
//! pelo próprio app, voltando à versão anterior se a nova não abrir.

use crate::{config::retry_transient, server::https_agent_with_timeout};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const REPOSITORY: Option<&str> = option_env!("KEEP_GITHUB_REPOSITORY");
const PUBLIC_KEY: Option<&str> = option_env!("KEEP_UPDATE_PUBLIC_KEY");
const LIMIT: u64 = 128 * 1024 * 1024;
/// Nome do executável publicado nas Releases.
pub const PACKAGE: &str = "keep-portable.exe";
/// Pasta temporária ao lado do executável: na mesma unidade, a troca é só renomear.
const STAGE: &str = ".keep-update";
/// Argumento com que a versão nova é aberta; ela confirma criando o arquivo indicado.
const ACK_FLAG: &str = "--keep-update-ack";
const START_TIMEOUT: Duration = Duration::from_secs(45);
const INCOMPLETE: &str = "a Release ainda não contém todos os arquivos de atualização";

#[derive(Clone, Debug)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Clone, Debug)]
pub struct Release {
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
    // A página de Releases, e não a API: a API aceita só 60 consultas por hora sem login,
    // por IP, e cada abertura do app gastava uma. O redirecionamento leva à tag mais nova
    // sem passar por esse limite.
    let response = https_agent_with_timeout(Duration::from_secs(15))
        .get(format!("https://github.com/{repository}/releases/latest"))
        .config()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .call()?;
    let header = |name: &str| {
        response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned)
    };
    let (location, retry_after) = (header("location"), header("retry-after"));
    let release = read_latest_response(
        response.status().as_u16(),
        location.as_deref(),
        retry_after.as_deref(),
        repository,
    )?;
    Ok(is_newer(release.version.trim_start_matches('v'), env!("CARGO_PKG_VERSION"))
        .then_some(release))
}

/// O GitHub recusou a consulta por excesso de pedidos.
#[derive(Debug)]
pub struct RateLimited {
    /// Quanto falta para poder consultar de novo, quando o GitHub informa.
    pub wait: Option<Duration>,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("o GitHub limitou as consultas")
    }
}

impl std::error::Error for RateLimited {}

/// Decide o que a resposta de `github.com/{repository}/releases/latest` significa. Sem
/// rede, para poder ser testada. O redirecionamento aponta para `releases/tag/{versão}`;
/// os arquivos da atualização saem dessa mesma tag. O agente não trata o status como
/// erro, então ele precisa ser conferido aqui.
fn read_latest_response(
    status: u16,
    location: Option<&str>,
    retry_after: Option<&str>,
    repository: &str,
) -> Result<Release> {
    if (300..400).contains(&status) {
        if location == Some(&format!("https://github.com/{repository}/releases")) {
            bail!("nenhuma versão publicada");
        }
        let prefix = format!("https://github.com/{repository}/releases/tag/");
        let tag = location.and_then(|to| to.strip_prefix(&prefix));
        return match tag {
            Some(tag) if plain_part(tag) => {
                Ok(Release { version: tag.to_owned(), assets: release_assets(repository, tag) })
            }
            _ => bail!("resposta inesperada do GitHub"),
        };
    }
    // Um 429 é sempre pedido de espera; um 403 só vale como limite quando traz a espera.
    if status == 429 || (status == 403 && retry_after.is_some()) {
        let wait = retry_after.and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_secs);
        return Err(RateLimited { wait }.into());
    }
    bail!("o GitHub respondeu com o código {status}")
}

/// Os arquivos da atualização, nos endereços de download da tag. Se algum faltar na
/// Release, o download é que recusa.
fn release_assets(repository: &str, version: &str) -> Vec<Asset> {
    [PACKAGE, "update.json", "update.sig"]
        .into_iter()
        .map(|name| Asset {
            name: name.into(),
            browser_download_url: format!(
                "https://github.com/{repository}/releases/download/{version}/{name}"
            ),
        })
        .collect()
}

/// Um pedaço de endereço sem barras, consultas nem âncoras.
fn plain_part(text: &str) -> bool {
    !text.is_empty() && !text.contains(['/', '\\', '?', '#'])
}

fn is_newer(candidate: &str, current: &str) -> bool {
    fn parse(version: &str) -> Option<[u64; 3]> {
        let mut parts = version.split('.').map(|p| p.parse().ok());
        let parsed = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(parsed)
    }
    matches!((parse(candidate), parse(current)), (Some(a), Some(b)) if a > b)
}

/// O endereço do arquivo `name` na Release `version`, e nenhum outro: nada de texto a mais
/// (consulta, caminho) depois do nome.
fn valid_asset_url(repository: &str, version: &str, name: &str, url: &str) -> bool {
    !repository.is_empty()
        && plain_part(version)
        && plain_part(name)
        && url == format!("https://github.com/{repository}/releases/download/{version}/{name}")
}

fn asset<'a>(release: &'a Release, name: &str) -> Result<&'a Asset> {
    let mut matches = release.assets.iter().filter(|a| a.name == name);
    let result = matches.next().context(INCOMPLETE)?;
    ensure!(matches.next().is_none(), "arquivo duplicado na Release");
    let repository = REPOSITORY.context("repositório não configurado")?;
    ensure!(
        valid_asset_url(repository, &release.version, name, &result.browser_download_url),
        "endereço de atualização não autorizado"
    );
    Ok(result)
}

/// Só se instala uma versão mais nova que a que está aberta.
fn ensure_upgrade(candidate: &str, current: &str) -> Result<()> {
    ensure!(is_newer(candidate, current), "esta versão já está instalada");
    Ok(())
}

/// O pacote baixado precisa ter o SHA-256 do manifesto assinado antes de ir para o disco.
fn check_package(package: &[u8], expected_sha256: &str) -> Result<()> {
    ensure!(sha256_hex(package) == expected_sha256, "o pacote está corrompido");
    Ok(())
}

/// Prazos de um download. Não há teto para o total: quem tem conexão lenta termina,
/// desde que os bytes continuem chegando.
#[derive(Clone, Copy)]
struct Deadlines {
    /// Para achar o endereço e, depois, para conectar (TLS incluído).
    setup: Duration,
    /// Sem receber nada por este tempo, o download falhou.
    idle: Duration,
}

const DOWNLOAD_DEADLINES: Deadlines =
    Deadlines { setup: Duration::from_secs(15), idle: Duration::from_secs(60) };

fn download(asset: &Asset, limit: u64, progress: impl FnMut(u64)) -> Result<Vec<u8>> {
    // O prazo total do agente é descartado em `receive`; o resto (só HTTPS, TLS) vale.
    let agent = https_agent_with_timeout(DOWNLOAD_DEADLINES.idle);
    receive(&agent, asset, DOWNLOAD_DEADLINES, limit, progress)
}

/// Recebe o arquivo com o agente dado. Separada de `download` para o teste usar um
/// servidor local e prazos curtos.
fn receive(
    agent: &ureq::Agent,
    asset: &Asset,
    deadlines: Deadlines,
    limit: u64,
    mut progress: impl FnMut(u64),
) -> Result<Vec<u8>> {
    let mut response = agent
        .get(&asset.browser_download_url)
        .config()
        .timeout_global(None)
        .timeout_resolve(Some(deadlines.setup))
        .timeout_connect(Some(deadlines.setup))
        // O pedido e os cabeçalhos são curtos: aqui o prazo é para a etapa inteira.
        .timeout_send_request(Some(deadlines.idle))
        .timeout_recv_response(Some(deadlines.idle))
        // No corpo o prazo recomeça a cada leitura da rede.
        .timeout_per_read(Some(deadlines.idle))
        .build()
        .call()?;
    ensure!(response.status().as_u16() != 404, INCOMPLETE);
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

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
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

pub fn prepare(release: &Release, progress: impl FnMut(u64)) -> Result<Prepared> {
    let key = PUBLIC_KEY
        .context("este build não tem a chave de atualização; baixe uma versão oficial")?;
    let bytes = download(asset(release, "update.json")?, 64 * 1024, |_| {})?;
    let signature = download(asset(release, "update.sig")?, 64, |_| {})?;
    let manifest = verify_manifest(&bytes, &signature, key)?;
    let version = release.version.trim_start_matches('v');
    ensure!(manifest.version == version, "versão do manifesto incorreta");
    let entry =
        manifest.files.iter().find(|f| f.name == PACKAGE).context("pacote ausente no manifesto")?;
    // O próprio arquivo em execução é substituído, mesmo que tenha sido renomeado.
    let mut prepared =
        reserve_upgrade(&manifest.version, env!("CARGO_PKG_VERSION"), std::env::current_exe()?)?;
    let package = download(asset(release, PACKAGE)?, LIMIT, progress)?;
    store_verified(&mut prepared, &package, &entry.sha256)?;
    Ok(prepared)
}

/// Recusa versão que não é mais nova antes de criar qualquer arquivo.
fn reserve_upgrade(candidate: &str, current: &str, target: PathBuf) -> Result<Prepared> {
    ensure_upgrade(candidate, current)?;
    Prepared::reserve(target)
}

/// Só grava o pacote depois de conferir o hash do manifesto assinado.
fn store_verified(prepared: &mut Prepared, package: &[u8], expected_sha256: &str) -> Result<()> {
    check_package(package, expected_sha256)?;
    prepared.store(package)
}

/// Apaga a pasta de atualização, a menos que ela esteja em uso. A trava de uma
/// atualização em andamento e um executável aberto não podem ser apagados; nesse caso
/// nada mais é tocado.
fn discard(stage: &Path) -> bool {
    for name in ["lock", "previous.exe"] {
        match fs::remove_file(stage.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    fs::remove_dir_all(stage).is_ok()
}

fn stage_of(target: &Path) -> Result<PathBuf> {
    Ok(target.parent().context("pasta do app ausente")?.join(STAGE))
}

/// Atualização em preparo ou pronta. Largar o valor descarta os arquivos dela.
pub struct Prepared {
    stage: PathBuf,
    target: PathBuf,
    hash: String,
    /// Impede que outra janela do Keep apague esta preparação.
    lock: Option<File>,
    /// A versão anterior não voltou ao lugar: a pasta é a única cópia dela.
    preserve: bool,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.preserve {
            self.lock = None;
            discard(&self.stage);
        }
    }
}

impl Prepared {
    /// Uma atualização "pronta" sem arquivos, para os testes da janela.
    #[cfg(debug_assertions)]
    pub fn inert() -> Self {
        Self {
            stage: PathBuf::new(),
            target: PathBuf::new(),
            hash: String::new(),
            lock: None,
            // Não há o que descartar ao largar.
            preserve: true,
        }
    }

    /// Reserva a pasta antes do download, para falhar cedo se não der para gravar.
    fn reserve(target: PathBuf) -> Result<Self> {
        let stage = stage_of(&target)?;
        // Sobra de uma tentativa interrompida.
        discard(&stage);
        fs::create_dir(&stage).context("não é possível preparar a atualização nesta pasta; confira as permissões ou se há outra atualização em andamento")?;
        let mut prepared = Self { stage, target, hash: String::new(), lock: None, preserve: false };
        let lock = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(prepared.stage.join("lock"))?;
        prepared.lock = Some(lock);
        Ok(prepared)
    }

    fn store(&mut self, package: &[u8]) -> Result<()> {
        let mut out = File::create(self.stage.join("payload.exe"))?;
        out.write_all(package)?;
        out.sync_all()?;
        self.hash = sha256_hex(package);
        Ok(())
    }

    /// Troca o executável e abre a versão nova. Em caso de sucesso, quem chamou deve
    /// fechar o app; em caso de erro, a versão anterior já voltou ao lugar.
    /// Bloqueia: chame fora da thread da interface.
    pub fn apply(mut self) -> Result<()> {
        self.apply_within(START_TIMEOUT)
    }

    fn apply_within(&mut self, timeout: Duration) -> Result<()> {
        let payload = self.stage.join("payload.exe");
        ensure!(
            sha256_hex(&fs::read(&payload)?) == self.hash,
            "o pacote foi alterado após o download"
        );
        // O Windows deixa renomear um executável aberto, mas o antivírus pode segurá-lo
        // por instantes.
        rename_with_retry(&self.target, &self.stage.join("previous.exe"))
            .context("não foi possível substituir o executável")?;
        rename_with_retry(&payload, &self.target)
            .context("não foi possível instalar a versão nova")
            .and_then(|()| start_and_confirm(&self.target, &self.stage.join("ready"), timeout))
            .map_err(|error| self.restore(error))
    }

    fn restore(&mut self, cause: anyhow::Error) -> anyhow::Error {
        // A versão nova pode nem existir mais, por exemplo se o antivírus a removeu.
        let _ = rename_with_retry(&self.target, &self.stage.join("failed.exe"));
        let previous = self.stage.join("previous.exe");
        match rename_with_retry(&previous, &self.target) {
            Ok(()) => cause,
            Err(error) => {
                self.preserve = true;
                cause
                    .context(format!("a versão anterior ficou em {} ({error})", previous.display()))
            }
        }
    }
}

/// Cerca de dois segundos de tentativas: o suficiente para uma verificação do antivírus.
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    retry_transient(25, Duration::from_millis(80), || fs::rename(from, to))
}

fn start_and_confirm(target: &Path, ready: &Path, timeout: Duration) -> Result<()> {
    let mut command = Command::new(target);
    command.arg(ACK_FLAG).arg(ready);
    if let Some(dir) = target.parent() {
        command.current_dir(dir);
    }
    let mut app = command.spawn().context("o Windows não deixou abrir a versão nova")?;
    let deadline = Instant::now() + timeout;
    loop {
        let exited = matches!(app.try_wait(), Ok(Some(_)));
        // Conferida depois da saída: confirmar e fechar em seguida ainda vale.
        if ready.is_file() {
            return Ok(());
        }
        if exited || Instant::now() > deadline {
            let _ = app.kill();
            let _ = app.wait();
            bail!("a versão nova não confirmou que abriu");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn own_stage() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|exe| stage_of(&exe).ok())
}

/// Esta versão foi aberta pelo atualizador, e a anterior espera a confirmação dela.
pub fn started_by_updater() -> bool {
    own_stage()
        .is_some_and(|stage| asks_confirmation(std::env::args_os().skip(1), &stage.join("ready")))
}

/// `args` sem o nome do programa.
fn asks_confirmation(mut args: impl Iterator<Item = OsString>, ready: &Path) -> bool {
    args.next().as_deref() == Some(OsStr::new(ACK_FLAG))
        && args.next().is_some_and(|path| Path::new(&path) == ready)
}

/// Chamado depois de criar a interface: confirma ao atualizador que esta versão abriu
/// e limpa a pasta de atualização quando a anterior já tiver saído.
pub fn finish_startup() {
    let Some(stage) = own_stage() else {
        return;
    };
    let ready = stage.join("ready");
    if started_by_updater() {
        let _ = fs::write(&ready, b"ready");
    }
    if !stage.is_dir() {
        return;
    }
    let cleanup = std::thread::Builder::new().name("update-cleanup".into()).spawn(move || {
        // Dá tempo a quem atualizou de ler a confirmação, inclusive o script da 0.1.4.
        std::thread::sleep(Duration::from_secs(5));
        for _ in 0..30 {
            if !stage.is_dir() || discard(&stage) {
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    if let Err(error) = cleanup {
        log::warn!("limpeza da atualização adiada: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "dono/keep";

    fn wait_of(error: &anyhow::Error) -> Option<Option<Duration>> {
        error.downcast_ref::<RateLimited>().map(|limited| limited.wait)
    }

    #[test]
    fn the_latest_redirect_gives_the_tag_and_its_three_files() {
        let location = "https://github.com/dono/keep/releases/tag/v9.9.9";
        let release = read_latest_response(302, Some(location), None, REPO).unwrap();
        assert_eq!(release.version, "v9.9.9");
        let names: Vec<_> = release.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, [PACKAGE, "update.json", "update.sig"]);
        for asset in &release.assets {
            assert!(
                valid_asset_url(REPO, &release.version, &asset.name, &asset.browser_download_url),
                "{}",
                asset.browser_download_url
            );
        }
    }

    #[test]
    fn a_redirect_to_another_repository_or_odd_tag_is_refused() {
        for bad in [
            "https://github.com/outro/keep/releases/tag/v9.9.9",
            "https://github.com/dono/keep/releases/tag/v1/../x",
            "https://github.com/dono/keep/releases/tag/v9.9.9?x=1",
            "https://github.com/dono/keep/releases/tag/",
            "/dono/keep/releases/tag/v9.9.9",
        ] {
            let error = read_latest_response(302, Some(bad), None, REPO).unwrap_err();
            assert!(error.to_string().contains("resposta inesperada"), "{bad}: {error}");
        }
        assert!(read_latest_response(302, None, None, REPO).is_err(), "sem Location");
    }

    #[test]
    fn a_429_is_a_rate_limit_with_the_retry_after_wait() {
        let error = read_latest_response(429, None, Some("30"), REPO).unwrap_err();
        assert_eq!(wait_of(&error), Some(Some(Duration::from_secs(30))), "429 com retry-after");
        let error = read_latest_response(429, None, None, REPO).unwrap_err();
        assert_eq!(wait_of(&error), Some(None), "429 sem espera informada");
    }

    #[test]
    fn a_403_without_a_wait_is_not_a_rate_limit() {
        let error = read_latest_response(403, None, None, REPO).unwrap_err();
        assert!(wait_of(&error).is_none(), "403 sem espera não é limitação");
        assert!(error.to_string().contains("403"), "mensagem: {error}");
    }

    #[test]
    fn a_repository_without_a_release_says_so() {
        // Sem versão publicada, o GitHub redireciona para a lista vazia.
        let list = "https://github.com/dono/keep/releases";
        let error = read_latest_response(302, Some(list), None, REPO).unwrap_err();
        assert!(error.to_string().contains("nenhuma versão publicada"), "{error}");
    }

    #[test]
    fn a_file_missing_from_the_release_is_explained() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update.sig", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        });
        let asset = Asset { name: "update.sig".into(), browser_download_url: url };
        let error = receive(&plain_agent(), &asset, SHORT, 1024, |_| {}).unwrap_err();
        assert!(error.to_string().contains("ainda não contém todos os arquivos"), "{error}");
    }

    #[test]
    fn other_statuses_report_the_code() {
        // Um repositório que não existe responde 404.
        let error = read_latest_response(404, None, None, REPO).unwrap_err();
        assert!(wait_of(&error).is_none(), "404 não é limitação");
        assert!(error.to_string().contains("404"), "mensagem: {error}");
    }

    #[test]
    fn asset_addresses_are_exactly_the_release_download_of_that_name() {
        let ok = "https://github.com/dono/keep/releases/download/v1.2.3/update.json";
        assert!(valid_asset_url("dono/keep", "v1.2.3", "update.json", ok));
        for bad in [
            "https://github.com/dono/keep/releases/download/v1.2.3/update.json?x=1",
            "https://github.com/dono/keep/releases/download/v1.2.3/update.json/../x",
            "https://github.com/dono/keep/releases/download/v1.2.3/other.json",
            "https://github.com/dono/keep/releases/download/v1.2.4/update.json",
            "https://github.com/outro/keep/releases/download/v1.2.3/update.json",
            "http://github.com/dono/keep/releases/download/v1.2.3/update.json",
            "https://github.com.evil.example/dono/keep/releases/download/v1.2.3/update.json",
        ] {
            assert!(!valid_asset_url("dono/keep", "v1.2.3", "update.json", bad), "{bad}");
        }
        assert!(!valid_asset_url("", "v1.2.3", "update.json", ok));
        assert!(!valid_asset_url("dono/keep", "v1/../2", "update.json", ok));
        assert!(!valid_asset_url("dono/keep", "v1.2.3", "a/b", ok));
    }

    #[test]
    fn only_a_newer_version_than_the_running_one_is_installed() {
        assert!(ensure_upgrade("9.9.9", "0.3.6").is_ok());
        assert!(ensure_upgrade("0.3.6", "0.3.6").is_err());
        assert!(ensure_upgrade("0.3.5", "0.3.6").is_err());
        assert!(ensure_upgrade("not-a-version", "0.3.6").is_err());
    }

    #[test]
    fn a_package_must_match_the_signed_hash_before_it_touches_the_disk() {
        let hash = sha256_hex(b"abc");
        assert!(check_package(b"abc", &hash).is_ok());
        assert!(check_package(b"abd", &hash).is_err());
        assert!(check_package(b"abc", &hash.to_uppercase()).is_err(), "o manifesto usa minúsculas");
        assert!(check_package(b"", &hash).is_err());
    }

    fn scratch(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("keep {label} {}", rand::random::<u32>()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn a_package_that_does_not_match_is_not_written_to_the_stage() {
        let root = scratch("hash-order");
        let mut prepared = Prepared::reserve(root.join("keep.exe")).unwrap();
        let wrong = sha256_hex(b"outro");
        assert!(store_verified(&mut prepared, b"abc", &wrong).is_err());
        assert!(!root.join(STAGE).join("payload.exe").exists(), "gravou antes de conferir");
        store_verified(&mut prepared, b"abc", &sha256_hex(b"abc")).unwrap();
        assert!(root.join(STAGE).join("payload.exe").is_file());
        drop(prepared);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_old_version_is_refused_before_the_stage_exists() {
        let root = scratch("downgrade");
        let target = root.join("keep.exe");
        assert!(reserve_upgrade("0.3.5", "0.3.6", target.clone()).is_err());
        assert!(!root.join(STAGE).exists(), "reservou a pasta antes de recusar");
        let prepared = reserve_upgrade("0.3.7", "0.3.6", target).unwrap();
        assert!(root.join(STAGE).is_dir());
        drop(prepared);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_file_held_for_a_moment_does_not_stop_the_swap_or_the_rollback() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = scratch("held");
        let target = root.join("keep.exe");
        fs::write(&target, b"antigo").unwrap();
        let mut prepared = Prepared::reserve(target.clone()).unwrap();
        prepared.store(b"isto nao e um programa").unwrap();
        // Como um antivírus: o executável fica aberto sem compartilhamento por instantes.
        let held = OpenOptions::new().read(true).share_mode(0).open(&target).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let error = prepared.apply_within(Duration::from_secs(3)).unwrap_err();
        release.join().unwrap();
        // A troca passou depois da espera; só a abertura da versão nova falhou.
        let shown = format!("{error:#}");
        assert!(!shown.contains("substituir o executável"), "{shown}");
        assert!(shown.contains("abrir a versão nova"), "{shown}");
        assert_eq!(fs::read(&target).unwrap(), b"antigo", "voltou a versão anterior");
        drop(prepared);
        fs::remove_dir_all(root).unwrap();
    }

    const SHORT: Deadlines =
        Deadlines { setup: Duration::from_secs(5), idle: Duration::from_millis(1500) };

    /// Servidor local que anuncia `announced` bytes e entrega um bloco a cada `pause`.
    /// Depois do último bloco a conexão fica aberta, sem mandar nada, até o cliente sair.
    fn slow_server(announced: usize, blocks: usize, pause: Duration) -> Asset {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/pacote", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {announced}\r\n\r\n");
            if stream.write_all(head.as_bytes()).is_err() {
                return;
            }
            for _ in 0..blocks {
                std::thread::sleep(pause);
                if stream.write_all(&[b'k'; 1024]).is_err() {
                    return;
                }
            }
            // Um teto no servidor: o teste que não tiver prazo falha em vez de travar.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
            let _ = stream.read(&mut byte);
        });
        Asset { name: PACKAGE.into(), browser_download_url: url }
    }

    fn plain_agent() -> ureq::Agent {
        // O prazo total curto do agente precisa ser descartado pelo download.
        crate::server::http_agent_with_timeout(Duration::from_secs(1))
    }

    #[test]
    fn a_slow_body_without_long_pauses_finishes() {
        // 3 s no total: o dobro do prazo de inatividade e o triplo do prazo do agente. Cada
        // pausa é um sexto da inatividade: uma máquina ocupada não derruba o teste.
        let asset = slow_server(12 * 1024, 12, Duration::from_millis(250));
        let mut seen = 0;
        let body = receive(&plain_agent(), &asset, SHORT, 64 * 1024, |total| seen = total).unwrap();
        assert_eq!(body, vec![b'k'; 12 * 1024]);
        assert_eq!(seen, 12 * 1024, "o progresso acompanha");
    }

    #[test]
    fn a_body_that_stops_arriving_fails() {
        let asset = slow_server(12 * 1024, 3, Duration::from_millis(50));
        let started = Instant::now();
        let error = receive(&plain_agent(), &asset, SHORT, 64 * 1024, |_| {}).unwrap_err();
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(10), "demorou {elapsed:?}");
        assert!(format!("{error:#}").contains("timeout: per read"), "{error:#}");
    }

    #[test]
    fn a_body_larger_than_the_limit_is_still_refused() {
        let asset = slow_server(4 * 1024, 4, Duration::from_millis(10));
        let error = receive(&plain_agent(), &asset, SHORT, 2 * 1024, |_| {}).unwrap_err();
        assert!(error.to_string().contains("grande demais"), "{error:#}");
    }

    #[test]
    fn the_real_download_still_refuses_plain_http() {
        let asset = slow_server(1024, 1, Duration::ZERO);
        let error = download(&asset, 64 * 1024, |_| {}).unwrap_err();
        assert!(
            matches!(error.downcast_ref::<ureq::Error>(), Some(ureq::Error::RequireHttpsOnly(_))),
            "{error:#}"
        );
    }

    #[test]
    fn compares_numerically() {
        assert!(is_newer("0.10.0", "0.9.5"));
        for v in ["0.1.0", "0.0.9", "1.0.0-beta", "1.0"] {
            assert!(!is_newer(v, "0.1.0"));
        }
    }

    #[test]
    fn only_the_updater_argument_counts() {
        let ready = Path::new(r"C:\Keep\.keep-update\ready");
        let asks = |args: &[&str]| asks_confirmation(args.iter().map(OsString::from), ready);
        assert!(asks(&["--keep-update-ack", r"C:\Keep\.keep-update\ready"]));
        assert!(!asks(&["--keep-update-ack", r"C:\Outra\.keep-update\ready"]));
        assert!(!asks(&["--keep-update-ack"]));
        assert!(!asks(&["--outro", r"C:\Keep\.keep-update\ready"]));
        assert!(!asks(&[]));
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

    /// Os valores vêm do OpenSSL, para a chave de teste de 32 bytes 7. Quem já instalou o
    /// Keep confere a próxima versão com o código antigo: a chave pública e a assinatura
    /// não podem mudar quando as bibliotecas forem atualizadas.
    #[test]
    fn signs_and_verifies_exactly_like_the_standard() {
        use ed25519_dalek::{Signer, SigningKey};
        const PUBLIC: &str = "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
        const SIGNATURE: &str = "WnKr96V25bG5Zcwfc8SB5SXCgp/lrpLE0wY5M9FCdWOwpz8DEgeFV8VsgGIb6H+ivSrEsH0QiEDfN9O57ye+CQ==";
        let key = SigningKey::from_bytes(&[7; 32]);
        let bytes = br#"{"version":"0.1.4","files":[]}"#;
        assert_eq!(STANDARD.encode(key.verifying_key().to_bytes()), PUBLIC);
        assert_eq!(STANDARD.encode(key.sign(bytes).to_bytes()), SIGNATURE);
        let signature = STANDARD.decode(SIGNATURE).unwrap();
        assert_eq!(verify_manifest(bytes, &signature, PUBLIC).unwrap().version, "0.1.4");
    }

    /// O manifesto publicado traz o SHA-256 em 64 letras minúsculas, com os zeros.
    #[test]
    fn hashes_the_package_as_lowercase_hex() {
        let root = std::env::temp_dir().join(format!("keep hash {}", rand::random::<u32>()));
        fs::create_dir_all(&root).unwrap();
        let mut prepared = Prepared::reserve(root.join("keep.exe")).unwrap();
        prepared.store(b"abc").unwrap();
        assert_eq!(
            prepared.hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        drop(prepared);
        fs::remove_dir_all(root).unwrap();
    }

    /// Compila um programa mínimo que faz o papel de uma versão do app.
    fn program(dir: &Path, name: &str, body: &str) -> PathBuf {
        let source = dir.join(format!("{name}.rs"));
        fs::write(&source, format!("fn main() {{ {body} }}")).unwrap();
        let exe = dir.join(format!("{name}.exe"));
        let status = Command::new("rustc")
            .args(["--crate-name", "fixture"])
            .arg(&source)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap();
        assert!(status.success());
        exe
    }

    /// Pasta com acento e apóstrofo, com a "versão antiga" aberta, como numa troca real.
    fn running_app(label: &str) -> (PathBuf, PathBuf, std::process::Child) {
        let root = std::env::temp_dir()
            .join(format!("keep update ' ação {label} {}", rand::random::<u32>()));
        fs::create_dir_all(&root).unwrap();
        let old =
            program(&root, "antiga", "std::thread::sleep(std::time::Duration::from_secs(60))");
        let target = root.join("meu keep.exe");
        fs::copy(old, &target).unwrap();
        fs::write(root.join("vizinho.txt"), "preserve-me").unwrap();
        let process = Command::new(&target).spawn().unwrap();
        (root, target, process)
    }

    fn finish(root: PathBuf, mut old: std::process::Child) {
        old.kill().unwrap();
        old.wait().unwrap();
        let stage = root.join(STAGE);
        assert!(!stage.exists() || discard(&stage), "sem o processo antigo a pasta sai");
        assert_eq!(fs::read_to_string(root.join("vizinho.txt")).unwrap(), "preserve-me");
        for _ in 0..50 {
            if fs::remove_dir_all(&root).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("não foi possível limpar {}", root.display());
    }

    #[test]
    fn swaps_a_running_executable_and_waits_for_the_new_one() {
        let (root, target, old) = running_app("troca");
        let new = program(
            &root,
            "nova",
            r#"let args: Vec<_> = std::env::args_os().collect();
               std::fs::write(&args[2], b"ready").unwrap();"#,
        );
        let package = fs::read(new).unwrap();
        let mut prepared = Prepared::reserve(target.clone()).unwrap();
        prepared.store(&package).unwrap();
        prepared.apply_within(Duration::from_secs(20)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), package);
        drop(prepared);
        assert!(root.join(STAGE).join("previous.exe").exists(), "em uso, a cópia fica");
        finish(root, old);
    }

    #[test]
    fn restores_the_previous_version_when_the_new_one_fails() {
        for (label, body) in [
            ("saiu", "std::process::exit(1)"),
            ("travou", "std::thread::sleep(std::time::Duration::from_secs(60))"),
        ] {
            let (root, target, old) = running_app(label);
            let before = fs::read(&target).unwrap();
            let new = program(&root, "nova", body);
            let mut prepared = Prepared::reserve(target.clone()).unwrap();
            prepared.store(&fs::read(new).unwrap()).unwrap();
            assert!(prepared.apply_within(Duration::from_secs(3)).is_err());
            assert_eq!(fs::read(&target).unwrap(), before, "volta o executável anterior");
            drop(prepared);
            assert!(!root.join(STAGE).exists());
            finish(root, old);
        }
    }

    #[test]
    fn restores_when_windows_refuses_to_start_the_new_file() {
        let (root, target, old) = running_app("recusado");
        let before = fs::read(&target).unwrap();
        let mut prepared = Prepared::reserve(target.clone()).unwrap();
        prepared.store(b"isto nao e um programa").unwrap();
        assert!(prepared.apply_within(Duration::from_secs(3)).is_err());
        assert_eq!(fs::read(&target).unwrap(), before);
        drop(prepared);
        assert!(!root.join(STAGE).exists());
        finish(root, old);
    }

    #[test]
    fn a_second_window_cannot_discard_an_update_in_progress() {
        let (root, target, old) = running_app("trava");
        let prepared = Prepared::reserve(target.clone()).unwrap();
        assert!(!discard(&root.join(STAGE)));
        assert!(Prepared::reserve(target).is_err());
        drop(prepared);
        assert!(!root.join(STAGE).exists());
        finish(root, old);
    }
}
