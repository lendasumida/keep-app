//! Login com o Discord (somente nome e foto) e guarda da sessão.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Mutex,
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
/// Validade padrão quando o servidor omite `expiresIn` (0).
const DEFAULT_EXPIRES_IN: u64 = 24 * 60 * 60;
static REFRESH: Mutex<()> = Mutex::new(());
/// Quantas vezes a sessão foi apagada; protege o arquivo durante uma renovação.
static FORGOTTEN: Mutex<u64> = Mutex::new(0);

fn forgotten_generation() -> u64 {
    *FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    server: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
    /// Instante a partir do qual o token deve ser renovado (0 em sessões salvas antigas).
    #[serde(default)]
    refresh_at: u64,
    /// Geração de `FORGOTTEN` quando esta sessão foi obtida/carregada.
    #[serde(skip)]
    generation: u64,
    pub user: User,
}

impl Account {
    fn from_tokens(server: &Server, tokens: Tokens, previous_refresh: Option<String>) -> Self {
        let current = now();
        let lifetime = if tokens.expires_in == 0 { DEFAULT_EXPIRES_IN } else { tokens.expires_in };
        let margin = REFRESH_MARGIN.min(lifetime / 2);
        let expires_at = current.saturating_add(lifetime);
        let refresh_at = expires_at.saturating_sub(margin);
        Self {
            server: server.url().to_owned(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token.or(previous_refresh),
            expires_at,
            refresh_at,
            generation: forgotten_generation(),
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
            refresh_at: 0,
            generation: forgotten_generation(),
            user: User { id: "0".into(), name: "Prévia".into(), avatar_url: None },
        }
    }

    /// Sessão válida por um dia, sem passar pelo disco.
    #[cfg(test)]
    pub(crate) fn signed_in_for_test(server: &Server, token: &str) -> Self {
        let expires_at = now() + DEFAULT_EXPIRES_IN;
        Self {
            server: server.url().to_owned(),
            access_token: token.to_owned(),
            refresh_token: None,
            expires_at,
            refresh_at: expires_at.saturating_sub(REFRESH_MARGIN),
            generation: forgotten_generation(),
            user: User { id: "42".into(), name: "Ana".into(), avatar_url: None },
        }
    }

    /// Quando o token atual vence; muda quando a sessão é renovada.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    /// `true` se o token ou validade diferem de outra cópia da mesma sessão.
    pub fn token_changed(&self, other: &Self) -> bool {
        self.expires_at != other.expires_at
            || self.access_token != other.access_token
            || self.refresh_token != other.refresh_token
    }

    /// Sessão salva para este servidor, se houver.
    pub fn load(server: &Server) -> Option<Self> {
        let generation = forgotten_generation();
        let sealed = fs::read(path().ok()?).ok()?;
        let plain = dpapi::unprotect(&sealed).ok()?;
        let mut account: Self = serde_json::from_slice(&plain).ok()?;
        account.generation = generation;
        (account.server == server.url()).then_some(account)
    }

    /// Grava cifrado: só este usuário do Windows consegue ler.
    pub fn save(&self) -> Result<()> {
        let _turn = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        self.save_to(&path()?)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let sealed = dpapi::protect(&serde_json::to_vec(self)?)?;
        config::replace_file(path, &sealed).context("não foi possível salvar a sessão")
    }

    pub fn forget() {
        let mut forgotten = FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner());
        *forgotten += 1;
        if let Ok(path) = path() {
            remove_session(&path);
        }
    }

    /// Token válido, renovando se estiver perto de vencer.
    pub fn access_token(&mut self, server: &Server) -> Result<&str> {
        if self.expiring() {
            if forgotten_generation() != self.generation {
                return Err(Unauthorized.into());
            }
            // O Discord invalida o token de renovação depois de usado: uma tarefa por
            // vez, aproveitando o que outra acabou de renovar.
            let _turn = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
            if forgotten_generation() != self.generation {
                return Err(Unauthorized.into());
            }
            if let Some(saved) = Self::load(server) {
                if saved.user.id != self.user.id {
                    return Err(Unauthorized.into());
                }
                self.adopt(saved);
            }
            if self.expiring() {
                let refresh = self.refresh_token.clone().ok_or(Unauthorized)?;
                let tokens = server.refresh(&refresh)?;
                // Se a pessoa saiu ou entrou com outra conta enquanto isso, não regrava.
                let forgotten = FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner());
                if *forgotten != self.generation {
                    return Err(Unauthorized.into());
                }
                if Self::load(server).is_some_and(|saved| saved.user.id != self.user.id) {
                    return Err(Unauthorized.into());
                }
                *self = Self::from_tokens(server, tokens, Some(refresh));
                self.generation = *forgotten;
                // O Discord já invalidou o refresh_token antigo: um erro transitório de
                // disco não pode descartar o novo token em memória.
                let save_result = path().and_then(|p| self.save_to(&p));
                drop(forgotten);
                if let Err(error) = save_result {
                    log::warn!("sessão renovada em memória, mas não gravada no disco: {error:#}");
                }
            }
        }
        Ok(&self.access_token)
    }

    fn expiring(&self) -> bool {
        if self.refresh_at > 0 {
            now() >= self.refresh_at
        } else {
            self.expires_at <= now().saturating_add(REFRESH_MARGIN)
        }
    }

    /// Adota uma sessão renovada em outra tarefa, se for da mesma pessoa, servidor e mais nova.
    pub fn adopt(&mut self, other: Self) {
        if other.server == self.server
            && other.user.id == self.user.id
            && other.expires_at > self.expires_at
        {
            *self = other;
        }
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
    Ok(Account::from_tokens(server, server.exchange_code(&code, &verifier)?, None))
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
    fn sessions_are_encrypted_at_rest() {
        let sealed = dpapi::protect(b"token-secreto").unwrap();
        assert!(!sealed.windows(5).any(|w| w == b"token"));
        assert_eq!(dpapi::unprotect(&sealed).unwrap(), b"token-secreto");
    }

    #[test]
    fn short_or_zero_expires_in_does_not_immediately_expire() {
        let server = Server::new("https://keep.invalid").unwrap();
        let make = |expires_in| {
            Account::from_tokens(
                &server,
                Tokens {
                    access_token: "a".into(),
                    refresh_token: Some("r".into()),
                    expires_in,
                    user: User { id: "1".into(), name: "Ana".into(), avatar_url: None },
                },
                None,
            )
        };
        assert!(!make(0).expiring());
        assert!(!make(600).expiring());
        assert!(!make(3600).expiring());
    }

    #[test]
    fn adopt_checks_server_and_forget_blocks_stale_refresh() {
        let a = Server::new("https://a.invalid").unwrap();
        let b = Server::new("https://b.invalid").unwrap();
        let mut acc = Account::signed_in_for_test(&a, "t1");
        let mut other = Account::signed_in_for_test(&b, "t2");
        other.expires_at += 1000;
        acc.adopt(other);
        assert_eq!(acc.access_token, "t1", "não pode adotar token de outro servidor");

        let mut stale = Account::from_tokens(
            &a,
            Tokens {
                access_token: "old".into(),
                refresh_token: Some("ref".into()),
                expires_in: 1,
                user: User { id: "1".into(), name: "Ana".into(), avatar_url: None },
            },
            None,
        );
        stale.refresh_at = 1;
        stale.generation = forgotten_generation().wrapping_sub(1);
        let err = stale.access_token(&a).unwrap_err();
        assert!(err.downcast_ref::<Unauthorized>().is_some());
    }
}
