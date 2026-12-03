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
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(8);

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
    let mut backoff = MIN_BACKOFF;
    loop {
        let connected = tokio::select! {
            result = timeout(CONNECT_TIMEOUT, connect_async(&url)) => result,
            () = closed(&mut outgoing) => return,
        };
        let failure = match connected {
            Ok(Ok((socket, _))) => {
                let (mut sink, mut stream) = socket.split();
                let mut ping = Instant::now() + PING_EVERY;
                let mut heard = Instant::now();
                let mut hosted = false;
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
                                    if text.as_str() == "pong" {
                                        if hosted {
                                            backoff = MIN_BACKOFF;
                                        }
                                    } else {
                                        match serde_json::from_str::<Frame>(text.as_str()) {
                                            Ok(frame) => {
                                                if matches!(frame, Frame::Hosted { .. }) {
                                                    hosted = true;
                                                    backoff = MIN_BACKOFF;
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
            Ok(Err(error)) => error.to_string(),
            Err(_) => "tempo esgotado ao conectar".to_owned(),
        };
        log::warn!("sinalização desconectada: {failure}");
        if events.send(Event::Disconnected(failure)).is_err() {
            return;
        }
        tokio::select! {
            () = sleep(backoff) => {}
            () = closed(&mut outgoing) => return,
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn send_text<S>(sink: &mut S, text: String) -> Result<(), String>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match timeout(SEND_TIMEOUT, sink.send(Message::text(text))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("tempo esgotado ao enviar mensagem para a sala".to_owned()),
    }
}

/// Descarta mensagens enquanto desconectado (serão renegociadas) e retorna quando o canal fecha.
async fn closed(outgoing: &mut mpsc::UnboundedReceiver<Value>) {
    while outgoing.recv().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;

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
