//! Oferta de duas vagas, sem abrir captura nem encoder de hardware.

use std::sync::atomic::AtomicUsize;

use super::super::{
    CaptureChoice, Format, Packet, Recovery, SourceId, lock, probe_packets, switch_committing,
    tests::{KEY_720, control},
    video_size,
};
use super::*;

#[derive(Default)]
struct Encoders {
    live: AtomicUsize,
    peak: AtomicUsize,
}

struct Open<'a> {
    slots: &'a Encoders,
    name: &'static str,
    race_on_drop: Option<&'a Shared>,
}

impl Encoders {
    fn open(&self, name: &'static str) -> Open<'_> {
        let live = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(live, Ordering::SeqCst);
        Open { slots: self, name, race_on_drop: None }
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if let Some(shared) = self.race_on_drop {
            // Uma liberação prematura permitiria abrir o terceiro ainda no destrutor.
            let _light = shared.open_light(|| Ok(self.slots.open("leve"))).unwrap();
        }
        self.slots.live.fetch_sub(1, Ordering::SeqCst);
    }
}

fn producer() -> LightProducer {
    let control = Arc::new(LightControl::default());
    control.bitrate_kbps.store(1500, Ordering::Release);
    let shared = Arc::new(Shared { generation: control.generation.clone(), ..Shared::default() });
    let mut producer = LightProducer {
        control,
        shared,
        tx: mpsc::sync_channel(1).0,
        converter: None,
        next: Instant::now(),
        dirty: false,
        active: false,
        blank: false,
        conversion_failures: 0,
    };
    producer.shared.generation.store(1, Ordering::Release);
    producer.poll();
    producer
}

#[test]
fn switch_encoder_busy_worker_cannot_admit_a_third_encoder() {
    let slots = Encoders::default();
    let mut stage = slots.open("antigo");
    let light = producer();
    let video = control(SourceId::Monitor(1));
    video.set_source(SourceId::Window(2));
    let wanted = lock(&video.choice).clone();
    let (entered, busy) = mpsc::channel();
    let (finish, done) = mpsc::channel();
    std::thread::scope(|scope| {
        let slots = &slots;
        let shared = &light.shared;
        scope.spawn(move || {
            // O pedido chega com a abertura presa no driver, antes de ela retornar.
            let _light = shared
                .open_light(|| {
                    let encoder = slots.open("leve");
                    entered.send(()).unwrap();
                    done.recv_timeout(Duration::from_secs(3)).unwrap();
                    Ok(encoder)
                })
                .unwrap()
                .unwrap();
        });
        busy.recv_timeout(Duration::from_secs(3)).unwrap();
        let switched = switch_committing(
            &video,
            &mut stage,
            &wanted,
            Some(&light),
            |_, _| Ok((slots.open("candidato"), None)),
            || light.revoke(),
        );
        finish.send(()).unwrap();
        let peak = slots.peak.load(Ordering::SeqCst);
        assert!(peak <= 2, "pico de {peak} encoders");
        let old_usable =
            !switched && stage.name == "antigo" && video.requested().0 == SourceId::Monitor(1);
        assert!(old_usable);
    });
    assert!(light.shared.open_light(|| Ok(slots.open("leve"))).unwrap().is_some());
    assert!(!light.control.unavailable.load(Ordering::Acquire));
}

#[test]
fn switch_encoder_refusal_preserves_main_and_requests_light_idr() {
    let slots = Encoders::default();
    let mut stage = slots.open("antigo");
    let light = producer();
    let video = control(SourceId::Monitor(1));
    video.set_source(SourceId::Window(2));
    let wanted = lock(&video.choice).clone();
    let switched = switch_committing(
        &video,
        &mut stage,
        &wanted,
        Some(&light),
        |_, _| {
            let _candidate = slots.open("candidato");
            assert!(light.reserve_encoder().is_err());
            assert!(light.shared.open_light(|| Ok(slots.open("leve"))).unwrap().is_none());
            assert!(video.choice.try_lock().is_ok() && video.active.try_lock().is_ok());
            Err(anyhow::anyhow!("formato recusado"))
        },
        || panic!("troca recusada"),
    );
    let old_usable = !switched && stage.name == "antigo" && video.rejected_switches() == 1;
    assert!(old_usable);
    assert_eq!(light.control.bitrate_kbps.load(Ordering::Acquire), 1500);
    assert!(!light.control.unavailable.load(Ordering::Acquire));
    assert!(light.control.keyframe_wanted.load(Ordering::Acquire));
    assert!(light.shared.open_light(|| Ok(slots.open("leve"))).unwrap().is_some());
}

#[test]
fn switch_encoder_drops_old_or_superseded_candidate_before_resuming_light() {
    for superseded in [false, true] {
        let slots = Encoders::default();
        let light = producer();
        let mut stage = slots.open("antigo");
        stage.race_on_drop = Some(&light.shared);
        let video = control(SourceId::Monitor(1));
        video.set_source(SourceId::Window(2));
        let wanted = lock(&video.choice).clone();
        let switched = switch_committing(
            &video,
            &mut stage,
            &wanted,
            Some(&light),
            |_, _| {
                let mut candidate = slots.open("candidato");
                candidate.race_on_drop = Some(&light.shared);
                if superseded {
                    video.set_source(SourceId::Window(3));
                }
                Ok((candidate, None))
            },
            || light.revoke(),
        );
        assert_eq!(switched, !superseded);
        assert_eq!(stage.name, if superseded { "antigo" } else { "candidato" });
        assert_eq!(
            light.control.generation.load(Ordering::Acquire),
            if superseded { 1 } else { 2 }
        );
        let _resumed = light.shared.open_light(|| Ok(slots.open("leve"))).unwrap().unwrap();
        let peak = slots.peak.load(Ordering::SeqCst);
        assert!(peak <= 2);
    }
}

#[test]
fn switch_encoder_recovery_waits_for_light_and_holds_slot_through_drop() {
    let slots = Encoders::default();
    let light = producer();
    let shared = &light.shared;
    let mut stage = slots.open("antigo");
    stage.race_on_drop = Some(shared);
    let finished = AtomicBool::new(false);
    let (entered, busy) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut encoding = shared.open_light(|| Ok(slots.open("leve"))).unwrap();
            assert!(encoding.is_some());
            entered.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while !finished.load(Ordering::Acquire) && !shared.yield_to_switch(&mut encoding) {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
        });
        busy.recv_timeout(Duration::from_secs(3)).unwrap();
        let reopened = Recovery::default().retry(
            &mut stage,
            anyhow::anyhow!("falha"),
            Some(&light),
            |_, _| {
                let new = slots.open("novo");
                let _racing_light = shared.open_light(|| Ok(slots.open("leve")))?;
                light.control.bitrate_kbps.store(900, Ordering::Release);
                Ok(new)
            },
        );
        finished.store(true, Ordering::Release);
        assert!(reopened.unwrap());
    });
    assert_eq!(stage.name, "novo");
    let _resumed = shared.open_light(|| Ok(slots.open("leve"))).unwrap().unwrap();
    let peak = slots.peak.load(Ordering::SeqCst);
    assert!(peak <= 2, "pico de {peak} encoders");
    assert_eq!(light.control.bitrate_kbps.load(Ordering::Acquire), 900);
    assert!(light.control.keyframe_wanted.load(Ordering::Acquire));
}

