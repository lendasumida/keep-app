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
    let (rx, cancel) = state.activate(1);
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
                if queue { MESSAGE + i as usize * 1024 } else { 0 },
            );
            if i < 3 {
                r.unwrap()
            } else {
                assert_eq!(r, Err(Outcome::Limited));
            }
        }
    }
}

#[test]
fn fhd_probe_keeps_retry_on_hidden_and_never_reuses_a_smaller_target() {
    let mut s = State::default();
    let t = Instant::now();
    s.finish(t, 1, Outcome::Limited);
    s.revoke();
    assert_eq!(s.action(t + Duration::from_millis(500), 2, true), Action::Wait);
    let t = t + RETRY;
    s.finish(t, 11, Outcome::Confirmed);
    s.confirmed_rate = 12000;
    assert!(!s.covers(13000));
    assert!(s.covers(12000));
    assert!(s.covers(9000));
    s.revoke();
    assert!(!s.covers(12000));
}

#[test]
fn fhd_probe_cannot_confirm_with_only_fictitious_light_bytes() {
    let mut s = Samples::default();
    for ms in (250..=2000).step_by(250) {
        let mut msg = report(5, 1, ms, 0);
        msg["video"] = json!(ms * 1875);
        s.add(&serde_json::from_value(msg).unwrap(), 0, 0).unwrap();
    }
    assert_eq!(s.verdict(&ProbePlan::new(12000, 2000, 13000).unwrap()), Outcome::Limited);
}

#[test]
fn fhd_probe_retains_the_delay_trend_between_exploratory_steps() {
    let mut s = Samples::default();
    for i in 1..=3 {
        let mut msg = report(i, i.into(), 100, 6250);
        msg["rtt"] = json!(30 * i + 30);
        s.next_step();
        let value = s.add(&serde_json::from_value(msg).unwrap(), 6250, 0);
        if i < 3 { value.unwrap() } else { assert_eq!(value, Err(Outcome::Limited)) }
    }
}

#[test]
fn fhd_probe_light_baseline_counts_useful_video_and_missing_audio_is_never_a_zero() {
    let t = Instant::now();
    for (order, short) in [(true, true), (false, false), (false, true)] {
        for positive in [false, true] {
            let mut cap = capacity::Capacity::default();
            let complete = json!({"ms":if short {499}else{501},"data":0,"video":if short {62375}else{62625},"loss":0,"audioLoss":u8::from(positive),"concealed":0});
            let missing = json!({"ms":if short {501}else{499},"data":0,"video":if short {62625}else{62375},"loss":0});
            let inputs = if order { [&complete, &missing] } else { [&missing, &complete] };
            for (i, remote) in inputs.into_iter().enumerate() {
                let at = t + Duration::from_millis(i as u64 * 500);
                cap.observe(
                    capacity::Sample {
                        remote,
                        sent: at,
                        main_kbps: 12000,
                        main_since: None,
                        queue_bytes: Some(0),
                    },
                    at,
                );
            }
            let now = t + Duration::from_millis(510);
            assert!(!cap.healthy_light(now));
            if positive {
                assert_eq!(cap.decision(now), Decision::Hold);
            } else {
                assert_eq!(cap.useful_light(now), Some(1000));
            }
        }
    }
}

#[test]
fn fhd_probe_offer_is_checked_in_each_second_even_if_the_average_passes() {
    assert!(!exposed(3250000, 2000, [182 * 8125, 200 * 8125]));
    assert!(exposed(3250000, 2000, [190 * 8125, 200 * 8125]));
    assert!(!exposed(6250, 100, [5100, 0]));
}

impl Host {
    // Reproduce an unacknowledged packet without involving the test network.
    pub(in crate::rtc) fn hold_probe_for_test(
        &self,
        id: &str,
        kbps: u32,
    ) -> (impl Drop + use<>, Arc<Notify>) {
        let mut peers = self.lock();
        let v = peers.get_mut(id).unwrap().video.as_mut().unwrap();
        let live = v.live.as_mut().unwrap();
        let (_rx, notify) = live.probing.activate(1);
        (Reservation::take(&self.probe_kbps, kbps, kbps, false).unwrap(), notify)
    }
}

#[test]
fn fhd_probe_slow_drain_holds_charge_until_the_transport_is_really_gone() {
    for state in [RTCPeerConnectionState::Connected, RTCPeerConnectionState::Failed] {
        let done = transport_done(Some(state));
        assert_eq!(drain(512, Duration::from_millis(750), done), Drain::Retire);
    }
    assert!(transport_done(Some(RTCPeerConnectionState::Closed)));
    assert!(transport_done(None));
    assert_eq!(drain(10, Duration::from_millis(499), false), Drain::Wait);
    assert_eq!(drain(10, Duration::from_millis(500), false), Drain::Retire);
    assert_eq!(drain(10, Duration::from_millis(750), true), Drain::Release);
    assert_eq!(drain(0, Duration::from_millis(250), false), Drain::Release);
}

#[test]
fn fhd_probe_drained_short_burst_is_not_a_sustained_deficit() {
    assert_eq!(ramp(500, 4062, 0), Err(Outcome::Unknown));
    assert_eq!(ramp(1000, 6250, 500), Err(Outcome::Limited));
    assert_eq!(ramp(4000, 45000, 0), Ok(()));
    assert_eq!(ramp(4000, 50000, 100), Err(Outcome::Limited));
}

#[test]
fn fhd_probe_compares_queue_excess_at_each_offered_rate() {
    let mut samples = Samples::default();
    for (i, (kbps, queued)) in [(500, 0), (1000, 641), (2000, 2532)].into_iter().enumerate() {
        samples.next_step();
        samples.bytes_per_ms = (kbps as usize).div_ceil(8);
        let msg = report(i as u32 + 1, 1, 100, kbps * 100 / 8);
        samples.add(&serde_json::from_value(msg).unwrap(), kbps * 100 / 8, queued).unwrap();
    }
}

#[test]
fn fhd_probe_unknowns_do_not_authorize_other_paths() {
    let t = Instant::now();
    let mut s = State::default();
    s.finish(t, 1, Outcome::Unknown);
    s.finish(t + RETRY, 11, Outcome::Unknown);
    assert_eq!(s.action(t + RETRY * 2, 21, true), Action::Protected);
    s.revoke();
    assert_eq!(s.action(t + RETRY * 2, 21, true), Action::Probe);
}

