//! One browser socket can send ICE checks to multiple interfaces of its own
//! machine. Windows can then use the destination address as the source too.
//! Only authenticated, same-address checks in this ICE generation count.
use super::*;

#[derive(Default)]
pub(super) struct LocalChecks {
    // Remote socket -> (bound local socket, ICE priority). Conflicts stay unknown.
    sockets: HashMap<SocketAddr, Option<(SocketAddr, u32)>>,
}

impl LocalChecks {
    pub(super) fn record(&mut self, bound: SocketAddr, from: SocketAddr, priority: u32) -> bool {
        if bound.ip() != from.ip() || from.ip().is_unspecified() || from.port() == 0 {
            return false;
        }
        let value = Some((bound, priority));
        if let Some(seen) = self.sockets.get_mut(&from) {
            if seen.is_none() || *seen == value {
                return false;
            }
            *seen = None;
        } else if self.sockets.len() < 32 {
            self.sockets.insert(from, value);
        } else {
            return false;
        }
        true
    }

    pub(super) fn confirms(&self, pair: &CandidatePair, announced: &dyn Candidate) -> bool {
        if pair.local.candidate_type() != CandidateType::Host
            || pair.local.component() != 1
            || pair.local.addr().ip() != pair.remote.addr().ip()
            || announced.candidate_type() != CandidateType::Host
            || !announced.address().ends_with(".local")
            || announced.port() != pair.remote.port()
            || announced.network_type() != pair.remote.network_type()
        {
            return false;
        }
        // RFC 8445 §7.1.1 changes the type preference to peer reflexive.
        // Keep the exact local preference and component on BOTH observed paths.
        let priority = (u32::from(CandidateType::PeerReflexive.preference()) << 24)
            | (announced.priority() & 0x00ff_ffff);
        self.sockets.get(&pair.remote.addr()) == Some(&Some((pair.local.addr(), priority)))
            && matches!(self.sockets.get(&announced.addr()), Some(Some((_, p))) if *p == priority)
    }
}