#[test]
fn switch_encoder_stopped_demand_does_not_prove_worker_release() {
    for unavailable in [false, true] {
        let mut light = producer();
        let shared = light.shared.clone();
        let worker = shared.open_light(|| Ok(())).unwrap().unwrap();
        if unavailable {
            light.control.suspend();
        } else {
            light.control.bitrate_kbps.store(0, Ordering::Release);
        }
        light.poll();
        let mut stage = "antigo";
        let mut recovery = Recovery::default();
        let opened =
            recovery.retry(&mut stage, anyhow::anyhow!("falha"), Some(&light), |_, _| Ok("novo"));
        let old_usable = !opened.unwrap() && stage == "antigo";
        assert!(old_usable);
        drop(worker);
        assert!(
            recovery
                .retry(&mut stage, anyhow::anyhow!("falha"), Some(&light), |_, _| Ok("novo"))
                .unwrap()
        );
        assert_eq!(stage, "novo");
        assert_eq!(light.control.bitrate_kbps.load(Ordering::Acquire), 0);
        assert_eq!(light.control.unavailable.load(Ordering::Acquire), unavailable);
        assert!(!light.control.keyframe_wanted.load(Ordering::Acquire));
    }
}

#[test]
fn switch_encoder_stretch_rejects_bare_idr_but_source_only_skips_probe() {
    let video = control(SourceId::Monitor(1));
    let light = producer();
    let on_air = lock(&video.choice).clone();
    let size = |choice: &CaptureChoice| {
        video_size((1024, 768), choice.quality.resolution.bounds(), choice.stretch)
    };
    let mut stage = size(&on_air);
    let attempt = |stage: &mut (u32, u32)| {
        let wanted = lock(&video.choice).clone();
        switch_committing(
            &video,
            stage,
            &wanted,
            Some(&light),
            |_, wanted| {
                let candidate = size(wanted);
                let format =
                    Format { width: candidate.0, height: candidate.1, fps: 60, bitrate_kbps: 4000 };
                wanted.probe_format_change(&on_air, format, &video.fps_limit, |_| {
                    let idr = Packet {
                        data: vec![0, 0, 1, 0x65, 0xb8, 0x49, 0x3c],
                        keyframe: true,
                        time: Duration::ZERO,
                    };
                    probe_packets(candidate, vec![idr])
                        .ok_or_else(|| anyhow::anyhow!("sem chave utilizável"))
                })?;
                Ok((candidate, None))
            },
            || light.revoke(),
        )
    };

    video.set_stretch(true);
    assert_ne!(size(&lock(&video.choice)), stage);
    assert!(!attempt(&mut stage), "stretch aceito sem chave utilizável");
    assert_eq!(stage, (1024, 768));
    assert_eq!(video.requested(), (on_air.source, false));
    assert_eq!(video.rejected_switches(), 1);
    assert_eq!(light.control.generation.load(Ordering::Acquire), 1);

    video.set_source(SourceId::Window(2));
    assert!(attempt(&mut stage));
    assert_eq!(video.active_source().0, SourceId::Window(2));
}

