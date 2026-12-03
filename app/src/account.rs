//! Login com o Discord (somente nome e foto) e guarda da sessão.

use std::{
    fs,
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

const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
/// Renova o token antes que ele vença no meio de uma transmissão.
const REFRESH_MARGIN: u64 = 60 * 60;
static REFRESH: Mutex<()> = Mutex::new(());
/// A geração da sessão atual. Sair ou gravar outro login encerra a geração anterior.
static SESSION: Mutex<u64> = Mutex::new(0);

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    server: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
    /// Só vale dentro deste processo, inclusive nas cópias entregues às tarefas.
    #[serde(skip)]
    session_generation: u64,
    pub user: User,
}

impl Account {
    fn from_tokens(
        server: &Server,
        tokens: Tokens,
        previous_refresh: Option<String>,
        session_generation: u64,
    ) -> Self {
        Self {
            server: server.url().to_owned(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token.or(previous_refresh),
            expires_at: now().saturating_add(tokens.expires_in),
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
            session_generation: 0,
            user: User { id: "42".into(), name: "Ana".into(), avatar_url: None },
        }
    }

    /// Quando o token atual vence; muda quando a sessão é renovada.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    /// Sessão salva para este servidor, se houver.
    pub fn load(server: &Server) -> Option<Self> {
        let generation = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        Self::load_from(server, &path().ok()?, *generation)
    }

    fn load_from(server: &Server, path: &Path, session_generation: u64) -> Option<Self> {
        let sealed = fs::read(path).ok()?;
        let plain = dpapi::unprotect(&sealed).ok()?;
        let mut account: Self = serde_json::from_slice(&plain).ok()?;
        account.session_generation = session_generation;
        (account.server == server.url()).then_some(account)
    }

    /// Grava um login novo e invalida as tarefas que ainda usam a conta anterior.
    pub fn save(&mut self) -> Result<()> {
        self.save_new_in(&path()?, &SESSION)
    }

    fn save_new_in(&mut self, file: &Path, generation: &Mutex<u64>) -> Result<()> {
        let mut current = self.current_session(generation)?;
        self.save_to(file)?;
        *current += 1;
        self.session_generation = *current;
        Ok(())
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let sealed = dpapi::protect(&serde_json::to_vec(self)?)?;
        config::replace_file(path, &sealed).context("não foi possível salvar a sessão")
    }

    pub fn forget() {
        let mut generation = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        *generation += 1;
        if let Ok(path) = path() {
            remove_session(&path);
        }
    }

    /// Token válido, renovando se estiver perto de vencer.
    pub fn access_token(&mut self, server: &Server) -> Result<&str> {
        self.access_token_in(server, &SESSION, path, |refresh| server.refresh(refresh))
    }

    fn access_token_in(
        &mut self,
        server: &Server,
        generation: &Mutex<u64>,
        file: impl Fn() -> Result<PathBuf>,
        refresh_token: impl FnOnce(&str) -> Result<Tokens>,
    ) -> Result<&str> {
        drop(self.current_session(generation)?);
        if self.expiring() {
            // O Discord invalida o token de renovação depois de usado: uma tarefa por
            // vez, aproveitando o que outra acabou de renovar.
            let _turn = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
            let current = self.current_session(generation)?;
            if let Some(saved) =
                file().ok().and_then(|file| Self::load_from(server, &file, *current))
            {
                self.adopt(saved);
            }
            drop(current);
            if self.expiring() {
                let refresh = self.refresh_token.clone().ok_or(Unauthorized)?;
                let tokens = refresh_token(&refresh)?;
                let _current = self.current_session(generation)?;
                // Login novo e renovação gravam sob a mesma trava, sem segurar a trava
                // durante a consulta à rede.
                *self = Self::from_tokens(server, tokens, Some(refresh), self.session_generation);
                self.save_to(&file()?)?;
            }
        }
        drop(self.current_session(generation)?);
        Ok(&self.access_token)
    }

    fn current_session<'a>(&self, generation: &'a Mutex<u64>) -> Result<MutexGuard<'a, u64>> {
        let current = generation.lock().unwrap_or_else(|e| e.into_inner());
        if *current == self.session_generation { Ok(current) } else { Err(Unauthorized.into()) }
    }

    pub fn ensure_current(&self) -> Result<()> {
        drop(self.current_session(&SESSION)?);
        Ok(())
    }

    fn expiring(&self) -> bool {
        self.expires_at <= now() + REFRESH_MARGIN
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

/// Apaga a sessão e o que uma gravação interrompida tenha deixado ao lado dela.
fn remove_session(path: &Path) {
    let _ = fs::remove_file(path);
    let Some(entries) = path.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        // Os temporários de `config::replace_file`: `session.<processo>.tmp`.
        let leftover = entry.file_name().to_str().is_some_and(|name| {
            name.strip_prefix("session.")
                .and_then(|rest| rest.strip_suffix(".tmp"))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        });
        if leftover {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Abre o Discord no navegador e espera a resposta em um endereço local.
pub fn login(server: &Server, cancel: &AtomicBool) -> Result<Account> {
    let generation = *SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let settings = server.oauth_settings()?;
    let port = loopback_port(&settings.redirect_uri)?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("a porta {port} está ocupada por outro programa"))?;
    listener.set_nonblocking(true)?;

    let state = Alphanumeric.sample_string(&mut rand::rng(), 32);
    let verifier = Alphanumeric.sample_string(&mut rand::rng(), 64);
    let url = format!(
        "https://discord.com/oauth2/authorize?response_type=code&scope=identify&client_id={}&redirect_uri={}&state={state}&code_challenge={}&code_challenge_method=S256",
        encode(&settings.client_id),
        encode(&settings.redirect_uri),
        challenge(&verifier),
    );
    shell::open_url(&url)?;

    let code = wait_for_code(&listener, &state, cancel)?;
    // Quem chamou grava a sessão, depois de conferir que o login não foi cancelado.
    Ok(Account::from_tokens(server, server.exchange_code(&code, &verifier)?, None, generation))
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
        let signed_out = Mutex::new(1);
        let result = account.access_token_in(
            &server,
            &signed_out,
            || panic!("uma tarefa cancelada não precisa de disco"),
            |_| panic!("uma tarefa cancelada não deve fazer pedido"),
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
    fn signing_out_removes_leftovers() {
        let dir = test_dir("session-remove");
        for name in ["session.bin", "session.123.tmp", "session.abc.tmp", "config.123.tmp"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        remove_session(&dir.join("session.bin"));
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["config.123.tmp", "session.abc.tmp"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refresh_started_before_a_new_login_cannot_replace_it() {
        let dir = test_dir("session-newer-login");
        let file = dir.join("session.bin");
        let generation = Mutex::new(0);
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
            &generation,
            || Ok(file.clone()),
            |_| {
                new_login.save_new_in(&file, &generation)?;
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
        let generation = Mutex::new(0);
        let server = Server::new("https://keep.invalid").unwrap();
        let mut account = Account::signed_in_for_test(&server, "login-novo");
        account.save_new_in(&file, &generation).unwrap();
        account.expires_at = 0;
        account.refresh_token = Some("renovar".to_owned());
        account.save_to(&file).unwrap();
        let user = account.user.clone();
        let token = account
            .access_token_in(
                &server,
                &generation,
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
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sessions_are_encrypted_at_rest() {
        let sealed = dpapi::protect(b"token-secreto").unwrap();
        assert!(!sealed.windows(5).any(|w| w == b"token"));
        assert_eq!(dpapi::unprotect(&sealed).unwrap(), b"token-secreto");
    }
}
