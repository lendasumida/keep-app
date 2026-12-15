use super::*;

fn report(id: u32, round: u64, ms: u32, bytes: u32) -> Value {
    json!({"type":"probe_result","id":id,"round":round,"ms":ms,"bytes":bytes,
           "video":ms*250,"loss":0,"audioLoss":0,"concealed":0,"rtt":60})
}

#[test]
fn fhd_probe_on_the_wire_has_a_distinct_bounded_header() {
    let key = Key { id: 7, round: 0x0001_0203_0405, duration: 100 };
    let bytes = packet(key, 258, 32);
    assert_eq!(&bytes[..16], &[0, 0, 0, 7, 0, 0, 0, 1, 2, 3, 4, 5, 1, 2, 0, 100]);
    assert_eq!(bytes.len(), 48);
    assert!(bytes[16..].iter().all(|b| *b == 0));
    let mut money = Cost::default();
    assert!(money.spend(4 * 1024 * 1024 - 16));
    assert!(!money.spend(1));
    assert_eq!(money.0, 4 * 1024 * 1024);
}

#[test]
fn fhd_probe_room_excludes_an_rtp_loan_and_keeps_the_increment_until_drain() {
    let room = Arc::<AtomicU32>::default();
    assert!(Reservation::take(&room, 13000, 12999, false).is_none());
    assert!(Reservation::take(&room, 13000, 13000, true).is_none());
    let draining = Reservation::take(&room, 13000, 13000, false).unwrap();
    assert_eq!(room.load(Ordering::Acquire), 13000);
    assert!(Reservation::take(&room, 500, 50000, false).is_none());
    drop(draining);
    assert!(Reservation::take(&room, 500, 50000, false).is_some());
    assert_eq!(room.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn fhd_probe_only_accepts_the_expected_reply_once_and_revocation_wakes_the_writer() {
    let (mut state, mut rx, cancel) = active_test();
    let key = Key { id: 4, round: 8, duration: 2000 };
    state.active.as_mut().unwrap().expect(key);
    for msg in [report(3, 8, 250, 400000), report(4, 6, 250, 400000), report(4, 8, 500, 800000)] {
        state.receive(&msg);
    }
    assert!(rx.try_recv().is_err());
    let msg = report(4, 8, 250, 400000);
    state.receive(&msg);
    state.receive(&msg);
    assert_eq!(rx.try_recv().unwrap().bytes, 400000);
    assert!(rx.try_recv().is_err());
    state.revoke();
    tokio::time::timeout(Duration::from_millis(20), cancel.notified()).await.unwrap();
    state.receive(&report(4, 8, 500, 800000));
    assert!(rx.try_recv().is_err());
}

fn active_test() -> (State, mpsc::Receiver<Reading>, Arc<Notify>) {
    let mut state = State::default();
    let (rx, cancel) = state.activate();
    (state, rx, cancel)
}

#[test]
fn fhd_probe_needs_fresh_proof_after_incomplete_or_insufficient_readings() {
    let t = Instant::now();
    let mut state = State::default();
    assert_eq!(state.action(t, 1, true), Action::Probe);
    state.finish(t, 1, Outcome::Unknown);
    assert_eq!(state.action(t + Duration::from_secs(4), 9, true), Action::Wait);
    let t = t + Duration::from_secs(5);
    assert_eq!(state.action(t, 1, true), Action::Wait);
    assert_eq!(state.action(t, 11, true), Action::Probe);
    state.finish(t, 11, Outcome::Unknown);
    let t = t + Duration::from_secs(5);
    assert_eq!(state.action(t, 21, false), Action::Wait);
    assert_eq!(state.action(t, 21, true), Action::Protected);
    state.finish(t, 21, Outcome::Limited);
    assert_eq!(state.action(t + Duration::from_secs(1), 23, true), Action::Wait);
    let t = t + Duration::from_secs(8);
    assert_eq!(state.action(t, 37, true), Action::Probe);
    state.finish(t, 37, Outcome::Confirmed);
    assert_eq!(state.action(t, 37, true), Action::Protected);
    state.revoke();
    assert_eq!(state.action(t, 38, true), Action::Probe);
}

#[test]
fn fhd_probe_never_substitutes_bursts_for_two_steady_windows() {
    let plan = ProbePlan::new(12000, 2000, 13000).unwrap();
    for (bytes, expected) in [(1625000, Outcome::Confirmed), (356250, Outcome::Limited)] {
        let mut samples = Samples::default();
        for ms in (250..=2000).step_by(250) {
            let read: Reading =
                serde_json::from_value(report(4, 8, ms, bytes * ms / 1000)).unwrap();
            samples.add(&read, 3250000, 0).unwrap();
        }
        assert_eq!(samples.verdict(&plan), expected);
    }
}

#[test]
fn fhd_probe_bad_audio_stops_even_with_a_late_sample() {
    let mut m = report(1, 2, 250, 320000);
    m["late"] = json!(13);
    let mut s = Samples::default();
    let read = |msg: &Value| serde_json::from_value::<Reading>(msg.clone()).unwrap();
    assert_eq!(s.add(&read(&m), 400000, 0), Err(Outcome::Unknown));
    for k in ["loss", "audioLoss", "concealed"] {
        m[k] = json!(1);
        assert_eq!(s.add(&read(&m), 400000, 0), Err(Outcome::Limited));
        m[k] = json!(0);
    }
    m.as_object_mut().unwrap().remove("late");
    assert_eq!(s.add(&read(&m), 200000, 0), Err(Outcome::Unknown));
    s.add(&read(&m), 400000, 0).unwrap();
    assert_eq!(s.add(&read(&report(1, 2, 500, 1)), 800000, 0), Err(Outcome::Unknown));
}

#[test]
fn fhd_probe_stops_on_two_consecutive_growing_samples() {
    for queue in [true, false] {
        let mut s = Samples::default();
        for i in 1..=3 {
            let mut msg = report(1, 2, 250 * i, 400000 * i);
            if !queue {
                msg["rtt"] = json!(60 + i);
            }
            let r = s.add(
                &serde_json::from_value(msg).unwrap(),
                400000 * i,
                if queue { i as usize * 1024 } else { 0 },
            );
            if i < 3 {
                r.unwrap()
            } else {
                assert_eq!(r, Err(Outcome::Limited));
            }
        }
    }
}
