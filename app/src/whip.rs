//! Publicação única no MediaMTX. A captura e as trilhas continuam sendo as do Keep.

use std::{
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use ureq::Agent;
use webrtc::{
    peer_connection::{
        RTCPeerConnection, configuration::RTCConfiguration,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::{
        RTCRtpTransceiverInit, rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::{TrackLocal, track_local_static_sample::TrackLocalStaticSample},
};

use crate::{
    bitrate::Feedback,
    rtc::{self, FeedbackTasks, Reports},
    server::{Unauthorized, api_agent},
};

pub const ORIGIN: &str = "https://media.burf.win";
pub const GUILD_ID: &str = "381206335041044481";
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const ICE_TIMEOUT: Duration = Duration::from_secs(7);

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoomReply {
    id: String,
    watch_path: String,
    whip_url: String,
    publish_token: String,
}

pub struct VpsRoom {
    id: String,
    token: String,
    pub watch_url: String,
}

impl VpsRoom {
    pub fn available() -> Result<bool> {
        #[derive(Deserialize)]
        struct Availability {
            available: bool,
        }
        let mut response = api_agent(true, HTTP_TIMEOUT)
            .get(format!("{ORIGIN}/api/vps/rooms?availability=1"))
            .call()?;
        if response.status().as_u16() != 200 {
            bail!("não foi possível consultar a disponibilidade da VPS");
        }
        let state: Availability = response.body_mut().with_config().limit(4096).read_json()?;
        Ok(state.available)
    }

    pub fn announcement(&self) -> serde_json::Value {
        serde_json::json!({ "id": self.id, "proof": self.token })
    }

    fn whip_path(&self) -> String {
        format!("/keep-vps/{}/whip", self.id)
    }

    pub fn create(access_token: &str, password: &str) -> Result<Self> {
        if password.encode_utf16().count() > 128 {
            bail!("a senha da live pode ter até 128 caracteres");
        }
        let agent = api_agent(true, HTTP_TIMEOUT);
        let mut response = agent
            .post(format!("{ORIGIN}/api/vps/rooms"))
            .header("Authorization", format!("Bearer {access_token}"))
            .send_json(serde_json::json!({ "password": password }))
            .context("não foi possível acessar o Keep VPS")?;
        match response.status().as_u16() {
            200 => {}
            401 => return Err(Unauthorized.into()),
            403 => bail!("só membros do servidor Discord autorizado podem transmitir pela VPS"),
            409 => bail!("já há uma transmissão ou reserva na VPS"),
            429 => bail!("muitas tentativas. Aguarde um minuto e tente de novo"),
            503 => bail!("a VPS não conseguiu conferir seu acesso pelo Discord. Tente mais tarde"),
            status => bail!("não foi possível criar a sala VPS (HTTP {status})"),
        }
        let reply: RoomReply = response.body_mut().with_config().limit(8192).read_json()?;
        if !valid_hex(&reply.id, 32)
            || !valid_hex(&reply.publish_token, 64)
            || reply.watch_path != format!("/vps/{}", reply.id)
            || reply.whip_url != format!("{ORIGIN}/keep-vps/{}/whip", reply.id)
        {
            bail!("a VPS retornou uma sala inválida");
        }
        Ok(Self {
            watch_url: format!("{ORIGIN}{}", reply.watch_path),
            id: reply.id,
            token: reply.publish_token,
        })
    }

    pub(crate) fn ready(&self) -> Result<bool> {
        #[derive(Deserialize)]
        struct State {
            ready: bool,
        }
        let mut response = api_agent(true, HTTP_TIMEOUT)
            .get(format!("{ORIGIN}/api/vps/rooms/{}", self.id))
            .call()?;
        if response.status().as_u16() != 200 {
            bail!("a sala VPS deixou de estar disponível");
        }
        let state: State = response.body_mut().with_config().limit(4096).read_json()?;
        Ok(state.ready)
    }

    pub(crate) fn cancel(&self) {
        let _ = api_agent(true, HTTP_TIMEOUT)
            .delete(format!("{ORIGIN}/api/vps/rooms/{}", self.id))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
    }
}

fn resource_url(path: &str, location: &str) -> Option<String> {
    let relative = location.strip_prefix(ORIGIN).unwrap_or(location);
    let id = relative.strip_prefix(path)?.strip_prefix('/')?;
    let valid = id.len() == 36
        && id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && id.bytes().all(|byte| byte == b'-' || byte.is_ascii_hexdigit());
    valid.then(|| format!("{ORIGIN}{relative}"))
}

struct Resource {
    agent: Agent,
    url: String,
    token: String,
}

impl Drop for Resource {
    fn drop(&mut self) {
        let _ = self
            .agent
            .delete(&self.url)
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
    }
}

fn exchange(room: &VpsRoom, sdp: &str) -> Result<(Resource, String)> {
    let agent = api_agent(true, HTTP_TIMEOUT);
    let path = room.whip_path();
    let mut response = agent
        .post(format!("{ORIGIN}{path}"))
        .header("Authorization", format!("Bearer {}", room.token))
        .header("Content-Type", "application/sdp")
        .send(sdp)
        .context("falha ao enviar a oferta WHIP")?;
    if response.status().as_u16() != 201 {
        bail!("o MediaMTX recusou a publicação (HTTP {})", response.status());
    }
    let url = response
        .headers()
        .get("Location")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| resource_url(&path, value))
        .context("o MediaMTX retornou uma sessão inválida")?;
    let resource = Resource { agent, url, token: room.token.clone() };
    let answer = response.body_mut().with_config().limit(96 * 1024).read_to_string()?;
    Ok((resource, answer))
}

pub(crate) struct WhipPeer {
    pub pc: RTCPeerConnection,
    pub video: Arc<TrackLocalStaticSample>,
    pub audio: Arc<TrackLocalStaticSample>,
    reports: Arc<Mutex<Reports>>,
    _feedback: FeedbackTasks,
    resource: Option<Resource>,
}

impl WhipPeer {
    pub(crate) async fn connect(room: Arc<VpsRoom>, keyframe: Arc<AtomicBool>) -> Result<Self> {
        let pc = rtc::media_api()?.new_peer_connection(RTCConfiguration::default()).await?;
        let (video, audio) = rtc::sample_tracks();
        let reports = Arc::new(Mutex::new(Reports::default()));
        let mut peer = Self {
            pc,
            video,
            audio,
            reports,
            _feedback: FeedbackTasks(Vec::new()),
            resource: None,
        };
        if let Err(error) = peer.negotiate(room, keyframe).await {
            peer.close().await;
            return Err(error);
        }
        Ok(peer)
    }

    async fn negotiate(&mut self, room: Arc<VpsRoom>, keyframe: Arc<AtomicBool>) -> Result<()> {
        for track in [&self.video, &self.audio] {
            let sender = self
                .pc
                .add_transceiver_from_track(
                    track.clone() as Arc<dyn TrackLocal + Send + Sync>,
                    Some(RTCRtpTransceiverInit {
                        direction: RTCRtpTransceiverDirection::Sendonly,
                        send_encodings: Vec::new(),
                    }),
                )
                .await?
                .sender()
                .await;
            self._feedback.0.push(tokio::spawn(rtc::read_feedback(
                sender,
                self.reports.clone(),
                keyframe.clone(),
            )));
        }
        let offer = self.pc.create_offer(None).await?;
        let mut gathered = self.pc.gathering_complete_promise().await;
        self.pc.set_local_description(offer).await?;
        tokio::time::timeout(ICE_TIMEOUT, gathered.recv())
            .await
            .context("tempo esgotado ao reunir candidatos ICE")?;
        let local = self.pc.local_description().await.context("oferta WHIP vazia")?;
        let (resource, answer) =
            tokio::task::spawn_blocking(move || exchange(&room, &local.sdp)).await??;
        self.resource = Some(resource);
        self.pc.set_remote_description(RTCSessionDescription::answer(answer)?).await?;
        Ok(())
    }

    pub(crate) fn feedback(&self) -> Feedback {
        let mut result = Feedback { viewers: 1, ..Default::default() };
        self.reports.lock().unwrap_or_else(|error| error.into_inner()).collect(&mut result);
        result
    }

    pub(crate) async fn close(mut self) {
        if let Some(resource) = self.resource.take() {
            let _ = tokio::task::spawn_blocking(move || drop(resource)).await;
        }
        let _ = self.pc.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_a_whip_resource_on_the_room_origin() {
        let path = "/keep-vps/0123456789abcdef0123456789abcdef/whip";
        let resource = format!("{path}/550e8400-e29b-41d4-a716-446655440000");
        let absolute = format!("{ORIGIN}{resource}");
        assert_eq!(resource_url(path, &resource), Some(absolute.clone()));
        assert_eq!(resource_url(path, &absolute), Some(absolute));
        assert!(resource_url(path, &format!("https://example.org{resource}")).is_none());
        assert!(resource_url(path, &format!("{resource}?redirect=1")).is_none());
    }
}
