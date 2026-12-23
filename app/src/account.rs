//! Login com o Discord (nome, foto e lista de servidores) e guarda da sessão.

use std::{
    fs,
    io::ErrorKind,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::distr::{Alphanumeric, SampleString};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    config, dpapi,
    server::{Server, Tokens, Unauthorized, User},
    shell,
};

/// O que o login pede ao Discord: quem é a pessoa e em quais servidores ela está.
pub const SCOPES: &str = "identify guilds";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
/// Renova o token antes que ele vença no meio de uma transmissão.
const REFRESH_MARGIN: u64 = 60 * 60;
/// Quanto o token atual ainda precisa valer para seguir com ele depois de uma renovação que falhou.
const KEEP_CURRENT_FOR: u64 = 60;
static REFRESH: Mutex<()> = Mutex::new(());
static SESSION: Mutex<SessionState> = Mutex::new(SessionState::new());

struct SessionState {
    /// Sair ou gravar outro login encerra a geração anterior.
    generation: u64,
    renewal: Option<Renewal>,
    forget_pending: bool,
}

struct Renewal {
    account: Account,
    pending_save: bool,
}

impl SessionState {
    const fn new() -> Self {
        Self { generation: 0, renewal: None, forget_pending: false }
    }

    fn advance(&mut self) {
        self.generation += 1;
        self.renewal = None;
    }

    /// Encerra a geração atual e apaga a sessão salva, agora ou na próxima chance.
    fn forget(&mut self, file: impl FnOnce() -> Result<PathBuf>) -> Result<()> {
        self.advance();
        self.forget_pending = true;
        self.flush(file)
    }

    fn persist_pending(&mut self, file: impl FnOnce() -> Result<PathBuf>) -> Result<()> {
        if let Some(renewal) = &mut self.renewal
            && renewal.pending_save
        {
            renewal.account.save_to(&file()?)?;
            renewal.pending_save = false;
        }
        Ok(())
    }

    fn finish(&mut self, file: impl FnOnce() -> Result<PathBuf>) -> Result<()> {
        let result = self.flush(file);
        // Nenhuma tarefa deste processo pode gravar depois que outra instância abrir.
        self.advance();
        result
    }

