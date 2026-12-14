//! Prova bilateral efêmera, exclusiva de T7. Nunca muda a classificação RTP.
use super::*;
use webrtc::{
    dtls_transport::dtls_transport_state::RTCDtlsTransportState,
    ice_transport::{ice_protocol::RTCIceProtocol, ice_transport_state::RTCIceTransportState},
};

pub(in crate::rtc) const LEASE: Duration = Duration::from_millis(1500);

pub(in crate::rtc) struct Route {
    remote_lab: bool,
    endpoints: Option<[SocketAddr; 2]>,
    pc: std::sync::Weak<RTCPeerConnection>,
    generation: u64,
    pair: Option<RTCIceCandidatePair>,
    round: u64,
    pending: Option<Instant>,
    verified: Option<Instant>,
    revoked: bool,
}

impl Route {
    pub(in crate::rtc) fn new(
        pc: &Arc<RTCPeerConnection>,
        generation: u64,
        remote_lab: bool,
    ) -> Self {
        Self {
            remote_lab,
            endpoints: None,
            pc: Arc::downgrade(pc),
            generation,
            pair: None,
            round: 0,
            pending: None,
            verified: None,
            revoked: false,
        }
    }

    pub(in crate::rtc) fn bind_remote(&mut self, endpoints: [SocketAddr; 2]) -> Result<()> {
        ensure!(
            self.remote_lab && self.endpoints.is_none() && self.pair.is_none() && !self.revoked
        );
        self.endpoints = Some(endpoints);
        Ok(())
    }

    fn matches_network(&self, pair: &RTCIceCandidatePair) -> bool {
        if self.remote_lab {
            let Some(expected) = self.endpoints else { return false };
            return [&pair.local, &pair.remote].iter().zip(expected).all(|(c, addr)| {
                c.typ == RTCIceCandidateType::Srflx
                    && c.port == addr.port()
                    && c.address.parse::<std::net::IpAddr>().ok() == Some(addr.ip())
            });
        }
        pair.local.typ == RTCIceCandidateType::Host
            && matches!(pair.remote.typ, RTCIceCandidateType::Host | RTCIceCandidateType::Prflx)
            && pair.local.address == "127.0.0.1"
            && pair.remote.address == "127.0.0.1"
    }

    pub(in crate::rtc) fn changed(&self, pair: &RTCIceCandidatePair) -> bool {
        self.pair.as_ref().is_some_and(|old| old != pair)
    }

    pub(in crate::rtc) fn proven_prflx(&self) -> bool {
        self.verified.is_some_and(|t| t.elapsed() < LEASE)
            && self.pair.as_ref().is_some_and(|p| p.remote.typ == RTCIceCandidateType::Prflx)
    }

    fn matches(&self, peer: &Peer, pair: &RTCIceCandidatePair) -> bool {
        let Some(pc) = &peer.pc else { return false };
        let dtls = pc.dtls_transport();
        !self.revoked
            && self.generation == peer.generation
            && self.pc.as_ptr() == Arc::as_ptr(pc)
            && peer.connected()
            && dtls.state() == RTCDtlsTransportState::Connected
            && matches!(
                dtls.ice_transport().state(),
                RTCIceTransportState::Connected | RTCIceTransportState::Completed
            )
            && peer.relays.is_empty()
            && through_relay(pair, &peer.relays) != Some(true)
            && !self.changed(pair)
            && self.matches_network(pair)
            && [&pair.local, &pair.remote]
                .iter()
                .all(|c| c.protocol == RTCIceProtocol::Udp && c.component == 1 && c.port != 0)
            && self.verified.is_none_or(|t| t.elapsed() < LEASE)
    }
}

impl Peer {
    pub(in crate::rtc) fn permits_data(&self, pair: &RTCIceCandidatePair) -> bool {
        let Some(video) = &self.video else { return false };
        let Some(route) = &video.t7_route else {
            return video.selected == Some(false) && loopback(pair);
        };
        route.verified.is_some()
            && video.selected == through_relay(pair, &self.relays)
            && route.matches(self, pair)
    }
}

impl PeerVideo {
    pub(in crate::rtc) fn revoke_t7(&mut self) {
        if let Some(route) = &mut self.t7_route {
            route.revoked = true;
            route.verified = None;
            route.pending = None;
            self.lab.cancel("route");
        }
    }
}