#[test]
fn fhd_probe_a_ramp_may_reveal_media_queueing_but_cannot_prove_full_capacity() {
    let mut step = report(2, 3, 100, 20000);
    step["healthMs"] = json!(180);
    step["assembled"] = json!(5);
    step["assemblyUs"] = json!(32000);
    let mut samples = Samples::default();
    let reading = |msg: &Value| serde_json::from_value::<Reading>(msg.clone()).unwrap();
    assert_eq!(samples.add(&reading(&step), 25000, 0), Err(Outcome::Limited));
    step["assemblyUs"] = json!(750);
    samples.add(&reading(&step), 25000, 0).unwrap();
    assert_eq!(samples.verdict(&ProbePlan::new(12000, 2000, 13000).unwrap()), Outcome::Unknown);
    step["ms"] = json!(1000);
    assert_eq!(samples.add(&reading(&step), 25000, 0), Err(Outcome::Unknown));
}

#[test]
fn fhd_probe_warmup_keeps_total_deadline_and_confirmation_bytes() {
    assert!(can_confirm(Duration::from_secs(3), Some(105), 370_000, 13000));
    assert!(!can_confirm(Duration::from_millis(3920), Some(105), 370_000, 13000));
    assert!(!can_confirm(Duration::from_secs(3), Some(105), 1_030_000, 13000));
}

#[test]
fn fhd_probe_uses_the_same_links_quiet_assembly_as_control() {
    for (quiet, loaded, frames, verdict) in [
        (100, 15376, 5, Err(Outcome::Limited)),
        (300, 19252, 6, Err(Outcome::Limited)),
        (4400, 25000, 5, Ok(())),
        (400, 6500, 5, Ok(())),
    ] {
        let mut s = Samples::default();
        let mut m = report(7, 40, 100, 22500);
        m["healthMs"] = json!(180);
        m["quietUs"] = json!(quiet);
        m["assemblyUs"] = json!(loaded);
        m["assembled"] = json!(frames);
        assert_eq!(s.add(&serde_json::from_value(m).unwrap(), 25000, 0), verdict);
    }
}

#[test]
fn fhd_probe_spares_a_useless_increase_after_a_slow_first_screen() {
    // Na bancada, as repetições consumiram 4,1 s até entregar o degrau
    // de 4 Mbps. A próxima carga de 8 Mbps já não podia confirmar 13 Mbps.
    let plan = ProbePlan::for_path(12000, 2000, 14000).unwrap();
    assert!(plan.full && plan.steps.contains(&4000) && plan.steps.contains(&8000));
    let step = |first, rate, ms, bytes| {
        screen_step(first, rate, &plan, Duration::from_millis(ms), Some(118), bytes)
    };
    assert_eq!(step(true, 8000, 4100, 300_000), Err(Outcome::Unknown));
    assert_eq!(step(true, 4000, 4100, 300_000), Ok(()));
    assert_eq!(step(false, 8000, 4100, 300_000), Ok(()));
    assert_eq!(step(true, 8000, 3000, 300_000), Ok(()));
    assert_eq!(step(true, 8000, 3000, 1_030_000), Err(Outcome::Unknown));
    assert_eq!(step(false, 8000, 3000, 1_030_000), Ok(()));
}

#[test]
fn fhd_probe_shortens_only_the_first_screen_when_two_full_windows_cannot_fit() {
    for (light, mid) in [(1500, 3000), (2000, 2500), (0, 4000)] {
        let mut plan = ProbePlan::for_path(20000, light, 25000).unwrap();
        let mut second = ProbePlan::for_path(20000, light, 25000).unwrap();
        let before = plan.wire_bytes();
        plan.limit_first_screen(0);
        second.limit_first_screen(1);
        assert!(!plan.full && !second.full);
        assert_eq!(plan.target_kbps, 25000);
        assert!(plan.steps.contains(&mid));
        assert_eq!(plan.steps.last(), Some(&4000));
        assert_eq!(plan.extra_kbps, 4000);
        assert_eq!(
            plan.total_bytes,
            plan.steps.iter().map(|rate| (u64::from(*rate) * 100).div_ceil(8)).sum::<u64>()
        );
        assert!(plan.wire_bytes() < before);
        assert_eq!(second.extra_kbps, 20000);
        assert_eq!(second.wire_bytes(), before);
    }
    for (main, spare) in [(12000, 13000), (20000, 1800)] {
        let mut plan = ProbePlan::for_path(main, 2000, spare).unwrap();
        let before = (plan.full, plan.extra_kbps, plan.steps.clone(), plan.wire_bytes());
        plan.limit_first_screen(0);
        assert_eq!((plan.full, plan.extra_kbps, plan.steps.clone(), plan.wire_bytes()), before);
    }
}

#[test]
fn fhd_probe_rate_above_the_budget_still_checks_the_light_without_confirming() {
    let plan = ProbePlan::for_path(20000, 1500, 25000).unwrap();
    assert!(!plan.full);
    assert_eq!(plan.steps, [500, 1000, 2000, 3000, 4000, 8000, 16000, 20000]);
    assert_eq!(plan.extra_kbps, 20000);
    assert_eq!(plan.total_bytes, 681250);
    let small = ProbePlan::for_path(20000, 1500, 3000).unwrap();
    assert_eq!(small.steps, [500, 1000, 2000, 3000]);
    assert_eq!(small.total_bytes, 81250);
    let w = Window { ms: 1000, video: 187500, probe: 375000, queue_grew: false };
    assert_eq!(plan.confirm(&[w, w]), Decision::Measure);
    assert!(ProbePlan::for_path(12000, 2000, 13000).unwrap().full);
    assert!(ProbePlan::for_path(20000, 2000, 0).is_none());
    assert!(ProbePlan::for_path(u32::MAX, 2000, 25000).is_none());
}

#[test]
fn fhd_probe_normal_ack_variation_during_confirmation_is_not_a_growing_congestion_queue() {
    let mut s = Samples { bytes_per_ms: 1625, ..Default::default() };
    for (i, bytes) in [167472, 177939, 179102].into_iter().enumerate() {
        let ms = (i as u32 + 1) * 250;
        let mut m = report(1, 1, ms, ms * 1625);
        m["rtt"] = json!(104);
        s.add(&serde_json::from_value(m).unwrap(), ms * 1625, bytes).unwrap();
    }
    // Acima da variação de um fragmento, duas altas ainda mandam parar.
    for (i, bytes) in [198000, 218000].into_iter().enumerate() {
        let ms = 1000 + i as u32 * 250;
        let mut m = report(1, 1, ms, ms * 1625);
        m["rtt"] = json!(104);
        let result = s.add(&serde_json::from_value(m).unwrap(), ms * 1625, bytes);
        if i == 0 {
            result.unwrap()
        } else {
            assert_eq!(result, Err(Outcome::Limited));
        }
    }
}

