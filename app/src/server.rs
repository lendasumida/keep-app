//! Chamadas HTTP ao Worker do Keep.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ureq::{
    Agent, Body,
    http::Response,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

pub const USER_AGENT: &str = concat!("keep-app/", env!("CARGO_PKG_VERSION"));

pub fn http_agent() -> Agent {
    http_agent_with_timeout(Duration::from_secs(15))
}

/// Downloads de atualização podem levar mais tempo que as chamadas normais da API.
pub fn http_agent_with_timeout(timeout: Duration) -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(15)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// Para o GitHub e os arquivos de atualização: só HTTPS, inclusive nos redirecionamentos
/// (o download passa por outro endereço do GitHub, mas nunca pode cair para HTTP).
pub(crate) fn https_agent_with_timeout(timeout: Duration) -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .http_status_as_error(false)
        .https_only(true)
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(15)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthSettings {
    pub client_id: String,
    pub redirect_uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: u64,
    pub user: User,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub room_id: String,
    pub token: String,
    pub room_url: String,
    pub host_name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct IceServer {
    #[serde(deserialize_with = "one_or_many")]
    pub urls: Vec<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub credential: Option<String>,
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Urls {
        One(String),
        Many(Vec<String>),
    }
    Ok(match Urls::deserialize(deserializer)? {
        Urls::One(url) => vec![url],
        Urls::Many(urls) => urls,
    })
}

/// Uso do TURN da Cloudflare, que retransmite o vídeo quando a conexão direta não dá.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayUsage {
    pub state: RelayState,
    #[serde(default)]
    pub used_bytes: Option<u64>,
    pub limit_bytes: u64,
    pub window_days: u32,
    /// A conta é a dona do bot e pode ver o consumo por live.
    #[serde(default)]
    pub owner: bool,
}

/// Retransmissão consumida por live e por quem transmitiu, num período. Só o dono recebe.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayReport {
    pub state: RelayState,
    pub days: u32,
    pub total_bytes: u64,
    /// Consumo que não corresponde a nenhuma live registrada.
    pub unattributed_bytes: u64,
    pub hosts: Vec<HostUsage>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostUsage {
    pub name: String,
    pub bytes: u64,
    /// Pela conexão de quem transmitiu.
    pub host_bytes: u64,
    /// Somado pelas conexões de quem assistiu.
    pub viewer_bytes: u64,
    pub lives: Vec<LiveUsage>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveUsage {
    /// Em milissegundos desde 1970.
    pub started_at: u64,
    /// Ausente enquanto a live está no ar.
    pub ended_at: Option<u64>,
    pub host_bytes: u64,
    pub viewer_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayState {
    Ok,
    /// O limite foi atingido e o TURN está desligado.
    Blocked,
    /// O servidor não conseguiu conferir o uso; por segurança, o TURN fica desligado.
    Unknown,
    /// Este servidor não usa o TURN da Cloudflare.
    Off,
}

/// Situação do Keep num servidor do Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeepState {
    /// Ninguém pediu o Keep.
    None,
    Pending,
    Approved,
    Rejected,
    Blocked,
}

/// De quem é a retransmissão do servidor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnSource {
    /// Conta Cloudflare do próprio servidor.
    Own,
    /// Servidor configurado antes do cadastro: usa a conta do Keep.
    Legacy,
    /// Só conexão direta.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Guild {
    pub id: String,
    /// Pode vir vazio na área do dono, em servidor configurado antes do cadastro.
    pub name: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    /// A área do dono não informa.
    #[serde(default)]
    pub is_admin: bool,
    pub keep: KeepState,
    #[serde(default)]
    pub bot_missing: bool,
    #[serde(default)]
    pub announce_channel_id: Option<String>,
    pub turn: TurnSource,
    /// Link para um admin adicionar o bot.
    #[serde(default)]
    pub install_url: Option<String>,
    /// Quem pediu; só na área do dono.
    #[serde(default)]
    pub requested_by: Option<String>,
    /// Em milissegundos desde 1970; só na área do dono.
    #[serde(default)]
    pub requested_at: Option<u64>,
    /// Veio das variáveis do ambiente e usa o direito à retransmissão do dono, mesmo com
    /// conta própria ligada; só na área do dono.
    #[serde(default)]
    pub legacy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuildList {
    pub guilds: Vec<Guild>,
    /// Página da Cloudflare que cria o token com as permissões já marcadas.
    pub cloudflare_token_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
}

/// A decisão do dono do Keep sobre um servidor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Reject,
    Block,
    Unblock,
}