const KEY_16: &[u8] = &[
    0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 0xda, 0x79, // SPS: um macrobloco
    0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80, // PPS 0 → SPS 0
    0, 0, 1, 0x65, 0xb8, 0x49, 0x3c, // IDR → PPS 0
];

fn packet(ms: u64, keyframe: bool, data: &[u8]) -> Packet {
    Packet { time: Duration::from_millis(ms), keyframe, data: data.to_vec() }
}

#[test]
fn switch_encoder_probe_rejects_wrong_dimensions_before_replacing_the_old_stage() {
    use super::super::{Resolution, VideoQuality};
    let video = control(SourceId::Monitor(1));
    let light = producer();
    let on_air = lock(&video.choice).clone();
    let mut stage = on_air.quality.resolution.bounds();
    let wanted = VideoQuality { resolution: Resolution::P720, fps: 30, max_bitrate_kbps: 3000 };
    let attempt = |stage: &mut (u32, u32), data: &[u8]| {
        video.set_quality(wanted);
        let choice = lock(&video.choice).clone();
        switch_committing(
            &video,
            stage,
            &choice,
            Some(&light),
            |_, choice| {
                let candidate = choice.quality.resolution.bounds();
                let format =
                    Format { width: candidate.0, height: candidate.1, fps: 30, bitrate_kbps: 3000 };
                choice.probe_format_change(&on_air, format, &video.fps_limit, |_| {
                    probe_packets(candidate, vec![packet(10, true, data)])
                        .ok_or_else(|| anyhow::anyhow!("sem chave para a candidata"))
                })?;
                Ok((candidate, None))
            },
            || {},
        )
    };
    assert!(!attempt(&mut stage, KEY_16), "SPS de outra resolução confirmou a troca");
    assert_eq!(stage, (1920, 1080));
    assert_eq!(video.quality(), (on_air.quality, on_air.quality));
    assert!(attempt(&mut stage, KEY_720));
    assert_eq!(stage, (1280, 720));
    assert_eq!(video.quality(), (wanted, wanted));
}

#[test]
fn switch_encoder_probe_skips_dangling_pps_and_slice_until_matching_key() {
    let mut bad_pps = KEY_16.to_vec();
    bad_pps[15] = 0xa0; // PPS 0 → SPS 1
    let mut bad_slice = KEY_16.to_vec();
    bad_slice[22] = 0xb4; // IDR → PPS 1
    for invalid in [&bad_pps, &bad_slice] {
        assert!(h264::can_start_track(invalid));
        assert!(probe_packets((16, 16), vec![packet(1, true, invalid)]).is_none());
    }
    let accepted = probe_packets(
        (16, 16),
        vec![
            packet(1, true, &bad_pps),
            packet(2, true, &bad_slice),
            packet(3, true, KEY_16),
            packet(4, false, &[0, 0, 1, 0x41, 0xe2, 0x2a]),
        ],
    )
    .unwrap();
    assert_eq!(accepted.len(), 2);
    assert_eq!(accepted[0].time, Duration::from_millis(3));
    assert_eq!(accepted[1].time, Duration::from_millis(4));
}

#[test]
fn switch_encoder_probe_requires_sps_pps_and_keeps_times_and_deltas() {
    let start = KEY_16;
    assert!(h264::active_sps(start, 16, 16).is_some());
    let idr = &start[18..];
    assert!(h264::is_keyframe(idr));
    let delta = &[0, 0, 1, 0x41, 0xe2, 0x2a];
    assert!(probe_packets((16, 16), vec![packet(1, true, idr)]).is_none());
    let packets = probe_packets(
        (16, 16),
        vec![
            packet(2, true, idr),
            packet(5, false, start),
            packet(8, true, start),
            packet(25, false, delta),
        ],
    )
    .unwrap();
    assert_eq!(packets.len(), 2);
    assert_eq!(packets[0].time, Duration::from_millis(8));
    assert_eq!(packets[0].data, start);
    assert_eq!(packets[1].time, Duration::from_millis(25));
    assert_eq!(packets[1].data, delta);
    assert!(!packets[1].keyframe);
}