#[test]
fn fhd_probe_checks_for_pressure_before_doubling_over_a_lighter_rtp_copy() {
    let plan = ProbePlan::for_path(12_000, 1_500, 22_000).unwrap();
    assert!(plan.full);
    assert_eq!(plan.steps, [500, 1000, 2000, 3000, 4000, 8000, 13500]);
    assert_eq!(plan.total_bytes, 3_775_000);
    let plan = ProbePlan::for_path(4320, 1_500, 20_000).unwrap();
    assert_eq!(plan.steps, [500, 1000, 2000, 3000, 3900]);
    let plan = ProbePlan::for_path(4320, 2_000, 20_000).unwrap();
    assert_eq!(plan.steps, [500, 1000, 2000, 2500, 3400]);
}

#[test]
fn fhd_probe_a_short_assembly_spike_cannot_double_the_next_offer_unchecked() {
    let mut s = Samples { bytes_per_ms: 125, ..Default::default() };
    let mut m = report(7, 40, 100, 12500);
    m["healthMs"] = json!(180);
    m["quietUs"] = json!(150);
    m["assemblyUs"] = json!(15801);
    m["assembled"] = json!(6);
    let read = |msg: &Value| serde_json::from_value::<Reading>(msg.clone()).unwrap();
    s.add(&read(&m), 12500, 0).unwrap();
    assert!(s.repeat_pressure);
    s.next_step();
    assert_eq!(s.add(&read(&m), 12500, 0), Err(Outcome::Limited));
    let mut one = Samples { bytes_per_ms: 125, ..Default::default() };
    one.add(&read(&m), 12500, 0).unwrap();
    one.next_step();
    m["assemblyUs"] = json!(200);
    one.add(&read(&m), 12500, 0).unwrap();
    assert!(!one.repeat_pressure);
    m["loss"] = json!(1);
    assert_eq!(one.add(&read(&m), 12500, 0), Err(Outcome::Limited));
}

#[test]
fn fhd_probe_counts_headers_before_choosing_a_full_or_partial_ramp() {
    let plan = ProbePlan::for_path(13680, 2000, 20000).unwrap();
    assert!(!plan.full);
    assert!(plan.steps.len() > 3);
    for rate in [4000, 12000, 13670, 13680, 13696, 14000, 20000] {
        let plan = ProbePlan::for_path(rate, 2000, 21000).unwrap();
        let sent = plan.steps.len() * 20 + if plan.full { 400 } else { 0 };
        assert!(plan.total_bytes as usize + sent * PROBE_HEADER <= MAX_WIRE);
    }
}

#[test]
fn fhd_probe_drained_repeats_keep_rate_and_real_deadline_for_each_increase() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    // O primeiro retorno saudável em uma rota de 100 ms fica pronto em ~280 ms.
    // Repetir o mesmo valor está liberado, dobrar ainda não.
    assert_eq!(ramp_due(&mut Some(start), start, false, 0), start);
    assert_eq!(ramp_due(&mut Some(start), start, true, 0), start + ms(500));
    let second = start + ms(285);
    assert_eq!(ramp_due(&mut Some(start), second, true, 0), start + ms(500));
    assert_eq!(ramp_due(&mut Some(start), second, false, 1), second + ms(500));
    assert_eq!(ramp_due(&mut Some(start), second, true, 1), second + ms(500));
    let next = start + ms(570);
    assert_eq!(ramp_due(&mut None, next, true, 0), next + ms(500));
    assert_eq!(ramp_due(&mut Some(start), next, true, 0), next);
}

#[test]
fn fhd_probe_distinguishes_a_single_slow_frame_from_sustained_pressure_at_low_rate() {
    let mut m = report(7, 40, 100, 11500);
    m["healthMs"] = json!(180);
    m["quietUs"] = json!(150);
    m["assemblyUs"] = json!(21100);
    m["assembled"] = json!(7);
    let read = |msg: &Value| serde_json::from_value::<Reading>(msg.clone()).unwrap();
    let mut low = Samples { bytes_per_ms: 125, ..Default::default() };
    assert_eq!(low.add(&read(&m), 12500, 0), Ok(()));
    assert!(low.repeat_pressure);
    low.next_step();
    assert_eq!(low.add(&read(&m), 12500, 0), Err(Outcome::Limited));
    for (rate, frames, total) in [(250, 7, 21100), (125, 6, 21100), (125, 8, 25000)] {
        let mut sample = Samples { bytes_per_ms: rate, ..Default::default() };
        m["assembled"] = json!(frames);
        m["assemblyUs"] = json!(total);
        assert_eq!(sample.add(&read(&m), 12500, 0), Err(Outcome::Limited));
    }
}

#[test]
fn fhd_probe_repeat_keeps_its_quiet_control_and_missing_counts_are_inconclusive() {
    for (loaded, result) in [
        (json!(21100), Err(Outcome::Limited)),
        (Value::Null, Err(Outcome::Unknown)),
        (json!(1100), Ok(())),
    ] {
        let mut s = Samples { bytes_per_ms: 125, ..Default::default() };
        let mut msg = report(7, 40, 100, 11500);
        msg["healthMs"] = json!(180);
        msg["quietUs"] = json!(100);
        msg["assemblyUs"] = json!(21100);
        msg["assembled"] = json!(7);
        s.add(&serde_json::from_value(msg.clone()).unwrap(), 12500, 0).unwrap();
        assert!(s.repeat_pressure);
        s.next_step();
        msg["quietUs"] = Value::Null;
        msg["assemblyUs"] = loaded;
        assert_eq!(s.add(&serde_json::from_value(msg).unwrap(), 12500, 0), result);
    }
}

#[test]
fn fhd_probe_growth_clock_does_not_include_validation_wait() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let mut first = None;
    let written = start + ms(60);
    assert_eq!(ramp_due(&mut first, written, false, 0), written);
    let subsequent = ramp_due(&mut first, written + ms(280), true, 0);
    assert_eq!(first, Some(written));
    assert_eq!(subsequent, start + ms(560));
}

#[test]
fn fhd_probe_standby_tests_the_combined_rate_without_weakening_the_regular_proof() {
    let p = ProbePlan::with_standby(8000, 1500, 20000, 2000).unwrap();
    assert_eq!(p.target_kbps, 10527);
    assert_eq!(p.extra_kbps, 9027);
    assert!(p.full && p.wire_bytes() <= MAX_WIRE as u64);
    assert_eq!(p.steps.last(), Some(&9027));
    // Em sala apertada a sonda normal continua disponível, sem valer
    // como autorização para manter os dois fluxos.
    let tight = ProbePlan::with_standby(8000, 1500, 8500, 2000).unwrap();
    assert_eq!(tight.target_kbps, 10000);
    let ordinary = ProbePlan::with_standby(12000, 2000, 20000, 2000).unwrap();
    assert_eq!(ordinary.target_kbps, 15000);
    let large = ProbePlan::with_standby(20000, 1500, 23000, 2000).unwrap();
    assert!(!large.full);
    assert!(ProbePlan::with_standby(u32::MAX, 1500, 30000, 2000).is_none());
}