    fn flush(&mut self, file: impl FnOnce() -> Result<PathBuf>) -> Result<()> {
        if self.forget_pending {
            remove_session(&file()?)?;
            self.forget_pending = false;
            Ok(())
        } else {
            self.persist_pending(file)
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    server: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
    /// A partir de quando renovar, quando a validade é conhecida. Sessões salvas antes
    /// deste campo, ou sem validade informada, usam a margem fixa de uma hora.
    #[serde(default)]
    refresh_at: Option<u64>,
    /// O que o login pediu. Obrigatório: sem ele, a sessão é anterior à lista de
    /// servidores e a pessoa precisa entrar de novo.
    scopes: String,
    /// Só vale dentro deste processo, inclusive nas cópias entregues às tarefas.
    #[serde(skip)]
    session_generation: u64,
    pub user: User,
}

/// O que se encontrou ao procurar a sessão salva.
pub enum Restored {
    Signed(Account),
    /// Havia uma sessão sem a lista de servidores; ela foi apagada.
    Outdated,
    None,
}

/// Quanto antes do fim renovar: uma hora, mas nunca mais que metade da validade, para um
/// token curto não ser renovado a cada uso.
fn refresh_margin(lifetime: u64) -> u64 {
    REFRESH_MARGIN.min(lifetime / 2)
}

impl Account {
    fn from_tokens(
        server: &Server,
        tokens: Tokens,
        previous_refresh: Option<String>,
        session_generation: u64,
    ) -> Self {
        let expires_at = now().saturating_add(tokens.expires_in);
        // Sem validade informada (0), nada se presume: vale o comportamento de sempre.
        let refresh_at = (tokens.expires_in > 0)
            .then(|| expires_at.saturating_sub(refresh_margin(tokens.expires_in)));
        Self {
            server: server.url().to_owned(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token.or(previous_refresh),
            expires_at,
            refresh_at,
            scopes: SCOPES.to_owned(),
            session_generation,
            user: tokens.user,
        }
    }

    /// Usuário fictício para conferir a interface em desenvolvimento.
    #[cfg(debug_assertions)]
    pub fn preview() -> Self {
        Self {
            server: String::new(),
            access_token: String::new(),
            refresh_token: None,
            expires_at: 0,
            refresh_at: None,
            scopes: SCOPES.to_owned(),
            session_generation: 0,
            user: User { id: "0".into(), name: "Prévia".into(), avatar_url: None },
        }
    }

    /// Sessão válida por um dia, sem passar pelo disco.
    #[cfg(test)]
    pub(crate) fn signed_in_for_test(server: &Server, token: &str) -> Self {
        Self {
            server: server.url().to_owned(),
            access_token: token.to_owned(),
            refresh_token: None,
            expires_at: now() + 24 * 60 * 60,
            refresh_at: None,
            scopes: SCOPES.to_owned(),
            session_generation: 0,
            user: User { id: "42".into(), name: "Ana".into(), avatar_url: None },
        }
    }

    /// Quando o token atual vence; muda quando a sessão é renovada.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    /// Sessão deste servidor, em memória após uma renovação ou salva no disco.
    pub fn load(server: &Server) -> Option<Self> {
        match Self::restore(server) {
            Restored::Signed(account) => Some(account),
            Restored::Outdated | Restored::None => None,
        }
    }

    /// Como `load`, dizendo se uma sessão antiga demais acabou de ser descartada.
    pub fn restore(server: &Server) -> Restored {
        Self::restore_in(server, &SESSION, path)
    }

    fn restore_in(
        server: &Server,
        session: &Mutex<SessionState>,
        file: impl FnOnce() -> Result<PathBuf>,
    ) -> Restored {
        let mut current = session.lock().unwrap_or_else(|e| e.into_inner());
        if current.forget_pending {
            return Restored::None;
        }
        if let Some(renewal) = &current.renewal {
            return if renewal.account.server == server.url() {
                Restored::Signed(renewal.account.clone())
            } else {
                Restored::None
            };
        }
        let Ok(file) = file() else {
            return Restored::None;
        };
        match Self::read_saved(server, &file) {
            Some(mut account) if account.has_the_servers() => {
                account.session_generation = current.generation;
                Restored::Signed(account)
            }
            Some(_) => {
                if let Err(error) = current.forget(|| Ok(file)) {
                    log::warn!("a sessão antiga não foi removida: {error:#}");
                }
                Restored::Outdated
            }
            None => Restored::None,
        }
    }

    fn load_from(server: &Server, path: &Path, session_generation: u64) -> Option<Self> {
        let mut account = Self::read_saved(server, path).filter(Self::has_the_servers)?;
        account.session_generation = session_generation;
        Some(account)
    }

    /// A sessão deste servidor como está no disco, mesmo as anteriores a `scopes`.
    fn read_saved(server: &Server, path: &Path) -> Option<Self> {
        if signed_out_marker(path).try_exists().ok()? {
            return None;
        }
        let sealed = fs::read(path).ok()?;
        let plain = dpapi::unprotect(&sealed).ok()?;
        let mut saved: serde_json::Value = serde_json::from_slice(&plain).ok()?;
        saved.as_object_mut()?.entry("scopes").or_insert_with(|| "".into());
        let account: Self = serde_json::from_value(saved).ok()?;
        (account.server == server.url()).then_some(account)
    }

    fn has_the_servers(&self) -> bool {
        self.scopes.split_whitespace().any(|scope| scope == "guilds")
    }

    /// Grava um login novo e invalida as tarefas que ainda usam a conta anterior.
    pub fn save(&mut self) -> Result<()> {
        self.save_new_in(&path()?, &SESSION)
    }

    fn save_new_in(&mut self, file: &Path, session: &Mutex<SessionState>) -> Result<()> {
        let mut current = self.current_session(session)?;
        self.save_to(file)?;
        remove_if_present(&signed_out_marker(file))
            .context("não foi possível reativar a sessão neste computador")?;
        current.forget_pending = false;
        current.advance();
        self.session_generation = current.generation;
        Ok(())
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let sealed = dpapi::protect(&serde_json::to_vec(self)?)?;
        config::replace_file(path, &sealed).context("não foi possível salvar a sessão")
    }

    pub fn forget() -> Result<()> {
        Self::forget_in(&SESSION, path)
    }

    fn forget_in(
        session: &Mutex<SessionState>,
        file: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<()> {
        session.lock().unwrap_or_else(|e| e.into_inner()).forget(file)
    }

    /// Última tentativa de salvar antes de liberar a instância do Keep.
    pub fn finish_process() {
        if let Err(error) = Self::finish_in(&SESSION, path) {
            log::warn!("a alteração da sessão não foi salva antes de fechar: {error:#}");
        }
    }

    fn finish_in(
        session: &Mutex<SessionState>,
        file: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<()> {
        // Uma renovação em andamento pode já ter invalidado o token no Discord.
        let _turn = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        session.lock().unwrap_or_else(|e| e.into_inner()).finish(file)
    }

    /// Entrega a sessão em disco à versão nova antes de ela abrir.
    pub fn handoff(apply: impl FnOnce() -> Result<()>) -> Result<()> {
        Self::handoff_in(&SESSION, path, apply)
    }

    fn handoff_in(
        session: &Mutex<SessionState>,
        file: impl FnOnce() -> Result<PathBuf>,
        apply: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        // Enquanto a outra versão abre e carrega o disco, nenhuma tarefa pode renovar
        // o token que ela está prestes a usar.
        let _turn = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        session.lock().unwrap_or_else(|e| e.into_inner()).flush(file)?;
        apply()?;
        session.lock().unwrap_or_else(|e| e.into_inner()).advance();
        Ok(())
    }

    /// Token válido, renovando se estiver perto de vencer.
    pub fn access_token(&mut self, server: &Server) -> Result<&str> {
        self.access_token_in(server, &SESSION, path, |refresh| server.refresh(refresh))
    }

    fn access_token_in(
        &mut self,
        server: &Server,
        session: &Mutex<SessionState>,
        file: impl Fn() -> Result<PathBuf>,
        refresh_token: impl FnOnce(&str) -> Result<Tokens>,
    ) -> Result<&str> {
        {
            let mut current = self.current_session(session)?;
            if self.use_renewal(&current) {
                // A sessão continua válida se o disco ainda não aceitar a gravação.
                let _ = current.persist_pending(&file);
            }
        }
        if self.expiring() {
            // O Discord invalida o token de renovação depois de usado: uma tarefa por
            // vez, aproveitando o que outra acabou de renovar.
            let _turn = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
            self.use_latest_before_refresh(server, &mut *self.current_session(session)?, &file);
            if self.expiring() {
                let refresh = self.refresh_token.clone().ok_or(Unauthorized)?;
                let tokens = match refresh_token(&refresh) {
                    Ok(tokens) => tokens,
                    // A renovação começa antes do fim: se o token atual ainda vale por um tempo, uma falha
                    // passageira não derruba a tarefa. A próxima tenta renovar de novo. A
                    // sessão recusada (`Unauthorized`) segue para o login.
                    Err(error)
                        if self.expires_at > now().saturating_add(KEEP_CURRENT_FOR)
                            && error.downcast_ref::<Unauthorized>().is_none() =>
                    {
                        log::warn!(
                            "a renovação da sessão falhou; o token atual segue valendo: {error:#}"
                        );
                        drop(self.current_session(session)?);
                        return Ok(&self.access_token);
                    }
                    Err(error) => return Err(error),
                };
                let mut current = self.current_session(session)?;
                // Login novo e renovação gravam sob a mesma trava, sem segurar a trava
                // durante a consulta à rede.
                *self = Self::from_tokens(server, tokens, Some(refresh), self.session_generation);
                current.renewal = Some(Renewal { account: self.clone(), pending_save: true });
                if let Err(error) = current.persist_pending(file) {
                    log::warn!(
                        "a sessão renovada continua na memória; gravação pendente: {error:#}"
                    );
                }
            }
        }
        drop(self.current_session(session)?);
        Ok(&self.access_token)
    }

    fn use_latest_before_refresh(
        &mut self,
        server: &Server,
        current: &mut SessionState,
        file: impl Fn() -> Result<PathBuf>,
    ) {
        if self.use_renewal(current) {
            let _ = current.persist_pending(file);
        } else if let Some(saved) =
            file().ok().and_then(|file| Self::load_from(server, &file, current.generation))
        {
            self.adopt(saved);
        }
    }

    fn use_renewal(&mut self, current: &SessionState) -> bool {
        if let Some(renewal) = &current.renewal
            && self.same_session(&renewal.account)
        {
            self.clone_from(&renewal.account);
            return true;
        }
        false
    }

    fn current_session<'a>(
        &self,
        session: &'a Mutex<SessionState>,
    ) -> Result<MutexGuard<'a, SessionState>> {
        let current = session.lock().unwrap_or_else(|e| e.into_inner());
        if current.generation == self.session_generation {
            Ok(current)
        } else {
            Err(Unauthorized.into())
        }
    }

    pub fn ensure_current(&self) -> Result<()> {
        drop(self.current_session(&SESSION)?);
        Ok(())
    }

    fn expiring(&self) -> bool {
        let current = now();
        match self.refresh_at {
            // Vencido vale sempre, mesmo que o horário de renovação ainda esteja adiante.
            Some(at) => current >= at || self.expires_at <= current,
            None => self.expires_at <= current.saturating_add(REFRESH_MARGIN),
        }
    }

    /// Adota uma sessão renovada em outra tarefa, se for da mesma pessoa e mais nova.
    pub fn adopt(&mut self, other: Self) {
        if self.same_session(&other) && other.expires_at > self.expires_at {
            *self = other;
        }
    }

    pub fn same_session(&self, other: &Self) -> bool {
        self.session_generation == other.session_generation
            && self.server == other.server
            && self.user.id == other.user.id
    }
}

fn path() -> Result<PathBuf> {
    Ok(config::data_dir()?.join("session.bin"))
}

fn signed_out_marker(path: &Path) -> PathBuf {
    path.with_file_name("session-signed-out")
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Se a exclusão não for possível, um registro vazio impede restaurar o arquivo antigo.
fn remove_session(path: &Path) -> Result<()> {
    if let Err(error) = remove_if_present(path) {
        config::replace_file(&signed_out_marker(path), b"").with_context(|| {
            format!("não foi possível registrar a saída; a sessão não foi removida: {error}")
        })?;
    }
    let Some(entries) = path.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        // Os temporários de `config::replace_file`: `session.<processo>-<sequência>.tmp`,
        // e `session.<processo>.tmp` de versões anteriores.
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let leftover = entry.file_name().to_str().is_some_and(|name| {
            name.strip_prefix("session.").and_then(|rest| rest.strip_suffix(".tmp")).is_some_and(
                |id| match id.split_once('-') {
                    Some((process, sequence)) => digits(process) && digits(sequence),
                    None => digits(id),
                },
            )
        });
        if leftover {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Abre o Discord no navegador e espera a resposta em um endereço local.
pub fn login(server: &Server, cancel: &AtomicBool) -> Result<Account> {
    let generation = SESSION.lock().unwrap_or_else(|e| e.into_inner()).generation;
    let settings = server.oauth_settings()?;
    let port = loopback_port(&settings.redirect_uri)?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("a porta {port} está ocupada por outro programa"))?;
    listener.set_nonblocking(true)?;

    let state = Alphanumeric.sample_string(&mut rand::rng(), 32);
    let verifier = Alphanumeric.sample_string(&mut rand::rng(), 64);
    let url = authorize_url(&settings.client_id, &settings.redirect_uri, &state, &verifier);
    shell::open_url(&url)?;

    let code = wait_for_code(&listener, &state, cancel)?;
    // Quem chamou grava a sessão, depois de conferir que o login não foi cancelado.
    Ok(Account::from_tokens(server, server.exchange_code(&code, &verifier)?, None, generation))
}

fn authorize_url(client_id: &str, redirect_uri: &str, state: &str, verifier: &str) -> String {
    format!(
        "https://discord.com/oauth2/authorize?response_type=code&scope={}&client_id={}&redirect_uri={}&state={state}&code_challenge={}&code_challenge_method=S256",
        encode(SCOPES),
        encode(client_id),
        encode(redirect_uri),
        challenge(verifier),
    )
}

/// Só endereços do próprio computador são aceitos como retorno.
fn loopback_port(redirect_uri: &str) -> Result<u16> {
    redirect_uri
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/callback"))
        .and_then(|port| port.parse().ok())
        .context("o servidor enviou um endereço de retorno inválido")
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn wait_for_code(listener: &TcpListener, state: &str, cancel: &AtomicBool) -> Result<String> {
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            bail!("login cancelado");
        }
        match listener.accept() {
            Ok((stream, _)) => {
                // Pedidos soltos (favicon, varreduras) não encerram a espera.
                if let Some(outcome) = answer(stream, state) {
                    return outcome;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
    bail!("o login demorou demais. Tente de novo.")
}

fn answer(stream: TcpStream, state: &str) -> Option<Result<String>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut reader = BufReader::new((&stream).take(8 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    // Consome os cabeçalhos para o navegador não receber conexão interrompida.
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        header.clear();
    }

    let outcome = parse_callback(&line, state);
    let (status, message) = match &outcome {
        Some(Ok(_)) => ("200 OK", "Pronto! Pode fechar esta aba e voltar para o Keep."),
        Some(Err(_)) => ("200 OK", "O login não foi concluído. Volte para o Keep e tente de novo."),
        None => ("404 Not Found", "Nada aqui."),
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Keep</title><body style=\"font:18px system-ui;background:#1e1f22;color:#f2f3f5;display:grid;place-items:center;height:90vh\">{message}"
    );
    let _ = write!(
        &stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    outcome
}

/// `None` quando o pedido não é a resposta deste login.
fn parse_callback(request_line: &str, state: &str) -> Option<Result<String>> {
    let target = request_line.split_whitespace().nth(1)?;
    let query = target.strip_prefix("/callback?")?;
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    };
    if param("state") != Some(state) {
        return None;
    }
    Some(match (param("code"), param("error")) {
        (Some(code), None) => Ok(code.to_owned()),
        (_, Some("access_denied")) => Err(anyhow!("você recusou o acesso no Discord")),
        _ => Err(anyhow!("o Discord não concluiu o login")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_queued_before_sign_out_cannot_use_an_unexpired_token_afterwards() {
        let server = Server::new("https://keep.invalid").unwrap();
        let mut account = Account::signed_in_for_test(&server, "token-de-teste");
        let signed_out = Mutex::new(SessionState { generation: 1, ..SessionState::new() });
        let result = account.access_token_in(
            &server,
            &signed_out,
            || panic!("uma tarefa cancelada não precisa de disco"),
            |_| panic!("uma tarefa cancelada não deve fazer pedido"),
        );
        assert!(result.unwrap_err().downcast_ref::<Unauthorized>().is_some());
    }

    /// Uma conta com a renovação já devida e o token valendo mais `left` segundos.
    fn due_for_renewal(server: &Server, left: i64) -> Account {
        let mut account = Account::signed_in_for_test(server, "token-de-teste");
        account.refresh_token = Some("refresh".to_owned());
        account.refresh_at = Some(now().saturating_sub(1));
        account.expires_at = now().saturating_add_signed(left);
        account
    }

    #[test]
    fn a_failed_renewal_keeps_a_token_that_still_works() {
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = due_for_renewal(&server, 120);
        let token = account.access_token_in(
            &server,
            &session,
            || bail!("sem disco"),
            |_| {
                // A rede não é feita com a trava da sessão na mão.
                assert!(session.try_lock().is_ok(), "a trava da sessão ficou presa na rede");
                Err(anyhow!("o Discord não respondeu"))
            },
        );
        assert_eq!(token.unwrap(), "token-de-teste");
        assert!(session.try_lock().is_ok());
        assert_eq!(account.refresh_token.as_deref(), Some("refresh"), "a renovação segue pendente");
    }

    #[test]
    fn a_failed_renewal_fails_when_the_token_is_about_to_expire() {
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = due_for_renewal(&server, 5);
        let result = account.access_token_in(
            &server,
            &session,
            || bail!("sem disco"),
            |_| Err(anyhow!("o Discord não respondeu")),
        );
        assert_eq!(result.unwrap_err().to_string(), "o Discord não respondeu");
        assert_eq!(account.refresh_token.as_deref(), Some("refresh"), "a sessão salva sobrevive");
    }

    #[test]
    fn a_failed_renewal_still_fails_once_the_token_expired() {
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = due_for_renewal(&server, -1);
        let result = account.access_token_in(
            &server,
            &session,
            || bail!("sem disco"),
            |_| Err(anyhow!("o Discord não respondeu")),
        );
        assert_eq!(result.unwrap_err().to_string(), "o Discord não respondeu");
    }

    #[test]
    fn a_refused_renewal_still_sends_the_person_to_the_login() {
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = due_for_renewal(&server, 120);
        let result = account.access_token_in(
            &server,
            &session,
            || bail!("sem disco"),
            |_| Err(Unauthorized.into()),
        );
        assert!(result.unwrap_err().downcast_ref::<Unauthorized>().is_some());
    }

    #[test]
    fn accepts_only_the_answer_to_this_login() {
        let ok = parse_callback("GET /callback?code=abc&state=s1 HTTP/1.1", "s1");
        assert_eq!(ok.unwrap().unwrap(), "abc");
        assert!(parse_callback("GET /callback?code=abc&state=other HTTP/1.1", "s1").is_none());
        assert!(parse_callback("GET /favicon.ico HTTP/1.1", "s1").is_none());
        let denied = parse_callback("GET /callback?error=access_denied&state=s1 HTTP/1.1", "s1");
        assert!(denied.unwrap().is_err());
    }

    #[test]
    fn the_login_asks_for_the_servers() {
        let url = authorize_url("123", "http://127.0.0.1:53682/callback", "estado", "verificador");
        assert!(url.contains("&scope=identify%20guilds&"), "{url}");
        assert!(url.contains("&state=estado&"), "{url}");
        assert!(url.contains(&format!("&code_challenge={}&", challenge("verificador"))), "{url}");
        shell::validate_url(&url).unwrap();
    }

    #[test]
    fn a_session_without_the_servers_scope_is_outdated() {
        let dir = test_dir("session-without-scope");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let other = Server::new("https://outro.invalid").unwrap();
        let current = Account::signed_in_for_test(&server, "antigo");
        let seal = |scopes: Option<&str>| {
            let mut saved = serde_json::to_value(&current).unwrap();
            match scopes {
                Some(scopes) => saved["scopes"] = scopes.into(),
                None => assert!(saved.as_object_mut().unwrap().remove("scopes").is_some()),
            }
            let sealed = dpapi::protect(&serde_json::to_vec(&saved).unwrap()).unwrap();
            fs::write(&file, sealed).unwrap();
        };
        for scopes in [None, Some("identify")] {
            let session = Mutex::new(SessionState::new());
            let restore = |server| Account::restore_in(server, &session, || Ok(file.clone()));
            seal(scopes);
            // A sessão de outro servidor não é desta conta: fica onde está.
            assert!(matches!(restore(&other), Restored::None));
            assert!(file.is_file());
            assert!(Account::load_from(&server, &file, 0).is_none());
            assert!(matches!(restore(&server), Restored::Outdated), "{scopes:?}");
            assert!(!file.exists(), "a sessão antiga continuou no disco");
            assert!(matches!(restore(&server), Restored::None));
        }
        // Um arquivo que não é uma sessão não pede novo login.
        fs::write(&file, dpapi::protect(b"{}").unwrap()).unwrap();
        let session = Mutex::new(SessionState::new());
        let restored = Account::restore_in(&server, &session, || Ok(file.clone()));
        assert!(matches!(restored, Restored::None));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_session_round_trips_with_its_scopes() {
        let dir = test_dir("session-with-scope");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = Account::from_tokens(&server, tokens_valid_for(86_400), None, 0);
        account.save_new_in(&file, &session).unwrap();
        let Restored::Signed(saved) = Account::restore_in(&server, &session, || Ok(file.clone()))
        else {
            panic!("a sessão nova não voltou");
        };
        assert!(saved.same_session(&account));
        assert_eq!(saved.scopes, SCOPES);
        assert!(file.is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn matches_the_pkce_reference_vector() {
        // RFC 7636, apêndice B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn only_loopback_redirects() {
        assert_eq!(loopback_port("http://127.0.0.1:53682/callback").unwrap(), 53682);
        assert!(loopback_port("https://evil.example/callback").is_err());
    }

    /// Pasta própria do teste: a sessão de verdade nunca é tocada.
    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keep-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_session_is_replaced_whole() {
        let dir = test_dir("session-replace");
        let (path, old) = (dir.join("session.bin"), dir.join("antigo"));
        let server = Server::new("https://keep.invalid").unwrap();
        let token = |file: &Path| {
            let plain = dpapi::unprotect(&fs::read(file).unwrap()).unwrap();
            serde_json::from_slice::<Account>(&plain).unwrap().access_token
        };
        Account::signed_in_for_test(&server, "primeiro").save_to(&path).unwrap();
        // Um segundo nome para o mesmo conteúdo: gravar por cima mudaria os dois, e uma
        // interrupção no meio deixaria a sessão pela metade.
        fs::hard_link(&path, &old).unwrap();
        Account::signed_in_for_test(&server, "segundo").save_to(&path).unwrap();
        assert_eq!(token(&old), "primeiro");
        assert_eq!(token(&path), "segundo");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "sobrou arquivo temporário");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_logout_that_cannot_reach_disk_reports_failure_and_retries_at_exit() {
        let dir = test_dir("session-logout-without-disk");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let account = Account::signed_in_for_test(&server, "antigo");
        account.save_to(&file).unwrap();

        let error = Account::forget_in(&session, || bail!("pasta indisponível"));
        assert!(error.is_err());
        assert!(account.current_session(&session).is_err());
        let restored = Account::restore_in(&server, &session, || Ok(file.clone()));
        assert!(matches!(restored, Restored::None));
        assert!(file.is_file());
        let handoff = Account::handoff_in(
            &session,
            || bail!("pasta ainda indisponível"),
            || panic!("não abra a versão nova sem persistir a saída"),
        );
        assert!(handoff.is_err());

        Account::finish_in(&session, || Ok(file.clone())).unwrap();
        assert!(!file.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_locked_session_file_cannot_sign_the_user_back_in_after_logout() {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};

        let dir = test_dir("session-locked-during-logout");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        Account::signed_in_for_test(&server, "antigo").save_to(&file).unwrap();
        // FILE_SHARE_READ: a sessão continua legível, mas ninguém pode apagá-la
        // ou substituí-la enquanto este handle estiver aberto.
        let locked = OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        assert!(Account::load_from(&server, &file, 0).is_some());
        assert!(fs::remove_file(&file).is_err());

        remove_session(&file).unwrap();
        assert!(file.is_file());
        assert_eq!(fs::metadata(signed_out_marker(&file)).unwrap().len(), 0);
        assert!(Account::load_from(&server, &file, 0).is_none(), "restaurou a sessão encerrada");

        let session = Mutex::new(SessionState::new());
        let mut new_login = Account::signed_in_for_test(&server, "novo");
        assert!(new_login.save_new_in(&file, &session).is_err());
        assert!(Account::load_from(&server, &file, 0).is_none());
        drop(locked);
        new_login.save_new_in(&file, &session).unwrap();
        assert_eq!(Account::load_from(&server, &file, 0).unwrap().access_token, "novo");
        fs::remove_dir_all(&dir).unwrap();
    }

    fn tokens_valid_for(expires_in: u64) -> Tokens {
        Tokens {
            access_token: "a".into(),
            refresh_token: Some("r".into()),
            expires_in,
            user: User { id: "1".into(), name: "Ana".into(), avatar_url: None },
        }
    }

    #[test]
    fn the_refresh_margin_is_at_most_half_of_the_token_life() {
        assert_eq!(refresh_margin(600), 300);
        assert_eq!(refresh_margin(7_200), 3_600);
        assert_eq!(refresh_margin(7 * 24 * 3_600), 3_600);
        assert_eq!(refresh_margin(1), 0);
    }

    #[test]
    fn a_short_lived_token_is_not_refreshed_on_every_use() {
        let server = Server::new("https://keep.invalid").unwrap();
        let account = Account::from_tokens(&server, tokens_valid_for(600), None, 0);
        assert!(!account.expiring(), "um token de 10 minutos acabou de ser emitido");
        assert_eq!(account.refresh_at, Some(account.expires_at - 300));
        let long = Account::from_tokens(&server, tokens_valid_for(86_400), None, 0);
        assert_eq!(long.refresh_at, Some(long.expires_at - 3_600));
        assert!(!long.expiring());
    }

    #[test]
    fn a_token_past_its_refresh_time_or_its_end_is_expiring() {
        let server = Server::new("https://keep.invalid").unwrap();
        let mut account = Account::from_tokens(&server, tokens_valid_for(600), None, 0);
        account.refresh_at = Some(now().saturating_sub(1));
        assert!(account.expiring());
        account.refresh_at = Some(u64::MAX);
        account.expires_at = now();
        assert!(account.expiring(), "vencido vale mesmo com o horário de renovação adiante");
    }

    #[test]
    fn an_answer_without_a_lifetime_keeps_the_previous_behaviour() {
        let server = Server::new("https://keep.invalid").unwrap();
        let account = Account::from_tokens(&server, tokens_valid_for(0), None, 0);
        assert_eq!(account.refresh_at, None);
        assert!(account.expiring());
    }

    #[test]
    fn sessions_saved_before_the_refresh_time_existed_still_load() {
        let server = Server::new("https://keep.invalid").unwrap();
        let account = Account::signed_in_for_test(&server, "t");
        let mut saved = serde_json::to_value(&account).unwrap();
        assert!(saved.as_object_mut().unwrap().remove("refresh_at").is_some());
        let loaded: Account = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded.refresh_at, None);
        assert_eq!(loaded.expires_at, account.expires_at);
        assert!(!loaded.expiring());
    }

    #[test]
    fn signing_out_removes_leftovers() {
        let dir = test_dir("session-remove");
        for name in [
            "session.bin",
            "session.123.tmp",
            "session.123-7.tmp",
            "session.123-.tmp",
            "session.-7.tmp",
            "session.1-2-3.tmp",
            "session.abc.tmp",
            "config.123-7.tmp",
        ] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        remove_session(&dir.join("session.bin")).unwrap();
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "config.123-7.tmp",
                "session.-7.tmp",
                "session.1-2-3.tmp",
                "session.123-.tmp",
                "session.abc.tmp"
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refresh_started_before_a_new_login_cannot_replace_it() {
        let dir = test_dir("session-newer-login");
        let file = dir.join("session.bin");
        let session = Mutex::new(SessionState::new());
        let server = Server::new("https://keep.invalid").unwrap();
        let mut previous = Account::signed_in_for_test(&server, "anterior");
        previous.expires_at = 0;
        previous.refresh_token = Some("renovar".to_owned());
        let mut new_login = Account::signed_in_for_test(&server, "login-novo");
        let refreshed = Tokens {
            access_token: "resposta-atrasada".to_owned(),
            refresh_token: None,
            expires_in: 7_200,
            user: previous.user.clone(),
        };
        let stale = previous.access_token_in(
            &server,
            &session,
            || Ok(file.clone()),
            |_| {
                new_login.save_new_in(&file, &session)?;
                Ok(refreshed)
            },
        );
        let rejected = stale.unwrap_err();
        assert!(rejected.downcast_ref::<Unauthorized>().is_some());
        let saved = Account::load_from(&server, &file, 1).unwrap();
        assert!(saved.same_session(&new_login));
        assert_eq!(saved.access_token, "login-novo");
        previous.expires_at = u64::MAX;
        new_login.adopt(previous);
        assert_eq!(new_login.access_token, "login-novo");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renewal_preserves_the_current_login_and_saves_the_new_token() {
        let dir = test_dir("session-refreshed");
        let file = dir.join("session.bin");
        let session = Mutex::new(SessionState::new());
        let server = Server::new("https://keep.invalid").unwrap();
        let mut account = Account::signed_in_for_test(&server, "login-novo");
        account.save_new_in(&file, &session).unwrap();
        account.expires_at = 0;
        account.refresh_token = Some("renovar".to_owned());
        account.save_to(&file).unwrap();
        let user = account.user.clone();
        let token = account
            .access_token_in(
                &server,
                &session,
                || Ok(file.clone()),
                |refresh| {
                    assert_eq!(refresh, "renovar");
                    Ok(Tokens {
                        access_token: "renovado".to_owned(),
                        refresh_token: Some("renovar-de-novo".to_owned()),
                        expires_in: 7_200,
                        user,
                    })
                },
            )
            .unwrap();
        assert_eq!(token, "renovado");
        let saved = Account::load_from(&server, &file, 1).unwrap();
        assert!(saved.same_session(&account));
        assert_eq!(saved.access_token, "renovado");
        assert_eq!(saved.refresh_token.as_deref(), Some("renovar-de-novo"));
        assert_eq!(saved.scopes, SCOPES, "a renovação perdeu a lista de servidores");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn adopting_a_rotation_after_waiting_for_the_refresh_lock_retries_the_save() {
        let dir = test_dir("session-rotated-while-queued");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let mut waiting = Account::signed_in_for_test(&server, "antigo");
        waiting.expires_at = 0;
        let account = Account::signed_in_for_test(&server, "novo");
        let mut current = SessionState {
            renewal: Some(Renewal { account, pending_save: true }),
            ..SessionState::new()
        };
        // Estado encontrado ao obter a trava: a outra tarefa já renovou, mas o disco falhou.
        waiting.use_latest_before_refresh(&server, &mut current, || Ok(file.clone()));
        assert_eq!(waiting.access_token, "novo");
        assert_eq!(
            Account::load_from(&server, &file, 0).map(|a| a.access_token).as_deref(),
            Some("novo")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_rotated_token_available_and_retries_the_save() {
        let dir = test_dir("session-rotated-token");
        let file = dir.join("session.bin");
        // Windows não pode substituir uma pasta pelo arquivo de sessão.
        fs::create_dir(&file).unwrap();
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = Account::signed_in_for_test(&server, "antigo");
        account.expires_at = 0;
        account.refresh_token = Some("refresh-antigo".to_owned());
        let mut waiting = account.clone();
        let user = account.user.clone();
        let renewed = account.access_token_in(
            &server,
            &session,
            || Ok(file.clone()),
            |_| {
                Ok(Tokens {
                    access_token: "novo".to_owned(),
                    refresh_token: Some("refresh-novo".to_owned()),
                    expires_in: 7_200,
                    user,
                })
            },
        );
        assert_eq!(renewed.unwrap(), "novo");
        assert!(file.is_dir());

        let token = waiting.access_token_in(
            &server,
            &session,
            || Ok(file.clone()),
            |_| panic!("outra tarefa já renovou a sessão; não envie o token antigo"),
        );
        assert_eq!(token.unwrap(), "novo");
        fs::remove_dir(&file).unwrap();

        let token = waiting.access_token_in(
            &server,
            &session,
            || Ok(file.clone()),
            |_| panic!("só a gravação precisa ser refeita"),
        );
        assert_eq!(token.unwrap(), "novo");
        let persisted = Account::load_from(&server, &file, 0).unwrap();
        assert_eq!(persisted.access_token, "novo");
        assert_eq!(persisted.refresh_token.as_deref(), Some("refresh-novo"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn closing_saves_a_pending_renewal_without_another_request() {
        let dir = test_dir("session-rotated-on-exit");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = Account::signed_in_for_test(&server, "antigo");
        account.expires_at = 0;
        account.refresh_token = Some("refresh-antigo".to_owned());
        account.save_to(&file).unwrap();
        let user = account.user.clone();
        let token = account.access_token_in(
            &server,
            &session,
            || bail!("pasta da sessão indisponível"),
            |_| {
                Ok(Tokens {
                    access_token: "novo".to_owned(),
                    refresh_token: Some("refresh-novo".to_owned()),
                    expires_in: 7_200,
                    user,
                })
            },
        );
        assert_eq!(token.unwrap(), "novo");
        assert_eq!(Account::load_from(&server, &file, 0).unwrap().access_token, "antigo");

        session.lock().unwrap().finish(|| Ok(file.clone())).unwrap();
        let reopened = Account::load_from(&server, &file, 0).unwrap();
        assert_eq!(reopened.refresh_token.as_deref(), Some("refresh-novo"));
        assert!(account.current_session(&session).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn closing_waits_for_the_refresh_that_can_invalidate_the_saved_token() {
        let dir = test_dir("session-exit-during-refresh");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = Account::signed_in_for_test(&server, "antigo");
        account.expires_at = 0;
        account.refresh_token = Some("refresh-antigo".to_owned());
        account.save_to(&file).unwrap();
        let user = account.user.clone();
        let (refresh_started, refreshing) = std::sync::mpsc::channel();
        let (reply, response) = std::sync::mpsc::channel();
        let (finished, closing) = std::sync::mpsc::channel();

        std::thread::scope(|threads| {
            threads.spawn(|| {
                account
                    .access_token_in(
                        &server,
                        &session,
                        || Ok(file.clone()),
                        move |_| {
                            refresh_started.send(()).unwrap();
                            response.recv().unwrap();
                            Ok(Tokens {
                                access_token: "novo".to_owned(),
                                refresh_token: Some("refresh-novo".to_owned()),
                                expires_in: 7_200,
                                user,
                            })
                        },
                    )
                    .map(str::to_owned)
            });
            refreshing.recv().unwrap();
            threads.spawn(|| {
                finished.send(Account::finish_in(&session, || Ok(file.clone()))).unwrap()
            });
            let early_close = closing.recv_timeout(Duration::from_millis(100)).is_ok();
            reply.send(()).unwrap();
            assert!(!early_close, "fechou enquanto o Discord ainda renovava o token");
        });

        assert_eq!(Account::load_from(&server, &file, 0).unwrap().access_token, "novo");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_replacement_process_reads_the_renewal_before_it_confirms_startup() {
        let dir = test_dir("session-on-update");
        let file = dir.join("session.bin");
        let server = Server::new("https://keep.invalid").unwrap();
        let session = Mutex::new(SessionState::new());
        let mut account = Account::signed_in_for_test(&server, "antigo");
        account.expires_at = 0;
        account.refresh_token = Some("refresh-antigo".to_owned());
        account.save_to(&file).unwrap();
        let user = account.user.clone();
        assert_eq!(
            account
                .access_token_in(
                    &server,
                    &session,
                    || bail!("sem acesso ao disco"),
                    |_| Ok(Tokens {
                        access_token: "novo".to_owned(),
                        refresh_token: Some("refresh-novo".to_owned()),
                        expires_in: 7_200,
                        user,
                    }),
                )
                .unwrap(),
            "novo",
        );

        let failed = Account::handoff_in(
            &session,
            || Ok(file.clone()),
            || {
                assert_eq!(Account::load_from(&server, &file, 0).unwrap().access_token, "novo");
                bail!("a versão nova não abriu")
            },
        );
        assert!(failed.is_err());
        assert!(account.current_session(&session).is_ok());
        Account::handoff_in(&session, || Ok(file.clone()), || Ok(())).unwrap();
        assert!(account.current_session(&session).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sessions_are_encrypted_at_rest() {
        let sealed = dpapi::protect(b"token-secreto").unwrap();
        assert!(!sealed.windows(5).any(|w| w == b"token"));
        assert_eq!(dpapi::unprotect(&sealed).unwrap(), b"token-secreto");
    }
}