impl Decision {
    fn path(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Block => "block",
            Self::Unblock => "unblock",
        }
    }
}

/// O servidor manda os campos de `RelayUsage` e `sharedWith` no mesmo objeto.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuildUsage {
    #[serde(flatten)]
    pub usage: RelayUsage,
    /// Quantos servidores usam a mesma conta, contando este; 0 sem retransmissão.
    pub shared_with: u32,
}

/// Recusa 422 ao conectar a Cloudflare.
#[derive(Debug)]
pub struct CloudflareRefused {
    pub code: String,
    /// `(id, nome)` das contas, com `choose-account`. Vazia quando a Cloudflare não as
    /// listou: aí é preciso pedir o Account ID à pessoa.
    pub accounts: Vec<(String, String)>,
}

impl std::fmt::Display for CloudflareRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(cloudflare_problem(&self.code))
    }
}

impl std::error::Error for CloudflareRefused {}

/// A frase em português de uma recusa do token da Cloudflare.
pub fn cloudflare_problem(code: &str) -> &'static str {
    match code {
        "token-invalid" => "O token não foi aceito. Crie outro pelo botão e cole aqui.",
        "missing-realtime" => {
            "A Cloudflare não deixou criar o TURN. Em conta nova, ative antes o Realtime (pede um cartão). Se já está ativo, crie outro token pelo botão."
        }
        "missing-analytics" => {
            "O token não tem a permissão Account Analytics. Crie outro pelo botão."
        }
        "choose-account" => "Escolha a conta Cloudflare do servidor.",
        _ => "Não foi possível conectar a Cloudflare com este token.",
    }
}

/// O corpo das respostas que trazem um servidor.
#[derive(Deserialize)]
struct OneGuild {
    guild: Guild,
}

/// A sessão do Discord expirou ou foi revogada.
#[derive(Debug)]
pub struct Unauthorized;

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Entre com o Discord novamente.")
    }
}

impl std::error::Error for Unauthorized {}

#[derive(Clone)]
pub struct Server {
    base: String,
    agent: Agent,
    /// Para conectar a Cloudflare: o Worker faz várias consultas a ela antes de responder.
    slow_agent: Agent,
}

/// Agente da API do Keep. Não segue redirecionamentos: o pedido leva credenciais (o
/// token de acesso e o `x-peek-token`) que não podem ir para outro endereço, e o
/// servidor do Keep não precisa redirecionar chamadas de API.
pub(crate) fn api_agent(https_only: bool, timeout: Duration) -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .http_status_as_error(false)
        .max_redirects(0)
        .https_only(https_only)
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(15)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