#[test]
fn fhd_probe_only_lends_standby_capacity_to_one_current_writer() {
    let now = Instant::now();
    let mut s = State { confirmed_rate: 8000, confirmed_total: 10000, ..Default::default() };
    s.finish(now, 7, Outcome::Unknown);
    assert_eq!(s.standby_capacity(now), None);
    s.finish(now, 8, Outcome::Confirmed);
    assert_eq!(s.standby_capacity(now).map(|v| v.0), Some(10000));
    assert_eq!(s.standby_capacity(now + Duration::from_millis(1500)), None);
    s.consume();
    assert_eq!(s.standby_capacity(now), None);
}

#[test]
fn fhd_probe_last_slot_cannot_outlive_the_overall_deadline() {
    let end = Instant::now() + DEADLINE;
    let start = end - Duration::from_millis(2);
    assert_eq!(slot_deadline(start, 0, end + WATCHDOG, end), end);
    let early = end - Duration::from_millis(1);
    assert_eq!(slot_deadline(start, 0, early, end), early);
    assert_eq!(
        slot_deadline(start, 0, end + WATCHDOG, end + WATCHDOG),
        start + Duration::from_millis(5)
    );
}

#[test]
fn fhd_probe_mid_step_preserves_the_quiet_reference_until_a_healthy_repeat() {
    let read = |floor: u32, loaded: u32, bytes: u32| {
        let mut r = report(4, 6, 100, bytes);
        r["healthMs"] = json!(180);
        r["quietUs"] = json!(floor);
        r["assemblyUs"] = json!(loaded);
        r["assembled"] = json!(6);
        serde_json::from_value::<Reading>(r).unwrap()
    };
    for (base, quiet, loaded, bytes, warning) in [
        (55, 80, 4510, 33615, true),
        (64, 10680, 2600, 37350, true),
        (73, 7808, 3000, 37350, true),
        (5510, 7808, 3250, 37350, false),
        (55, 80, 4510, 37350, false),
        (55, 80, 300, 33615, false),
    ] {
        let mut s = Samples { bytes_per_ms: 125, ..Default::default() };
        s.add(&read(base, 420, 12500), 12500, 0).unwrap();
        s.next_step();
        s.bytes_per_ms = 374;
        s.add(&read(quiet, loaded, bytes), 37350, 0).unwrap();
        assert_eq!(s.repeat_pressure, warning, "{base}/{quiet}/{bytes}");
        if warning {
            s.next_step();
            assert_eq!(s.add(&read(quiet, loaded, bytes), 37350, 0), Err(Outcome::Limited));
            let mut clean = Samples { bytes_per_ms: 125, ..Default::default() };
            clean.add(&read(base, 420, 12500), 12500, 0).unwrap();
            clean.next_step();
            clean.bytes_per_ms = 374;
            clean.add(&read(quiet, loaded, bytes), 37350, 0).unwrap();
            assert!(clean.repeat_pressure);
            clean.next_step();
            clean.add(&read(base, 520, 37350), 37350, 0).unwrap();
            assert!(!clean.repeat_pressure);
        }
    }
    let mut s = Samples { bytes_per_ms: 374, ..Default::default() };
    s.add(&read(80, 4510, 33615), 37350, 0).unwrap();
    assert!(s.repeat_pressure);
    s.next_step();
    s.add(&read(80, 520, 37350), 37350, 0).unwrap();
    assert!(!s.repeat_pressure);
}

#[test]
fn fhd_probe_a_timed_out_ramp_write_can_only_warm_the_same_step() {
    let now = Instant::now();
    let later = now + Duration::from_millis(100);
    let mut s = Samples::default();
    assert_eq!(s.short_write(100, false, now, later, later), Err(Outcome::Unknown));
    assert_eq!(s.short_write(2000, false, now, later, later), Err(Outcome::Unknown));
    assert_eq!(s.short_write(100, true, now, later, now), Err(Outcome::Unknown));
    assert_eq!(s.short_write(100, true, now, now, later), Err(Outcome::Revoked));
    s.short_write(100, true, now, later, later).unwrap();
    s.bytes = 48_000;
    assert_eq!(s.admit_step(4000, 0), Err(Outcome::Unknown));
    assert_eq!(s.admit_step(4000, 1), Err(Outcome::Limited));
    s.next_step();
    s.bytes = 48_000;
    assert_eq!(s.admit_step(4000, 0), Ok(()));
}

#[test]
fn fhd_probe_skips_only_expired_confirmation_slots_and_credits_no_missing_bytes() {
    let now = Instant::now();
    let later = now + Duration::from_millis(10);
    let mut s = Samples::default();
    assert_eq!(s.short_write(2000, true, now, later, later), Ok(AfterTimeout::SkipSlot));
    assert!(!s.partial_step);
    assert_eq!(s.short_write(2000, true, now, now, later), Err(Outcome::Revoked));
    assert_eq!(s.short_write(2000, true, now, later, now), Err(Outcome::Unknown));
    assert_eq!(s.short_write(2000, false, now, later, later), Err(Outcome::Unknown));
    assert_eq!(s.short_write(100, true, now, later, later), Ok(AfterTimeout::WaitForReport));
    assert!(s.partial_step);
    // Parcela de índice 23 perdida após uma primeira escrita válida a 9072 kbps.
    const TOTAL: u32 = 2_268_000;
    const SLOT: u32 = TOTAL / 400;
    for base in [0, 200] {
        assert!(can_still_confirm(TOTAL, base + 23, 23 * SLOT));
        assert!(can_still_confirm(TOTAL, base + 23, 14 * SLOT));
        assert!(!can_still_confirm(TOTAL, base + 23, 13 * SLOT));
        assert!(can_still_confirm(TOTAL, base + 199, 190 * SLOT));
        assert!(!can_still_confirm(TOTAL, base + 199, 190 * SLOT - 1));
    }
    assert_eq!(s.finish_slots(TOTAL, 2000, [200 * SLOT, 190 * SLOT]), Ok(()));
    assert_eq!(s.finish_slots(TOTAL, 2000, [189 * SLOT, 200 * SLOT]), Err(Outcome::Unknown));
}

