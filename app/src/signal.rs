//! Lado do host no protocolo de salas do Keep (`room.ts` no Worker).

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

const PING_EVERY: Duration = Duration::from_secs(20);
/// Sem nenhuma resposta por esse tempo, a conexão está morta.
const SILENCE_LIMIT: Duration = Duration::from_secs(50);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(8);
/// Uma mensagem que não sai neste prazo significa conexão travada, não lenta.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Uma conexão aceita pela sala que dura isso é considerada estável.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// Variação aleatória da espera (±20%), para hosts não reconectarem todos juntos.
const JITTER: f64 = 0.2;

/// A espera antes de reconectar: só volta ao mínimo quando a conexão aceita pela sala durou
/// o bastante (`STABLE_AFTER`). Uma conexão que recebe `hosted` e cai logo não pode virar
/// um laço de tentativas.
struct Backoff {
    next: Duration,
}

impl Backoff {
    fn new() -> Self {
        Self { next: MIN_BACKOFF }
    }

    /// Registra uma queda e devolve quanto esperar antes de tentar de novo.
    /// `hosted_for` é quanto tempo a sala manteve o host aceito, se chegou a aceitar.
    fn failed(&mut self, hosted_for: Option<Duration>) -> Duration {
        if hosted_for >= Some(STABLE_AFTER) {
            self.next = MIN_BACKOFF;
        }
        let wait = self.next;
        self.next = (wait * 2).min(MAX_BACKOFF);
        wait
    }
}

/// Quanto esperar quando a sala recusou a conexão com 429 (`Retry-After`, ou o padrão
/// de `lives` quando o cabeçalho falta ou é ilegível). `None` para qualquer outro erro.
fn rate_limited_for(error: &tokio_tungstenite::tungstenite::Error) -> Option<Duration> {
    let tokio_tungstenite::tungstenite::Error::Http(response) = error else {
        return None;
    };
    if response.status().as_u16() != 429 {
        return None;
    }
    let retry_after = response.headers().get("retry-after").and_then(|value| value.to_str().ok());
    Some(crate::lives::rate_limit_wait(retry_after))
}

/// Aplica a variação à espera; `unit` fica em `[-1.0, 1.0]`.
fn jittered(wait: Duration, unit: f64) -> Duration {
    wait.mul_f64(1.0 + JITTER * unit)
}

async fn send_text<S>(sink: &mut S, text: String) -> Result<(), String>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    send_text_within(sink, text, SEND_TIMEOUT).await
}