impl Server {
    pub fn new(url: &str) -> Result<Self> {
        let base = normalize_url(url)?;
        let https_only = base.starts_with("https://");
        let agent = api_agent(https_only, Duration::from_secs(15));
        let slow_agent = api_agent(https_only, Duration::from_secs(45));
        Ok(Self { base, agent, slow_agent })
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    /// Endereço do WebSocket em que o host de uma sala se conecta.
    pub fn host_socket_url(&self, room_id: &str) -> String {
        let socket_base = self.base.replacen("http", "ws", 1);
        format!("{socket_base}/ws?room={room_id}&role=host")
    }

    /// Endereço do WebSocket com a lista de quem está ao vivo.
    pub fn lives_socket_url(&self) -> String {
        format!("{}/api/app/lives", self.base.replacen("http", "ws", 1))
    }

    pub fn oauth_settings(&self) -> Result<OAuthSettings> {
        read(self.agent.get(format!("{}/api/app/oauth", self.base)).call())
    }

    pub fn exchange_code(&self, code: &str, code_verifier: &str) -> Result<Tokens> {
        self.tokens(&serde_json::json!({ "code": code, "codeVerifier": code_verifier }))
    }

    pub fn refresh(&self, refresh_token: &str) -> Result<Tokens> {
        self.tokens(&serde_json::json!({ "refreshToken": refresh_token }))
    }

    fn tokens(&self, body: &serde_json::Value) -> Result<Tokens> {
        read(self.agent.post(format!("{}/api/app/oauth", self.base)).send_json(body))
    }

    /// Cria a sala no servidor `guild_id`. `listed` controla se ela aparece na lista de
    /// lives; `announce`, se o bot publica o aviso no canal do Discord. Com `guild_id`
    /// vazio o campo não vai, e vale o caminho obsoleto do Worker (veja o PROTOCOL.md).
    pub fn create_room(
        &self,
        access_token: &str,
        guild_id: &str,
        listed: bool,
        announce: bool,
    ) -> Result<Room> {
        let mut body = serde_json::json!({ "listed": listed, "announce": announce });
        if !guild_id.is_empty() {
            body["guildId"] = guild_id.into();
        }
        read(
            self.agent
                .post(format!("{}/api/app/rooms", self.base))
                .header("Authorization", format!("Bearer {access_token}"))
                .send_json(body),
        )
    }

    /// Os servidores da pessoa e a situação do Keep em cada um.
    pub fn guilds(&self, access_token: &str) -> Result<GuildList> {
        self.get(access_token, "/api/app/guilds")
    }

    pub fn announce_vps(&self, access_token: &str, room: &crate::whip::VpsRoom) -> Result<()> {
        read::<serde_json::Value>(
            self.agent
                .post(format!("{}/api/app/vps/announce", self.base))
                .header("Authorization", format!("Bearer {access_token}"))
                .send_json(room.announcement()),
        )?;
        Ok(())
    }

    /// Um admin pede o Keep num servidor onde o bot já entrou.
    pub fn request_guild(&self, access_token: &str, guild_id: &str) -> Result<Guild> {
        let url = format!("{}/api/app/guilds/{}/request", self.base, snowflake(guild_id)?);
        one_guild(
            self.agent
                .post(url)
                .header("Authorization", format!("Bearer {access_token}"))
                .send_empty(),
        )
    }

    /// Canais onde as lives podem ser avisadas.
    pub fn channels(&self, access_token: &str, guild_id: &str) -> Result<Vec<Channel>> {
        #[derive(Deserialize)]
        struct Channels {
            channels: Vec<Channel>,
        }
        let path = format!("/api/app/guilds/{}/channels", snowflake(guild_id)?);
        let found: Channels = self.get(access_token, &path)?;
        Ok(found.channels)
    }

    /// Grava o canal de aviso; o bot manda uma mensagem de teste antes.
    pub fn set_announce(
        &self,
        access_token: &str,
        guild_id: &str,
        channel_id: &str,
    ) -> Result<Guild> {
        let body = serde_json::json!({ "channelId": channel_id });
        let path = format!("/api/app/guilds/{}/announce", snowflake(guild_id)?);
        one_guild(self.put(&self.agent, access_token, &path, &body)).map_err(|error| {
            // Aqui não há aviso de live para desmarcar: o que resta é a permissão.
            if error.to_string() == BOT_FAILED { anyhow!(CHANNEL_FAILED) } else { error }
        })
    }

    /// Liga a conta Cloudflare do servidor. `account_id` só quando uma recusa
    /// `choose-account` o pedir. Uma recusa do token vem como [`CloudflareRefused`].
    pub fn connect_cloudflare(
        &self,
        access_token: &str,
        guild_id: &str,
        token: &str,
        account_id: Option<&str>,
    ) -> Result<Guild> {
        #[derive(Deserialize)]
        struct Account {
            id: String,
            name: String,
        }
        #[derive(Deserialize)]
        struct Refusal {
            code: String,
            #[serde(default)]
            accounts: Vec<Account>,
        }
        let mut body = serde_json::json!({ "token": token });
        if let Some(account_id) = account_id {
            body["accountId"] = account_id.into();
        }
        let path = format!("/api/app/guilds/{}/cloudflare", snowflake(guild_id)?);
        let mut response =
            self.put(&self.slow_agent, access_token, &path, &body).context(UNREACHABLE)?;
        if response.status().as_u16() != 422 {
            return one_guild(Ok(response));
        }
        let Ok(refusal) = response.body_mut().read_json::<Refusal>() else {
            bail!("o servidor Keep respondeu 422");
        };
        Err(CloudflareRefused {
            code: refusal.code,
            accounts: refusal.accounts.into_iter().map(|a| (a.id, a.name)).collect(),
        }
        .into())
    }

    pub fn disconnect_cloudflare(&self, access_token: &str, guild_id: &str) -> Result<Guild> {
        let path = format!("/api/app/guilds/{}/cloudflare", snowflake(guild_id)?);
        one_guild(self.delete(access_token, &path))
    }

    /// Limite mensal de retransmissão, em GB, para todos os servidores da mesma conta.
    pub fn set_limit(&self, access_token: &str, guild_id: &str, gb: u32) -> Result<Guild> {
        let body = serde_json::json!({ "limitGb": gb });
        let path = format!("/api/app/guilds/{}/limit", snowflake(guild_id)?);
        one_guild(self.put(&self.agent, access_token, &path, &body))
    }

    pub fn guild_usage(&self, access_token: &str, guild_id: &str) -> Result<GuildUsage> {
        self.get(access_token, &format!("/api/app/guilds/{}/usage", snowflake(guild_id)?))
    }

    /// Como `relay_report`, com as lives só deste servidor.
    pub fn guild_report(
        &self,
        access_token: &str,
        guild_id: &str,
        days: u32,
    ) -> Result<RelayReport> {
        let id = snowflake(guild_id)?;
        self.get(access_token, &format!("/api/app/guilds/{id}/report?days={days}"))
    }

    /// Apaga a configuração do servidor e faz o bot sair.
    pub fn remove_guild(&self, access_token: &str, guild_id: &str) -> Result<()> {
        let path = format!("/api/app/guilds/{}", snowflake(guild_id)?);
        let answer = self.delete(access_token, &path);
        read::<serde_json::Value>(answer).map(drop)
    }

    /// Todos os servidores cadastrados; só o dono do Keep.
    pub fn owner_guilds(&self, access_token: &str) -> Result<Vec<Guild>> {
        #[derive(Deserialize)]
        struct Guilds {
            guilds: Vec<Guild>,
        }
        let found: Guilds = self.get(access_token, "/api/app/owner/guilds")?;
        Ok(found.guilds)
    }

    pub fn decide(&self, access_token: &str, guild_id: &str, decision: Decision) -> Result<Guild> {
        let id = snowflake(guild_id)?;
        let url = format!("{}/api/app/owner/guilds/{id}/{}", self.base, decision.path());
        one_guild(
            self.agent
                .post(url)
                .header("Authorization", format!("Bearer {access_token}"))
                .send_empty(),
        )
    }

    fn get<T: DeserializeOwned>(&self, access_token: &str, path: &str) -> Result<T> {
        read(
            self.agent
                .get(format!("{}{path}", self.base))
                .header("Authorization", format!("Bearer {access_token}"))
                .call(),
        )
    }

    fn put(
        &self,
        agent: &Agent,
        access_token: &str,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<Response<Body>, ureq::Error> {
        agent
            .put(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {access_token}"))
            .send_json(body)
    }

    fn delete(&self, access_token: &str, path: &str) -> Result<Response<Body>, ureq::Error> {
        self.agent
            .delete(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {access_token}"))
            .call()
    }

    pub fn relay_usage(&self, access_token: &str) -> Result<RelayUsage> {
        read(
            self.agent
                .get(format!("{}/api/app/usage", self.base))
                .header("Authorization", format!("Bearer {access_token}"))
                .call(),
        )
    }

    pub fn relay_report(&self, access_token: &str, days: u32) -> Result<RelayReport> {
        read(
            self.agent
                .get(format!("{}/api/app/report?days={days}", self.base))
                .header("Authorization", format!("Bearer {access_token}"))
                .call(),
        )
    }

    /// `room_token` identifica quem transmite, para o consumo dessa conexão ser contado
    /// à parte.
    pub fn ice_servers(&self, room_id: &str, room_token: &str) -> Result<Vec<IceServer>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Ice {
            ice_servers: Vec<IceServer>,
        }
        let ice: Ice = read(
            self.agent
                .get(format!("{}/api/ice?room={room_id}", self.base))
                .header("x-peek-token", room_token)
                .call(),
        )?;
        Ok(ice.ice_servers)
    }
}

const BAD_GUILD: &str = "Servidor do Discord inválido.";

/// O id entra no caminho do pedido: só dígitos, para ele não virar outra rota.
fn snowflake(guild_id: &str) -> Result<&str> {
    if guild_id.is_empty() || !guild_id.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!(BAD_GUILD);
    }
    Ok(guild_id)
}

fn read<T: DeserializeOwned>(result: Result<Response<Body>, ureq::Error>) -> Result<T> {
    let mut response = result.context(UNREACHABLE)?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        return response.body_mut().read_json().context("resposta inesperada do servidor Keep");
    }
    if status == 401 {
        return Err(Unauthorized.into());
    }
    let body = response.body_mut().read_json::<serde_json::Value>().ok();
    let Some(failure) = body.as_ref().and_then(serde_json::Value::as_object) else {
        bail!("o servidor Keep respondeu {status}");
    };
    let code = failure.get("code").and_then(serde_json::Value::as_str);
    let message = failure.get("error").and_then(serde_json::Value::as_str);
    if code.is_none() && message.is_none() {
        bail!("o servidor Keep respondeu {status}");
    }
    Err(anyhow!("{}", explain(status, code, message.unwrap_or_default())))
}

fn one_guild(result: Result<Response<Body>, ureq::Error>) -> Result<Guild> {
    read::<OneGuild>(result).map(|answer| answer.guild)
}

/// A frase em português de uma recusa. O código decide; um código desconhecido vale pelo
/// status, sem olhar o texto; sem código, o servidor é antigo e o texto ainda conta.
fn explain(status: u16, code: Option<&str>, message: &str) -> String {
    let Some(code) = code else {
        return translate(status, message);
    };
    let known = match code {
        "not-a-member" => "Sua conta não está em um servidor autorizado.",
        "stream-not-allowed" => HELD,
        "owner-only" => "Só o dono do Keep pode fazer isso.",
        "not-guild-admin" => "Só um admin do servidor pode fazer isso.",
        "guild-not-found" => "Este servidor não usa o Keep.",
        "guild-not-approved" => "Este servidor ainda não foi liberado para o Keep.",
        "guild-not-configured" => "Um admin do servidor ainda precisa escolher o canal de aviso.",
        "bot-not-in-guild" => BOT_NOT_IN_GUILD,
        "bot-missing" => "O bot do Keep saiu do servidor. Um admin precisa adicioná-lo de novo.",
        "guild-blocked" => "Este servidor não pode usar o Keep.",
        "guild-rejected" => "O pedido foi recusado. Tente de novo daqui a alguns dias.",
        "invalid-channel" => "Escolha um canal de texto.",
        "invalid-limit" => "Escolha um limite de 1 a 1000 GB.",
        "cloudflare-not-connected" => "Conecte uma conta Cloudflare a este servidor antes.",
        "cloudflare-unavailable" => "Não foi possível falar com a Cloudflare. Tente de novo.",
        "token-invalid" | "choose-account" | "missing-realtime" | "missing-analytics" => {
            cloudflare_problem(code)
        }
        "not-found" => OUTDATED,
        "rate-limited" => "Muitos pedidos seguidos. Espere um minuto e tente de novo.",
        "room-not-created" => UNFINISHED,
        "internal-error" => UNFINISHED,
        "announcement-failed" => BOT_FAILED,
        "discord-unavailable" => DISCORD_FAILED,
        "server-not-configured" => NOT_CONFIGURED,
        _ => {
            log::warn!("servidor Keep respondeu {status} ({code}): {message}");
            return translate(status, "");
        }
    };
    known.to_owned()
}

/// A recusa de um pedido feito antes de o bot entrar: vale a pena perguntar de novo.
pub const BOT_NOT_IN_GUILD: &str = "O bot ainda não entrou no servidor. Tente de novo.";
const HELD: &str = "Você ainda não pode transmitir: aceite as regras do servidor no Discord ou espere o castigo terminar.";
const OUTDATED: &str =
    "Este servidor Keep ainda não tem esse recurso. Publique a versão nova do Worker.";
const BOT_FAILED: &str = "O bot não conseguiu publicar o aviso no Discord. Desmarque o aviso para transmitir assim mesmo, ou confira as permissões do bot no canal.";
const CHANNEL_FAILED: &str =
    "Dê ao bot permissão de ver o canal, enviar mensagens e inserir links neste canal.";
const UNREACHABLE: &str = "não foi possível conectar ao servidor Keep";
const DISCORD_FAILED: &str = "Não foi possível falar com o Discord. Tente de novo.";
const NOT_CONFIGURED: &str = "O servidor Keep não está configurado para o app.";
const UNFINISHED: &str = "O servidor Keep não conseguiu concluir o pedido. Tente de novo.";

/// Para recusas sem código conhecido. As mensagens do servidor vêm em inglês.
fn translate(status: u16, message: &str) -> String {
    let known = match status {
        403 if message.starts_with("You cannot stream yet") => HELD,
        403 => "Sua conta não está em um servidor autorizado.",
        404 => OUTDATED,
        409 => "Entre em um canal de voz do Discord e tente de novo.",
        502 if message.starts_with("The bot could not post") => BOT_FAILED,
        502 => DISCORD_FAILED,
        503 => NOT_CONFIGURED,
        500 => UNFINISHED,
        _ => {
            log::warn!("servidor Keep respondeu {status}: {message}");
            return format!("O servidor Keep recusou o pedido (código {status}).");
        }
    };
    known.to_owned()
}

/// Aceita `https`, ou `http` só para o próprio computador (desenvolvimento).
pub fn normalize_url(url: &str) -> Result<String> {
    let raw = url.trim().trim_end_matches('/');
    if raw.is_empty() {
        bail!("informe o endereço do servidor Keep");
    }
    let normalized = match raw.split_once("://") {
        Some((scheme, rest)) => format!("{}://{rest}", scheme.to_ascii_lowercase()),
        None => format!("https://{raw}"),
    };
    if normalized.contains(|c: char| c.is_whitespace() || c.is_control())
        || normalized.contains(['?', '#', '\\'])
    {
        bail!("endereço inválido");
    }
    let uri: ureq::http::Uri = normalized.parse().context("endereço inválido")?;
    let authority = uri.authority().context("endereço inválido")?;
    if authority.as_str().contains('@') {
        bail!("endereço inválido");
    }
    let host = uri.host().filter(|host| !host.is_empty()).context("endereço inválido")?;
    // A autoridade é só `host` ou `host:porta`: nada de texto colado depois do colchete ou
    // da porta, que um leitor enxerga como o host de confiança e outro como o de verdade.
    let exact = match authority.port_u16() {
        Some(port) => authority.as_str() == format!("{host}:{port}"),
        None => authority.as_str() == host,
    };
    if !exact {
        bail!("endereço inválido");
    }
    let local = matches!(host.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "[::1]");
    match uri.scheme_str() {
        Some("https") => Ok(normalized),
        Some("http") if local => Ok(normalized),
        _ => bail!("o servidor precisa usar https"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guild_id_that_is_not_a_number_never_reaches_a_path() {
        let server = Server::new("https://keep.invalid").unwrap();
        for id in ["", "../owner", "1/2", "1?x=1", "12a", "１２"] {
            let refused = [
                server.request_guild("t", id).map(drop),
                server.channels("t", id).map(drop),
                server.set_announce("t", id, "1").map(drop),
                server.connect_cloudflare("t", id, "c", None).map(drop),
                server.disconnect_cloudflare("t", id).map(drop),
                server.set_limit("t", id, 1).map(drop),
                server.guild_usage("t", id).map(drop),
                server.guild_report("t", id, 7).map(drop),
                server.remove_guild("t", id),
                server.decide("t", id, Decision::Approve).map(drop),
            ];
            for (route, result) in refused.into_iter().enumerate() {
                assert_eq!(result.unwrap_err().to_string(), BAD_GUILD, "rota {route}, {id:?}");
            }
        }
        assert_eq!(snowflake("123456789012345678").unwrap(), "123456789012345678");
    }

    #[test]
    fn connecting_cloudflare_waits_longer_with_the_same_protections() {
        for (url, https_only) in [("https://keep.invalid", true), ("http://localhost:3000", false)]
        {
            let server = Server::new(url).unwrap();
            for (agent, seconds) in [(&server.agent, 15), (&server.slow_agent, 45)] {
                let config = agent.config();
                assert_eq!(config.timeouts().global, Some(Duration::from_secs(seconds)));
                assert_eq!(config.max_redirects(), 0);
                assert_eq!(config.https_only(), https_only);
            }
        }
    }

    #[test]
    fn requires_https_outside_this_computer() {
        assert_eq!(normalize_url(" keep.example.dev/ ").unwrap(), "https://keep.example.dev");
        assert_eq!(normalize_url("http://localhost:3000").unwrap(), "http://localhost:3000");
        assert!(normalize_url("http://keep.example.dev").is_err());
        assert!(normalize_url("http://localhost@evil.example").is_err());
        assert!(normalize_url("http://localhost.evil.example").is_err());
        assert!(normalize_url("ftp://keep.example").is_err());
        assert!(normalize_url("").is_err());
    }

    #[test]
    fn the_address_must_be_exactly_a_host_and_an_optional_port() {
        assert_eq!(normalize_url("HTTPS://keep.example.dev").unwrap(), "https://keep.example.dev");
        assert_eq!(
            normalize_url("https://keep.example.dev/base/").unwrap(),
            "https://keep.example.dev/base"
        );
        assert_eq!(normalize_url("http://[::1]:3000").unwrap(), "http://[::1]:3000");
        assert_eq!(normalize_url("http://127.0.0.1:8787").unwrap(), "http://127.0.0.1:8787");
        for invalid in [
            "http://[::1]evil.example",
            "http://localhost:80?foo",
            "https://keep.example?x=1",
            "https://keep.example#frag",
            "https://user@keep.example",
            "https://keep.example:",
            "https://keep.example:abc",
            "https://keep example",
            "https://keep.example\\evil",
            "https://",
        ] {
            assert!(normalize_url(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn server_messages_are_shown_in_portuguese() {
        for status in [400, 403, 404, 409, 413, 500, 502, 503] {
            let shown = translate(status, "Something in English.");
            assert!(!shown.contains("English"), "{status}: {shown}");
        }
        assert!(
            translate(502, "The bot could not post in the announcement channel.").contains("bot")
        );
        // Quem está no servidor, mas retido por ele, precisa saber o motivo.
        let held = translate(403, "You cannot stream yet: accept the server rules.");
        assert!(held.contains("regras") && held.contains("castigo"), "{held}");
        assert!(translate(403, "You are not a member.").contains("autorizado"));
    }

    #[test]
    fn reads_the_relay_usage() {
        let usage: RelayUsage = serde_json::from_str(
            r#"{"state":"ok","usedBytes":1200,"limitBytes":750000000000,"windowDays":31}"#,
        )
        .unwrap();
        assert_eq!((usage.state, usage.used_bytes), (RelayState::Ok, Some(1200)));
        let unknown: RelayUsage = serde_json::from_str(
            r#"{"state":"unknown","usedBytes":null,"limitBytes":1,"windowDays":31}"#,
        )
        .unwrap();
        assert_eq!(unknown.used_bytes, None);
        // Um servidor anterior ao relatório não diz quem é o dono.
        assert!(!unknown.owner);
    }

    #[test]
    fn reads_the_report_by_live() {
        let report: RelayReport = serde_json::from_str(
            r#"{"state":"ok","days":7,"totalBytes":30,"unattributedBytes":5,"hosts":[
                {"name":"Ana","bytes":25,"hostBytes":5,"viewerBytes":20,"lives":[
                    {"startedAt":1000,"endedAt":null,"hostBytes":5,"viewerBytes":20}]}]}"#,
        )
        .unwrap();
        assert_eq!((report.state, report.days, report.total_bytes), (RelayState::Ok, 7, 30));
        let live = &report.hosts[0].lives[0];
        assert_eq!((live.started_at, live.ended_at, live.viewer_bytes), (1000, None, 20));
    }

    #[test]
    fn builds_the_socket_url() {
        let server = Server::new("https://keep.example").unwrap();
        assert_eq!(server.host_socket_url("abc123"), "wss://keep.example/ws?room=abc123&role=host");
        assert_eq!(server.lives_socket_url(), "wss://keep.example/api/app/lives");
    }

    #[test]
    fn ice_urls_may_be_one_or_many() {
        let one: IceServer = serde_json::from_str(r#"{"urls":"stun:a"}"#).unwrap();
        let many: IceServer =
            serde_json::from_str(r#"{"urls":["turn:a","turn:b"],"username":"u","credential":"c"}"#)
                .unwrap();
        assert_eq!(one.urls, ["stun:a"]);
        assert_eq!(many.urls.len(), 2);
    }
}