#[test]
fn fhd_probe_ramp_compares_the_eighteen_complete_slots_on_the_wire() {
    for (kbps, bytes) in [(2551, 28698), (13051, 146823), (4000, 45000), (3001, 33760)] {
        let total = kbps * 100 / 8;
        assert_eq!(bytes, total * 18 / 20);
        assert_eq!(ramp(kbps, bytes, 0), Ok(()));
        assert_eq!(ramp(kbps, bytes - 1, 0), Err(Outcome::Unknown));
        assert_eq!(ramp(kbps, bytes, 1), Err(Outcome::Limited));
        // O emissor continua obrigado a oferecer 95% do patamar.
        assert!(!exposed(total, 100, [bytes, 0]));
    }
}

#[test]
fn fhd_probe_dropped_timer_slots_never_advance_the_ramp() {
    let mut s = Samples::default();
    assert_eq!(s.finish_slots(50_000, 100, [44_999, 0]), Err(Outcome::Unknown));
    for bytes in [154980, 154981] {
        s.next_step();
        s.finish_slots(163137, 100, [bytes, 0]).unwrap();
        s.bytes = bytes;
        assert_eq!(s.admit_step(13051, 0), Err(Outcome::Unknown));
    }
    s.next_step();
    assert_eq!(s.finish_slots(163137, 100, [154979, 0]), Err(Outcome::Unknown));
    s.finish_slots(50_000, 100, [47_500, 0]).unwrap();
    s.bytes = 47_500;
    assert_eq!(s.admit_step(4000, 0), Err(Outcome::Unknown));
    s.next_step();
    s.finish_slots(50_000, 100, [50_000, 0]).unwrap();
    s.bytes = 47_500;
    assert_eq!(s.admit_step(4000, 0), Ok(()));
    s.next_step();
    s.finish_slots(1_000_000, 2000, [475_000, 490_000]).unwrap();
    assert!(!s.partial_step);
    assert_eq!(s.finish_slots(1_000_000, 2000, [474_999, 500_000]), Err(Outcome::Unknown));
}

#[test]
fn fhd_probe_cwnd_repeats_use_the_current_steps_quiet_reference() {
    let mut s = Samples { bytes_per_ms: 1643, ..Default::default() };
    let mut m = report(7, 40, 100, 114948);
    m["quietUs"] = json!(88);
    m["healthMs"] = json!(180);
    m["assemblyUs"] = json!(800);
    m["assembled"] = json!(6);
    s.add(&serde_json::from_value(m.clone()).unwrap(), 164212, 0).unwrap();
    assert_eq!(s.admit_step(13137, 0), Err(Outcome::Unknown));
    s.next_step();
    m["bytes"] = json!(147790);
    m["quietUs"] = Value::Null;
    m["assemblyUs"] = json!(22835);
    assert_eq!(s.add(&serde_json::from_value(m).unwrap(), 164212, 0), Err(Outcome::Limited));
}

#[test]
fn fhd_probe_allows_one_retest_of_a_drained_partial_high_step_without_new_harm() {
    let read = |us: u32, loss: u32, rtt: u32| {
        let mut m = report(31, 39, 100, 140000);
        m["loss"] = json!(loss);
        m["rtt"] = json!(rtt);
        m["healthMs"] = json!(180);
        m["assemblyUs"] = json!(us);
        m["assembled"] = json!(5);
        m["quietUs"] = json!(134);
        serde_json::from_value::<Reading>(m).unwrap()
    };
    let sample =
        || Samples { partial_step: true, bytes_per_ms: 2000, rtt: Some(128), ..Default::default() };
    let mut s = sample();
    let transient = read(15316, 0, 128);
    s.add(&transient, 160000, 0).unwrap();
    assert!(s.repeat_pressure);
    assert_eq!(s.admit_step(16000, 0), Err(Outcome::Unknown));
    s.next_step();
    assert_eq!(s.add(&transient, 160000, 0), Err(Outcome::Limited));
    for (rate, partial, us, queued, lost, rtt) in [
        (500, true, 15316, 0, 0, 128),
        (2000, false, 15316, 0, 0, 128),
        (2000, true, 17500, 0, 0, 128),
        (2000, true, 15316, 1, 0, 128),
        (2000, true, 15316, 0, 1, 128),
        (2000, true, 15316, 0, 0, 129),
    ] {
        let mut s = sample();
        s.bytes_per_ms = rate;
        s.partial_step = partial;
        assert_eq!(s.add(&read(us, lost, rtt), 160000, queued), Err(Outcome::Limited));
    }
}

#[test]
fn fhd_probe_withdrawal_respects_cooldown_even_without_a_new_measurement() {
    use webrtc::ice_transport::{ice_candidate::RTCIceCandidate, ice_protocol::RTCIceProtocol};
    let direct = RTCIceCandidate {
        address: "192.0.2.12".into(),
        port: 2000,
        protocol: RTCIceProtocol::Udp,
        typ: RTCIceCandidateType::Host,
        component: 1,
        ..Default::default()
    };
    let pair = RTCIceCandidatePair::new(direct.clone(), direct);
    let proof = |live: &mut Live, at: Instant| {
        let round = live.check(Some(&pair), at).unwrap();
        let status = json!({"type":"route_status","round":round,"preference":"auto",
            "direct":true,"full":true,"ext":{"prepare":1,"capacity":1}});
        live.reply(1, &status, at);
        round
    };
    for outcome in [Some(Outcome::Limited), Some(Outcome::Unknown), None] {
        let mut live = Live::new(1);
        let now = Instant::now();
        let first = proof(&mut live, now);
        let start = now + Duration::from_millis(500);
        assert!(live.ready(start)); // Cliente v1 sem histórico.
        if let Some(result) = outcome {
            live.probing.finish(start, first, result);
        } else {
            let (_rx, _cancel) = live.probing.activate(first);
            live.probing.active.as_mut().unwrap().expect(Key {
                id: 1,
                round: first,
                duration: 100,
            });
            live.probing.receive(&report(1, first, 100, 6250));
            assert!(live.probing.active.as_ref().unwrap().expected.is_none());
            live.probing.revoke();
        }
        let (deadline, prior) = live.probing.retry.unwrap();
        assert_eq!(prior, first);
        assert_eq!(live.probing.action(deadline, first, true), Action::Wait);
        for i in 1..=9 {
            let at = deadline - RETRY + Duration::from_millis(i * 500);
            assert!(proof(&mut live, at) > first);
            assert!(!live.ready(at));
        }
        assert!(!live.ready(deadline - Duration::from_millis(1)));
        assert!(live.ready(deadline));
    }
}