async fn send_text_within<S>(sink: &mut S, text: String, limit: Duration) -> Result<(), String>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match timeout(limit, sink.send(Message::text(text))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("tempo esgotado ao enviar mensagem para a sala".to_owned()),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Viewer {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Frame {
    Hosted {
        viewers: Vec<Viewer>,
        connections: Vec<Viewer>,
    },
    ViewerJoined {
        id: String,
    },
    ViewerLeft {
        id: String,
    },
    Viewers {
        viewers: Vec<Viewer>,
    },
    Signal {
        from: String,
        data: Value,
    },
    Error {
        code: String,
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug)]
pub enum Event {
    Frame(Frame),
    /// A conexão caiu; o vídeo que já está conectado continua.
    Disconnected(String),
}

#[derive(Clone)]
pub struct Hello {
    pub token: String,
    pub name: String,
    pub session: String,
}

impl Hello {
    fn frame(&self) -> Value {
        json!({ "type": "host", "token": self.token, "name": self.name, "session": self.session })
    }
}

/// Mantém o host conectado, reconectando quando preciso. Termina quando o canal de
/// saída é fechado, avisando a sala que a transmissão acabou.
pub async fn run(
    url: String,
    hello: Hello,
    mut outgoing: mpsc::UnboundedReceiver<Value>,
    events: mpsc::UnboundedSender<Event>,
) {
    let mut backoff = Backoff::new();
    loop {
        let mut hosted_at: Option<Instant> = None;
        let mut rate_limit: Option<Duration> = None;
        let connected = tokio::select! {
            result = timeout(CONNECT_TIMEOUT, connect_async(&url)) => result,
            () = closed(&mut outgoing) => return,
        };
        let failure = match connected {
            Ok(Ok((socket, _))) => {
                let (mut sink, mut stream) = socket.split();
                let mut ping = Instant::now() + PING_EVERY;
                let mut heard = Instant::now();
                if let Err(error) = send_text(&mut sink, hello.frame().to_string()).await {
                    error
                } else {
                    loop {
                        tokio::select! {
                            message = outgoing.recv() => match message {
                                Some(value) => {
                                    if let Err(error) = send_text(&mut sink, value.to_string()).await {
                                        break error;
                                    }
                                }
                                None => {
                                    // Encerramento pedido: avisa a sala e fecha com o código normal.
                                    let goodbye = async {
                                        sink.send(Message::text(json!({ "type": "stop" }).to_string())).await?;
                                        sink.send(Message::Close(Some(CloseFrame {
                                            code: CloseCode::Normal,
                                            reason: "stop".into(),
                                        }))).await?;
                                        // Espera a confirmação para o aviso não se perder.
                                        while let Some(Ok(_)) = stream.next().await {}
                                        Ok::<_, tokio_tungstenite::tungstenite::Error>(())
                                    };
                                    let _ = timeout(Duration::from_secs(3), goodbye).await;
                                    return;
                                }
                            },
                            incoming = stream.next() => match incoming {
                                Some(Ok(Message::Text(text))) => {
                                    heard = Instant::now();
                                    if text.as_str() != "pong" {
                                        match serde_json::from_str(text.as_str()) {
                                            Ok(frame) => {
                                                if matches!(frame, Frame::Hosted { .. }) {
                                                    hosted_at.get_or_insert_with(Instant::now);
                                                }
                                                let _ = events.send(Event::Frame(frame));
                                            }
                                            Err(error) => log::warn!("mensagem da sala ignorada: {error}"),
                                        }
                                    }
                                }
                                Some(Ok(Message::Close(frame))) => {
                                    break frame.map_or_else(|| "conexão fechada".to_owned(), |f| f.reason.to_string());
                                }
                                Some(Ok(_)) => heard = Instant::now(),
                                Some(Err(error)) => break error.to_string(),
                                None => break "conexão fechada".to_owned(),
                            },
                            () = sleep_until(ping) => {
                                // A partir de agora, não do horário perdido: depois de uma
                                // suspensão não há rajada de pings atrasados.
                                ping = Instant::now() + PING_EVERY;
                                if heard.elapsed() > SILENCE_LIMIT {
                                    break "o servidor parou de responder".to_owned();
                                }
                                if let Err(error) = send_text(&mut sink, "ping".to_owned()).await {
                                    break error;
                                }
                            }
                        }
                    }
                }
            }
            Ok(Err(error)) => match rate_limited_for(&error) {
                Some(wait) => {
                    rate_limit = Some(wait);
                    "Muitas tentativas; aguardando para reconectar.".to_owned()
                }
                None => error.to_string(),
            },
            Err(_) => "tempo esgotado ao conectar".to_owned(),
        };
        log::warn!("sinalização desconectada: {failure}");
        if events.send(Event::Disconnected(failure)).is_err() {
            return;
        }
        // O 429 manda esperar o que o servidor pediu: sem variação e sem crescer a espera.
        let wait = rate_limit.unwrap_or_else(|| {
            let hosted_for = hosted_at.map(|at| at.elapsed());
            jittered(backoff.failed(hosted_for), rand::random::<f64>() * 2.0 - 1.0)
        });
        tokio::select! {
            () = sleep(wait) => {}
            () = closed(&mut outgoing) => return,
        }
    }
}

/// Descarta mensagens enquanto desconectado (serão renegociadas) e retorna quando o canal fecha.
async fn closed(outgoing: &mut mpsc::UnboundedReceiver<Value>) {
    while outgoing.recv().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_send_that_never_completes_is_given_up() {
        type Error = tokio_tungstenite::tungstenite::Error;
        let mut stuck = Box::pin(futures_util::sink::unfold((), |(), _message: Message| {
            std::future::pending::<Result<(), Error>>()
        }));
        let started = std::time::Instant::now();
        let result =
            send_text_within(&mut stuck, "ping".to_owned(), Duration::from_millis(100)).await;
        assert!(result.unwrap_err().contains("tempo esgotado"));
        assert!(started.elapsed() < Duration::from_secs(2));

        let mut open = Box::pin(futures_util::sink::unfold((), |(), _message: Message| async {
            Ok::<(), Error>(())
        }));
        assert!(send_text_within(&mut open, "ping".to_owned(), SEND_TIMEOUT).await.is_ok());
    }

    #[test]
    fn a_connection_that_drops_right_after_hosted_keeps_growing_the_wait() {
        let mut backoff = Backoff::new();
        let one = Some(Duration::from_secs(1));
        assert_eq!(backoff.failed(one), MIN_BACKOFF);
        assert_eq!(backoff.failed(one), Duration::from_secs(1));
        assert_eq!(backoff.failed(one), Duration::from_secs(2));
    }

    #[test]
    fn a_stable_hosted_connection_restarts_the_wait() {
        let mut backoff = Backoff::new();
        for _ in 0..4 {
            backoff.failed(None);
        }
        // A próxima espera seria de 4 s; uma conexão estável a reinicia.
        assert_eq!(backoff.failed(Some(STABLE_AFTER)), MIN_BACKOFF);
        assert_eq!(backoff.failed(None), MIN_BACKOFF * 2);
    }

    #[test]
    fn the_wait_never_passes_the_maximum() {
        let mut backoff = Backoff::new();
        let mut last = Duration::ZERO;
        for _ in 0..10 {
            last = backoff.failed(None);
        }
        assert_eq!(last, MAX_BACKOFF);
    }

    #[test]
    fn jitter_stays_within_twenty_percent() {
        let wait = Duration::from_secs(10);
        assert_eq!(jittered(wait, -1.0), Duration::from_secs(8));
        assert_eq!(jittered(wait, 0.0), Duration::from_secs(10));
        assert_eq!(jittered(wait, 1.0), Duration::from_secs(12));
    }

    #[test]
    fn a_429_is_recognised_with_its_retry_after() {
        use tokio_tungstenite::tungstenite::{Error, http};
        let refuse = |status: u16| {
            let response = http::Response::builder()
                .status(status)
                .header("retry-after", "30")
                .body(None)
                .unwrap();
            Error::Http(Box::new(response))
        };
        assert_eq!(rate_limited_for(&refuse(429)), Some(Duration::from_secs(30)));
        assert_eq!(rate_limited_for(&refuse(502)), None);
        assert_eq!(rate_limited_for(&Error::ConnectionClosed), None);
    }

    #[tokio::test]
    // O tipo do erro é imposto pela biblioteca.
    #[allow(clippy::result_large_err)]
    async fn the_host_waits_for_the_retry_after_before_trying_again() {
        use tokio_tungstenite::tungstenite::{
            accept_hdr,
            handshake::server::{ErrorResponse, Request, Response},
            http,
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let (seen, connections) = mpsc::unbounded_channel();
        let server = std::thread::spawn(move || {
            // 1ª conexão: recusada com 429.
            let (stream, _) = listener.accept().unwrap();
            seen.send(std::time::Instant::now()).unwrap();
            let refuse = |_: &Request, _: Response| {
                let response = http::Response::builder()
                    .status(429)
                    .header("retry-after", "1")
                    .body(None)
                    .unwrap();
                Err::<Response, ErrorResponse>(response)
            };
            assert!(accept_hdr(stream, refuse).is_err());
            // 2ª conexão: aceita; segura até o host encerrar.
            let (stream, _) = listener.accept().unwrap();
            let mut socket =
                accept_hdr(stream, |_: &Request, response: Response| Ok(response)).unwrap();
            // Só depois do handshake, para o host não ser encerrado no meio dele.
            seen.send(std::time::Instant::now()).unwrap();
            loop {
                match socket.read() {
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
        let (events, _events_rx) = mpsc::unbounded_channel();
        let hello = Hello { token: "x".into(), name: "n".into(), session: "s".into() };
        let host = tokio::spawn(run(url, hello, outgoing_rx, events));

        let limit = Duration::from_secs(15);
        let mut connections = connections;
        let first = timeout(limit, connections.recv()).await.unwrap().unwrap();
        let second = timeout(limit, connections.recv()).await.unwrap().unwrap();
        let gap = second.duration_since(first);
        assert!(gap >= Duration::from_secs(1), "reconectou cedo demais: {gap:?}");
        assert!(gap < Duration::from_secs(10), "esperou demais: {gap:?}");

        drop(outgoing);
        timeout(limit, host).await.unwrap().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn reads_the_room_protocol() {
        let hosted: Frame = serde_json::from_str(
            r#"{"type":"hosted","viewers":[{"id":"k","name":"Ana"}],"connections":[{"id":"c","name":"Ana"}]}"#,
        )
        .unwrap();
        assert!(
            matches!(hosted, Frame::Hosted { ref connections, .. } if connections[0].id == "c")
        );
        let joined: Frame =
            serde_json::from_str(r#"{"type":"viewer-joined","id":"c","name":"Ana"}"#).unwrap();
        assert!(matches!(joined, Frame::ViewerJoined { ref id } if id == "c"));
        let other: Frame = serde_json::from_str(r#"{"type":"novidade","x":1}"#).unwrap();
        assert!(matches!(other, Frame::Unknown));
    }
}
