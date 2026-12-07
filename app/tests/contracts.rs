//! Confere o app contra os exemplos de `contracts/v1`, os mesmos que o projeto do
//! servidor confere. O protocolo está descrito em `design/PROTOCOL.md`.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use keep::{
    rtc::Host,
    server::{
        Channel, CloudflareRefused, Decision, KeepState, RelayState, Server, TurnSource,
        Unauthorized, cloudflare_problem,
    },
    signal::{self, Event, Frame, Hello},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::{Message, protocol::frame::coding::CloseCode};
use webrtc::{
    ice_transport::ice_candidate::RTCIceCandidateInit,
    peer_connection::sdp::{sdp_type::RTCSdpType, session_description::RTCSessionDescription},
};

const HTTP: &str = include_str!("../../contracts/v1/http.json");
const SOCKET: &str = include_str!("../../contracts/v1/socket.json");
const SUMS: &str = include_str!("../../contracts/v1/SHA256SUMS");
const WAIT: Duration = Duration::from_secs(15);
const GUILD: &str = "300000000000000003";

fn corpus(text: &str) -> Value {
    serde_json::from_str(text).expect("corpus em JSON")
}

fn text<'a>(value: &'a Value, path: &str) -> &'a str {
    value.pointer(path).and_then(Value::as_str).unwrap_or_else(|| panic!("falta {path}"))
}

/// Um campo novo em qualquer objeto: o app precisa continuar entendendo.
fn with_future_fields(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut grown: serde_json::Map<String, Value> = fields
                .iter()
                .map(|(key, value)| (key.clone(), with_future_fields(value)))
                .collect();
            grown.insert("futureField".to_owned(), json!({ "n": 1 }));
            Value::Object(grown)
        }
        Value::Array(items) => Value::Array(items.iter().map(with_future_fields).collect()),
        other => other.clone(),
    }
}

/// Tudo o que o exemplo tem existe em `real`, com o mesmo tipo.
fn assert_shape(real: &Value, example: &Value, path: &str) {
    match example {
        Value::Object(fields) => {
            for (key, expected) in fields {
                let found = real.get(key).unwrap_or_else(|| panic!("falta {path}.{key}"));
                assert_shape(found, expected, &format!("{path}.{key}"));
                if key == "type" {
                    assert_eq!(found, expected, "{path}.{key}");
                }
            }
        }
        other => assert_eq!(
            std::mem::discriminant(real),
            std::mem::discriminant(other),
            "tipo de {path}: {real}"
        ),
    }
}

struct Asked {
    line: String,
    headers: Vec<String>,
    body: Value,
}