#[test]
fn fhd_probe_drained_repeat_can_use_later_slots_without_promoting_a_partial_ramp() {
    let now = Instant::now();
    let end = now + Duration::from_millis(100);
    for case in [
        "clean", "queued", "loss", "rtt", "low", "missing", "slow", "pressure", "clock",
        "complete", "sparse",
    ] {
        let mut s = Samples {
            rtt: Some(70),
            bytes_per_ms: if case == "low" { 500 } else { 1625 },
            ..Default::default()
        };
        let sent = match case {
            "clock" | "complete" => {
                let sent = if case == "clock" { 154375 } else { 162500 };
                s.finish_slots(162500, 100, [sent, 0]).unwrap();
                sent
            }
            _ => {
                assert_eq!(
                    s.short_write(100, true, now, end, end),
                    Ok(AfterTimeout::WaitForReport)
                );
                73125
            }
        };
        let mut r: Reading = serde_json::from_value(report(1, 1, 100, sent)).unwrap();
        r.rtt = Some(if case == "rtt" { 71 } else { 70 });
        r.health_ms = (case != "missing").then_some(180);
        r.assembly_us = Some(if case == "slow" { 19000 } else { 434 });
        r.assembled = Some(6);
        if case == "loss" {
            r.bytes -= 1;
        }
        if case == "pressure" {
            r.quiet_us = Some(100);
            r.assembly_us = Some(15348);
        }
        if case == "sparse" {
            r.assembled = Some(2);
        }
        s.add(&r, sent, usize::from(case == "queued")).unwrap();
        s.next_step();
        let expected = if matches!(case, "clean" | "clock") {
            AfterTimeout::SkipSlot
        } else {
            AfterTimeout::WaitForReport
        };
        assert_eq!(s.short_write(100, true, now, end, end), Ok(expected), "{case}");
        if case == "clean" {
            assert_eq!(s.finish_slots(162500, 100, [105625, 0]), Ok(()));
            s.bytes = 105625;
            assert_eq!(s.admit_step(13000, 0), Err(Outcome::Unknown));
            s.bytes = 162500;
            assert_eq!(s.admit_step(13000, 0), Err(Outcome::Unknown));
            assert_eq!(s.short_write(100, true, now, now, end), Err(Outcome::Revoked));
            assert_eq!(s.short_write(100, true, now, end, now), Err(Outcome::Unknown));
            assert_eq!(s.short_write(100, false, now, end, end), Err(Outcome::Unknown));
            s.next_step();
            assert_eq!(s.finish_slots(162500, 100, [105625, 0]), Err(Outcome::Unknown));
        }
    }
}

#[test]
fn fhd_probe_rechecks_slow_assembly_with_a_short_high_rate_delivery_before_confirmation() {
    let mut r: Reading = serde_json::from_value(report(1, 1, 100, 138252)).unwrap();
    r.health_ms = Some(180);
    r.quiet_us = Some(144);
    r.assembly_us = Some(1490);
    r.assembled = Some(6);
    let mut s = Samples { bytes_per_ms: 1627, ..Default::default() };
    s.add(&r, 162650, 0).unwrap();
    assert_eq!(s.admit_step(13012, 0), Err(Outcome::Unknown));
    assert!(!s.repeat_pressure);
    s.next_step();
    r.bytes = 146385;
    r.assembly_us = Some(8421);
    r.assembled = Some(5);
    r.quiet_us = None;
    s.add(&r, 162650, 0).unwrap();
    assert_eq!(s.admit_step(13012, 0), Err(Outcome::Unknown));
    assert!(s.repeat_pressure);
    s.next_step();
    assert_eq!(s.add(&r, 162650, 0), Err(Outcome::Limited));

    for (bytes, time) in [(154518, 8421), (146385, 1065)] {
        let mut s = Samples { bytes_per_ms: 1627, ..Default::default() };
        r.quiet_us = Some(144);
        r.bytes = bytes;
        r.assembly_us = Some(time);
        s.add(&r, 162650, 0).unwrap();
        assert_eq!(s.admit_step(13012, 0), Ok(()));
    }
}

#[test]
fn fhd_probe_rechecks_pressure_with_enough_fresh_light_frames() {
    let mut r: Reading = serde_json::from_value(report(1, 1, 100, 146385)).unwrap();
    r.health_ms = Some(180);
    r.assembly_us = Some(3368);
    r.assembled = Some(2);
    let mut s = Samples {
        repeat_pressure: true,
        step_quiet: Some(144),
        bytes_per_ms: 1627,
        ..Default::default()
    };
    assert_eq!(s.add(&r, 162650, 0), Err(Outcome::Unknown));
}

#[test]
fn fhd_probe_tail_never_replaces_a_possible_confirmation_or_escalates_a_signal() {
    let now = Instant::now();
    let until = now + WATCHDOG;
    let p = ProbePlan::for_path(12000, 2000, 20000).unwrap();
    assert_eq!(p.extra_kbps, 13000);
    let at = Duration::from_millis(3900);
    for case in [
        "recovered",
        "clock",
        "partial_rx",
        "rtt",
        "slow",
        "queued",
        "orphan",
        "pressure",
        "too_few",
        "low",
        "no_reference",
    ] {
        let mut s = Samples {
            rtt: Some(71),
            bytes_per_ms: if case == "low" { 500 } else { 1000 },
            stalled_low: true,
            ..Default::default()
        };
        if case == "clock" {
            s.finish_slots(100000, 100, [95000, 0]).unwrap();
        } else {
            assert_eq!(
                s.short_write(100, true, now, until, until),
                Ok(AfterTimeout::WaitForReport)
            );
        }
        let sent = if case == "clock" { 95000 } else { 40000 };
        let mut r: Reading = serde_json::from_value(report(23, 144, 100, sent)).unwrap();
        r.health_ms = if case == "orphan" { None } else { Some(180) };
        r.rtt = Some(if case == "rtt" { 72 } else { 71 });
        r.assembly_us = Some(match case {
            "slow" => 5400,
            "pressure" => 15000,
            _ => 571,
        });
        r.assembled = Some(if case == "too_few" { 2 } else { 5 });
        r.quiet_us = (case != "no_reference").then_some(118);
        if case == "partial_rx" {
            r.bytes -= 1;
        }
        s.add(&r, sent, usize::from(case == "queued")).unwrap();
        assert!(!s.tail_due(&p, Duration::from_secs(3), 300000, false));
        assert_eq!(s.tail_due(&p, at, 300000, false), case == "recovered", "{case}");
        assert_eq!(s.admit_step(8000, 0), Err(Outcome::Unknown));
        if case == "recovered" {
            s.stalled_low = false;
            assert!(!s.tail_due(&p, at, 300000, false));
            assert!(s.tail_due(&p, at, 300000, true));
        }
        s.next_step();
        assert!(!s.tail_due(&p, at, 300000, false));
    }
}

