//! Per-process UDP totals for one isolated Keep bench. No peer identifiers.
use crate::candidate::{Candidate, CandidateType};
use crate::network_type::NetworkType;
use portable_atomic::{AtomicU64, Ordering::SeqCst};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub sent_packets: u64,
    pub sent_bytes: u64,
    pub sent_wire_bytes: u64,
    pub received_packets: u64,
    pub received_bytes: u64,
    pub received_wire_bytes: u64,
    pub unsupported: u64,
    pub send_errors: u64,
}

pub(crate) static METER: Meter = Meter::new();

/// Cumulative since process start. Wire counts include base IP and UDP headers.
/// An increase in unsupported or send_errors invalidates a measurement window.
pub fn snapshot() -> Snapshot {
    METER.snapshot()
}

fn header(candidate: &dyn Candidate) -> Option<u64> {
    match candidate.candidate_type() {
        CandidateType::Host | CandidateType::ServerReflexive | CandidateType::PeerReflexive => {}
        _ => return None,
    }
    match candidate.network_type() {
        NetworkType::Udp4 => Some(20 + 8),
        NetworkType::Udp6 => Some(40 + 8),
        _ => None,
    }
}

struct Flow {
    packets: AtomicU64,
    bytes: AtomicU64,
    wire_bytes: AtomicU64,
}

impl Flow {
    const fn new() -> Self {
        Self { packets: AtomicU64::new(0), bytes: AtomicU64::new(0), wire_bytes: AtomicU64::new(0) }
    }
}

pub(crate) struct Meter {
    started: AtomicU64,
    finished: AtomicU64,
    sent: Flow,
    received: Flow,
    unsupported: AtomicU64,
    send_errors: AtomicU64,
}

impl Meter {
    const fn new() -> Self {
        Self {
            started: AtomicU64::new(0),
            finished: AtomicU64::new(0),
            sent: Flow::new(),
            received: Flow::new(),
            unsupported: AtomicU64::new(0),
            send_errors: AtomicU64::new(0),
        }
    }

    pub(crate) fn sent(
        &self,
        local: &dyn Candidate,
        remote: &dyn Candidate,
        requested: usize,
        actual: Option<usize>,
    ) {
        if actual != Some(requested) {
            self.failed_send();
            return;
        }
        let overhead = header(local).filter(|&n| header(remote) == Some(n));
        self.record(&self.sent, overhead, requested);
    }

    pub(crate) fn failed_send(&self) {
        self.started.fetch_add(1, SeqCst);
        self.send_errors.fetch_add(1, SeqCst);
        self.finished.fetch_add(1, SeqCst);
    }

    pub(crate) fn received(&self, local: &dyn Candidate, bytes: usize) {
        self.record(&self.received, header(local), bytes);
    }

    fn record(&self, flow: &Flow, overhead: Option<u64>, bytes: usize) {
        self.started.fetch_add(1, SeqCst);
        if let Some(overhead) = overhead {
            flow.bytes.fetch_add(bytes as u64, SeqCst);
            flow.wire_bytes.fetch_add(bytes as u64 + overhead, SeqCst);
            flow.packets.fetch_add(1, SeqCst);
        } else {
            self.unsupported.fetch_add(1, SeqCst);
        }
        self.finished.fetch_add(1, SeqCst);
    }

    fn snapshot(&self) -> Snapshot {
        // Multiple candidate sockets can write at once. A completed count before
        // the read equal to the started count after it excludes partial packets.
        loop {
            let done = self.finished.load(SeqCst);
            let s = Snapshot {
                sent_packets: self.sent.packets.load(SeqCst),
                sent_bytes: self.sent.bytes.load(SeqCst),
                sent_wire_bytes: self.sent.wire_bytes.load(SeqCst),
                received_packets: self.received.packets.load(SeqCst),
                received_bytes: self.received.bytes.load(SeqCst),
                received_wire_bytes: self.received.wire_bytes.load(SeqCst),
                unsupported: self.unsupported.load(SeqCst),
                send_errors: self.send_errors.load(SeqCst),
            };
            if done == self.started.load(SeqCst) {
                return s;
            }
            std::thread::yield_now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::candidate::candidate_base::CandidateBase;
    use serde_json::json;

    fn candidate(network: NetworkType, kind: CandidateType) -> CandidateBase {
        let c = CandidateBase { candidate_type: kind, ..Default::default() };
        c.network_type.store(network as u8, SeqCst);
        c
    }

    #[test]
    fn keep_wire_distinguishes_both_directions_and_address_families() {
        let m = Meter::new();
        let v4 = candidate(NetworkType::Udp4, CandidateType::Host);
        let v6 = candidate(NetworkType::Udp6, CandidateType::ServerReflexive);
        let peer = candidate(NetworkType::Udp4, CandidateType::PeerReflexive);
        m.sent(&v4, &peer, 1200, Some(1200));
        m.sent(&v6, &v6, 21, Some(21));
        m.received(&v4, 80);
        m.received(&v6, 42);
        assert_eq!(
            serde_json::to_value(m.snapshot()).unwrap(),
            json!({
                "sentPackets": 2, "sentBytes": 1221, "sentWireBytes": 1297,
                "receivedPackets": 2, "receivedBytes": 122, "receivedWireBytes": 198,
                "unsupported": 0, "sendErrors": 0
            })
        );
        assert_eq!(m.snapshot().sent_packets, 2);
    }

    #[test]
    fn keep_wire_marks_missing_partial_and_unsupported_writes() {
        let m = Meter::new();
        let v4 = candidate(NetworkType::Udp4, CandidateType::Host);
        let relay = candidate(NetworkType::Udp4, CandidateType::Relay);
        let tcp = candidate(NetworkType::Tcp4, CandidateType::Host);
        m.sent(&v4, &v4, 40, None);
        m.sent(&v4, &v4, 40, Some(39));
        m.sent(&v4, &relay, 40, Some(40));
        m.sent(&relay, &v4, 40, Some(40));
        m.received(&relay, 40);
        m.received(&tcp, 40);
        let s = m.snapshot();
        assert_eq!((s.unsupported, s.send_errors), (4, 2));
        assert_eq!((s.sent_packets, s.received_packets), (0, 0));
        assert_eq!((s.sent_wire_bytes, s.received_wire_bytes), (0, 0));
    }

    #[test]
    fn keep_wire_concurrent_updates_never_split_a_datagram() {
        let m = Meter::new();
        let v4 = candidate(NetworkType::Udp4, CandidateType::Host);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    for _ in 0..2000 {
                        m.sent(&v4, &v4, 80, Some(80));
                        m.received(&v4, 40);
                    }
                });
            }
            for _ in 0..1000 {
                let s = m.snapshot();
                assert_eq!(s.sent_wire_bytes, s.sent_packets * 108);
                assert_eq!(s.received_wire_bytes, s.received_packets * 68);
                assert!(s.sent_packets >= s.received_packets);
            }
        });
        let s = m.snapshot();
        assert_eq!((s.sent_packets, s.received_packets), (6000, 6000));
    }
}