impl Asked {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|line| {
            let (found, value) = line.split_once(':')?;
            found.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// Um servidor que responde uma vez a cada pedido, na ordem, e conta o que recebeu.
fn http_server(answers: Vec<(u16, Value)>) -> (Server, mpsc::Receiver<Asked>) {
    raw_server(answers.into_iter().map(|(status, body)| (status, body.to_string())).collect())
}

/// O mesmo, com o corpo exatamente como escrito.
fn raw_server(answers: Vec<(u16, String)>) -> (Server, mpsc::Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = Server::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let (seen, asked) = mpsc::channel();
    thread::spawn(move || {
        for (status, answer) in answers {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            let mut reader = BufReader::new(stream);
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim_end().is_empty() {
                    break;
                }
                lines.push(line.trim_end().to_owned());
            }
            let mut request = Asked { line: lines.remove(0), headers: lines, body: Value::Null };
            let length: usize =
                request.header("content-length").map_or(0, |value| value.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            if length > 0 {
                request.body = serde_json::from_slice(&body).unwrap();
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
            seen.send(request).unwrap();
        }
    });
    (server, asked)
}

#[test]
fn the_corpus_matches_its_checksums() {
    let files = [("http.json", HTTP), ("socket.json", SOCKET)];
    assert_eq!(SUMS.lines().count(), files.len());
    for (name, content) in files {
        // O Git pode entregar o arquivo com fim de linha do Windows.
        let digest = Sha256::digest(content.replace('\r', "").as_bytes());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let line = format!("{hex}  {name}");
        assert!(SUMS.lines().any(|found| found == line), "esperado em SHA256SUMS: {line}");
    }
}

#[test]
fn the_login_requests_and_answers_follow_the_examples() {
    let http = corpus(HTTP);
    let answers =
        ["oauthSettings", "tokens", "tokens"].map(|name| (200, with_future_fields(&http[name])));
    let (server, asked) = http_server(answers.to_vec());

    let settings = server.oauth_settings().unwrap();
    assert_eq!(settings.client_id, text(&http, "/oauthSettings/clientId"));
    assert_eq!(settings.redirect_uri, text(&http, "/oauthSettings/redirectUri"));
    assert_eq!(asked.recv_timeout(WAIT).unwrap().line, "GET /api/app/oauth HTTP/1.1");

    let login = &http["loginRequest"];
    let tokens = server.exchange_code(text(login, "/code"), text(login, "/codeVerifier")).unwrap();
    assert_eq!(tokens.access_token, text(&http, "/tokens/accessToken"));
    assert_eq!(tokens.refresh_token.as_deref(), Some(text(&http, "/tokens/refreshToken")));
    assert_eq!(tokens.expires_in, http["tokens"]["expiresIn"].as_u64().unwrap());
    assert_eq!(tokens.user.id, text(&http, "/tokens/user/id"));
    assert_eq!(tokens.user.name, text(&http, "/tokens/user/name"));
    assert_eq!(tokens.user.avatar_url.as_deref(), Some(text(&http, "/tokens/user/avatarUrl")));
    let sent = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(sent.line, "POST /api/app/oauth HTTP/1.1");
    assert_eq!(&sent.body, login);

    server.refresh(text(&http, "/refreshRequest/refreshToken")).unwrap();
    assert_eq!(asked.recv_timeout(WAIT).unwrap().body, http["refreshRequest"]);
}

#[test]
fn the_room_and_relay_calls_follow_the_examples() {
    let http = corpus(HTTP);
    let answers =
        ["room", "iceOne", "iceMany", "room"].map(|name| (200, with_future_fields(&http[name])));
    let (server, asked) = http_server(answers.to_vec());

    let request = &http["roomRequest"];
    let room = server
        .create_room(
            "acesso-de-exemplo",
            GUILD,
            request["listed"].as_bool().unwrap(),
            request["announce"].as_bool().unwrap(),
        )
        .unwrap();
    assert_eq!(room.room_id, text(&http, "/room/roomId"));
    assert_eq!(room.token, text(&http, "/room/token"));
    assert_eq!(room.room_url, text(&http, "/room/roomUrl"));
    assert_eq!(room.host_name, text(&http, "/room/hostName"));
    let sent = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(sent.line, "POST /api/app/rooms HTTP/1.1");
    assert_eq!(&sent.body, request);
    assert_eq!(sent.header("authorization"), Some("Bearer acesso-de-exemplo"));

    let one = server.ice_servers(&room.room_id, &room.token).unwrap();
    assert_eq!(one[0].urls, [text(&http, "/iceOne/iceServers/0/urls")]);
    assert_eq!((&one[0].username, &one[0].credential), (&None, &None));
    let sent = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(sent.line, format!("GET /api/ice?room={} HTTP/1.1", room.room_id));
    assert_eq!(sent.header("x-peek-token"), Some(room.token.as_str()));

    let many = server.ice_servers(&room.room_id, &room.token).unwrap();
    assert_eq!(many[0].urls.len(), 2);
    assert_eq!(many[0].username.as_deref(), Some(text(&http, "/iceMany/iceServers/0/username")));
    assert_eq!(
        many[0].credential.as_deref(),
        Some(text(&http, "/iceMany/iceServers/0/credential"))
    );
    asked.recv_timeout(WAIT).unwrap();

    // Sem servidor escolhido o campo não vai: o Worker trata "" como servidor não liberado.
    server.create_room("acesso-de-exemplo", "", true, false).unwrap();
    assert_eq!(asked.recv_timeout(WAIT).unwrap().body, http["roomRequestLegacy"]);
}

#[test]
fn the_usage_and_report_answers_follow_the_examples() {
    let http = corpus(HTTP);
    let answers = ["usage", "usageMinimal", "usageBlocked", "usageOff", "report"]
        .map(|name| (200, with_future_fields(&http[name])));
    let (server, asked) = http_server(answers.to_vec());

    let usage = server.relay_usage("acesso-de-exemplo").unwrap();
    assert_eq!(usage.state, RelayState::Ok);
    assert_eq!(usage.used_bytes, http["usage"]["usedBytes"].as_u64());
    assert_eq!(Some(usage.limit_bytes), http["usage"]["limitBytes"].as_u64());
    assert_eq!(Some(u64::from(usage.window_days)), http["usage"]["windowDays"].as_u64());
    assert!(usage.owner);
    assert_eq!(asked.recv_timeout(WAIT).unwrap().line, "GET /api/app/usage HTTP/1.1");

    // Sem `owner` e com o uso desconhecido, como um servidor anterior ao relatório.
    let minimal = server.relay_usage("acesso-de-exemplo").unwrap();
    assert_eq!(
        (minimal.state, minimal.used_bytes, minimal.owner),
        (RelayState::Unknown, None, false)
    );

    asked.recv_timeout(WAIT).unwrap();
    for (example, state) in [("usageBlocked", RelayState::Blocked), ("usageOff", RelayState::Off)] {
        let usage = server.relay_usage("acesso-de-exemplo").unwrap();
        assert_eq!(usage.state, state);
        assert_eq!(usage.used_bytes, http[example]["usedBytes"].as_u64());
        assert!(usage.owner);
        asked.recv_timeout(WAIT).unwrap();
    }
    let report = server.relay_report("acesso-de-exemplo", 7).unwrap();
    assert_eq!(asked.recv_timeout(WAIT).unwrap().line, "GET /api/app/report?days=7 HTTP/1.1");
    assert_eq!(Some(report.total_bytes), http["report"]["totalBytes"].as_u64());
    assert_eq!(Some(report.unattributed_bytes), http["report"]["unattributedBytes"].as_u64());
    let host = &report.hosts[0];
    assert_eq!(host.name, text(&http, "/report/hosts/0/name"));
    assert_eq!(host.bytes, host.host_bytes + host.viewer_bytes);
    assert_eq!(
        Some(host.lives[0].started_at),
        http["report"]["hosts"][0]["lives"][0]["startedAt"].as_u64()
    );
    assert_eq!(host.lives[0].ended_at, None);
    assert_eq!(
        host.lives[1].ended_at,
        Some(http["report"]["hosts"][0]["lives"][1]["endedAt"].as_u64().expect("endedAt"))
    );
}

#[test]
fn a_refusal_is_explained_without_the_server_text() {
    let http = corpus(HTTP);
    let (server, _asked) = http_server(vec![(403, with_future_fields(&http["error"]))]);
    let shown = server.create_room("acesso-de-exemplo", GUILD, true, true).unwrap_err().to_string();
    assert!(!shown.contains(text(&http, "/error/error")), "{shown}");
    assert!(shown.contains("autorizado"), "{shown}");
}

/// O próximo pedido recebido: linha, login e corpo.
fn expect(asked: &mpsc::Receiver<Asked>, line: &str, body: &Value) {
    let sent = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(sent.line, format!("{line} HTTP/1.1"));
    assert_eq!(sent.header("authorization"), Some("Bearer acesso-de-exemplo"), "{line}");
    assert_eq!(&sent.body, body, "{line}");
}

#[test]
fn the_guild_calls_follow_the_examples() {
    let http = corpus(HTTP);
    let listed = &http["guilds"]["guilds"];
    let one = (200, with_future_fields(&json!({ "guild": listed[0] })));
    let example = |name: &str| (200, with_future_fields(&http[name]));
    let (server, asked) = http_server(vec![
        example("guilds"),
        one.clone(),
        example("channels"),
        one.clone(),
        one.clone(),
        one.clone(),
        one.clone(),
        one.clone(),
        example("guildUsage"),
        example("report"),
        example("guildRemoved"),
        example("ownerGuilds"),
        example("ownerDecision"),
        example("ownerDecision"),
        example("ownerDecision"),
        example("ownerDecision"),
    ]);
    let token = "acesso-de-exemplo";
    let base = format!("/api/app/guilds/{GUILD}");
    let none = Value::Null;

    let list = server.guilds(token).unwrap();
    expect(&asked, "GET /api/app/guilds", &none);
    assert_eq!(list.cloudflare_token_url, text(&http, "/guilds/cloudflareTokenUrl"));
    assert_eq!(list.guilds.len(), 2);
    let first = &list.guilds[0];
    assert_eq!(first.id, GUILD);
    assert_eq!(first.name, text(&http, "/guilds/guilds/0/name"));
    assert_eq!(first.icon_url.as_deref(), Some(text(&http, "/guilds/guilds/0/iconUrl")));
    assert_eq!(
        (first.is_admin, first.keep, first.bot_missing, first.turn),
        (true, KeepState::Approved, false, TurnSource::Legacy)
    );
    assert_eq!(
        first.announce_channel_id.as_deref(),
        Some(text(&http, "/guilds/guilds/0/announceChannelId"))
    );
    assert_eq!(first.install_url, None);
    let other = &list.guilds[1];
    assert_eq!((other.keep, other.turn), (KeepState::None, TurnSource::None));
    assert_eq!((&other.icon_url, &other.announce_channel_id), (&None, &None));
    assert_eq!(other.install_url.as_deref(), Some(text(&http, "/guilds/guilds/1/installUrl")));

    assert_eq!(&server.request_guild(token, GUILD).unwrap(), first);
    expect(&asked, &format!("POST {base}/request"), &none);

    let channels = server.channels(token, GUILD).unwrap();
    expect(&asked, &format!("GET {base}/channels"), &none);
    assert_eq!(
        channels[0],
        Channel {
            id: text(&http, "/channels/channels/0/id").to_owned(),
            name: text(&http, "/channels/channels/0/name").to_owned(),
        }
    );
    assert_eq!(channels.len(), 2);

    let channel = text(&http, "/announceRequest/channelId");
    assert_eq!(&server.set_announce(token, GUILD, channel).unwrap(), first);
    expect(&asked, &format!("PUT {base}/announce"), &http["announceRequest"]);

    let cloudflare = &http["cloudflareRequest"];
    let cf_token = text(cloudflare, "/token");
    server
        .connect_cloudflare(token, GUILD, cf_token, Some(text(cloudflare, "/accountId")))
        .unwrap();
    expect(&asked, &format!("PUT {base}/cloudflare"), cloudflare);
    // Sem conta escolhida o campo não vai.
    server.connect_cloudflare(token, GUILD, cf_token, None).unwrap();
    expect(&asked, &format!("PUT {base}/cloudflare"), &json!({ "token": cf_token }));

    server.disconnect_cloudflare(token, GUILD).unwrap();
    expect(&asked, &format!("DELETE {base}/cloudflare"), &none);

    let limit = u32::try_from(http["limitRequest"]["limitGb"].as_u64().unwrap()).unwrap();
    server.set_limit(token, GUILD, limit).unwrap();
    expect(&asked, &format!("PUT {base}/limit"), &http["limitRequest"]);

    let usage = server.guild_usage(token, GUILD).unwrap();
    expect(&asked, &format!("GET {base}/usage"), &none);
    assert_eq!(usage.usage.state, RelayState::Ok);
    assert_eq!(usage.usage.used_bytes, http["guildUsage"]["usedBytes"].as_u64());
    assert_eq!(Some(usage.usage.limit_bytes), http["guildUsage"]["limitBytes"].as_u64());
    assert!(!usage.usage.owner);
    assert_eq!(usage.shared_with, 1);

    let report = server.guild_report(token, GUILD, 7).unwrap();
    expect(&asked, &format!("GET {base}/report?days=7"), &none);
    assert_eq!(Some(report.total_bytes), http["report"]["totalBytes"].as_u64());

    server.remove_guild(token, GUILD).unwrap();
    expect(&asked, &format!("DELETE {base}"), &none);

    let owned = server.owner_guilds(token).unwrap();
    expect(&asked, "GET /api/app/owner/guilds", &none);
    assert_eq!((owned[0].is_admin, owned[0].requested_at), (false, None));
    assert_eq!((owned[0].legacy, owned[1].legacy), (true, false));
    assert_eq!(owned[1].keep, KeepState::Pending);
    assert_eq!(
        owned[1].requested_by.as_deref(),
        Some(text(&http, "/ownerGuilds/guilds/1/requestedBy"))
    );
    assert_eq!(owned[1].requested_at, http["ownerGuilds"]["guilds"][1]["requestedAt"].as_u64());

    let pending = &owned[1].id;
    for (decision, action) in [
        (Decision::Approve, "approve"),
        (Decision::Reject, "reject"),
        (Decision::Block, "block"),
        (Decision::Unblock, "unblock"),
    ] {
        let decided = server.decide(token, pending, decision).unwrap();
        assert_eq!(decided.id, text(&http, "/ownerDecision/guild/id"));
        expect(&asked, &format!("POST /api/app/owner/guilds/{pending}/{action}"), &none);
    }
}

#[test]
fn a_cloudflare_refusal_keeps_its_code_and_accounts() {
    let http = corpus(HTTP);
    let refusal = |status: u16, body: Value| {
        let (server, _asked) = http_server(vec![(status, body)]);
        server.connect_cloudflare("acesso-de-exemplo", GUILD, "token", None).unwrap_err()
    };

    let error = refusal(422, with_future_fields(&http["chooseAccount"]));
    let refused = error.downcast_ref::<CloudflareRefused>().expect("recusa da Cloudflare");
    assert_eq!(refused.code, "choose-account");
    let account = |index: usize| {
        let at = &http["chooseAccount"]["accounts"][index];
        (text(at, "/id").to_owned(), text(at, "/name").to_owned())
    };
    assert_eq!(refused.accounts, [account(0), account(1)]);
    assert_eq!(error.to_string(), cloudflare_problem("choose-account"));

    // Lista vazia: a Cloudflare não disse a conta; o app vai pedir o Account ID.
    let error = refusal(422, json!({ "code": "choose-account", "error": "x", "accounts": [] }));
    assert!(error.downcast_ref::<CloudflareRefused>().unwrap().accounts.is_empty());

    for (code, phrase) in [
        ("token-invalid", "O token não foi aceito. Crie outro pelo botão e cole aqui."),
        (
            "missing-realtime",
            "A Cloudflare não deixou criar o TURN. Em conta nova, ative antes o Realtime (pede um cartão). Se já está ativo, crie outro token pelo botão.",
        ),
        (
            "missing-analytics",
            "O token não tem a permissão Account Analytics. Crie outro pelo botão.",
        ),
        ("choose-account", "Escolha a conta Cloudflare do servidor."),
    ] {
        let error = refusal(422, json!({ "code": code, "error": "Remote text." }));
        assert_eq!(error.downcast_ref::<CloudflareRefused>().unwrap().code, code);
        assert_eq!(error.to_string(), phrase);
        assert_eq!(cloudflare_problem(code), phrase);
    }

    // As outras recusas continuam como nas demais chamadas.
    let error = refusal(403, json!({ "code": "not-guild-admin", "error": "x" }));
    assert!(error.downcast_ref::<CloudflareRefused>().is_none());
    assert_eq!(error.to_string(), "Só um admin do servidor pode fazer isso.");
    let error = refusal(401, json!({ "code": "login-required", "error": "x" }));
    assert!(error.downcast_ref::<Unauthorized>().is_some());
    assert_eq!(refusal(422, json!({})).to_string(), "o servidor Keep respondeu 422");
}

#[test]
fn a_failed_test_message_asks_for_the_channel_permissions() {
    let body = json!({ "code": "announcement-failed", "error": "Remote text." });
    let (server, _asked) = http_server(vec![(502, body)]);
    let error = server.set_announce("acesso-de-exemplo", GUILD, "1").unwrap_err();
    assert_eq!(
        error.to_string(),
        "Dê ao bot permissão de ver o canal, enviar mensagens e inserir links neste canal."
    );
}

/// O que o app mostra ao receber este status e este corpo ao criar uma sala.
fn shown(status: u16, body: Value) -> anyhow::Error {
    let (server, _asked) = http_server(vec![(status, body)]);
    server.create_room("acesso-de-exemplo", GUILD, true, true).unwrap_err()
}

const RULES: &str = "Você ainda não pode transmitir: aceite as regras do servidor no Discord ou espere o castigo terminar.";
const NOT_MEMBER: &str = "Sua conta não está em um servidor autorizado.";
const MISSING: &str =
    "Este servidor Keep ainda não tem esse recurso. Publique a versão nova do Worker.";
const BOT: &str = "O bot não conseguiu publicar o aviso no Discord. Desmarque o aviso para transmitir assim mesmo, ou confira as permissões do bot no canal.";
const DISCORD: &str = "Não foi possível falar com o Discord. Tente de novo.";
const NOT_CONFIGURED: &str = "O servidor Keep não está configurado para o app.";
const UNFINISHED: &str = "O servidor Keep não conseguiu concluir o pedido. Tente de novo.";
const TOO_MANY: &str = "Muitos pedidos seguidos. Espere um minuto e tente de novo.";
const OWNER_ONLY: &str = "Só o dono do Keep pode fazer isso.";
const VOICE: &str = "Entre em um canal de voz do Discord e tente de novo.";

fn refused(status: u16) -> String {
    format!("O servidor Keep recusou o pedido (código {status}).")
}

#[test]
fn every_refusal_in_the_catalogue_is_explained() {
    let http = corpus(HTTP);
    let catalogue = http["errors"].as_array().unwrap();
    assert!(!catalogue.is_empty());
    for entry in catalogue {
        let status = u16::try_from(entry["status"].as_u64().unwrap()).unwrap();
        let code = text(entry, "/code");
        let error = shown(status, json!({ "error": entry["error"], "code": code }));
        // Só o 401 faz o app renovar a sessão ou pedir um novo login.
        assert_eq!(error.downcast_ref::<Unauthorized>().is_some(), status == 401, "{code}");
        if status == 401 {
            continue;
        }
        let expected = match code {
            "not-a-member" => NOT_MEMBER.to_owned(),
            "stream-not-allowed" => RULES.to_owned(),
            "owner-only" => OWNER_ONLY.to_owned(),
            "not-found" => MISSING.to_owned(),
            "rate-limited" => TOO_MANY.to_owned(),
            "room-not-created" => UNFINISHED.to_owned(),
            "internal-error" => UNFINISHED.to_owned(),
            "announcement-failed" => BOT.to_owned(),
            "discord-unavailable" => DISCORD.to_owned(),
            "server-not-configured" => NOT_CONFIGURED.to_owned(),
            "invalid-channel" => "Escolha um canal de texto.".to_owned(),
            "not-guild-admin" => "Só um admin do servidor pode fazer isso.".to_owned(),
            "guild-not-found" => "Este servidor não usa o Keep.".to_owned(),
            "guild-not-approved" => "Este servidor ainda não foi liberado para o Keep.".to_owned(),
            "guild-not-configured" => {
                "Um admin do servidor ainda precisa escolher o canal de aviso.".to_owned()
            }
            "bot-not-in-guild" => "O bot ainda não entrou no servidor. Tente de novo.".to_owned(),
            "bot-missing" => {
                "O bot do Keep saiu do servidor. Um admin precisa adicioná-lo de novo.".to_owned()
            }
            "guild-blocked" => "Este servidor não pode usar o Keep.".to_owned(),
            "guild-rejected" => {
                "O pedido foi recusado. Tente de novo daqui a alguns dias.".to_owned()
            }
            "invalid-limit" => "Escolha um limite de 1 a 1000 GB.".to_owned(),
            "cloudflare-not-connected" => {
                "Conecte uma conta Cloudflare a este servidor antes.".to_owned()
            }
            "cloudflare-unavailable" => {
                "Não foi possível falar com a Cloudflare. Tente de novo.".to_owned()
            }
            "token-invalid" | "choose-account" | "missing-realtime" | "missing-analytics" => {
                cloudflare_problem(code).to_owned()
            }
            // Erros do próprio programa: nada a pedir à pessoa.
            "invalid-json" | "missing-login-code" | "request-too-large" | "websocket-required" => {
                refused(status)
            }
            other => panic!("código sem frase no teste: {other}"),
        };
        assert_eq!(error.to_string(), expected, "{code}");
    }
}

#[test]
fn a_server_without_codes_is_explained_as_before() {
    let http = corpus(HTTP);
    for entry in http["errors"].as_array().unwrap() {
        let status = u16::try_from(entry["status"].as_u64().unwrap()).unwrap();
        let message = text(entry, "/error");
        let error = shown(status, json!({ "error": message }));
        assert_eq!(error.downcast_ref::<Unauthorized>().is_some(), status == 401, "{message}");
        let expected = match status {
            401 => continue,
            403 if message.starts_with("You cannot stream yet") => RULES.to_owned(),
            403 => NOT_MEMBER.to_owned(),
            404 => MISSING.to_owned(),
            // Os 409 de hoje são todos de rotas que um servidor sem códigos não tem.
            409 => VOICE.to_owned(),
            500 => UNFINISHED.to_owned(),
            502 if message.starts_with("The bot could not post") => BOT.to_owned(),
            502 => DISCORD.to_owned(),
            503 => NOT_CONFIGURED.to_owned(),
            other => refused(other),
        };
        assert_eq!(error.to_string(), expected, "{message}");
    }
}

#[test]
fn the_code_decides_and_remote_text_is_never_shown() {
    let reworded = json!({ "error": "Reworded text.", "code": "stream-not-allowed" });
    assert_eq!(shown(403, reworded).to_string(), RULES);
    // Código que este app não conhece: vale o status, sem olhar a frase.
    let newer = json!({ "error": "You cannot stream yet: new rule.", "code": "from-the-future" });
    assert_eq!(shown(403, newer).to_string(), NOT_MEMBER);
    let unknown = json!({ "error": "Secret detail.", "code": "from-the-future" });
    assert_eq!(shown(418, unknown).to_string(), refused(418));
    // Um código que não é texto é ignorado, como se faltasse.
    let odd = json!({ "error": "The bot could not post.", "code": 7 });
    assert_eq!(shown(502, odd).to_string(), BOT);
    // Cada código conhecido decide sozinho, mesmo com um status que não combina.
    for (code, expected) in [
        ("not-a-member", NOT_MEMBER),
        ("stream-not-allowed", RULES),
        ("owner-only", OWNER_ONLY),
        ("not-found", MISSING),
        ("rate-limited", TOO_MANY),
        ("room-not-created", UNFINISHED),
        ("internal-error", UNFINISHED),
        ("announcement-failed", BOT),
        ("discord-unavailable", DISCORD),
        ("server-not-configured", NOT_CONFIGURED),
    ] {
        let body = json!({ "error": "Any text.", "code": code });
        assert_eq!(shown(418, body).to_string(), expected, "{code}");
    }
    // JSON válido em outro formato.
    assert_eq!(shown(502, json!("texto")).to_string(), "o servidor Keep respondeu 502");
}

#[test]
fn an_internal_failure_has_its_own_message_without_changing_legacy_servers() {
    for status in [500, 418] {
        let error = shown(status, json!({ "code": "internal-error", "error": "Private detail." }));
        assert_eq!(error.to_string(), UNFINISHED);
        assert!(error.downcast_ref::<Unauthorized>().is_none());
    }
    assert_eq!(shown(500, json!({ "error": "Old server failure." })).to_string(), UNFINISHED);
    // An old client that does not know the new code can still use the 500 status.
    assert_eq!(
        shown(500, json!({ "code": "from-the-future", "error": "Private detail." })).to_string(),
        UNFINISHED
    );
}

#[test]
fn a_code_without_the_english_message_still_explains_the_refusal() {
    assert_eq!(shown(403, json!({ "code": "stream-not-allowed" })).to_string(), RULES);
    assert_eq!(shown(403, json!({ "code": "stream-not-allowed", "error": 7 })).to_string(), RULES);
    assert_eq!(shown(403, json!({ "code": "from-the-future" })).to_string(), NOT_MEMBER);
    assert_eq!(shown(502, json!({})).to_string(), "o servidor Keep respondeu 502");
}

#[test]
fn the_keep_api_does_not_follow_redirects() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // Um segundo endereço que não pode receber o pedido (nem os cabeçalhos dele).
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = other.local_addr().unwrap();
    let reached = Arc::new(AtomicBool::new(false));
    let flag = reached.clone();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = other.accept() {
            flag.store(true, Ordering::SeqCst);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\
                  Connection: close\r\n\r\n{}",
            );
        }
    });
    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = Server::new(&format!("http://{}", first.local_addr().unwrap())).unwrap();
    thread::spawn(move || {
        let (mut stream, _) = first.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim_end().is_empty() {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        write!(
            stream,
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target}/outro\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let error = server.create_room("acesso-de-exemplo", GUILD, true, true).unwrap_err();
    thread::sleep(Duration::from_millis(300));
    assert!(!reached.load(Ordering::SeqCst), "o pedido foi repetido em outro endereço");
    assert_eq!(error.to_string(), "o servidor Keep respondeu 307");
}

#[test]
fn a_body_that_is_not_the_expected_json_is_reported_by_status() {
    let bodies = [
        "<html>Bad gateway</html>",
        r#"{"error":"cortado","code":"#,
        r#"[7,"stream-not-allowed"]"#,
        "",
    ];
    for status in [401, 429, 502] {
        for body in bodies {
            let (server, _asked) = raw_server(vec![(status, body.to_owned())]);
            let error = server.create_room("acesso-de-exemplo", GUILD, true, true).unwrap_err();
            // O 401 vale mesmo sem corpo legível: é o que pede um novo login.
            assert_eq!(error.downcast_ref::<Unauthorized>().is_some(), status == 401);
            if status != 401 {
                assert_eq!(error.to_string(), format!("o servidor Keep respondeu {status}"));
            }
        }
    }
}

#[tokio::test]
async fn a_room_that_drops_every_connection_is_retried_ever_slower() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?room=sala00exemplo&role=host", listener.local_addr().unwrap());
    let hello = Hello { token: "t".into(), name: "n".into(), session: "s".into() };
    let (send, outgoing) = tokio::sync::mpsc::unbounded_channel();
    let (events, _received) = tokio::sync::mpsc::unbounded_channel();
    let running = tokio::spawn(signal::run(url, hello, outgoing, events));

    let mut accepted = Vec::new();
    for _ in 0..3 {
        let (stream, _) = tokio::time::timeout(WAIT, listener.accept())
            .await
            .expect("sem nova tentativa")
            .unwrap();
        accepted.push(std::time::Instant::now());
        let mut room = tokio_tungstenite::accept_async(stream).await.unwrap();
        room.next().await.unwrap().unwrap();
        // Um "pong" sem o `hosted` não prova que a sala aceitou a transmissão.
        room.send(Message::text("pong")).await.unwrap();
        drop(room);
    }
    let first_gap = accepted[1] - accepted[0];
    let second_gap = accepted[2] - accepted[1];
    // `signal.rs` aplica jitter de ±20%: a 1ª espera fica em 0,4–0,6 s e a 2ª em
    // 0,8–1,2 s. Os intervalos possíveis nunca se cruzam, então a 2ª é sempre
    // maior que a 1ª e nunca menor que 0,8 s (750 ms dá folga para a latência).
    assert!(
        second_gap >= Duration::from_millis(750) && second_gap > first_gap,
        "a espera não cresceu: 1ª {first_gap:?}, 2ª {second_gap:?}"
    );
    drop(send);
    let _ = tokio::time::timeout(WAIT, running).await;
}

#[tokio::test]
async fn the_room_connection_speaks_the_documented_frames() {
    let socket = corpus(SOCKET);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?room=sala00exemplo&role=host", listener.local_addr().unwrap());
    let hello = &socket["hostToServer"]["host"];
    let hello = Hello {
        token: text(hello, "/token").to_owned(),
        name: text(hello, "/name").to_owned(),
        session: text(hello, "/session").to_owned(),
    };
    let (send, outgoing) = tokio::sync::mpsc::unbounded_channel();
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    let running = tokio::spawn(signal::run(url, hello, outgoing, events));

    let exchange = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut room = tokio_tungstenite::accept_async(stream).await.unwrap();
        let first = room.next().await.unwrap().unwrap();
        assert_eq!(corpus(first.to_text().unwrap()), socket["hostToServer"]["host"]);

        // "pong" e um tipo desconhecido não podem derrubar a conexão.
        room.send(Message::text("pong")).await.unwrap();
        room.send(Message::text(socket["unknown"].to_string())).await.unwrap();
        let Some(Event::Frame(Frame::Unknown)) = received.recv().await else {
            panic!("tipo desconhecido");
        };

        let frames = &socket["serverToHost"];
        let mut next = async |name: &str| {
            let frame = with_future_fields(&frames[name]).to_string();
            room.send(Message::text(frame)).await.unwrap();
            match received.recv().await {
                Some(Event::Frame(frame)) => frame,
                other => panic!("{name}: {other:?}"),
            }
        };
        let Frame::Hosted { viewers, connections } = next("hosted").await else {
            panic!("hosted");
        };
        assert_eq!(viewers[0].id, text(frames, "/hosted/viewers/0/id"));
        assert_eq!(viewers[0].name, text(frames, "/hosted/viewers/0/name"));
        assert_eq!(connections[0].id, text(frames, "/hosted/connections/0/id"));
        let Frame::ViewerJoined { id } = next("viewerJoined").await else {
            panic!("viewer-joined");
        };
        assert_eq!(id, text(frames, "/viewerJoined/id"));
        let Frame::ViewerLeft { id } = next("viewerLeft").await else {
            panic!("viewer-left");
        };
        assert_eq!(id, text(frames, "/viewerLeft/id"));
        let Frame::Viewers { viewers } = next("viewers").await else {
            panic!("viewers");
        };
        assert_eq!(viewers[0].name, text(frames, "/viewers/viewers/0/name"));
        // Lidos nos mesmos tipos que `Host::handle_signal` usa.
        let Frame::Signal { from, data } = next("answer").await else {
            panic!("signal");
        };
        assert_eq!(from, text(&frames["answer"], "/from"));
        let answer: RTCSessionDescription =
            serde_json::from_value(data["sdp"].clone()).expect("resposta SDP");
        assert_eq!(answer.sdp_type, RTCSdpType::Answer);
        assert_eq!(answer.sdp, text(&frames["answer"], "/data/sdp/sdp"));
        let Frame::Signal { from, data } = next("candidate").await else {
            panic!("signal");
        };
        assert_eq!(from, text(&frames["candidate"], "/from"));
        let candidate: RTCIceCandidateInit =
            serde_json::from_value(data["candidate"].clone()).expect("candidato");
        assert_eq!(candidate.candidate, text(&frames["candidate"], "/data/candidate/candidate"));
        assert_eq!(
            (candidate.sdp_mid.as_deref(), candidate.sdp_mline_index),
            (Some(text(&frames["candidate"], "/data/candidate/sdpMid")), Some(0))
        );
        // Os códigos de recusa e erro usam o mesmo formato.
        for (name, expected) in [
            ("errorBadJson", "bad-json"),
            ("errorBadRequest", "bad-request"),
            ("errorReplaced", "replaced"),
            ("errorTaken", "taken"),
            ("errorNotIssued", "not-issued"),
        ] {
            let Frame::Error { code, message } = next(name).await else {
                panic!("error");
            };
            assert_eq!(code, expected);
            assert!(!message.is_empty());
        }

        // Fechar o canal de saída encerra com "stop" e o código normal.
        drop(send);
        let goodbye = room.next().await.unwrap().unwrap();
        assert_eq!(corpus(goodbye.to_text().unwrap()), socket["hostToServer"]["stop"]);
        let Some(Ok(Message::Close(Some(close)))) = room.next().await else {
            panic!("fechamento");
        };
        assert_eq!(close.code, CloseCode::Normal);
        while let Some(Ok(_)) = room.next().await {}
    };
    tokio::time::timeout(WAIT, exchange).await.expect("a conversa terminou");
    running.await.unwrap();
}