#[test]
fn fhd_probe_a_tail_keeps_the_watchdog_data_but_cannot_prove_capacity() {
    let mut s = Samples::default();
    let p = ProbePlan::for_path(12000, 2000, 20000).unwrap();
    let r = |ms: u32| serde_json::from_value::<Reading>(report(51, 3, ms, ms * 1625)).unwrap();
    assert_eq!(Pulse::Tail.duration(), 2000);
    assert!(Pulse::Tail.can_skip(3250000, 120, 0));
    assert!(!Pulse::Proof.can_skip(3250000, 120, 0));
    for ms in (250..=2000).step_by(250) {
        Pulse::Tail.record(&mut s, &r(ms), ms * 1625, 0).unwrap();
        assert!(s.windows.is_empty());
    }
    assert_eq!(s.verdict(&p), Outcome::Unknown);
    for case in ["loss", "audio", "concealed", "stalled_video", "stalled_data", "missing"] {
        let mut s = Samples::default();
        let mut sample = r(250);
        match case {
            "loss" => sample.loss = Some(1),
            "audio" => sample.audio_loss = Some(1),
            "concealed" => sample.concealed = Some(1),
            "stalled_video" => sample.video = Some(0),
            "stalled_data" => sample.bytes = 0,
            _ => sample.video = None,
        }
        assert_eq!(
            Pulse::Tail.record(&mut s, &sample, 250 * 1625, 0),
            Err(if case == "missing" { Outcome::Unknown } else { Outcome::Limited })
        );
    }
}

#[test]
fn fhd_probe_tail_saves_time_and_bytes_for_the_last_complete_health_interval() {
    let tail = |ms, used| Pulse::Tail.send_ms(13000, Duration::from_millis(ms), Some(70), used);
    let block = 13000 * 250 / 8 + 50 * PROBE_HEADER;
    // Além dos primeiros 5 ms, a leitura pode levar 10 ms, a revalidação 115 ms e a
    // atualização de contadores em cada segundo inteiro mais 60 ms.
    assert_eq!(tail(2261, 0), Ok(2000));
    assert_eq!(tail(2260, 0), Ok(1750));
    assert_eq!(tail(2110, 0), Ok(1750));
    assert_eq!(tail(1261, 0), Ok(1000));
    assert_eq!(tail(1260, 0), Ok(750));
    assert_eq!(tail(451, 0), Ok(250));
    assert_eq!(tail(450, 0), Err(Outcome::Unknown));
    assert_eq!(tail(4000, MAX_WIRE - block), Ok(250));
    assert_eq!(tail(4000, MAX_WIRE - block + 1), Err(Outcome::Unknown));
    assert_eq!(Pulse::Tail.send_ms(13000, DEADLINE, None, 0), Err(Outcome::Unknown));
    assert_eq!(Pulse::Proof.send_ms(13000, DEADLINE, None, 0), Ok(2000));
    assert_eq!(Pulse::Step.send_ms(500, DEADLINE, None, 0), Ok(100));
}

#[test]
fn fhd_probe_tail_waits_for_last_damage_even_below_the_proof_floor() {
    let mut s = Samples::default();
    for ms in (250..=1750).step_by(250) {
        let r = serde_json::from_value::<Reading>(report(51, 3, ms, ms * 800)).unwrap();
        Pulse::Tail.record(&mut s, &r, ms * 800, 0).unwrap();
    }
    let sent = [800000, 800000];
    assert_eq!(Pulse::Proof.finish(&mut s, 3250000, sent), Err(Outcome::Unknown));
    assert_eq!(Pulse::Tail.finish(&mut s, 3250000, sent), Ok(()));
    let mut r = serde_json::from_value::<Reading>(report(51, 3, 2000, 1600000)).unwrap();
    r.audio_loss = Some(1);
    assert_eq!(Pulse::Tail.record(&mut s, &r, 1600000, 0), Err(Outcome::Limited));
}

#[test]
fn fhd_probe_a_single_delivered_slot_is_not_a_sustained_recovery() {
    let p = ProbePlan::for_path(12000, 2000, 20000).unwrap();
    let now = Instant::now();
    let until = now + WATCHDOG;
    let mut s = Samples { rtt: Some(70), bytes_per_ms: 500, ..Default::default() };
    s.short_write(100, true, now, until, until).unwrap();
    s.next_step();
    s.bytes_per_ms = 1000;
    let mut r: Reading = serde_json::from_value(report(1, 40, 100, 5000)).unwrap();
    r.health_ms = Some(180);
    r.assembly_us = Some(600);
    r.assembled = Some(5);
    r.quiet_us = Some(120);
    r.rtt = Some(70);
    let late = Duration::from_millis(3900);
    s.short_write(100, true, now, until, until).unwrap();
    s.add(&r, r.bytes, 0).unwrap();
    assert!(!s.tail_due(&p, late, 400000, false));
    s.next_step();
    s.short_write(100, true, now, until, until).unwrap();
    r.bytes = 40000;
    s.add(&r, r.bytes, 0).unwrap();
    assert!(s.tail_due(&p, late, 400000, false));
}

#[test]
fn fhd_probe_repeated_short_low_delivery_then_drained_write_allows_exploration() {
    let p = ProbePlan::for_path(12000, 2000, 20000).unwrap();
    let now = Instant::now();
    let until = now + WATCHDOG;
    for (first, second, expected) in
        [(37500, 40000, true), (37500, 45000, false), (45000, 45000, false)]
    {
        let mut s = Samples { rtt: Some(70), bytes_per_ms: 500, ..Default::default() };
        let mut r: Reading = serde_json::from_value(report(1, 40, 100, first)).unwrap();
        r.health_ms = Some(180);
        r.assembly_us = Some(720);
        r.assembled = Some(5);
        r.quiet_us = Some(118);
        r.rtt = Some(70);
        for b in [first, second, 45000] {
            s.next_step();
            r.bytes = b;
            s.add(&r, 50000, 0).unwrap();
        }
        assert!(s.admit_step(4000, 0).is_ok());
        s.next_step();
        s.bytes_per_ms = 1000;
        s.short_write(100, true, now, until, until).unwrap();
        r.bytes = 40000;
        s.add(&r, 40000, 0).unwrap();
        assert_eq!(s.tail_due(&p, Duration::from_millis(3910), 300000, false), expected);
    }
}