impl Host {
    pub(in crate::rtc) fn revoke_t7(&self, id: &str, generation: u64) {
        if let Some(video) = self
            .lock()
            .get_mut(id)
            .filter(|p| p.generation == generation)
            .and_then(|p| p.video.as_mut())
        {
            video.revoke_t7();
        }
    }

    // Ler o par outra vez na resposta. Nunca manter o mutex durante o await.
    async fn t7_selected(&self, id: &str) -> Option<(Arc<RTCPeerConnection>, RTCIceCandidatePair)> {
        let pc = self.lock().get(id).filter(|p| p.connected())?.pc.clone()?;
        let pair = pc.dtls_transport().ice_transport().get_selected_candidate_pair().await?;
        Some((pc, pair))
    }

    pub(in crate::rtc) async fn t7_current(&self, id: &str) -> bool {
        let Some((pc, pair)) = self.t7_selected(id).await else { return false };
        self.lock().get(id).is_some_and(|peer| {
            peer.pc.as_ref().is_some_and(|active| Arc::ptr_eq(active, &pc))
                && peer
                    .video
                    .as_ref()
                    .and_then(|v| v.t7_route.as_ref())
                    .is_some_and(|r| r.pending.is_none())
                && peer.permits_data(&pair)
        })
    }

    pub(in crate::rtc) async fn t7_check(
        &self,
        id: &str,
        host_port: u16,
        receiver: Option<u16>,
    ) -> Result<(bool, Option<Value>)> {
        ensure!(self.t7);
        let selected = self.t7_selected(id).await;
        let mut peers = self.lock();
        let peer = peers.get_mut(id).ok_or_else(|| anyhow::anyhow!("peer"))?;
        let route = peer
            .video
            .as_ref()
            .and_then(|v| v.t7_route.as_ref())
            .ok_or_else(|| anyhow::anyhow!("bancada"))?;
        if selected.is_none() && route.pair.is_none() && !route.revoked {
            return Ok((false, None));
        }
        let valid = selected.as_ref().is_some_and(|(pc, pair)| {
            route.pc.as_ptr() == Arc::as_ptr(pc)
                && route.matches(peer, pair)
                && pair.local.port == host_port
                && receiver.is_none_or(|port| port == pair.remote.port)
        }) && route.pending.is_none_or(|t| t.elapsed() < LEASE);
        let video = peer.video.as_mut().unwrap();
        if !valid {
            video.revoke_t7();
            anyhow::bail!("par local não confirmado")
        }
        let route = video.t7_route.as_mut().unwrap();
        let verified = route.verified.is_some();
        if route.pending.is_some() {
            return Ok((verified, None));
        }
        route.pair = Some(selected.unwrap().1);
        route.round += 1;
        route.pending = Some(Instant::now());
        Ok((
            verified,
            Some(json!({"type":"check","round":route.round,"peerGeneration":route.generation})),
        ))
    }

    pub(in crate::rtc) async fn t7_reply(&self, id: &str, msg: &Value) -> bool {
        if !self.t7 {
            return false;
        }
        let selected = self.t7_selected(id).await;
        let mut peers = self.lock();
        let Some(peer) = peers.get_mut(id) else { return false };
        let Some(route) = peer.video.as_ref().and_then(|v| v.t7_route.as_ref()) else {
            return false;
        };
        let valid = selected.as_ref().is_some_and(|(pc, pair)| {
            route.pc.as_ptr() == Arc::as_ptr(pc)
                && route.matches(peer, pair)
                && route.pending.is_some_and(|t| t.elapsed() < LEASE)
                && msg["type"] == "proof"
                && msg["round"] == route.round
                && msg["peerGeneration"] == route.generation
                && msg["hostPort"] == pair.local.port
                && msg["receiverPort"] == pair.remote.port
        });
        let video = peer.video.as_mut().unwrap();
        if valid {
            let route = video.t7_route.as_mut().unwrap();
            // A validade conta do desafio, nunca da chegada tardia da prova.
            route.verified = route.pending.take();
        } else {
            video.revoke_t7();
        }
        valid
    }
}