#[tokio::test]
async fn the_host_sends_offers_and_candidates_in_the_documented_shape() {
    let socket = corpus(SOCKET);
    let (outgoing, mut sent) = tokio::sync::mpsc::unbounded_channel();
    // Lista vazia: só endereços desta máquina, sem falar com nada de fora.
    let (server, _asked) = http_server(vec![(200, json!({ "iceServers": [] }))]);
    let host =
        Host::new(server, "sala00exemplo".into(), String::new(), outgoing, Arc::default()).unwrap();
    let viewer = text(&socket, "/hostToServer/offer/to").to_owned();
    host.offer_to(viewer.clone());
    let (mut offer, mut candidate) = (false, false);
    let collect = async {
        while !(offer && candidate) {
            let message = sent.recv().await.unwrap();
            assert_eq!(message["to"], viewer.as_str());
            if message["data"]["sdp"].is_object() {
                assert_shape(&message, &socket["hostToServer"]["offer"], "offer");
                assert_eq!(message["data"]["sdp"]["type"], "offer");
                offer = true;
            } else {
                assert_shape(&message, &socket["hostToServer"]["candidate"], "candidate");
                candidate = true;
            }
        }
    };
    tokio::time::timeout(WAIT, collect).await.expect("oferta e candidato");
    host.close().await;
}