#[test]
fn fhd_probe_a_passive_hold_breaks_the_sequence_of_unknowns_without_erasing_backoff() {
    let t = Instant::now();
    for decision in [Decision::Hold, Decision::Measure] {
        let mut live = Live::new(1);
        live.probing.finish(t, 127, Outcome::Unknown);
        live.observe_capacity(decision);
        assert_eq!(
            live.probing.action(t + RETRY - Duration::from_millis(1), 128, true),
            Action::Wait
        );
        assert_eq!(live.probing.action(t + RETRY, 127, true), Action::Wait);
        assert_eq!(live.probing.action(t + RETRY, 137, true), Action::Probe);
        live.probing.finish(t + RETRY, 137, Outcome::Unknown);
        let next = t + RETRY * 2;
        if decision == Decision::Hold {
            assert_eq!(live.probing.action(next, 147, true), Action::Probe);
            live.probing.finish(next, 147, Outcome::Unknown);
            assert_eq!(live.probing.action(next + RETRY, 157, true), Action::Protected);
        } else {
            assert_eq!(live.probing.action(next, 147, true), Action::Protected);
        }
    }
}

#[test]
fn fhd_probe_passive_damage_revokes_pending_and_completed_permission() {
    let mut live = Live::new(1);
    let now = Instant::now();
    live.probing.finish(now, 2, Outcome::Confirmed);
    assert_eq!(live.probing.action(now, 3, true), Action::Protected);
    live.observe_capacity(Decision::Hold);
    assert_eq!(live.probing.action(now, 3, true), Action::Probe);
    let (mut receiver, _notify) = live.probing.activate(3);
    live.observe_capacity(Decision::Measure);
    assert!(live.probing.busy());
    live.observe_capacity(Decision::Hold);
    assert!(!live.probing.busy());
    assert!(matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)));
    assert_eq!(live.probing.action(now, 4, true), Action::Wait);
    assert_eq!(live.probing.action(now + RETRY * 2, 3, true), Action::Wait);
    assert_eq!(live.probing.action(now + RETRY * 2, 4, true), Action::Probe);
}

#[test]
fn fhd_probe_two_missed_low_ticks_wait_for_health_but_cannot_raise_rate() {
    for kbps in [500u32, 1000, 2000, 2551, 4000] {
        let total = kbps * 100 / 8;
        let offered = total * 18 / 20;
        let mut sample =
            Samples { bytes_per_ms: (kbps as usize).div_ceil(8), ..Default::default() };
        assert!(!exposed(total, 100, [offered, 0]));
        assert_eq!(Pulse::Step.finish(&mut sample, total, [offered, 0]), Ok(()));
        assert!(sample.partial_step);
        assert!(!sample.write_timeout);
        let read = serde_json::from_value(report(2, 3, 100, offered)).unwrap();
        Pulse::Step.record(&mut sample, &read, offered, 0).unwrap();
        assert_eq!(sample.admit_step(kbps, 0), Err(Outcome::Unknown));
        assert_eq!(sample.admit_step(kbps, 1), Err(Outcome::Limited));
        assert!(!sample.tail_ready);
        assert!(!sample.stalled_low);
        sample.next_step();
        Pulse::Step.finish(&mut sample, total, [offered, 0]).unwrap();
        let mut lost = report(3, 4, 100, offered);
        lost["audioLoss"] = json!(1);
        let read = serde_json::from_value(lost).unwrap();
        assert_eq!(Pulse::Step.record(&mut sample, &read, offered, 0), Err(Outcome::Limited));
        sample.next_step();
        assert_eq!(Pulse::Step.finish(&mut sample, total, [offered - 1, 0]), Err(Outcome::Unknown));
        Pulse::Step.finish(&mut sample, total, [total, 0]).unwrap();
        assert!(!sample.partial_step);
    }
    let mut high = Samples { bytes_per_ms: 1000, ..Default::default() };
    assert_eq!(Pulse::Step.finish(&mut high, 100000, [90000, 0]), Err(Outcome::Unknown));
    assert_eq!(
        Pulse::Proof.finish(&mut high, 2_000_000, [900000, 1_000_000]),
        Err(Outcome::Unknown)
    );
}

#[test]
fn fhd_probe_clock_skips_do_not_prove_two_short_deliveries() {
    let mut s = Samples { bytes_per_ms: 500, ..Default::default() };
    let mut r: Reading = serde_json::from_value(report(1, 40, 100, 40_000)).unwrap();
    r.health_ms = Some(180);
    r.assembly_us = Some(700);
    r.assembled = Some(5);
    r.quiet_us = Some(115);
    for sent in [47500, 47500, 50000] {
        s.next_step();
        s.finish_slots(50_000, 100, [sent, 0]).unwrap();
        s.add(&r, sent, 0).unwrap();
        assert!(!s.stalled_low);
    }
    s.next_step();
    s.finish_slots(50_000, 100, [50000, 0]).unwrap();
    s.add(&r, 50000, 0).unwrap();
    assert!(s.stalled_low);
}

#[test]
fn fhd_probe_expired_tick_cannot_displace_one_that_is_still_timely() {
    let (tx, mut rx) = mpsc::channel(1);
    let due = Instant::now();
    let slot = Duration::from_millis(5);
    // Ao acordar 6 ms tarde, a segunda parcela já caducou e a terceira ainda cabe.
    let late = due + Duration::from_millis(6);
    offer_tick(&tx, 1, due, late);
    offer_tick(&tx, 2, due + slot, late);
    assert_eq!(rx.try_recv().unwrap(), 2);
    // A fronteira é exclusiva, como no consumidor. Nunca compensar.
    offer_tick(&tx, 3, due, due + slot);
    assert!(rx.try_recv().is_err());
    offer_tick(&tx, 4, due, due + slot - Duration::from_micros(1));
    offer_tick(&tx, 5, due + slot, due + slot);
    assert_eq!(rx.try_recv().unwrap(), 4);
    assert!(rx.try_recv().is_err());
    // Preservar a falha imediata do consumidor se a primeira parcela expirou.
    offer_tick(&tx, 0, due, late);
    assert_eq!(rx.try_recv().unwrap(), 0);
}

#[test]
fn fhd_probe_short_delivery_needs_all_ticks_even_if_report_wins_the_select() {
    for sent in [45_000, 47_500, 50_000] {
        let mut s = Samples { bytes_per_ms: 500, ..Default::default() };
        let mut r: Reading = serde_json::from_value(report(1, 40, 100, 40_000)).unwrap();
        r.health_ms = Some(180);
        r.assembly_us = Some(700);
        r.assembled = Some(5);
        r.quiet_us = Some(115);
        for _ in 0..2 {
            s.next_step();
            s.add(&r, sent, 0).unwrap();
            s.finish_slots(50_000, 100, [sent, 0]).unwrap();
        }
        assert_eq!(s.stalled_low, sent == 50_000);
    }
}
