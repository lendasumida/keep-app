use super::*;

use webrtc::rtp::packet::Packet;

#[path = "rtc_fhd_av_capture.rs"]
mod fhd_av_capture;
#[path = "rtc_fhd_av_edge_test.rs"]
mod fhd_av_edge_test;
#[path = "rtc_fhd_av_source.rs"]
mod fhd_av_source;
#[path = "rtc_fhd_edge_test.rs"]
mod fhd_edge_test;
#[path = "rtc_fhd_live_test.rs"]
mod fhd_live_test;
#[path = "rtc_fhd_switch_test.rs"]
mod fhd_switch_test;
#[path = "rtc_whip_test.rs"]
mod whip_test;

mod delivery_regression_trace {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Change {
        Control,
        Offer31,
        Answer31,
        Both31,
        WrongPt,
        WrongMid,
        HighSps,
        InvalidSps,
        Unavailable,
        ShortBudget,
        UnknownRoute,
        Relay,
        Loss,
        OldGeneration,
        IncompleteIdr,
        T3Direct,
        T3Unknown,
        T3LowSps,
    }

    #[test]
    fn main_first_gate() {
        use Change::*;
        for (change, expected) in [
            (Control, "fila"),
            (Offer31, "fila"),
            (Answer31, "fila"),
            (Both31, "fila"),
            (InvalidSps, "compatibilidade"),
            (WrongPt, "PT"),
            (WrongMid, "MID"),
            (ShortBudget, "reserva"),
            (UnknownRoute, "rota"),
            (Relay, "rota"),
            (Loss, "saúde"),
            (IncompleteIdr, "IDR"),
        ] {
            assert_eq!(trace(VideoProfile::Main, change), expected, "{change:?}");
        }
    }

    #[test]
    fn light_first_gate() {
        use Change::*;
        for (change, expected) in [
            (Control, "fila"),
            (HighSps, "fila"),
            (InvalidSps, "compatibilidade"),
            (Unavailable, "indisponível"),
            (OldGeneration, "geração"),
            (IncompleteIdr, "IDR"),
        ] {
            assert_eq!(trace(VideoProfile::Light, change), expected, "{change:?}");
        }
    }

    #[test]
    fn t3_formats_with_hypothetical_sps() {
        use Change::*;
        use VideoProfile::*;
        for change in [T3Direct, T3LowSps] {
            assert_eq!(trace(Main, change), "fila");
        }
        assert_eq!(trace(Main, T3Unknown), "rota");
        for change in [T3Direct, T3Unknown] {
            assert_eq!(trace(Light, change), "fila");
        }
    }

    fn trace(profile: VideoProfile, change: Change) -> &'static str {
        let mut events = String::new();
        let gate = replay(profile, change, &mut events);
        eprintln!(
            "{profile:?}/{change:?} simulação: {events} → {gate}; RTP/decodificação não executados"
        );
        gate
    }

    fn replay(profile: VideoProfile, change: Change, events: &mut String) -> &'static str {
        use Change::*;
        use VideoProfile::*;
        use std::fmt::Write;

        let t3 = matches!(change, T3Direct | T3Unknown | T3LowSps);
        let low = OfferCase::R3.fmtp();
        let high = OfferCase::Level42.fmtp();
        let both_low = t3 || profile == Light || matches!(change, Both31);
        let tx = if both_low || matches!(change, Offer31) { low } else { high };
        let rx = if both_low || matches!(change, Answer31) { low } else { high };
        let pt = if matches!(change, WrongPt) { 103 } else { 102 };
        let mid = if matches!(change, WrongMid) { "x" } else { "v" };
        let media = |params, mid, direction| {
            format!(
                "m=video 9 UDP/TLS/RTP/SAVPF 102\na=mid:{mid}\na={direction}\n\
            a=rtpmap:102 H264/90000\na=fmtp:102 {params}\n"
            )
        };
        let offer = media(tx, "v", "sendonly");
        let answer = media(rx, mid, "recvonly");
        assert!(answer_accepts_video(&answer));
        write!(events, "sendonly {tx} → recvonly {rx} → PT={pt} MID=v/{mid}").unwrap();
        let (queue, mut output) = mpsc::channel(1);
        let mut video = PeerVideo::new(queue);
        {
            let mut binding = video.binding.lock().unwrap();
            binding.negotiation = Some((offer, answer));
            binding.set_codec(Some(RTCRtpCodecParameters {
                payload_type: pt,
                capability: h264_capability_for(rx),
                ..Default::default()
            }));
        }
        if !video.sync_binding() {
            assert!(matches!(change, WrongPt | WrongMid));
            return if pt != 102 { "PT" } else { "MID" };
        }

        // Estruturas Annex B de teste. Nenhum byte da sessão T3 foi coletado.
        let mut input = match profile {
            // Acima do teto do relay, para a rota decidir; abaixo do saldo de 32 Mbps.
            Main => main_idr(1, RELAY_CEILING_KBPS + 1_000),
            Light => idr(1, 81),
        };
        let f = input.encoder_format.as_mut().unwrap();
        if t3 && profile == Main {
            f.height = 1078;
            input.data[13] = 0xb0; // crop inferior do SPS sintético: 4 → 5
        }
        if profile == Light {
            input.light_generation = Some(if matches!(change, OldGeneration) { 1 } else { 2 });
            input.bitrate_kbps = 1500;
            f.bitrate_kbps = 1500;
        }
        match change {
            HighSps => input.data[6] = 42,
            InvalidSps => input.data[6] = 43,
            T3LowSps => input.data[6] = 31,
            IncompleteIdr => input.data.truncate(35), // só SPS e PPS
            _ => (),
        }
        let format = (f.width, f.height, f.fps);
        let sets = h264::active_sps(&input.data, f.width, f.height);
        assert_eq!(sets.is_none(), matches!(change, IncompleteIdr));
        let frame = OutboundVideo {
            data: input.data.into(),
            time: input.time,
            keyframe: sets.is_some(),
            epoch: 0,
            starts_main_trial: false,
            light_generation: input.light_generation,
            bitrate_kbps: input.bitrate_kbps,
        };
        write!(events, " → SPS={sets:?} {format:?} geração={:?}/2", frame.light_generation)
            .unwrap();
        if !frame_is_current(&frame, &AtomicU64::new(2)) {
            return "geração";
        }
        let route = match change {
            UnknownRoute | T3Unknown => None,
            Relay => Some(true),
            _ => Some(false),
        };
        let budget = if matches!(change, ShortBudget) { 9999 } else { 32_000 };
        if profile == Main && !t3 {
            video.profile = Light;
            video.evidence = Evidence::new(Light);
        }
        video.select(route);
        video.light_unavailable = matches!(change, Unavailable);
        let allowed = video.authorize(profile, &frame, Some(format), sets, true, budget);
        let compatible =
            video.router.compatible(profile, video.binding.lock().unwrap().caps.as_ref().unwrap());
        write!(
            events,
            " → compatível={compatible} taxa={}/{} relay={route:?} autorizado={allowed}",
            frame.bitrate_kbps, budget
        )
        .unwrap();
        if !allowed {
            assert!(output.try_recv().is_err());
            if video.light_unavailable {
                return "indisponível";
            }
            if !frame.keyframe {
                return "IDR";
            }
            if !compatible {
                assert_eq!(video.incompatible, profile == Main);
                return "compatibilidade";
            }
            if frame.bitrate_kbps > budget {
                return "reserva";
            }
            assert!(route.unwrap_or(true) && frame.bitrate_kbps > RELAY_CEILING_KBPS);
            return "rota";
        }

        // Simular a solicitação de troca, sem criar peer conectado. No cenário
        // T3 o principal começa ativo por padrão; Light é o destino da troca.
        let now = Instant::now() + Duration::from_secs(31);
        if profile == Main && !t3 {
            let loss = if matches!(change, Loss) { 0.12 } else { 0.0 };
            for i in 0..15 {
                let at = now - Duration::from_secs(14 - i);
                if let Some(target) = {
                    video.evidence.observe(at, Some(20000), Some(loss), false, 10000);
                    video.evidence.can_promote(at).then_some(Main)
                } {
                    video.pending = Some((target, now + Duration::from_secs(5)));
                }
            }
            write!(events, " → perda={loss} promoção={:?}", video.pending.map(|p| p.0)).unwrap();
        } else if profile == Light {
            assert!(video.can_request(Light));
            video.pending = Some((Light, now + Duration::from_secs(5)));
            events.push_str(" → pedido Light simulado");
        }
        if video.pending.is_some() {
            let delta = OutboundVideo {
                keyframe: false,
                data: Bytes::from_static(&[0, 0, 1, 0x41, 0x80]),
                ..frame.clone()
            };
            assert!(video.authorize(profile, &delta, Some(format), None, false, budget));
            assert_eq!(video.route(profile, &delta, now), VideoRoute::Ignored);
            assert!(output.try_recv().is_err());
            events.push_str(" → delta ignorado (aguarda IDR)");
        }
        let result = video.route(profile, &frame, now);
        write!(events, " → IDR={} route={result:?}", frame.keyframe).unwrap();
        if result == VideoRoute::Ignored && video.pending.is_none() {
            assert!(output.try_recv().is_err());
            return "saúde";
        }
        assert_eq!(
            result,
            if t3 && profile == Main { VideoRoute::Sent } else { VideoRoute::Switched }
        );
        assert_eq!(video.profile, profile);
        assert!(output.try_recv().unwrap().keyframe);
        "fila"
    }
}

#[derive(Clone, Copy)]
pub(super) enum OfferCase {
    R3,
    Level42,
}

impl OfferCase {
    pub(super) fn fmtp(self) -> &'static str {
        match self {
            Self::R3 => H264_FMTP,
            Self::Level42 => {
                "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e02a"
            }
        }
    }
}

async fn browser_offer(case: OfferCase) -> String {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = Server::new("http://127.0.0.1:9").unwrap();
    let host = Host::with_h264_fmtp(
        server,
        "room01".into(),
        String::new(),
        tx,
        Arc::default(),
        case.fmtp(),
    )
    .unwrap();
    let offer = local_offer(&host, rx).await;
    host.close().await;
    offer
}

pub(super) async fn local_offer(
    host: &Arc<Host>,
    mut rx: mpsc::UnboundedReceiver<Value>,
) -> String {
    host.ice.lock().await.put(Instant::now(), Vec::new());
    host.offer_to("viewer".into());
    loop {
        let message =
            tokio::time::timeout(Duration::from_secs(15), rx.recv()).await.unwrap().unwrap();
        if let Some(sdp) = message["data"]["sdp"]["sdp"].as_str() {
            assert_eq!(message["to"], "viewer");
            assert_eq!(message["data"]["sdp"]["type"], "offer");
            return sdp.to_owned();
        }
    }
}

#[tokio::test]
async fn browser_offer_differs_only_in_level() {
    let offers = [browser_offer(OfferCase::R3).await, browser_offer(OfferCase::Level42).await];
    let video_pt = VIDEO_PAYLOAD_TYPE.to_string();
    let [mut first, mut second] = offers.each_ref().map(|offer| {
        let mut fields = Vec::new();
        for line in offer.lines() {
            let line = line.to_ascii_lowercase();
            if let Some(map) = line.strip_prefix("a=rtpmap:") {
                fields.push(map.to_owned());
            } else if let Some(fmtp) = line.strip_prefix("a=fmtp:") {
                let (pt, params) = fmtp.split_once(' ').unwrap();
                for param in params.split(';').map(str::trim) {
                    fields.push(format!("{pt} {param}"));
                }
            } else if line.starts_with("a=rtcp-fb:") {
                fields.push(line);
            }
        }
        fields.sort();
        fields
    });
    let fields = [&first, &second];
    let param = |key: &str| {
        let prefix = format!("{video_pt} {key}=");
        fields.map(|codec| {
            let mut values = codec.iter().filter_map(|s| s.strip_prefix(&prefix));
            let value = values.next().unwrap();
            assert!(values.next().is_none());
            value
        })
    };
    let levels = param("profile-level-id");
    let modes = param("packetization-mode").map(|s| s.parse::<u8>().unwrap());
    let asymmetry = param("level-asymmetry-allowed").map(|s| s == "1");
    let opus_pts = fields.map(|codec| {
        assert!(codec.contains(&format!("{video_pt} h264/90000")));
        codec.iter().find_map(|s| s.strip_suffix(" opus/48000/2")).unwrap().parse::<u8>().unwrap()
    });
    assert_eq!(levels, ["42e01f", "42e02a"]);
    assert_eq!(modes, [1, 1]);
    assert_eq!(asymmetry, [true, true]);
    assert_eq!(opus_pts, [111, 111]);
    for codec in [&mut first, &mut second] {
        codec.retain(|s| !s.starts_with(&format!("{video_pt} profile-level-id=")));
    }
    assert_eq!(first, second);
}

fn section(params: &str) -> String {
    format!(
        "m=video 9 UDP/TLS/RTP/SAVPF 99 102\na=mid:v\na=rtpmap:99 H264/90000\na=fmtp:99 packetization-mode=1;profile-level-id=42e02a\na=rtpmap:102 H264/90000\na=fmtp:102 {params}\n"
    )
}

#[test]
fn browser_bound_payload_and_rejection() {
    let offer = section(OfferCase::Level42.fmtp());
    let answer = section(H264_FMTP);
    let rejected = answer.replace("video 9", "video 0");
    assert!(ReceiverCaps::new(&offer, &rejected, 102).is_none());
    for invalid in [
        String::new(),
        answer.replace("mid:v", "mid:x"),
        format!("{answer}a=sendonly\n"),
        answer.replace("99 102", "99"),
    ] {
        assert!(ReceiverCaps::new(&offer, &invalid, 102).is_none());
    }
    let codec = RTCRtpCodecParameters {
        payload_type: 102,
        capability: h264_capability_for(H264_FMTP),
        ..Default::default()
    };
    let caps_31 = ReceiverCaps::bound(&offer, &answer, &codec).unwrap();
    assert!(caps_31.accepts([66, 192, 42], 1920, 1080, 60));
    let light = idr(0, 81);
    let sps = h264::active_sps(&light.data, 960, 540).unwrap();
    assert!(caps_31.accepts(sps, 960, 540, 30));
    assert!(h264::active_sps(&light.data, 1920, 1080).is_none());
    assert!(
        ReceiverCaps::bound(&offer, &answer, &RTCRtpCodecParameters { payload_type: 99, ..codec })
            .is_none()
    );
    let caps_42 = ReceiverCaps::new(&offer, &offer, 102).unwrap();
    assert!(caps_42.accepts([66, 192, 42], 1920, 1080, 60));
    let extended = |extra: &str| section(&format!("{H264_FMTP};{extra}"));
    let recv = extended("max-recv-level=e02a");
    let symmetric = recv.replace("allowed=1", "allowed=0");
    assert!(ReceiverCaps::new(&answer, &symmetric, 102).unwrap().accepts(
        [66, 192, 42],
        1920,
        1080,
        60
    ));
    assert!(ReceiverCaps::new(&answer, &extended("max-recv-level=e01f"), 102).is_none());
    for tx in [&answer, &answer.replace("allowed=1", "allowed=0")] {
        assert!(ReceiverCaps::new(tx, &recv, 102).unwrap().accepts([66, 192, 42], 1920, 1080, 60));
    }
    for param in ["max-fs=8160", "max-mbps=489600"] {
        let caps = ReceiverCaps::new(&offer, &extended(param), 102).unwrap();
        assert!(caps.accepts([66, 192, 31], 1920, 1080, 10));
        assert!(caps.accepts([66, 192, 31], 1280, 720, 60));
        assert!(caps.accepts([66, 192, 42], 1920, 1080, 60));
    }
}

fn main_idr(ms: u64, kbps: u32) -> VideoFrame {
    let mut frame = idr(ms, 81);
    frame.bitrate_kbps = kbps;
    frame.encoder_format = Some(crate::video::encoder::Format {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: kbps,
    });
    frame.data[3..30].copy_from_slice(&[
        103, 66, 192, 42, 149, 160, 30, 0, 137, 249, 112, 22, 160, 32, 32, 40, 0, 0, 31, 64, 0, 14,
        166, 0, 120, 225, 85,
    ]);
    frame
}

fn invalid_main_idr(ms: u64, kbps: u32) -> VideoFrame {
    let mut frame = main_idr(ms, kbps);
    frame.data[6] = 43; // Nível inexistente, com SPS estruturalmente completo.
    frame
}

#[test]
fn sps_nvidia_requires_complete_rbsp_and_matching_crop() {
    let light = idr(0, 81);
    let main = main_idr(0, 4000).data;
    for (data, w, h) in [(main, 1920, 1080), (light.data, 960, 540)] {
        assert!(h264::active_sps(&data, w, h).is_some());
        assert!(h264::active_sps(&data, w, h + 2).is_none());
        assert!(h264::active_sps(&data, w - 2, h).is_none());
        for end in 4..30 {
            let mut short = data.clone();
            short.drain(end..30);
            assert!(h264::active_sps(&short, w, h).is_none(), "{w} corte {end}");
        }
    }
}

#[test]
fn receiver_caps_active_format() {
    use crate::video::encoder::Format;
    let offer = section(H264_FMTP);
    let caps = ReceiverCaps::new(&offer, &offer, 102).unwrap();
    let mut sample = idr(0, 81);
    let base = Format { width: 1280, height: 720, fps: 30, bitrate_kbps: 2000 };
    for (format, expected) in [
        (base, true),
        (Format { fps: 31, ..base }, true),
        (Format { height: 722, ..base }, true),
        (Format { width: 1282, ..base }, true),
        (Format { fps: 0, ..base }, false),
        (Format { height: 0, ..base }, false),
        (Format { width: 0, ..base }, false),
    ] {
        sample.encoder_format = Some(format);
        assert_eq!(accepts_sample(&caps, &sample), expected);
    }
}

#[test]
fn receiver_caps_31() {
    let offer = section(H264_FMTP);
    let caps = ReceiverCaps::new(&offer, &offer, 102).unwrap();
    assert!(caps.accepts([0x42, 0xc0, 31], 960, 540, 30));
    assert!(caps.accepts([0x42, 0xc0, 42], 1920, 1080, 60));
    assert!(!caps.accepts([0x64, 0, 31], 960, 540, 30));
    assert!(!caps.accepts([0x42, 0xc0, 0], 960, 540, 30));
    assert!(!caps.accepts([0x42, 0xc0, 43], 960, 540, 30));
    assert!(caps.accepts([0x42, 0xc0, 42], 960, 540, 30));
    assert!(caps.accepts([0x42, 0xc0, 31], 1280, 721, 1));
    assert!(caps.accepts([0x42, 0xc0, 31], 1280, 720, 31));
    for bad in [
        "".into(),
        section("profile-level-id=42e01f"),
        offer.replace("9 UDP", "0 UDP"),
        offer.replace("mid:v", "mid:x"),
        offer.replace("102 H264", "102 VP8"),
        format!("{offer}a=sendonly\n"),
        format!("{offer}{offer}"),
    ] {
        assert!(ReceiverCaps::new(&offer, &bad, 102).is_none());
    }
    assert!(ReceiverCaps::new(&offer, &offer, 99).unwrap().accepts(
        [0x42, 0xc0, 42],
        1920,
        1080,
        60
    ));
}

#[test]
fn receiver_caps_limits() {
    let offer = section(H264_FMTP);
    let extended =
        |extra: &str| ReceiverCaps::new(&offer, &section(&format!("{H264_FMTP};{extra}")), 102);
    assert!(extended("max-recv-level=e02a").unwrap().accepts([66, 192, 42], 1920, 1080, 60));
    assert!(extended("max-recv-level=42").is_none());
    assert!(extended("max-fs=8160;max-mbps=489600").unwrap().accepts(
        [66, 192, 42],
        1920,
        1080,
        60
    ));
    for invalid in
        ["max-fs=3599", "max-mbps=107999", "max-recv-level=31", "max-fs=9000;max-fs=8000"]
    {
        assert!(extended(invalid).is_none());
    }
    for extra in ["max-fs=8160", "max-mbps=489600"] {
        let caps = extended(extra).unwrap();
        assert!(caps.accepts([66, 192, 31], 1920, 1080, 10));
        assert!(caps.accepts([66, 192, 31], 1280, 720, 60));
    }
    let high = offer.replace("42e01f", "42e02a");
    assert!(ReceiverCaps::new(&offer, &high, 102).unwrap().accepts([66, 192, 42], 1920, 1080, 60));
    assert!(ReceiverCaps::new(&offer, &high.replace("allowed=1", "allowed=0"), 102).is_none());
}

#[test]
fn video_rate_and_binding_limits() {
    use crate::diagnostics::{limits, video_rate};
    assert_eq!(video_rate(1_000_000, 1000), Some(8000));
    assert_eq!(video_rate(1, 0), None);
    for (main, light, relay, expected, reason) in [
        (4, 0, false, 12500, "copies"),
        (4, 3, true, 11000, "copies+TURN"),
        (3, 1, false, 16000, "copies"),
        (3, 1, true, 11000, "TURN"),
    ] {
        let ceiling = profile_ceilings(main, light)[0];
        assert_eq!(limits(20000, ceiling, relay), (expected, reason));
        let mut controller = crate::bitrate::Controller::new(20000);
        controller.set_upload_ceiling(ceiling);
        let mut target = 0;
        for _ in 0..120 {
            target =
                controller.update(Feedback { viewers: main, relayed: relay, ..Default::default() });
        }
        assert_eq!(target, expected);
    }
}

#[tokio::test]
async fn video_rate_late_join_and_restricted_copy() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let (tx, mut signals) = mpsc::unbounded_channel();
        let mut host = Host::new(
            Server::new("http://127.0.0.1:9").unwrap(),
            "local00".into(),
            String::new(),
            tx,
            Arc::default(),
        )
        .unwrap();
        Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
        host.ice.lock().await.put(Instant::now(), Vec::new());
        let mut viewers = Vec::new();
        for (i, name) in ["a", "b", "c", "late"].into_iter().enumerate() {
            viewers.push(join(&host, &mut signals, name).await);
            if i == 3 {
                let mut excess = idr(275, 80);
                excess.bitrate_kbps = 10000;
                host.quality_feedback(10000, 10000, true, limits_for(10000)).await;
                host.send_video(VideoProfile::Main, excess);
                let reserved: u32 =
                    host.lock().values().map(|p| p.video.as_ref().unwrap().reserved).sum();
                assert_eq!(reserved, 30000);
                for (_, stream) in &mut viewers[..3] {
                    assert_eq!(stream.recv().await.unwrap().payload.last(), Some(&80));
                }
                assert_eq!(viewers[3].1.count(), 0);
                host.take_media();
                host.quality_feedback(8000, 8000, true, limits_for(8000)).await;
            }
            host.send_video(VideoProfile::Main, idr(i as u64 * 100, 81));
            if i == 3 {
                assert!(host.lock().values().all(|p| p.video.as_ref().unwrap().reserved == 8000));
            }
            for (_, stream) in &mut viewers {
                assert_eq!(stream.recv().await.unwrap().payload.last(), Some(&81));
            }
            let q = host.quality_feedback(8000, 8000, true, limits_for(32000)).await;
            assert_eq!(q.ceilings[0], [32000, 16000, 10666, 8000][i]);
            assert_eq!(q.copies.len(), i + 1);
            assert_eq!(host.take_media().bytes, [41, 0]);
            for copy in q.copies {
                assert_eq!(copy.relay, Some(false));
                assert_eq!(copy.api_bytes, [41, 0]);
            }
        }
        let mut mixed = host.selected_routes().await;
        mixed.get_mut("a").unwrap().1 = true;
        let q =
            host.feedback_for_routes(8000, 8000, true, &mixed, limits_for(8000), Instant::now());
        assert!(!q.profiles[0].relayed);
        assert_eq!(q.copies.iter().filter(|c| c.relay == Some(true)).count(), 1);
        assert_eq!(q.ceilings[0], 8000);
        for _ in 0..4 {
            host.lock()["late"].reports.lock().unwrap().record_loss(0.30, Instant::now());
            assert_eq!(
                host.quality_feedback(8000, 8000, true, limits_for(8000)).await.profiles[0].loss,
                0.0
            );
        }
        host.light_generation.store(2, Ordering::Release);
        let mut light = idr(400, 81);
        light.light_generation = Some(2);
        light.bitrate_kbps = 2000;
        host.send_video(VideoProfile::Light, light);
        viewers[3].1.recv().await.unwrap();
        let mut stale = idr(500, 81);
        stale.light_generation = Some(1);
        host.send_video(VideoProfile::Light, stale);
        let media = host.take_media();
        assert_eq!((media.bytes[1], media.accepted[1]), (41, 2000));
        let q = host.quality_feedback(8000, 8000, true, limits_for(10000)).await;
        assert_eq!(q.ceilings, [10000, 2000]);
        assert!(q.copies.iter().any(|c| c.api_bytes == [0, 41] && c.switches == 1));
        let q =
            host.feedback_for_routes(8000, 8000, true, &mixed, limits_for(8000), Instant::now());
        assert_eq!(
            crate::diagnostics::limits(32000, q.ceilings[0], q.profiles[0].relayed),
            (8000, "copies")
        );
        mixed.get_mut("a").unwrap().1 = false;
        mixed.get_mut("late").unwrap().1 = true;
        let q =
            host.feedback_for_routes(8000, 8000, true, &mixed, limits_for(8000), Instant::now());
        assert!(!q.profiles[0].relayed && q.profiles[1].relayed);
        host.quality_feedback(10000, 10000, true, limits_for(10000)).await;
        let mut resumed = idr(510, 85);
        resumed.light_generation = Some(2);
        resumed.bitrate_kbps = 2000;
        host.send_video(VideoProfile::Light, resumed);
        assert_eq!(viewers[3].1.recv().await.unwrap().payload.last(), Some(&85));
        let main = |ms, kbps| {
            let mut f = idr(ms, 82);
            f.bitrate_kbps = kbps;
            host.send_video(VideoProfile::Main, f);
        };
        main(550, 10000);
        let reservations = || {
            let peers = host.lock();
            ["a", "b", "c", "late"].map(|id| {
                let video = peers[id].video.as_ref().unwrap();
                (video.profile, video.reserved)
            })
        };
        use VideoProfile::{Light, Main};
        assert_eq!(reservations(), [(Main, 10000), (Main, 10000), (Main, 10000), (Light, 2000)]);
        let reserved =
            || host.lock().values().map(|p| p.video.as_ref().unwrap().reserved).sum::<u32>();
        assert_eq!(reserved(), 32000);
        report_recovery(&host, "late", 10000, Some(8000)).await;
        let q = host.quality_feedback(10000, 10000, true, limits_for(10000)).await;
        assert_eq!(q.ceilings, [8000, 2000]);
        assert!(q.wants_light);
        main(600, 10000);
        assert_eq!(reserved(), 32000);
        let mut delta = idr(620, 83);
        delta.keyframe = false;
        delta.data = vec![0, 0, 1, 0x41, 83];
        host.send_video(VideoProfile::Main, delta);
        assert_eq!(reserved(), 26000);
        let mut low = idr(640, 84);
        low.light_generation = Some(2);
        low.bitrate_kbps = 2000;
        host.send_video(VideoProfile::Light, low);
        assert_eq!(viewers[3].1.recv().await.unwrap().payload.last(), Some(&84));
        {
            let peers = host.lock();
            let v = peers["late"].video.as_ref().unwrap();
            assert_eq!(v.proof, 8000);
            assert!(v.loan_until.is_none());
        }
        main(660, 8000);
        assert_eq!(viewers[3].1.recv().await.unwrap().payload.last(), Some(&82));
        assert_eq!(reservations(), [(Main, 8000); 4]);
        assert_eq!(
            host.quality_feedback(8000, 8000, true, limits_for(8000)).await.profiles[0].viewers,
            4
        );
        host.close().await;
        for (pc, _) in viewers {
            pc.close().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[test]
#[ignore = "exige dois encoders H.264 de hardware locais; somente TestPattern"]
fn hardware_quality_switch_round_trip_1080p60() {
    let samples = capture_switch();
    assert_eq!(samples.len(), 3);
    for (profile, frame) in samples {
        if profile == VideoProfile::Main {
            let fmt = frame.encoder_format.unwrap();
            assert_eq!((fmt.width, fmt.height, fmt.fps), (1920, 1080, 60));
        }
    }
}

fn accepts_sample(caps: &ReceiverCaps, frame: &VideoFrame) -> bool {
    let fmt = frame.encoder_format.expect("IDR sem formato ativo");
    caps.accepts(h264::sps_triplet(&frame.data).unwrap(), fmt.width, fmt.height, fmt.fps)
}

fn capture_switch() -> Vec<(VideoProfile, VideoFrame)> {
    let mut samples = Vec::new();
    use crate::config::{MonitorCapture, Resolution};
    use crate::video::{
        pipeline::{LightControl, VideoPipeline, VideoSettings},
        sources::SourceId,
    };
    use VideoProfile::{Light, Main};

    // Uma fila comum preserva a ordem dos callbacks, sem ordenar pelos PTS.
    let (tx, frames) = std::sync::mpsc::channel();
    let main_tx = tx.clone();
    let light = Arc::new(LightControl::default());
    let pipeline = VideoPipeline::start_with_light(
        VideoSettings {
            resolution: Resolution::P1080,
            fps: 60,
            monitor_capture: MonitorCapture::Standard,
            stretch: false,
            force_software: false,
        },
        SourceId::TestPattern,
        None,
        8_000,
        8_000,
        move |frame| main_tx.send((Main, frame)).is_ok(),
        light.clone(),
        move |frame| tx.send((Light, frame)).is_ok(),
    )
    .unwrap();
    let status = pipeline.control.status();
    assert!(status.hardware, "{status:?}");
    eprintln!("Main: {}", status.encoder);
    let trace_start = Instant::now();
    let request = |profile| {
        eprintln!("{profile:?}: pedido de IDR em {:?}", trace_start.elapsed());
        let wanted = match profile {
            Main => &pipeline.control.keyframe_wanted,
            Light => &light.keyframe_wanted,
        };
        wanted.store(true, Ordering::Release);
    };
    let (queue, mut received) = mpsc::channel(1);
    let mut video = PeerVideo::new(queue);
    let mut last = None;
    for target in [Light, Main] {
        let mut sent = 0;
        let mut rejected = 0;
        let mut started = None;
        let warmup = Instant::now();
        loop {
            let (profile, input) = frames.recv_timeout(Duration::from_secs(1)).unwrap();
            let now = Instant::now();
            let frame = OutboundVideo {
                keyframe: input.keyframe && h264::can_start_track(&input.data),
                data: input.data.into(),
                time: input.time,
                epoch: 0,
                starts_main_trial: false,
                light_generation: input.light_generation,
                bitrate_kbps: input.bitrate_kbps,
            };
            assert!(!light.unavailable.load(Ordering::Acquire));
            assert!(frame_is_current(&frame, &light.generation));
            let route = video.route(profile, &frame, now);
            if route == VideoRoute::Switched
                || (samples.is_empty() && route == VideoRoute::Sent && frame.keyframe)
            {
                samples.push((
                    profile,
                    VideoFrame {
                        encoder_format: input.encoder_format,
                        data: frame.data.to_vec(),
                        time: frame.time,
                        keyframe: true,
                        light_generation: frame.light_generation,
                        bitrate_kbps: frame.bitrate_kbps,
                    },
                ));
            }
            if frame.keyframe {
                eprintln!("{profile:?}: IDR emitido em {:?}", frame.time);
            }
            if video.request_recovery(profile, now) {
                request(profile);
            }
            if route == VideoRoute::Recover && profile == target {
                rejected += 1;
                eprintln!("{target:?} IDR rejeitado: {:?}, último {last:?}", frame.time);
            }
            if matches!(route, VideoRoute::Sent | VideoRoute::Switched) {
                let queued = received.try_recv().unwrap();
                assert!(last.is_none_or(|pts| queued.time > pts));
                last = Some(queued.time);
                sent += 1;
            }
            if let Some(begin) = started {
                let elapsed = now.duration_since(begin);
                assert!(
                    elapsed < Duration::from_secs(5),
                    "{target:?} expirou em {elapsed:?}: {sent} enviados, {rejected} IDRs rejeitados"
                );
                if route == VideoRoute::Switched {
                    assert_eq!(video.profile, target);
                    assert!(frame.keyframe);
                    eprintln!(
                        "{target:?} em {elapsed:?}, PTS {last:?}, {sent} enviados, {rejected} rejeitados"
                    );
                    break;
                }
            } else if now.duration_since(warmup) >= Duration::from_secs(1) {
                assert!(sent > 0);
                eprintln!(
                    "{:?}: {sent} quadros em {:?}",
                    video.profile,
                    now.duration_since(warmup)
                );
                sent = 0;
                started = Some(now);
                video.pending = Some((target, now + Duration::from_secs(5)));
                if video.request_recovery(target, now) {
                    request(target);
                }
                light.bitrate_kbps.store(1_500, Ordering::Release);
            }
        }
    }
    samples
}

#[tokio::test]
#[ignore = "TestPattern, dois encoders locais e WebRTC sem STUN"]
async fn receiver_caps_late_hardware() {
    use VideoProfile::{Light, Main};
    let samples = tokio::task::spawn_blocking(capture_switch).await.unwrap();
    assert_eq!(samples.iter().map(|s| s.0).collect::<Vec<_>>(), [Main, Light, Main]);
    tokio::time::timeout(Duration::from_secs(30), async {
        let (tx, mut signals) = mpsc::unbounded_channel();
        let host = Host::new(
            Server::new("http://127.0.0.1:9").unwrap(),
            "local00".into(),
            String::new(),
            tx,
            Arc::default(),
        )
        .unwrap();
        host.ice.lock().await.put(Instant::now(), Vec::new());
        let (first, mut initial) = join_level(&host, &mut signals, "first", true).await;
        let mut warm = idr(0, 81);
        warm.data = samples[0].1.data.clone();
        warm.encoder_format = samples[0].1.encoder_format;
        host.send_video(Main, warm);
        initial.recv().await.unwrap();
        let (pc, mut stream) = join(&host, &mut signals, "late").await;
        let transport = pc.dtls_transport();
        let mut costs = Vec::new();
        for _ in 0..1000 {
            let start = Instant::now();
            let selected = transport.ice_transport().get_selected_candidate_pair().await;
            costs.push(start.elapsed());
            assert!(selected.is_some());
        }
        costs.sort_unstable();
        eprintln!(
            "consulta ICE loopback n=1000 mediana={:?} p99={:?} máx={:?}",
            costs[499], costs[989], costs[999]
        );
        let offer = pc.remote_description().await.unwrap();
        let answer = pc.local_description().await.unwrap();
        let pt = host.lock()["late"]
            .video
            .as_ref()
            .unwrap()
            .binding
            .lock()
            .unwrap()
            .codec
            .as_ref()
            .unwrap()
            .payload_type;
        let caps = ReceiverCaps::new(&offer.sdp, &answer.sdp, pt).unwrap();
        ReceiverCaps::describe(&offer.sdp, &answer.sdp, pt);
        ReceiverCaps::describe(
            &first.remote_description().await.unwrap().sdp,
            &first.local_description().await.unwrap().sdp,
            pt,
        );
        let mut healthy_pts = Vec::new();
        for (i, (profile, frame)) in samples.into_iter().enumerate() {
            if i != 0 {
                let mut peers = host.lock();
                let first = peers.get_mut("first").unwrap().video.as_mut().unwrap();
                // The normal plan grants this healthy viewer only Main. Our forced
                // round trip also needs a Light grant. Leave the late viewer on policy.
                if profile == Light {
                    first.grant[Light.index()] = limits_for(8_000).light_rate;
                }
                first.pending = Some((profile, Instant::now() + Duration::from_secs(5)));
            }
            if let Some(g) = frame.light_generation {
                host.light_generation.store(g, Ordering::Release)
            }
            let sps = h264::sps_triplet(&frame.data).unwrap();
            let fmt = frame.encoder_format.unwrap();
            let accepted = accepts_sample(&caps, &frame);
            assert!(accepted);
            let before = stream.count();
            host.send_video(profile, frame);
            let packet = tokio::time::timeout(Duration::from_secs(5), initial.recv())
                .await
                .unwrap_or_else(|_| panic!("first did not receive {profile:?}"))
                .unwrap();
            assert_eq!(packet.header.payload_type, pt);
            healthy_pts.push(packet.header.timestamp);
            // O receptor tardio aceita os dois formatos e continua em Main.
            if profile == Main {
                let packet = tokio::time::timeout(Duration::from_secs(5), stream.recv())
                    .await
                    .unwrap_or_else(|_| panic!("late did not receive {profile:?}"))
                    .unwrap();
                assert_eq!(packet.header.payload_type, pt);
            } else {
                assert!(
                    tokio::time::timeout(Duration::from_millis(150), stream.recv()).await.is_err()
                );
                assert_eq!(stream.count(), before);
                assert_eq!(host.lock()["late"].video.as_ref().unwrap().profile, Main);
            }
            eprintln!(
                "{profile:?} {}x{}p{} PT={pt} {caps:?} SPS={sps:02x?} compatível={accepted}",
                fmt.width, fmt.height, fmt.fps
            );
        }
        assert!(healthy_pts.windows(2).all(|w| w[1] > w[0]));
        host.close().await;
        first.close().await.unwrap();
        pc.close().await.unwrap();
    })
    .await
    .unwrap();
}

struct VideoPackets {
    audio: mpsc::UnboundedReceiver<(Packet, Instant)>,
    video_at: mpsc::UnboundedReceiver<Instant>,
    markers: mpsc::UnboundedReceiver<Packet>,
    total: Arc<AtomicU64>,
}
impl VideoPackets {
    async fn recv(&mut self) -> Option<Packet> {
        self.markers.recv().await
    }
    fn count(&self) -> u64 {
        self.total.load(Ordering::Acquire)
    }
}

// Em salas mistas, simular a recusa do SPS de teste em apenas um receptor.
// Uma resposta 3.1 sozinha já não implica essa limitação.
fn reject_main_sps(host: &Host, name: &str) {
    let mut peers = host.lock();
    let video = peers.get_mut(name).unwrap().video.as_mut().unwrap();
    assert!(video.sync_binding());
    video.router.rejected_sps = Some([66, 192, 42]);
}

async fn join(
    host: &Arc<Host>,
    signals: &mut mpsc::UnboundedReceiver<Value>,
    name: &str,
) -> (RTCPeerConnection, VideoPackets) {
    join_level(host, signals, name, false).await
}
async fn join_level(
    host: &Arc<Host>,
    signals: &mut mpsc::UnboundedReceiver<Value>,
    name: &str,
    high: bool,
) -> (RTCPeerConnection, VideoPackets) {
    join_with_ice(host, signals, name, high, true).await
}

async fn join_with_ice(
    host: &Arc<Host>,
    signals: &mut mpsc::UnboundedReceiver<Value>,
    name: &str,
    high: bool,
    trickle: bool,
) -> (RTCPeerConnection, VideoPackets) {
    let joined = connect_before_feedback(host, signals, name, high, trickle).await;
    host.quality_feedback(8000, 8000, true, limits_for(8000)).await;
    joined
}

async fn connect_before_feedback(
    host: &Arc<Host>,
    signals: &mut mpsc::UnboundedReceiver<Value>,
    name: &str,
    high: bool,
    trickle: bool,
) -> (RTCPeerConnection, VideoPackets) {
    connect_with_channels(host, signals, name, high, trickle, |_| {}).await
}

async fn connect_with_channels(
    host: &Arc<Host>,
    signals: &mut mpsc::UnboundedReceiver<Value>,
    name: &str,
    high: bool,
    trickle: bool,
    setup: impl FnOnce(&RTCPeerConnection),
) -> (RTCPeerConnection, VideoPackets) {
    connect_receiver(host, signals, name, high, trickle, setup, |_| String::new()).await
}

async fn connect_receiver(
    host: &Arc<Host>,
    signals: &mut mpsc::UnboundedReceiver<Value>,
    name: &str,
    high: bool,
    trickle: bool,
    setup: impl FnOnce(&RTCPeerConnection),
    reject_sections: fn(&mut RTCSessionDescription) -> String,
) -> (RTCPeerConnection, VideoPackets) {
    let mut media = MediaEngine::default();
    media.register_default_codecs().unwrap();
    let mut builder = APIBuilder::new().with_media_engine(media);
    if host.fhd_viewer.is_some() || host.adaptive_delivery {
        builder = builder.with_setting_engine(browser_test::local_settings());
    }
    let api = builder.build();
    let pc = api.new_peer_connection(RTCConfiguration::default()).await.unwrap();
    let (packets, stream) = mpsc::unbounded_channel();
    let (at, video_at) = mpsc::unbounded_channel();
    let (sound, audio) = mpsc::unbounded_channel();
    let total = Arc::new(AtomicU64::default());
    let count = total.clone();
    pc.on_track(Box::new(move |track, _, _| {
        let count = count.clone();
        let packets = packets.clone();
        let sound = sound.clone();
        let at = at.clone();
        Box::pin(async move {
            if track.kind() == RTPCodecType::Video {
                tokio::spawn(async move {
                    while let Ok((packet, _)) = track.read_rtp().await {
                        count.fetch_add(1, Ordering::Release);
                        if packet.header.marker {
                            let _ = at.send(Instant::now());
                        }
                        if packet.header.marker && packets.send(packet).is_err() {
                            break;
                        }
                    }
                });
            } else {
                tokio::spawn(async move {
                    while let Ok((packet, _)) = track.read_rtp().await {
                        if sound.send((packet, Instant::now())).is_err() {
                            break;
                        }
                    }
                });
            }
        })
    }));
    let (own, mut candidates) = mpsc::unbounded_channel();
    pc.on_ice_candidate(Box::new(move |candidate| {
        if let Some(candidate) = candidate {
            let _ = own.send(candidate.to_json().unwrap());
        }
        Box::pin(async {})
    }));

    // Permite ao receptor reter o anúncio ICE sem atrasar a conexão.
    setup(&pc);
    let before = host.connected();
    host.offer_to(name.to_owned());
    let mut early = Vec::new();
    let mut tick = tokio::time::interval(Duration::from_millis(25));
    while host.connected() <= before || pc.connection_state() != RTCPeerConnectionState::Connected {
        tokio::select! {
            Some(data) = signals.recv() => {
                if data["to"] != name {
                    continue;
                }
                let data = &data["data"];
                if let Some(sdp) = data.get("sdp") {
                    let mut offer = serde_json::from_value(sdp.clone()).unwrap();
                    let rejected = reject_sections(&mut offer);
                    pc.set_remote_description(offer).await.unwrap();
                    if trickle && !host.t7 {
                        for candidate in early.drain(..) {
                            pc.add_ice_candidate(candidate).await.unwrap();
                        }
                    }
                    if high{
                        for t in pc.get_transceivers().await{
                            if t.kind()==RTPCodecType::Video{
                                let capability=h264_capability_for(OfferCase::Level42.fmtp());
                                t.set_codec_preferences(vec![RTCRtpCodecParameters{capability,payload_type:VIDEO_PAYLOAD_TYPE,..Default::default()}]).await.unwrap();
                            }
                        }
                    }
                    let answer = pc.create_answer(None).await.unwrap();
                    if high{assert!(answer.sdp.contains("profile-level-id=42e02a"));}
                    let mut answer = if trickle {
                        if host.t7 {
                            assert!(!answer.sdp.contains("a=candidate:"));
                        }
                        pc.set_local_description(answer.clone()).await.unwrap();
                        answer
                    } else {
                        // Entregar os candidatos do receptor antes das sondagens ICE:
                        // um par remoto Prflx não comprova a rota direta exigida no teste.
                        let mut gathered = pc.gathering_complete_promise().await;
                        pc.set_local_description(answer).await.unwrap();
                        gathered.recv().await;
                        pc.local_description().await.unwrap()
                    };
                    answer.sdp.push_str(&rejected);
                    host.handle_signal(name, json!({"sdp": answer})).await;
                    for candidate in early.drain(..) {
                        pc.add_ice_candidate(candidate).await.unwrap();
                    }
                } else if let Some(candidate) = data.get("candidate") {
                    let candidate = serde_json::from_value(candidate.clone()).unwrap();
                    if pc.remote_description().await.is_some() {
                        pc.add_ice_candidate(candidate).await.unwrap();
                    } else {
                        early.push(candidate);
                    }
                }
            }
            Some(candidate) = candidates.recv(), if trickle && !host.t7 => host.handle_signal(name, json!({"candidate": candidate})).await,
            _ = tick.tick() => {}
        }
    }
    (pc, VideoPackets { markers: stream, total, audio, video_at })
}

use webrtc::interceptor::{self as ic, stream_info::StreamInfo};
#[derive(Default)]
pub(super) struct Gate {
    pub(super) clock: Mutex<Option<Instant>>,
    pub(super) video_clock: AtomicBool,
    pub(super) data_hold: AtomicBool,
    pub(super) data_pre_hold: AtomicBool,
    pub(super) data_entered: tokio::sync::Notify,
    pub(super) data_release: tokio::sync::Notify,
    pub(super) data_buffer: AtomicU32,
    marker_only: AtomicBool,
    video: AtomicBool,
    fail: AtomicBool,
    pub(super) probe: std::sync::OnceLock<Arc<super::browser_test::PacketProbe>>,
    bound: AtomicBool,
    armed: AtomicBool,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    retiring: tokio::sync::Notify,
    hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}
// Somente no teste multithread: manter a antiga escrita em Drop durante
// duas reconexões, sem depender da ordem em que Tokio atende abort().
struct Retirement<'a>(&'a Gate);
impl Drop for Retirement<'_> {
    fn drop(&mut self) {
        if let Some(rx) = self.0.hold.lock().unwrap().take() {
            self.0.retiring.notify_one();
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }
}
struct Intercept(Arc<Gate>);
pub(super) fn install(mut registry: Registry) -> (Registry, Arc<Gate>) {
    let gate = Arc::<Gate>::default();
    registry.add(Box::new(Intercept(gate.clone())));
    (registry, gate)
}
impl ic::InterceptorBuilder for Intercept {
    fn build(
        &self,
        _: &str,
    ) -> std::result::Result<Arc<dyn ic::Interceptor + Send + Sync>, ic::Error> {
        Ok(Arc::new(Intercept(self.0.clone())))
    }
}
type Writer = Arc<dyn ic::RTPWriter + Send + Sync>;
type Reader = Arc<dyn ic::RTPReader + Send + Sync>;
type ControlIn = Arc<dyn ic::RTCPReader + Send + Sync>;
type ControlOut = Arc<dyn ic::RTCPWriter + Send + Sync>;
#[async_trait::async_trait]
impl ic::Interceptor for Intercept {
    async fn bind_local_stream(&self, info: &StreamInfo, w: Writer) -> Writer {
        if (info.payload_type != 111) == self.0.video.load(Ordering::Acquire)
            && !self.0.bound.swap(true, Ordering::SeqCst)
        {
            Arc::new(Block(self.0.clone(), w))
        } else if info.payload_type != 111
            && let Some(probe) = self.0.probe.get()
        {
            Arc::new(Observe(probe.clone(), w))
        } else {
            w
        }
    }
    async fn bind_remote_stream(&self, _: &StreamInfo, r: Reader) -> Reader {
        r
    }
    async fn bind_rtcp_reader(&self, r: ControlIn) -> ControlIn {
        r
    }
    async fn bind_rtcp_writer(&self, w: ControlOut) -> ControlOut {
        w
    }
    async fn unbind_local_stream(&self, _: &StreamInfo) {}
    async fn unbind_remote_stream(&self, _: &StreamInfo) {}
    async fn close(&self) -> std::result::Result<(), ic::Error> {
        Ok(())
    }
}
struct Observe(Arc<super::browser_test::PacketProbe>, Writer);
#[async_trait::async_trait]
impl ic::RTPWriter for Observe {
    async fn write(&self, p: &Packet, a: &ic::Attributes) -> std::result::Result<usize, ic::Error> {
        let result = self.1.write(p, a).await?;
        self.0.record(p.header.payload_type);
        if p.header.marker && result > 0 {
            let _ = VIDEO_STAMP.try_with(|slot| slot.set(Some(p.header.timestamp)));
        }
        Ok(result)
    }
}
// Somente a bancada de duas páginas habilita a correlação via pipe local.
// O escopo acompanha esta escrita através de await, sem compartilhar o
// timestamp com outra conexão ou com retransmissões em tarefas separadas.
tokio::task_local! {
    static VIDEO_STAMP: std::cell::Cell<Option<u32>>;
}

async fn capture_stamp(write: impl Future<Output = bool>) -> (bool, Option<u32>) {
    VIDEO_STAMP
        .scope(std::cell::Cell::new(None), async {
            (write.await, VIDEO_STAMP.with(std::cell::Cell::get))
        })
        .await
}

#[derive(Default)]
pub(super) enum VideoAnchor {
    #[default]
    Pending,
    Anchored(u32),
    Invalid,
}

impl VideoAnchor {
    fn sample(&mut self, generation: u64, time: Duration, timestamp: u32) -> Option<Value> {
        // Mesmo truncamento do VideoClock. Uma nova origem na mesma
        // conexão invalida o mapeamento anterior em vez de emendar as séries.
        let origin = timestamp.wrapping_sub((time.as_micros() * 9 / 100) as u32);
        match *self {
            Self::Pending => {
                *self = Self::Anchored(origin);
                Some(
                    json!({"videoClock":{"generation":generation, "rtpTimestamp":timestamp, "ptsUs":time.as_micros()}}),
                )
            }
            Self::Anchored(previous) if origin != previous => {
                *self = Self::Invalid;
                Some(json!({"videoClock":{"generation":generation}}))
            }
            _ => None,
        }
    }

    pub(super) async fn observe(
        &mut self,
        host: &Host,
        generation: u64,
        time: Duration,
        write: impl Future<Output = bool>,
    ) -> bool {
        if !host.gate.video_clock.load(Ordering::Acquire) || matches!(self, Self::Invalid) {
            return write.await;
        }
        let (sent, stamp) = capture_stamp(write).await;
        if sent
            && let Some(timestamp) = stamp
            && let Some(anchor) = self.sample(generation, time, timestamp)
        {
            let _ = host.outgoing.send(anchor);
        }
        sent
    }
}

#[test]
fn fhd_edge_video_anchor_matches_wrapped_marks_and_rejects_a_clock_change() {
    let mut clock = VideoAnchor::default();
    let first = Duration::from_secs(1);
    let ts = u32::MAX - 2047;
    assert_eq!(
        clock.sample(2, first, ts),
        Some(json!({"videoClock":{"generation":2,"ptsUs":1000000,"rtpTimestamp":ts}}))
    );
    assert!(clock.sample(2, Duration::from_micros(1_033_334), ts.wrapping_add(3000)).is_none());
    assert!(clock.sample(2, Duration::from_secs(3), ts.wrapping_add(180000)).is_none());
    assert_eq!(
        clock.sample(2, Duration::from_secs(4), 7),
        Some(json!({"videoClock":{"generation":2}}))
    );
    assert!(clock.sample(2, Duration::from_secs(5), 13).is_none());
}

#[tokio::test]
async fn fhd_edge_video_anchor_observes_only_markers_in_the_current_write() {
    use ic::RTPWriter;
    let writer = Observe(
        Default::default(),
        Arc::new(ic::RTPWriterFn(Box::new(|_, _| Box::pin(async { Ok(1) })))),
    );
    let sample = |timestamp, marker| {
        let writer = &writer;
        capture_stamp(async move {
            let packet = Packet {
                header: webrtc::rtp::header::Header { timestamp, marker, ..Default::default() },
                ..Default::default()
            };
            writer.write(&packet, &ic::Attributes::default()).await.unwrap();
            tokio::task::yield_now().await;
            true
        })
    };
    let (a, b, partial) = tokio::join!(sample(0, true), sample(91, true), sample(13, false));
    assert_eq!(a, (true, Some(0)));
    assert_eq!(b, (true, Some(91)));
    assert_eq!(partial, (true, None));
}

struct Block(Arc<Gate>, Writer);
#[async_trait::async_trait]
impl ic::RTPWriter for Block {
    async fn write(&self, p: &Packet, a: &ic::Attributes) -> std::result::Result<usize, ic::Error> {
        if (p.header.marker || !self.0.marker_only.load(Ordering::Acquire))
            && self.0.armed.swap(false, Ordering::SeqCst)
        {
            let _retirement = Retirement(&self.0);
            self.0.entered.notify_one();
            self.0.release.notified().await;
        }
        // A trilha tenta todos os pacotes da amostra mesmo após o primeiro erro.
        if self.0.fail.load(Ordering::Acquire) {
            if p.header.marker {
                self.0.fail.store(false, Ordering::Release);
            }
            return Err(ic::Error::ErrIoEOF);
        }
        self.1.write(p, a).await
    }
}

fn limits_for(configured: u32) -> PolicyLimits {
    PolicyLimits { configured, common: 32000, light_rate: 2000, min_main_for_fps: 2000 }
}

// Uma cópia de uma geração removida ainda ocupa a saída, sem Peer nem
// concessão ativa. Restam 32 Mbps físicos para o cenário de pressão.
fn hold_retiring_copy(host: &Host) -> impl FnOnce() + '_ {
    host.data_kbps.fetch_add(18000, Ordering::Relaxed);
    move || {
        assert!(host.data_kbps.fetch_sub(18000, Ordering::Relaxed) >= 18000);
    }
}

// Nos controles de promoção só os IDRs de transição vão à fila RTP.
// Simular também a carga da fonte entre eles, junto com os relatórios.
fn offer_light_window(host: &Host, at: Instant) {
    let generation = host.light_generation.load(Ordering::Acquire);
    host.light_offer.lock().unwrap().record(generation, at, 187_500);
}

fn cycle(
    host: &Host,
    cap: u32,
    routes: &HashMap<String, (u64, bool)>,
    now: Instant,
) -> QualityFeedback {
    host.feedback_for_routes(cap, cap, true, routes, limits_for(cap), now)
}

#[tokio::test]
async fn priority_room_no_grant_before_feedback_or_below_floor() {
    let (host, mut signals) = priority_host().await;
    let (pc, mut packets) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
    let routes = host.selected_routes().await;
    for ms in [10, 20] {
        host.send_video(VideoProfile::Main, main_idr(ms, 8000));
        {
            let peers = host.lock();
            let v = peers["a"].video.as_ref().unwrap();
            assert!(v.router.streams[0].is_some());
            assert_eq!(v.last_queued, None);
            assert_eq!(host.charged_kbps(&peers), 0);
        }
        let q = host.feedback_for_routes(
            8000,
            8000,
            true,
            &routes,
            PolicyLimits { common: 1199, ..limits_for(8000) },
            Instant::now(),
        );
        assert_eq!(q.ceilings, [0, 0]);
        assert!(!q.wants_light);
    }
    cycle(&host, 8000, &routes, Instant::now());
    host.send_video(VideoProfile::Main, main_idr(30, 8000));
    tokio::time::timeout(Duration::from_secs(2), packets.recv()).await.unwrap().unwrap();
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn priority_room_probe_cancels_on_encoder_failure() {
    use VideoProfile::{Light, Main};
    let (host, mut signals) = priority_host().await;
    let a = join_level(&host, &mut signals, "a", true).await;
    let b = join_level(&host, &mut signals, "b", true).await;
    host.send_video(Main, main_idr(0, 8000));
    let c = join_level(&host, &mut signals, "c", true).await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    cycle(&host, 20000, &routes, t);
    host.send_video(Main, main_idr(100, 16000));
    let mut f = idr(110, 85);
    f.bitrate_kbps = 1500;
    f.light_generation = Some(0);
    host.send_video(Light, f);
    assert_eq!(cycle(&host, 20000, &routes, t).ceilings, [15250, 1500]);
    let q = host.feedback_for_routes(
        16000,
        16000,
        false,
        &routes,
        limits_for(20000),
        t + Duration::from_secs(1),
    );
    assert_eq!(q.ceilings[0], 16000);
    assert!(!q.wants_light);
    assert_eq!(host.probe.lock().unwrap().owner(), None);
    let retry = host.feedback_for_routes(
        16000,
        16000,
        false,
        &routes,
        limits_for(20000),
        t + Duration::from_secs(61),
    );
    assert!(retry.light_demand && !retry.wants_light);
    assert_eq!(retry.ceilings[0], 16000);
    host.close().await;
    for (pc, _) in [a, b, c] {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_room_busy_probe_revalidates_idr() {
    busy_probe(ProofCase::BeforeQueue).await;
}

#[tokio::test]
async fn priority_room_busy_probe_promotes_on_reduced_idr() {
    busy_probe(ProofCase::Success).await;
}

#[tokio::test]
async fn priority_diagnostics_paused_bindings() {
    let (mut host, mut signals) = priority_host().await;
    Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
    let (pc, mut rx) = join_level(&host, &mut signals, "a", true).await;
    let routes = host.selected_routes().await;
    let (sender, audio) = {
        let peers = host.lock();
        (peers["a"].pc.clone().unwrap(), peers["a"].audio_track.clone().unwrap())
    };
    let send = async |ms| {
        host.send_video(VideoProfile::Main, main_idr(ms, 8000));
        assert!(host.send_audio(vec![0xf8, 0xff, 41], FRAME_DURATION).await);
    };
    send(10).await;
    tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(2), rx.audio.recv()).await.unwrap().unwrap();
    let q = cycle(&host, 8000, &routes, Instant::now());
    assert_eq!((q.copies[0].audio_packets, q.copies[0].api_frame_kbps), (1, [8000, 0]));
    pause_bindings(&sender, &pc).await;
    assert!(audio.rtp.all_binding_paused().await);
    send(30).await;
    assert!(tokio::time::timeout(Duration::from_millis(200), rx.recv()).await.is_err());
    assert!(rx.audio.try_recv().is_err());
    let q = cycle(&host, 8000, &routes, Instant::now());
    let c = &q.copies[0];
    assert_eq!((c.audio_packets, c.api_frame_kbps, c.api_bytes), (0, [0, 0], [0, 0]));
    host.close().await;
    pc.close().await.unwrap();
}

async fn pause_bindings(sender: &RTCPeerConnection, pc: &RTCPeerConnection) {
    for t in sender.get_transceivers().await {
        t.set_direction(RTCRtpTransceiverDirection::Inactive).await;
    }
    let offer = sender.create_offer(None).await.unwrap();
    sender.set_local_description(offer.clone()).await.unwrap();
    pc.set_remote_description(offer).await.unwrap();
    let answer = pc.create_answer(None).await.unwrap();
    pc.set_local_description(answer.clone()).await.unwrap();
    sender.set_remote_description(answer).await.unwrap();
}

#[tokio::test]
async fn priority_diagnostics_turn_without_spare() {
    let (mut host, mut signals) = priority_host().await;
    Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
    let a = join_level(&host, &mut signals, "a", true).await;
    let b = join_level(&host, &mut signals, "b", true).await;
    let mut routes = host.selected_routes().await;
    routes.get_mut("b").unwrap().1 = true;
    let q = host.feedback_for_routes(
        8000,
        8000,
        true,
        &routes,
        // Nem com o principal no piso caberia uma cópia leve.
        PolicyLimits { common: 2699, ..limits_for(8000) },
        Instant::now(),
    );
    let c = copy_for(&q, routes["b"].0);
    assert!(c.paused);
    assert_eq!((c.main_block, c.probe_block), (Some("budget"), Some("route")));
    host.close().await;
    for (pc, _) in [a, b] {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_diagnostics_late_sample() {
    busy_probe(ProofCase::LateSample).await;
}

#[tokio::test]
async fn priority_end_to_end() {
    busy_probe(ProofCase::Measured).await;
    busy_probe(ProofCase::Cancelled).await;
    busy_probe(ProofCase::Paused).await;
    busy_probe(ProofCase::LateCycle).await;
}

fn copy_for(q: &QualityFeedback, generation: u64) -> &crate::diagnostics::CopyWindow {
    q.copies.iter().find(|c| c.generation == generation).unwrap()
}

#[tokio::test]
async fn priority_diagnostics_binding_and_audio() {
    let (mut host, mut signals) = priority_host().await;
    Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
    let (pc, mut rx) = join(&host, &mut signals, "low").await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    host.send_video(VideoProfile::Main, invalid_main_idr(10, 15000));
    let q = cycle(&host, 15000, &routes, t);
    assert!(q.wants_light);
    host.lock()["low"].video.as_ref().unwrap().binding.lock().unwrap().caps = None;
    for marker in [41, 42] {
        assert!(host.send_audio(vec![0xf8, 0xff, marker], FRAME_DURATION).await);
        let (packet, _) =
            tokio::time::timeout(Duration::from_secs(2), rx.audio.recv()).await.unwrap().unwrap();
        assert_eq!(packet.payload[2], marker);
    }
    let blocked = cycle(&host, 15000, &routes, t + Duration::from_secs(1));
    assert_eq!(blocked.copies.len(), 1, "falta diagnóstico da geração sem vínculo de vídeo");
    assert_eq!(q.copies[0].main_block, Some("capacity"));
    assert_eq!(q.copies[0].reason, "wait_idr");
    let c = &blocked.copies[0];
    assert!(c.paused);
    assert_eq!((c.reason, c.audio_packets, c.reserved_kbps), ("capacity", 2, 0));
    host.close().await;
    pc.close().await.unwrap();
}

#[derive(Clone, Copy, PartialEq)]
enum ProofCase {
    Paused,
    LateSample,
    Measured,
    Cancelled,
    SecondLoan,
    EarlyResume,
    BeforeQueue,
    Success,
    Loss,
    Generation,
    Deadline(Boundary, i32),
    LateQueue,
    LateCycle,
    Delta,
}

#[tokio::test]
async fn priority_review_second_loan_same_generation() {
    busy_probe(ProofCase::SecondLoan).await;
}

#[tokio::test]
async fn priority_review_resume_before_cooldown() {
    busy_probe(ProofCase::EarlyResume).await;
}

#[derive(Clone, Copy, PartialEq)]
enum Boundary {
    Loan,
    Switch,
    Evidence,
}

#[tokio::test]
async fn priority_review_loan_writer() {
    for offset in [1_000_000_000, 0, -1] {
        busy_probe(ProofCase::Deadline(Boundary::Loan, offset)).await;
    }
}
#[tokio::test]
async fn priority_review_loan_enqueue() {
    busy_probe(ProofCase::LateQueue).await;
}
#[tokio::test]
async fn priority_review_loan_cycle() {
    busy_probe(ProofCase::LateCycle).await;
}
#[tokio::test]
async fn priority_review_rejected_delta() {
    busy_probe(ProofCase::Delta).await;
}

#[tokio::test]
async fn priority_review_writer_loss() {
    busy_probe(ProofCase::Loss).await;
}
#[tokio::test]
async fn priority_review_writer_generation() {
    busy_probe(ProofCase::Generation).await;
}
#[tokio::test]
async fn priority_review_writer_expired() {
    for boundary in [Boundary::Evidence, Boundary::Switch] {
        for offset in [-1, 0, 1] {
            busy_probe(ProofCase::Deadline(boundary, offset)).await;
        }
    }
}

async fn busy_probe(case: ProofCase) {
    use VideoProfile::{Light, Main};
    let (mut host, mut signals) = priority_host().await;
    let measured = matches!(
        case,
        ProofCase::Measured | ProofCase::Cancelled | ProofCase::Paused | ProofCase::LateCycle
    );
    if measured || case == ProofCase::LateSample {
        Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
    }
    // A revalidação do IDR roda na regra real, com a vaga leve reservada. Só os casos do
    // empréstimo a desligam: com ela, ele só é alcançável com formatos desconhecidos ou
    // com reservas de dados.
    let loan = !matches!(
        case,
        ProofCase::BeforeQueue
            | ProofCase::Success
            | ProofCase::Loss
            | ProofCase::Generation
            | ProofCase::Delta
            | ProofCase::Deadline(Boundary::Evidence | Boundary::Switch, _)
    );
    host.probe.lock().unwrap().no_reserve = loan;
    let shared = if loan { 16000 } else { 15250 };
    let mut a = join_level(&host, &mut signals, "a", true).await;
    let mut b = join_level(&host, &mut signals, "b", true).await;
    host.send_video(Main, main_idr(0, 8000));
    let receive = async |rx: &mut VideoPackets| {
        tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap()
    };
    receive(&mut a.1).await;
    receive(&mut b.1).await;
    let gate = &host.gate;
    gate.video.store(true, Ordering::Release);
    gate.bound.store(false, Ordering::Release);
    gate.marker_only.store(true, Ordering::Release);
    let mut c = join_level(&host, &mut signals, "c", true).await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    let set_time = |now| *gate.clock.lock().unwrap() = Some(now);
    set_time(t);
    let feedback = |s| cycle(&host, 20000, &routes, at(s));
    let generation = host.lock()["c"].generation;
    assert_eq!(feedback(0).ceilings[0], shared);
    host.send_video(Main, main_idr(100, shared));
    receive(&mut a.1).await;
    receive(&mut b.1).await;
    assert_eq!(host.lock()["c"].video.as_ref().unwrap().reserved, 0);
    host.keyframes[1].store(false, Ordering::Release);
    assert!(feedback(1).wants_light);
    assert!(host.keyframes[1].load(Ordering::Acquire));
    let light = |ms| {
        let mut f = idr(ms, 85);
        f.bitrate_kbps = 1500;
        f.light_generation = Some(0);
        host.send_video(Light, f);
    };
    if loan {
        light(110);
        let mut source = crate::session::DropMeter::default();
        source.publish(&host, 50, 5, 0);
        let saturated = feedback(1);
        assert_eq!(saturated.profiles[0].sender_drops, 0.1);
        assert_eq!(saturated.ceilings[0], 16000);
        assert_eq!(host.probe.lock().unwrap().owner(), None);
        if measured {
            let mut relay = routes.clone();
            relay.get_mut("c").unwrap().1 = true;
            assert_eq!(copy_for(&cycle(&host, 20000, &relay, at(1)), generation).reason, "route");
            assert_eq!(copy_for(&saturated, generation).main_block, Some("pressure"));
            assert_eq!(copy_for(&saturated, generation).probe_block, Some("pressure"));
        }
        let cut = feedback(2);
        assert_eq!(cut.ceilings, [15250, 1500]);
        if measured {
            let copy = copy_for(&cut, generation);
            assert_eq!((copy.main_block, copy.probe_block), (Some("proof"), None));
            assert_eq!((copy.loan_kbps, copy.reserved_kbps, copy.reason), (1500, 0, "budget"));
            assert_eq!(cut.copies.iter().map(|c| c.reserved_kbps).sum::<u32>(), 32000);
        }
        light(120);
        assert_eq!(host.lock()["c"].video.as_ref().unwrap().reserved, 0);
        host.send_video(Main, main_idr(130, 15250));
        receive(&mut a.1).await;
        receive(&mut b.1).await;
        let admitted = feedback(3);
        assert_eq!(admitted.ceilings, [15250, 1500]);
        if measured {
            let copy = copy_for(&admitted, generation);
            assert_eq!(
                (copy.reason, copy.reserved_kbps, copy.api_frame_kbps),
                ("wait_idr", 1500, [0, 0])
            );
        }
    } else {
        assert_eq!(feedback(3).ceilings, [15250, 1500]);
    }
    set_time(at(3));
    light(140);
    receive(&mut c.1).await;
    if matches!(case, ProofCase::Cancelled | ProofCase::Paused) {
        let probing = feedback(3);
        assert_eq!(copy_for(&probing, generation).api_frame_kbps, [0, 1500]);
        assert_eq!(probing.copies.iter().map(|c| c.reserved_kbps).sum::<u32>(), 32000);
        set_time(at(4));
        let cancelled =
            host.feedback_for_routes(15250, 15250, false, &routes, limits_for(20000), at(4));
        assert_eq!(cancelled.ceilings[0], 16000);
        let copy = copy_for(&cancelled, generation);
        assert_eq!((copy.probe, copy.loan_kbps, copy.reserved_kbps), ("cancelled", 0, 0));
        assert_eq!(copy.reason, "encoder");
        assert!(copy.paused);
        for c in cancelled.copies.iter().filter(|c| c.generation != generation) {
            assert_eq!(
                (c.awaiting_api_rate, c.api_rate_return_ms, c.reserved_kbps),
                (true, None, 16000)
            );
        }
        if case == ProofCase::Paused {
            let sender = host.lock()["a"].pc.clone().unwrap();
            pause_bindings(&sender, &a.0).await;
            set_time(at(4) + Duration::from_millis(500));
            host.send_video(Main, main_idr(145, 16000));
            receive(&mut b.1).await;
            assert!(tokio::time::timeout(Duration::from_millis(200), a.1.recv()).await.is_err());
            let paused = cycle(&host, 20000, &routes, at(4) + Duration::from_millis(500));
            let sample = copy_for(&paused, routes["a"].0);
            assert_eq!(
                (sample.awaiting_api_rate, sample.api_rate_return_ms, sample.api_frame_kbps),
                (true, None, [0, 0])
            );
            assert_eq!(copy_for(&paused, routes["b"].0).api_rate_return_ms, Some(500));
        } else {
            set_time(at(5));
            host.send_video(Main, main_idr(150, 15500));
            receive(&mut a.1).await;
            receive(&mut b.1).await;
            let ramp = feedback(5);
            for c in ramp.copies.iter().filter(|c| c.generation != generation) {
                assert_eq!((c.awaiting_api_rate, c.api_frame_kbps[0]), (true, 15500));
            }
            set_time(at(6));
            host.send_video(Main, main_idr(160, 16000));
            receive(&mut a.1).await;
            receive(&mut b.1).await;
            let restored = feedback(7);
            for c in restored.copies.iter().filter(|c| c.generation != generation) {
                assert_eq!((c.api_rate_return_ms, c.api_frame_kbps[0]), (Some(2000), 16000));
            }
        }
        host.close().await;
        for (pc, _) in [a, b, c] {
            pc.close().await.unwrap();
        }
        return;
    }
    if matches!(case, ProofCase::SecondLoan | ProofCase::EarlyResume) {
        // Tempos relativos à primeira redução de teto.
        let start = at(2);
        let tick = |s: u64, cap, loss: bool, remb: bool| {
            let now = start + Duration::from_secs(s);
            set_time(now);
            let reports = host.lock()["c"].reports.clone();
            if loss {
                offer_light_window(&host, now);
                reports.lock().unwrap().record_loss(0., now);
            }
            if remb {
                reports.lock().unwrap().estimate_at(10666, now);
            }
            cycle(&host, cap, &routes, now).ceilings[0]
        };
        let generation = host.lock()["c"].generation;
        assert_eq!(host.probe.lock().unwrap().owner(), Some(generation));
        for s in 6..=19 {
            assert_eq!(tick(s, 20000, true, s >= 17), 15250);
        }
        assert_eq!(tick(20, 20000, false, false), 16000);
        assert_eq!(host.probe.lock().unwrap().owner(), None);
        assert!(host.lock()["c"].video.as_ref().unwrap().paused);
        host.send_video(Main, main_idr(150, 16000));
        receive(&mut a.1).await;
        receive(&mut b.1).await;
        let second = case == ProofCase::SecondLoan;
        let (resume, cap, rate) = if second {
            set_time(at(62) - Duration::from_nanos(1));
            assert_eq!(
                cycle(&host, 20000, &routes, at(62) - Duration::from_nanos(1)).ceilings[0],
                16000
            );
            assert_eq!(host.probe.lock().unwrap().owner(), None);
            (60, 20000, 15250)
        } else {
            (30, 15000, 15000)
        };
        assert_eq!(tick(resume, cap, false, false), rate);
        assert_eq!(host.probe.lock().unwrap().owner(), second.then_some(generation));
        host.send_video(Main, main_idr(160, rate));
        receive(&mut a.1).await;
        receive(&mut b.1).await;
        // Só há saldo para comprometer Light após confirmar a redução Main.
        assert_eq!(tick(resume + 1, cap, false, false), rate);
        assert!(!host.lock()["c"].video.as_ref().unwrap().paused);
        light(170);
        assert_eq!(receive(&mut c.1).await.payload.last(), Some(&85));
        let promote = if second { 77 } else { 50 };
        for s in resume + 2..=promote {
            let i = s - resume - 1;
            let ceiling = tick(s, cap, true, if second { i >= 14 } else { i >= 12 });
            assert_eq!(ceiling, if s == promote { 10666 } else { rate }, "t={s}");
            if i == 14 || i == 15 {
                let peers = host.lock();
                let v = peers["c"].video.as_ref().unwrap();
                let now = start + Duration::from_secs(s);
                assert_eq!(v.evidence.stable(now), i == 15);
                assert!(!v.evidence.qualified(now, 10666));
                assert!(v.pending.is_none());
            }
        }
        host.send_video(Main, main_idr(180, 10666));
        assert_eq!(receive(&mut c.1).await.payload.last(), Some(&81));
        assert_eq!(host.lock()["c"].generation, generation);
        assert_eq!(host.probe.lock().unwrap().owner(), None);
        assert!(host.lock().values().all(|p| {
            let v = p.video.as_ref().unwrap();
            v.profile == Main && v.charged_kbps() == 10666
        }));
        host.close().await;
        for (pc, _) in [a, b, c] {
            pc.close().await.unwrap();
        }
        return;
    }
    let early = matches!(case, ProofCase::Deadline(Boundary::Evidence | Boundary::Switch, _));
    let qualified = if early { at(12) } else { at(21) };
    let evidence = matches!(case, ProofCase::Deadline(Boundary::Evidence, _));
    let mut write = qualified;
    for s in 4..=18 {
        let now = qualified - Duration::from_millis((18 - s) * if early { 500 } else { 1000 });
        offer_light_window(&host, now);
        let reports = host.lock()["c"].reports.clone();
        reports.lock().unwrap().record_loss(0.0, now);
        if (if evidence { 13..=15 } else { 16..=18 }).contains(&s) {
            reports.lock().unwrap().estimate_at(10666, now);
        }
        assert_eq!(
            cycle(&host, 20000, &routes, now).ceilings[0],
            if s < 18 { 15250 } else { 10666 }
        );
    }
    set_time(qualified);
    let delta = |ms, rate| {
        let mut f = main_idr(ms, rate);
        f.keyframe = false;
        f.data = vec![0, 0, 1, 0x41, 87];
        host.send_video(Main, f);
    };
    host.send_video(Main, main_idr(150, 15250));
    assert_eq!(host.lock()["c"].video.as_ref().unwrap().profile, Light);
    if matches!(case, ProofCase::LateQueue | ProofCase::LateCycle) {
        assert_eq!(
            cycle(&host, 20000, &routes, at(22) - Duration::from_nanos(1)).ceilings[0],
            10666
        );
        write = at(22);
        set_time(write);
        if case == ProofCase::LateCycle {
            let expired = feedback(22);
            assert_eq!(expired.ceilings[0], 16000);
            let copy = copy_for(&expired, generation);
            assert_eq!((copy.probe, copy.loan_left_ms, copy.reserved_kbps), ("expired", None, 0));
        }
    } else if case == ProofCase::BeforeQueue {
        write = qualified + Duration::from_millis(1);
        set_time(write);
        host.lock()["c"].reports.lock().unwrap().estimate_at(1000, write);
    } else {
        gate.armed.store(true, Ordering::Release);
        light(155);
        tokio::time::timeout(Duration::from_secs(2), gate.entered.notified()).await.unwrap();
    }
    host.send_video(Main, main_idr(160, 10666));
    let mut success = matches!(case, ProofCase::Success | ProofCase::Delta | ProofCase::Measured);
    if !matches!(case, ProofCase::BeforeQueue | ProofCase::LateQueue | ProofCase::LateCycle) {
        {
            let peers = host.lock();
            let v = peers["c"].video.as_ref().unwrap();
            assert_eq!(v.last_queued, Some(Duration::from_millis(160)));
            assert_eq!(v.in_flight, 1500);
            assert_eq!((v.profile, v.reserved, v.committed), (Light, 1500, 10666));
            assert_eq!(host.charged_kbps(&peers), 31998);
        }
        match case {
            ProofCase::Measured => {
                for marker in [41, 42] {
                    assert!(host.send_audio(vec![0xf8, 0xff, marker], FRAME_DURATION).await);
                    let (p, _) = tokio::time::timeout(Duration::from_secs(2), c.1.audio.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(p.payload[2], marker);
                }
                let queued = feedback(21);
                assert_eq!(queued.charged_kbps, 31998);
                let copy = copy_for(&queued, generation);
                assert_eq!((copy.profile, copy.reason, copy.probe), (1, "queued_idr", "qualified"));
                assert_eq!((copy.audio_packets, copy.api_bytes[0], copy.switches), (2, 0, 0));
                assert_eq!((copy.loan_kbps, copy.loan_left_ms), (0, Some(1000)));
                assert_eq!(queued.copies.iter().map(|c| c.reserved_kbps).sum::<u32>(), 31998);
            }
            ProofCase::Loss | ProofCase::LateSample => {
                write = qualified + Duration::from_millis(1);
                set_time(write);
                host.lock()["c"].reports.lock().unwrap().record_loss(0.30, write)
            }
            ProofCase::Generation => {
                host.light_generation.fetch_add(1, Ordering::AcqRel);
            }
            ProofCase::Deadline(boundary, offset) => {
                let end = match boundary {
                    Boundary::Loan => {
                        assert_eq!(
                            cycle(&host, 20000, &routes, at(21) + Duration::from_millis(500))
                                .ceilings[0],
                            10666
                        );
                        at(22)
                    }
                    Boundary::Switch => {
                        offer_light_window(&host, at(14));
                        let reports = host.lock()["c"].reports.clone();
                        let mut r = reports.lock().unwrap();
                        r.record_loss(0., at(14));
                        r.estimate_at(10666, at(14));
                        drop(r);
                        assert_eq!(feedback(14).ceilings[0], 10666);
                        at(17)
                    }
                    Boundary::Evidence => at(16) - Duration::from_millis(500),
                };
                let distance = Duration::from_nanos(offset.unsigned_abs().into());
                write = if offset < 0 { end - distance } else { end + distance };
                set_time(write);
                success = offset < 0 || (evidence && offset == 0);
            }
            ProofCase::Delta => {
                delta(170, 11000);
                host.keyframes[0].store(false, Ordering::Release);
            }
            _ => {}
        }
        gate.release.notify_one();
        assert_eq!(receive(&mut c.1).await.payload.last(), Some(&85));
    }
    if !success {
        assert!(tokio::time::timeout(Duration::from_millis(200), c.1.recv()).await.is_err());
        assert_eq!(host.lock()["c"].video.as_ref().unwrap().profile, Light);
        if case == ProofCase::LateSample {
            assert!(host.lock()["c"].video.as_ref().unwrap().loan_until.is_none());
            write = at(23);
            set_time(write);
        }
        let denied = cycle(&host, 20000, &routes, write);
        assert_eq!(denied.ceilings[0], shared);
        if case == ProofCase::LateSample {
            assert_eq!(copy_for(&denied, generation).probe, "cancelled");
            assert_eq!(copy_for(&feedback(24), generation).probe, "none");
        }
        // Sem empréstimo, a promoção negada não tira a vaga leve.
        let kept = if loan { 0 } else { 1500 };
        assert_eq!(host.lock()["c"].video.as_ref().unwrap().charged_kbps(), kept);
    } else {
        receive(&mut c.1).await;
        if case == ProofCase::Delta {
            assert!(host.keyframes[0].load(Ordering::Acquire));
            assert!(host.lock()["c"].video.as_ref().unwrap().needs_keyframe);
            delta(180, 10666);
            host.send_video(Main, main_idr(190, 10666));
            assert_eq!(receive(&mut c.1).await.payload.last(), Some(&81));
            delta(200, 10666);
            assert_eq!(receive(&mut c.1).await.payload.last(), Some(&87));
        }
        let promoted = cycle(&host, 20000, &routes, write);
        assert_eq!(promoted.ceilings[0], 10666);
        if measured {
            let copy = copy_for(&promoted, generation);
            assert_eq!((copy.probe, copy.api_frame_kbps[0], copy.switches), ("promoted", 10666, 1));
            assert!(copy.api_bytes[0] > 0);
            assert!(
                promoted.copies.iter().all(|c| c.reserved_kbps == 10666 && !c.awaiting_api_rate)
            );
        }
        assert!(host.lock().values().all(|p| {
            let v = p.video.as_ref().unwrap();
            v.profile == Main && v.reserved == 10666
        }));
    }
    host.close().await;
    for (pc, _) in [a, b, c] {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_review_single_signal() {
    for kind in 0..3 {
        let (host, mut signals) = priority_host().await;
        let a = join_level(&host, &mut signals, "a", true).await;
        let b = join_level(&host, &mut signals, "b", true).await;
        let routes = host.selected_routes().await;
        host.send_video(VideoProfile::Main, main_idr(0, 8000));
        let t = Instant::now();
        cycle(&host, 20000, &routes, t);
        host.send_video(VideoProfile::Main, main_idr(20, 16000));
        // Perda ou fila cheia precisam de quatro ciclos em 13 s; o REMB nunca basta.
        let threshold = 4;
        for i in 1..=threshold {
            let at = t + Duration::from_secs(i);
            match kind {
                0 => host.lock()["b"].reports.lock().unwrap().record_loss(0.12, at),
                1 => host.lock()["b"].reports.lock().unwrap().estimate_at(3000, at),
                _ => {
                    host.lock().get_mut("b").unwrap().video.as_mut().unwrap().full_in_window = true
                }
            }
            let q = host.feedback_for_routes(16000, 16000, true, &routes, limits_for(20000), at);
            assert_eq!(q.profiles[0].loss, 0.0);
            assert_eq!(q.profiles[0].sender_drops, 0.0);
            let stays_main = i < threshold || kind == 1;
            assert_eq!(q.ceilings[0], if stays_main { 16000 } else { 20000 });
            if stays_main {
                let peers = host.lock();
                let v = peers["b"].video.as_ref().unwrap();
                assert_eq!((v.reserved, v.pending, v.paused), (16000, None, false));
            }
        }
        host.close().await;
        for (pc, _) in [a, b] {
            pc.close().await.unwrap();
        }
    }
}

#[tokio::test]
async fn priority_review_pressure_active_only() {
    for relay in [false, true] {
        let (host, mut signals) = priority_host().await;
        let mut a = join_level(&host, &mut signals, "a", true).await;
        let mut b = join_level(&host, &mut signals, "b", true).await;
        let mut routes = host.selected_routes().await;
        let t = Instant::now();
        cycle(&host, 8000, &routes, t);
        host.send_video(VideoProfile::Main, main_idr(0, 8000));
        a.1.recv().await.unwrap();
        b.1.recv().await.unwrap();
        for (_, r) in routes.values_mut() {
            *r = relay;
        }
        let c = connect_before_feedback(&host, &mut signals, "c", true, false).await;
        routes.insert("c".into(), (host.lock()["c"].generation, false));
        for id in ["a", "b"] {
            let mut peers = host.lock();
            let v = peers.get_mut(id).unwrap().video.as_mut().unwrap();
            v.selected = Some(relay);
            assert_eq!(v.reserved, 8000);
            v.full_in_window = true;
            peers[id].reports.lock().unwrap().record_loss(0.3, t);
        }
        let q = cycle(&host, 8000, &routes, t);
        assert_eq!((q.profiles[0].loss, q.profiles[0].sender_drops), (0.3, 0.025));
        assert_eq!(host.lock()["c"].video.as_ref().unwrap().reserved, 0);
        host.close().await;
        for (pc, _) in [a, b, c] {
            pc.close().await.unwrap();
        }
    }
}

#[tokio::test]
async fn priority_review_expired_promotion() {
    for via_route in [false, true] {
        let (host, mut signals) = priority_host().await;
        let (pc, mut rx) = join_level(&host, &mut signals, "a", true).await;
        let routes = host.selected_routes().await;
        host.send_video(VideoProfile::Main, main_idr(0, 8000));
        rx.recv().await.unwrap();
        for _ in 0..4 {
            host.lock()["a"].reports.lock().unwrap().record_loss(0.3, Instant::now());
            cycle(&host, 8000, &routes, Instant::now());
        }
        let mut f = idr(20, 85);
        f.light_generation = Some(0);
        f.bitrate_kbps = 1500;
        host.send_video(VideoProfile::Light, f);
        rx.recv().await.unwrap();
        report_recovery(&host, "a", 8000, None).await;
        let t = host.lock()["a"].video.as_ref().unwrap().pending.unwrap().1;
        if via_route {
            let mut peers = host.lock();
            let v = peers.get_mut("a").unwrap().video.as_mut().unwrap();
            let delta = OutboundVideo {
                data: Bytes::new(),
                time: Duration::from_millis(40),
                keyframe: false,
                epoch: 0,
                starts_main_trial: false,
                light_generation: None,
                bitrate_kbps: 8000,
            };
            assert_eq!(v.route(VideoProfile::Main, &delta, t), VideoRoute::Ignored);
        }
        cycle(&host, 8000, &routes, t);
        for i in 1..=30 {
            let at = t + Duration::from_secs(i);
            offer_light_window(&host, at);
            host.lock()["a"].reports.lock().unwrap().record_loss(0.0, at);
            cycle(&host, 8000, &routes, at);
            assert_eq!(
                host.lock()["a"].video.as_ref().unwrap().pending.is_some(),
                i == 30,
                "via_route={via_route} i={i}"
            );
        }
        host.close().await;
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_cumulative_discovery() {
    use VideoProfile::Main;
    for (direct, high) in [(true, false), (false, false), (true, true)] {
        let (host, mut signals) = priority_host().await;
        let mut viewers = Vec::new();
        for name in ["a", "b", "c", "d", "e"] {
            viewers.push(join_level(&host, &mut signals, name, true).await);
        }
        let mut routes = host.selected_routes().await;
        let t = Instant::now();
        assert_eq!(cycle(&host, 6400, &routes, t).ceilings, [6400, 0]);
        host.send_video(Main, main_idr(10, 6400));
        for (_, rx) in &mut viewers {
            next_marker(rx).await;
        }
        // TURN simulado na decisão e na fila; o escritor local vê ICE direto.
        for (name, (_, relay)) in &mut routes {
            *relay = true;
            let mut peers = host.lock();
            let v = peers.get_mut(name).unwrap().video.as_mut().unwrap();
            v.selected = Some(true);
            v.protected = false;
            assert_eq!(v.reserved, 6400);
        }
        assert_eq!(cycle(&host, 20000, &routes, t).ceilings, [6400, 0]);
        let new = connect_before_feedback(&host, &mut signals, "new", high, true).await;
        if !high {
            reject_main_sps(&host, "new");
        }
        routes.insert("new".into(), (host.lock()["new"].generation, !direct));
        host.keyframes[0].store(false, Ordering::Release);
        let q = cycle(&host, 20000, &routes, t);
        assert_eq!(q.ceilings, [6400, 0]);
        assert!(host.keyframes[0].load(Ordering::Acquire));
        assert_eq!(q.audience.len(), 5);
        assert_eq!(host.charged_kbps(&host.lock()), 32000);
        host.send_video(Main, main_idr(20, 6400));
        assert_eq!(host.lock()["new"].video.as_ref().unwrap().last_queued, None);
        let q = cycle(&host, 20000, &routes, t);
        if high {
            assert_eq!(q.ceilings, [20000, 2000]);
            host.send_video(Main, main_idr(30, 20000));
            assert_eq!(host.lock()["new"].video.as_ref().unwrap().reserved, 20000);
        } else {
            // A vaga leve já está reservada antes de o formato dela ser conhecido.
            assert_eq!(q.ceilings, [6100, 1500]);
            assert!(q.wants_light);
            let mut f = idr(30, 85);
            f.light_generation = Some(0);
            f.bitrate_kbps = 1500;
            host.send_video(VideoProfile::Light, f);
            assert_eq!(cycle(&host, 20000, &routes, t).ceilings, [6100, 1500]);
        }
        host.close().await;
        for (pc, _) in viewers.into_iter().chain([new]) {
            pc.close().await.unwrap();
        }
    }
}

async fn next_marker(rx: &mut VideoPackets) -> u8 {
    let packet = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    *packet.payload.last().unwrap()
}

#[tokio::test]
async fn priority_turn_loss_discovers_light_without_spare() {
    use VideoProfile::{Light, Main};
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    for name in ["a", "b", "c", "d", "e"] {
        viewers.push(join_with_ice(&host, &mut signals, name, true, false).await);
    }
    let mut routes = host.selected_routes().await;
    let generation = routes["e"].0;
    let t = Instant::now();
    assert_eq!(cycle(&host, 6400, &routes, t).ceilings, [6400, 0]);
    host.send_video(Main, main_idr(10, 6400));
    for (_, rx) in &mut viewers {
        assert_eq!(next_marker(rx).await, 81);
    }
    for (_, relay) in routes.values_mut() {
        *relay = true;
    }
    // Simular TURN na decisão e na fila. Restaurar o par ICE local antes
    // de ceder ao escritor para não simular uma troca de rota em pleno IDR.
    let relay = |enabled| {
        for peer in host.lock().values_mut() {
            let v = peer.video.as_mut().unwrap();
            v.selected = Some(enabled);
            v.protected = false;
        }
    };
    relay(true);
    let at = |s| t + Duration::from_secs(s);
    let tick = |s| {
        *host.gate.clock.lock().unwrap() = Some(at(s));
        let q = cycle(&host, 20000, &routes, at(s));
        assert_eq!(host.probe.lock().unwrap().owner(), None);
        let peers = host.lock();
        assert!(host.charged_kbps(&peers) <= 32000);
        assert!(peers.values().all(|p| p.video.as_ref().unwrap().charged_kbps() <= 8000));
        q
    };
    // A primeira das quatro janelas com perda que derrubam o principal.
    host.lock()["e"].reports.lock().unwrap().record_loss(0.3, at(0));
    assert_eq!(tick(0).ceilings, [6400, 0]);
    for s in 1..=3 {
        host.lock()["e"].reports.lock().unwrap().record_loss(0.3, at(s));
        host.keyframes[1].store(false, Ordering::Release);
        let q = tick(s);
        assert_eq!(q.profiles[0].loss, 0.0);
        if s < 3 {
            assert_eq!(q.ceilings, [6400, 0]);
            assert_eq!(q.audience.len(), 5);
            continue;
        }
        // A vaga leve é reservada já na queda, com o formato dela ainda desconhecido.
        assert_eq!(q.ceilings, [7625, 1500]);
        assert_eq!(q.audience.len(), 4);
        let peers = host.lock();
        let v = peers["e"].video.as_ref().unwrap();
        assert!(!v.paused && v.prefer_light && v.supports(Main));
        assert_eq!((v.pending.map(|p| p.0), v.charged_kbps()), (Some(Light), 1500));
        assert!(v.router.streams[1].is_none());
        assert!(q.light_demand, "TURN em queda por perda precisa descobrir Light sem sobra");
        assert!(q.wants_light && host.keyframes[1].load(Ordering::Acquire));
    }
    // Sem novos relatórios. A pressão da fonte não tira a vaga já reservada.
    host.source_pressure.lock().unwrap()[0] = 0.1;
    let pressure = tick(4);
    assert_eq!(pressure.profiles[0].sender_drops, 0.1);
    assert!(pressure.light_demand && pressure.wants_light);
    assert_eq!(pressure.ceilings, [7625, 1500]);
    host.send_video(Main, main_idr(20, 7625));
    let light = |ms, marker| {
        let mut f = idr(ms, marker);
        f.light_generation = Some(0);
        f.bitrate_kbps = 1500;
        host.send_video(Light, f);
    };
    // O primeiro IDR leve ensina o formato e já ocupa a vaga.
    light(30, 86);
    let resumed = tick(5);
    assert_eq!(resumed.ceilings, [7625, 1500]);
    assert_eq!(resumed.audience.len(), 5);
    {
        let peers = host.lock();
        assert_eq!(peers["e"].generation, generation);
        assert_eq!(host.charged_kbps(&peers), 32000);
        for (id, peer) in peers.iter() {
            let v = peer.video.as_ref().unwrap();
            let expected = if id == "e" { (Light, 1500) } else { (Main, 7625) };
            assert_eq!((v.profile, v.reserved), expected);
        }
    }
    relay(false);
    for (_, rx) in &mut viewers[..4] {
        assert_eq!(next_marker(rx).await, 81);
    }
    assert_eq!(next_marker(&mut viewers[4].1).await, 86);
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_cumulative_main_retry() {
    for sustained in [false, true] {
        let (host, mut signals) = priority_host().await;
        let (pc, mut rx) = join_level(&host, &mut signals, "a", true).await;
        let routes = host.selected_routes().await;
        let t = Instant::now();
        let tick = |s, loss: Option<f32>| {
            let now = t + Duration::from_secs(s);
            *host.gate.clock.lock().unwrap() = Some(now);
            if let Some(loss) = loss {
                host.lock()["a"].reports.lock().unwrap().record_loss(loss, now);
            }
            host.feedback_for_routes(8000, 8000, false, &routes, limits_for(8000), now);
            host.lock()["a"].video.as_ref().unwrap().paused
        };
        host.send_video(VideoProfile::Main, main_idr(0, 8000));
        next_marker(&mut rx).await;
        for (start, delay) in [(1, 5), (24, if sustained { 5 } else { 10 })] {
            for s in start..start + 3 {
                assert!(!tick(s, Some(0.3)));
            }
            assert!(tick(start + 3, Some(0.3)));
            assert!(tick(start + 2 + delay, None));
            assert!(!tick(start + 3 + delay, None), "sustained={sustained}, t={start}");
            // A pausa não conta como tempo no principal.
            assert_eq!(
                host.lock()["a"].video.as_ref().unwrap().main_since,
                Some(t + Duration::from_secs(start + 3 + delay))
            );
            host.send_video(VideoProfile::Main, main_idr(start * 100, 8000));
            assert_eq!(next_marker(&mut rx).await, 81);
            if start == 1 {
                // Quinze janelas sem perda; a primeira coincide com o fim da espera.
                for s in 9..=23 {
                    assert!(!tick(s, sustained.then_some(0.)));
                }
                assert!(
                    !host.lock()["a"]
                        .video
                        .as_ref()
                        .unwrap()
                        .evidence
                        .can_promote(t + Duration::from_secs(23))
                );
            }
        }
        host.close().await;
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_cumulative_cancel_before_idr() {
    cumulative_promotion(false, false).await;
}

#[tokio::test]
async fn priority_cumulative_cancel_queued() {
    cumulative_promotion(true, false).await;
}

#[tokio::test]
async fn priority_cumulative_partial_loan() {
    cumulative_promotion(true, true).await;
}

async fn cumulative_promotion(queued: bool, partial: bool) {
    use VideoProfile::{Light, Main};
    let (mut host, mut signals) = priority_host().await;
    Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
    let mut a = join_level(&host, &mut signals, "a", true).await;
    let mut b = join_level(&host, &mut signals, "b", true).await;
    let mut lows = Vec::new();
    // Só o empréstimo parcial desliga a reserva: com ela, ele só é alcançável com
    // formatos desconhecidos ou com reservas de dados.
    host.probe.lock().unwrap().no_reserve = partial;
    if partial {
        for name in ["d", "e"] {
            lows.push(join(&host, &mut signals, name).await);
            reject_main_sps(&host, name);
        }
    }
    let (cap, rate) = if partial { (14125, 1750) } else { (15000, 2000) };
    let gate = &host.gate;
    let light = |ms| {
        let mut f = idr(ms, 85);
        f.bitrate_kbps = rate;
        f.light_generation = Some(0);
        host.send_video(Light, f);
    };
    host.send_video(Main, main_idr(0, 8000));
    next_marker(&mut a.1).await;
    next_marker(&mut b.1).await;
    let initial = if partial { 13500 } else { cap };
    cycle(&host, initial, &host.selected_routes().await, Instant::now());
    host.send_video(Main, main_idr(10, initial));
    next_marker(&mut a.1).await;
    next_marker(&mut b.1).await;
    if partial {
        light(20);
        for (_, rx) in &mut lows {
            assert_eq!(next_marker(rx).await, 85);
        }
    }
    gate.video.store(true, Ordering::Release);
    gate.bound.store(false, Ordering::Release);
    gate.marker_only.store(true, Ordering::Release);
    let mut c = connect_before_feedback(&host, &mut signals, "c", true, true).await;
    let routes = host.selected_routes().await;
    let gen_c = routes["c"].0;
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    let reports = host.lock()["c"].reports.clone();
    let tick = |s| {
        *gate.clock.lock().unwrap() = Some(at(s));
        host.feedback_for_routes(
            cap,
            cap,
            true,
            &routes,
            PolicyLimits { light_rate: rate, ..limits_for(cap) },
            at(s),
        )
    };
    if partial {
        // Três pisos caberiam, mas o terceiro SPS ainda é desconhecido.
        host.keyframes[1].store(false, Ordering::Release);
        let q = cycle(&host, 13500, &routes, t);
        assert_eq!(q.ceilings, [13500, 2000]);
        assert_eq!(copy_for(&q, gen_c).reserved_kbps, 0);
        assert!(host.keyframes[1].load(Ordering::Acquire));
        assert_eq!(q.audience.len(), 4);
        assert_eq!(tick(0).ceilings, [14125, 1875]);
    }
    host.send_video(Main, main_idr(30, cap));
    next_marker(&mut a.1).await;
    next_marker(&mut b.1).await;
    light(40);
    for (_, rx) in &mut lows {
        next_marker(rx).await;
    }
    if partial {
        assert_eq!(host.charged_kbps(&host.lock()), 31750);
        let cut = tick(0);
        assert_eq!(cut.ceilings, [13375, 1750]);
        let copy = copy_for(&cut, gen_c);
        assert_eq!((copy.loan_kbps, copy.reserved_kbps), (1500, 0));
        light(50);
        assert_eq!(host.lock()["c"].video.as_ref().unwrap().last_queued, None);
        host.send_video(Main, main_idr(60, 13375));
        next_marker(&mut a.1).await;
        next_marker(&mut b.1).await;
        let admitted = tick(1);
        assert_eq!(admitted.charged_kbps, 32000);
        for name in ["d", "e", "c"] {
            assert_eq!(copy_for(&admitted, routes[name].0).reserved_kbps, 1750);
        }
    } else {
        assert_eq!(tick(1).ceilings, [15000, 2000]);
    }
    light(70);
    assert_eq!(next_marker(&mut c.1).await, 85);
    if partial {
        host.remove("e");
        let normal = tick(2);
        assert_eq!(normal.ceilings, [14125, 1875]);
        assert_eq!(normal.charged_kbps, 32000);
        assert_eq!(host.probe.lock().unwrap().owner(), None);
        assert_eq!(copy_for(&normal, gen_c).loan_left_ms, None);
    }
    let healthy = |s| {
        offer_light_window(&host, at(s));
        let mut r = reports.lock().unwrap();
        r.record_loss(0., at(s));
        r.estimate_at(10666, at(s));
    };
    for s in 3..=17 {
        healthy(s);
        assert_eq!(tick(s).ceilings[0], if s == 17 { 10666 } else { cap });
    }
    if queued {
        gate.armed.store(true, Ordering::Release);
        light(80);
        tokio::time::timeout(Duration::from_secs(2), gate.entered.notified()).await.unwrap();
        host.send_video(Main, main_idr(90, 10666));
        let peers = host.lock();
        let v = peers["c"].video.as_ref().unwrap();
        assert!(v.queued_promotion.is_some());
        assert_eq!((v.in_flight, v.committed, host.charged_kbps(&peers)), (rate, 10666, 31998));
    }
    reports.lock().unwrap().estimate_at(9000, at(18));
    *gate.clock.lock().unwrap() = Some(at(18));
    if !partial {
        assert_eq!(tick(18).ceilings, [cap, rate]);
    }
    if queued {
        gate.release.notify_one();
        assert_eq!(next_marker(&mut c.1).await, 85);
        assert!(tokio::time::timeout(Duration::from_millis(150), c.1.recv()).await.is_err());
    }
    assert_eq!(tick(18).ceilings[0], cap);
    light(100);
    assert_eq!(next_marker(&mut c.1).await, 85);
    let mut first_stable = None;
    for s in 19..=48 {
        healthy(s);
        let q = tick(s);
        assert_eq!(q.ceilings[0], if s == 48 { 10666 } else { cap }, "t={s}");
        let peers = host.lock();
        let v = peers["c"].video.as_ref().unwrap();
        assert_eq!(v.profile, Light);
        if v.evidence.stable(at(s)) {
            first_stable.get_or_insert(s);
        }
        assert_eq!(v.pending.is_some(), s == 48);
    }
    assert_eq!(first_stable, Some(33));
    host.send_video(Main, main_idr(110, 10666));
    assert_eq!(next_marker(&mut c.1).await, 81);
    assert_eq!(host.charged_kbps(&host.lock()), 31998);
    host.close().await;
    for (pc, _) in lows.into_iter().chain([a, b, c]) {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_room_turn_and_direct() {
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    for name in ["a", "b", "c", "d", "e"] {
        viewers.push(join_level(&host, &mut signals, name, true).await);
    }
    let mut routes = host.selected_routes().await;
    for (_, relay) in routes.values_mut() {
        *relay = true;
    }
    let now = Instant::now();
    assert_eq!(cycle(&host, 20000, &routes, now).ceilings[0], 6400);
    host.send_video(VideoProfile::Main, main_idr(10, 6400));
    assert!(host.lock().values().all(|p| p.video.as_ref().unwrap().reserved == 6400));
    routes.get_mut("a").unwrap().1 = false;
    let q = cycle(&host, 20000, &routes, now);
    assert_eq!(q.ceilings, [20000, 2000]);
    assert!(!q.profiles[0].relayed);
    host.send_video(VideoProfile::Main, main_idr(20, 20000));
    assert_eq!(host.lock()["a"].video.as_ref().unwrap().reserved, 20000);
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_controller_isolates_without_light_and_keeps_common_pressure() {
    let (host, mut signals) = priority_host().await;
    let a = join_level(&host, &mut signals, "a", true).await;
    let b = join_level(&host, &mut signals, "b", true).await;
    let routes = host.selected_routes().await;
    let now = Instant::now();
    cycle(&host, 15000, &routes, now);
    host.send_video(VideoProfile::Main, main_idr(0, 15000));
    for s in 1..=4 {
        let at = now + Duration::from_secs(s);
        host.lock()["b"].reports.lock().unwrap().record_loss(0.3, at);
        let q = host.feedback_for_routes(15000, 15000, false, &routes, limits_for(15000), at);
        assert_eq!(q.profiles[0].loss, 0.0);
        assert_eq!(q.ceilings[0], 15000);
        assert!(!q.wants_light);
    }
    assert!(host.lock()["b"].video.as_ref().unwrap().paused);
    let at = now + Duration::from_secs(5);
    host.lock()["a"].reports.lock().unwrap().record_loss(0.3, at);
    let q = host.feedback_for_routes(15000, 15000, false, &routes, limits_for(15000), at);
    assert_eq!(q.profiles[0].loss, 0.3);
    host.close().await;
    a.0.close().await.unwrap();
    b.0.close().await.unwrap();
}

#[tokio::test]
async fn priority_controller_isolates_a_direct_loss_behind_a_clean_relay() {
    // Live de 19/12: o celular (direto) perdia pacotes e cortava o encoder
    // compartilhado, enquanto o amigo pelo relay estava limpo.
    let (host, mut signals) = priority_host().await;
    let mut a = join_level(&host, &mut signals, "a", true).await;
    let mut b = join_level(&host, &mut signals, "b", true).await;
    let mut routes = host.selected_routes().await;
    let now = Instant::now();
    let at = |s| now + Duration::from_secs(s);
    cycle(&host, 11_000, &routes, now);
    host.send_video(VideoProfile::Main, main_idr(0, 11_000));
    assert_eq!(next_marker(&mut a.1).await, 81);
    assert_eq!(next_marker(&mut b.1).await, 81);
    // b passa a assistir pelo relay depois de receber o principal.
    routes.get_mut("b").unwrap().1 = true;
    host.lock().get_mut("b").unwrap().video.as_mut().unwrap().selected = Some(true);
    for s in 1..=2 {
        host.lock()["a"].reports.lock().unwrap().record_loss(0.3, at(s));
        host.lock()["b"].reports.lock().unwrap().record_loss(0.0, at(s));
        let q = cycle(&host, 11_000, &routes, at(s));
        assert_eq!(q.profiles[0].loss, 0.0, "s={s}: a perda só do direto não corta o encoder");
        assert!(!q.profiles[0].hold_increase);
        let peers = host.lock();
        for id in ["a", "b"] {
            assert_eq!(peers[id].video.as_ref().unwrap().profile, VideoProfile::Main, "{id}");
        }
    }
    // Um relay sem relatório há mais de 5 s não prova nada: a perda volta a cortar.
    host.lock()["a"].reports.lock().unwrap().record_loss(0.3, at(9));
    assert_eq!(cycle(&host, 11_000, &routes, at(9)).profiles[0].loss, 0.3);
    // Quando os dois perdem juntos, o problema é de quem transmite: corta.
    host.lock()["a"].reports.lock().unwrap().record_loss(0.3, at(20));
    host.lock()["b"].reports.lock().unwrap().record_loss(0.3, at(20));
    let q = cycle(&host, 11_000, &routes, at(20));
    assert_eq!(q.profiles[0].loss, 0.3);
    host.close().await;
    a.0.close().await.unwrap();
    b.0.close().await.unwrap();
}

#[tokio::test]
async fn queue_full_with_loss_shared_by_another_viewer_keeps_main() {
    // Live naebm37fha, 447–448 s: um pico do encoder encheu a fila do celular
    // (direto) e o amigo pelo relay perdeu 64% no mesmo segundo. A perda de uma
    // tentativa de 1080p é só de quem tenta e não conta como simultânea.
    for (b_loss, b_trial, demoted) in [(0.64, false, false), (0.0, false, true), (0.64, true, true)]
    {
        let (host, mut signals) = priority_host().await;
        let mut a = join_level(&host, &mut signals, "a", true).await;
        let mut b = join_level(&host, &mut signals, "b", true).await;
        let mut routes = host.selected_routes().await;
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        cycle(&host, 11_000, &routes, now);
        host.send_video(VideoProfile::Main, main_idr(0, 11_000));
        assert_eq!(next_marker(&mut a.1).await, 81);
        assert_eq!(next_marker(&mut b.1).await, 81);
        routes.get_mut("b").unwrap().1 = true;
        host.lock().get_mut("b").unwrap().video.as_mut().unwrap().selected = Some(true);
        host.lock()["a"].reports.lock().unwrap().record_loss(0.109, at(1));
        host.lock()["b"].reports.lock().unwrap().record_loss(b_loss, at(1));
        if b_trial {
            host.lock().get_mut("b").unwrap().video.as_mut().unwrap().main_trial_until =
                Some(at(30));
        }
        for s in 1..=2 {
            host.lock().get_mut("a").unwrap().video.as_mut().unwrap().full_in_window = true;
            let q = cycle(&host, 11_000, &routes, at(s));
            let peers = host.lock();
            let v = peers["a"].video.as_ref().unwrap();
            let case = format!("b_loss={b_loss} b_trial={b_trial} s={s}");
            assert_eq!(v.prefer_light, demoted && s == 2, "{case}");
            assert_eq!(q.wants_light, demoted && s == 2, "{case}");
        }
        host.close().await;
        a.0.close().await.unwrap();
        b.0.close().await.unwrap();
    }
}

#[tokio::test]
async fn loss_from_our_own_send_burst_keeps_main() {
    // Live de 22/12: quase toda perda chegou no segundo em que o encoder passou de
    // 13 Mbps com teto de 11. A mesma perda com o envio normal continua rebaixando.
    for burst in [true, false] {
        let (host, mut signals) = priority_host().await;
        let mut a = join_level(&host, &mut signals, "a", true).await;
        let routes = host.selected_routes().await;
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        cycle(&host, 11_000, &routes, now);
        host.send_video(VideoProfile::Main, main_idr(0, 11_000));
        assert_eq!(next_marker(&mut a.1).await, 81);
        assert_eq!(host.main_offer.lock().unwrap().0.len(), 1, "o envio alimenta a medida");
        for s in 1..=4 {
            let megabits = if burst { 20 } else { 10 };
            host.main_offer.lock().unwrap().record(at(s), megabits * 125_000);
            host.lock()["a"].reports.lock().unwrap().record_loss(0.6, at(s));
            let q = cycle(&host, 11_000, &routes, at(s));
            let demoted = !burst && s == 4;
            assert_eq!(q.wants_light, demoted, "pico={burst} s={s}");
            let peers = host.lock();
            assert_eq!(peers["a"].video.as_ref().unwrap().prefer_light, demoted);
        }
        host.close().await;
        a.0.close().await.unwrap();
    }
}

#[tokio::test]
async fn priority_controller_route_change() {
    use crate::bitrate::{Controller, FrameRate};
    let (host, mut signals) = priority_host().await;
    let a = join_level(&host, &mut signals, "a", true).await;
    let b = join_level(&host, &mut signals, "b", true).await;
    let mut routes = host.selected_routes().await;
    let generation = routes["b"].0;
    let now = Instant::now();
    cycle(&host, 15000, &routes, now);
    host.send_video(VideoProfile::Main, main_idr(10, 15000));
    let mut control = Controller::new(15000);
    let mut actual = Controller::new(15000);
    let mut rates = [FrameRate::default(), FrameRate::default()];
    for (step, route) in [None, Some(true), Some(false)].into_iter().enumerate() {
        routes.remove("b");
        if let Some(relay) = route {
            routes.insert("b".into(), (generation, relay));
        }
        for i in 0..25 {
            let q = cycle(&host, 15000, &routes, now + Duration::from_secs(step as u64 * 25 + i));
            assert_eq!(q.ceilings[0], 15000);
            actual.set_upload_ceiling(q.ceilings[0]);
            let x = actual.update(q.profiles[0]);
            let y = control.update(Default::default());
            assert_eq!(
                (x, rates[0].limit(x, 1920, 1080, 60)),
                (y, rates[1].limit(y, 1920, 1080, 60))
            );
            if route != Some(false) {
                assert!(host.lock()["b"].video.as_ref().unwrap().charged_kbps() <= 8000);
            }
        }
    }
    host.close().await;
    a.0.close().await.unwrap();
    b.0.close().await.unwrap();
}

#[tokio::test]
async fn direct_new_viewer_starts_and_stays_on_main_with_low_remb() {
    use VideoProfile::{Light, Main};
    const CAP: u32 = 11_000;
    let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(CAP) };
    for mixed in [false, true] {
        let (host, mut signals) = priority_host().await;
        let mut viewers = Vec::new();
        for name in ["a", "b", "c"] {
            viewers.push(connect_before_feedback(&host, &mut signals, name, false, false).await);
        }
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let routes = host.selected_routes().await;
        let cycle = |routes: &HashMap<_, _>, s| {
            host.feedback_for_routes(CAP, CAP, true, routes, limits, at(s))
        };
        let light = |ms| {
            let mut frame = idr(ms, 85);
            frame.light_generation = Some(0);
            frame.bitrate_kbps = 1_500;
            host.send_video(Light, frame);
        };
        cycle(&routes, 0);
        host.send_video(Main, main_idr(0, CAP));
        for (_, rx) in &mut viewers {
            assert_eq!(next_marker(rx).await, 81);
        }
        if mixed {
            let reports = host.lock()["a"].reports.clone();
            // A primeira das quatro janelas com perda, entre dois ciclos inteiros.
            let half = at(0) + Duration::from_millis(500);
            reports.lock().unwrap().record_loss(0.05, half);
            host.feedback_for_routes(CAP, CAP, true, &routes, limits, half);
            for s in 1..=3 {
                reports.lock().unwrap().estimate_at(1_500, at(s));
                reports.lock().unwrap().record_loss(0.05, at(s));
                assert_eq!(cycle(&routes, s).wants_light, s == 3);
            }
            light(3_000);
            assert_eq!(next_marker(&mut viewers[0].1).await, 85);
        }

        let (late, mut rx) =
            connect_before_feedback(&host, &mut signals, "late", false, false).await;
        let routes = host.selected_routes().await;
        assert!(!routes["late"].1);
        cycle(&routes, 4);
        if mixed {
            // O encoder leve pode responder ao pedido de IDR antes do principal.
            light(4_100);
            cycle(&routes, 5);
            light(5_100);
        }
        host.send_video(Main, main_idr(5_200, CAP));
        cycle(&routes, 6);
        host.send_video(Main, main_idr(6_100, CAP));
        assert_eq!(next_marker(&mut rx).await, 81, "sala mista={mixed}");
        let reports = host.lock()["late"].reports.clone();
        for s in 7..=306 {
            reports.lock().unwrap().estimate_at(1_500, at(s));
            reports.lock().unwrap().record_loss(0.0, at(s));
            let q = cycle(&routes, s);
            assert_eq!(q.profiles[0].viewers, if mixed { 3 } else { 4 });
            let peers = host.lock();
            let v = peers["late"].video.as_ref().unwrap();
            assert_eq!((v.profile, v.pending, v.reserved), (Main, None, CAP));
            assert_eq!(v.router.streams[0].unwrap().format, (1920, 1080, 60));
        }
        host.close().await;
        late.close().await.unwrap();
        for (pc, _) in viewers {
            pc.close().await.unwrap();
        }
    }
}

/// Um quadro dependente do anterior: quem precisar de um IDR não o recebe.
fn main_delta(ms: u64, kbps: u32) -> VideoFrame {
    let mut frame = main_idr(ms, kbps);
    frame.keyframe = false;
    frame.data = vec![0, 0, 1, 0x41, 87];
    frame
}

fn light_idr(ms: u64) -> VideoFrame {
    let mut frame = idr(ms, 85);
    frame.light_generation = Some(0);
    frame.bitrate_kbps = 1_500;
    frame
}

#[tokio::test]
async fn a_full_room_lowers_the_main_copy_without_interrupting_it() {
    use VideoProfile::{Light, Main};
    const CAP: u32 = 11_000;
    let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(CAP) };
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    let mut ms = 0;
    let mut rate = CAP;
    for n in 1..=10 {
        let name = n.to_string();
        viewers.push(connect_before_feedback(&host, &mut signals, &name, true, false).await);
        let routes = host.selected_routes().await;
        let cycle = || host.feedback_for_routes(CAP, CAP, true, &routes, limits, Instant::now());
        let expected = [CAP, 10_625, 10_250][(n as usize).saturating_sub(8)];
        assert_eq!(cycle().ceilings[0], expected, "{n} pessoas");
        // O encoder ainda não confirmou o corte: a cópia de antes continua valendo.
        ms += 10;
        host.send_video(Main, if n <= 4 { main_idr(ms, rate) } else { main_delta(ms, rate) });
        for (_, rx) in viewers.iter_mut().take(4) {
            assert_eq!(next_marker(rx).await, if n <= 4 { 81 } else { 87 }, "{n} pessoas");
        }
        if n <= 4 {
            continue;
        }
        // O corte confirmado passa sem IDR e abre a vaga de quem entrou.
        rate = expected;
        ms += 10;
        host.send_video(Main, main_delta(ms, rate));
        for (_, rx) in viewers.iter_mut().take(4) {
            assert_eq!(next_marker(rx).await, 87, "{n} pessoas");
        }
        // O primeiro IDR leve só ensina o formato a quem acabou de chegar.
        for _ in 0..2 {
            cycle();
            ms += 10;
            host.send_video(Light, light_idr(ms));
        }
        for (_, rx) in viewers.iter_mut().skip(4) {
            while next_marker(rx).await != 85 {}
        }
        let q = cycle();
        assert_eq!(q.audience.len(), n as usize, "todos recebem vídeo");
        assert_eq!((q.profiles[0].viewers, q.profiles[1].viewers), (4, n - 4));
        assert!(q.charged_kbps <= UPLOAD_BUDGET_KBPS);
        let peers = host.lock();
        for n in 1..=4 {
            let v = peers[&n.to_string()].video.as_ref().unwrap();
            assert_eq!((v.profile, v.reserved, v.paused), (Main, rate, false));
        }
    }
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_chosen_room_total_is_shared_without_interrupting_anyone() {
    use VideoProfile::Main;
    const CAP: u32 = 11_000;
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    for name in ["a", "b", "c"] {
        viewers.push(connect_before_feedback(&host, &mut signals, name, true, false).await);
    }
    let mut routes = host.selected_routes().await;
    let mut budget = crate::bitrate::RoomBudget::new(UPLOAD_BUDGET_KBPS);
    let mut charged = 0;
    // O mesmo que a sessão faz a cada segundo.
    let mut cycle = |routes: &HashMap<_, _>, room| {
        let (common, share) = budget.update(room, host.viewers(), charged);
        let limits = PolicyLimits { common, ..limits_for(CAP.min(share)) };
        let q = host.feedback_for_routes(CAP, CAP, true, routes, limits, Instant::now());
        charged = q.charged_kbps;
        q
    };
    assert_eq!(cycle(&routes, UPLOAD_BUDGET_KBPS).ceilings[0], CAP);
    host.send_video(Main, main_idr(10, CAP));
    for (_, rx) in &mut viewers {
        assert_eq!(next_marker(rx).await, 81);
    }
    // O total cai de 50 para 30: 33 já estão no ar, e o encoder ainda não cortou.
    assert_eq!(cycle(&routes, 30_000).ceilings[0], 10_000);
    host.send_video(Main, main_delta(20, CAP));
    for (_, rx) in &mut viewers {
        assert_eq!(next_marker(rx).await, 87, "a imagem parou antes do corte");
    }
    host.send_video(Main, main_delta(30, 10_000));
    for (_, rx) in &mut viewers {
        assert_eq!(next_marker(rx).await, 87, "o corte pediu outro IDR");
    }
    // Com o corte confirmado, o total novo vale por inteiro.
    cycle(&routes, 30_000);
    let q = cycle(&routes, 30_000);
    assert_eq!((q.profiles[0].viewers, q.charged_kbps), (3, 30_000));
    assert_eq!(host.common_kbps.load(Ordering::Relaxed), 30_000);

    // Quem entra depois também recebe a sua parte no principal, sem passar pelo leve.
    viewers.push(connect_before_feedback(&host, &mut signals, "d", true, false).await);
    routes = host.selected_routes().await;
    assert_eq!(cycle(&routes, 30_000).ceilings[0], 7_500);
    host.send_video(Main, main_delta(40, 7_500));
    cycle(&routes, 30_000);
    host.send_video(Main, main_idr(50, 7_500));
    assert_eq!(next_marker(&mut viewers[3].1).await, 81);
    let q = cycle(&routes, 30_000);
    assert_eq!((q.profiles[0].viewers, q.charged_kbps), (4, 30_000));
    assert_eq!(q.ceilings[0], 7_500);
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn the_smallest_room_total_never_goes_over_it() {
    use VideoProfile::{Light, Main};
    const ROOM: u32 = crate::bitrate::MIN_ROOM_KBPS;
    let limits = PolicyLimits { common: ROOM, ..limits_for(11_000) };
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    for n in 1..=5u32 {
        let name = n.to_string();
        viewers.push(connect_before_feedback(&host, &mut signals, &name, true, false).await);
        let routes = host.selected_routes().await;
        let cycle = || host.feedback_for_routes(ROOM, ROOM, true, &routes, limits, Instant::now());
        let mut q = cycle();
        for step in 0..4 {
            let ms = u64::from(n) * 100 + step * 10;
            host.send_video(Main, main_idr(ms, q.ceilings[0]));
            host.send_video(Light, light_idr(ms + 5));
            q = cycle();
        }
        let expected = n.min(crate::bitrate::viewers_with_video(ROOM));
        assert_eq!(q.audience.len() as u32, expected, "{n} pessoas");
        assert!(q.charged_kbps <= ROOM, "{n} pessoas: {}", q.charged_kbps);
    }
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_immediate_room_cut_releases_unaffordable_main_copies() {
    use VideoProfile::Main;
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    for name in ["a", "b"] {
        viewers.push(connect_before_feedback(&host, &mut signals, name, true, false).await);
    }
    let routes = HashMap::new();
    let tick = |common, configured| {
        let limits = PolicyLimits { common, ..limits_for(configured) };
        host.feedback_for_routes(11_000, 11_000, true, &routes, limits, Instant::now())
    };
    tick(32_000, 11_000);
    host.send_video(Main, main_idr(10, 11_000));
    assert_eq!(host.charged_kbps(&host.lock()), 22_000);
    tick(32_000, 10_000);
    host.send_video(Main, main_delta(20, 10_000));
    let cut = tick(5_000, 2_500);
    assert!(cut.charged_kbps <= 5_000);
    host.send_video(Main, main_idr(30, 2_500));
    let q = tick(5_000, 2_500);
    assert_eq!((q.audience.len(), q.charged_kbps), (2, 5_000));
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_full_queue_releases_old_references_when_the_cut_does_not_fit() {
    use VideoProfile::Main;
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
    let routes = host.selected_routes().await;
    cycle(&host, 11_000, &routes, Instant::now());
    host.send_video(Main, main_idr(10, 11_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    cycle(&host, 10_000, &routes, Instant::now());
    let queue = host.lock()["a"].video.as_ref().unwrap().queue.clone();
    let count = queue.max_capacity() as u64;
    for i in 1..=count {
        host.send_video(Main, main_delta(10 + i, 11_000));
    }
    assert_eq!(queue.capacity(), 0);
    host.send_video(Main, main_delta(11 + count, 10_000));
    assert!(host.lock()["a"].video.as_ref().unwrap().needs_keyframe);
    assert_eq!(host.charged_kbps(&host.lock()), 10_000);
    tokio::time::timeout(Duration::from_secs(2), async {
        while queue.capacity() != queue.max_capacity() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    host.send_video(Main, main_idr(12 + count, 10_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    drop(queue);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn rejected_references_do_not_keep_the_old_rate_reserved() {
    use VideoProfile::Main;
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
    let routes = host.selected_routes().await;
    cycle(&host, 11_000, &routes, Instant::now());
    host.send_video(Main, main_idr(10, 11_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    cycle(&host, 10_000, &routes, Instant::now());
    host.send_video(Main, main_delta(20, 11_000));
    host.send_video(Main, main_delta(30, 11_000));
    host.send_video(Main, main_delta(40, 10_000));
    assert_eq!(host.charged_kbps(&host.lock()), 11_000);
    // O escritor veta a primeira referência e descarta as seguintes até um IDR.
    host.common_kbps.store(5_000, Ordering::Relaxed);
    assert!(!host.lock()["a"].video.as_ref().unwrap().needs_keyframe);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !host.lock()["a"].video.as_ref().unwrap().needs_keyframe {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(host.charged_kbps(&host.lock()), 10_000);
    cycle(&host, 5_000, &routes, Instant::now());
    host.send_video(Main, main_idr(50, 5_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn a_bitrate_cut_keeps_the_queued_reference_charged_until_written() {
    use VideoProfile::Main;
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
    let routes = host.selected_routes().await;
    cycle(&host, 11_000, &routes, Instant::now());
    host.send_video(Main, main_idr(10, 11_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    cycle(&host, 10_000, &routes, Instant::now());
    // O primeiro quadro na taxa nova ainda precisa do anterior na fila.
    host.send_video(Main, main_delta(20, 11_000));
    host.send_video(Main, main_delta(30, 10_000));
    assert_eq!(host.charged_kbps(&host.lock()), 11_000);
    assert_eq!(next_marker(&mut rx).await, 87);
    assert_eq!(next_marker(&mut rx).await, 87);
    assert_eq!(host.charged_kbps(&host.lock()), 10_000);
    host.send_video(Main, main_delta(40, 10_000));
    assert_eq!(next_marker(&mut rx).await, 87);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn a_queued_frame_from_before_the_cut_cannot_break_the_next_keyframe() {
    use VideoProfile::Main;
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = connect_before_feedback(&host, &mut signals, "a", true, false).await;
    let routes = host.selected_routes().await;
    cycle(&host, 11_000, &routes, Instant::now());
    host.send_video(Main, main_idr(10, 11_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    cycle(&host, 10_000, &routes, Instant::now());
    // Os dois quadros entram antes de o escritor voltar a rodar.
    host.send_video(Main, main_delta(20, 11_000));
    host.send_video(Main, main_idr(30, 10_000));
    assert_eq!(next_marker(&mut rx).await, 81);
    host.send_video(Main, main_delta(40, 10_000));
    assert!(!host.lock()["a"].video.as_ref().unwrap().needs_keyframe);
    assert_eq!(next_marker(&mut rx).await, 87);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn a_fifth_viewer_does_not_interrupt_main_without_a_confirmed_direct_route() {
    use VideoProfile::Main;
    const OLD: u32 = 11_000;
    const NEW: u32 = 10_000;
    // O último a receber vídeo pode ser o primeiro a estabelecer a conexão.
    for (relay, order) in
        [(false, ["last", "a", "b", "c", "d"]), (true, ["a", "b", "c", "d", "last"])]
    {
        let (host, mut signals) = priority_host().await;
        let mut viewers = Vec::new();
        for name in order {
            viewers.push(connect_before_feedback(&host, &mut signals, name, true, false).await);
        }
        let mut routes = host.selected_routes().await;
        if relay {
            for (_, is_relay) in routes.values_mut() {
                *is_relay = true;
            }
        } else {
            // Par reflexivo sem confirmação da rota pelo ICE.
            routes.clear();
        }
        let cycle = |configured| {
            let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(configured) };
            host.feedback_for_routes(OLD, OLD, true, &routes, limits, Instant::now())
        };
        // Sem await durante o corte. O escritor local escolheria o par direto real.
        let binding = host.lock()["last"].video.as_ref().unwrap().binding.clone();
        let caps = binding.lock().unwrap().caps.take();
        assert_eq!(cycle(OLD).ceilings[0], OLD);
        host.send_video(Main, main_idr(10, OLD));
        binding.lock().unwrap().caps = caps;
        let cut = cycle(NEW);
        assert_eq!(cut.ceilings[0], NEW);
        assert_eq!(cut.audience.len(), 4);
        assert_eq!(cut.charged_kbps, 4 * OLD);
        for (ms, rate) in [(20, OLD), (30, NEW)] {
            host.send_video(Main, main_delta(ms, rate));
            let peers = host.lock();
            for name in ["a", "b", "c", "d"] {
                let v = peers[name].video.as_ref().unwrap();
                assert_eq!(v.last_queued, Some(Duration::from_millis(ms)), "{name}");
                assert_eq!((v.reserved, v.needs_keyframe), (rate, false));
            }
            assert!(peers["last"].video.as_ref().unwrap().needs_keyframe);
            assert!(host.charged_kbps(&peers) <= UPLOAD_BUDGET_KBPS);
        }
        host.send_video(Main, main_idr(40, NEW));
        let full = cycle(NEW);
        assert_eq!((full.audience.len(), full.charged_kbps), (5, 5 * NEW));
        host.close().await;
        for (pc, _) in viewers {
            pc.close().await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_full_mixed_room_lowers_the_main_copy_of_relay_viewers_without_a_new_idr() {
    use VideoProfile::{Light, Main};
    const CAP: u32 = 10_000;
    let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(CAP) };
    let (host, mut signals) = priority_host().await;
    let mut viewers = Vec::new();
    for name in ["direct", "b", "c", "d", "e", "last"] {
        viewers.push(connect_before_feedback(&host, &mut signals, name, true, false).await);
    }
    let mut routes = host.selected_routes().await;
    for (name, (_, relay)) in &mut routes {
        *relay = name != "direct";
    }
    let cycle = || host.feedback_for_routes(CAP, CAP, true, &routes, limits, Instant::now());
    let binding = host.lock()["last"].video.as_ref().unwrap().binding.clone();
    // Simular TURN na decisão e na fila até ceder ao escritor local.
    let caps = binding.lock().unwrap().caps.take();
    assert_eq!(cycle().ceilings[0], CAP);
    host.send_video(Main, main_idr(10, CAP));
    let check = |ms, rate| {
        let peers = host.lock();
        for name in ["direct", "b", "c", "d", "e"] {
            let v = peers[name].video.as_ref().unwrap();
            assert_eq!(v.last_queued, Some(Duration::from_millis(ms)), "{name}");
            assert_eq!((v.profile, v.reserved, v.needs_keyframe), (Main, rate, false), "{name}");
        }
    };
    check(10, CAP);
    // A sexta pessoa passa a contar.
    binding.lock().unwrap().caps = caps;
    assert_eq!(cycle().ceilings[0], 9_700);
    host.send_video(Main, main_delta(20, CAP));
    check(20, CAP);
    host.send_video(Main, main_delta(30, 9_700));
    check(30, 9_700);
    // Os deltas de 10 Mbps ainda estão pendentes nas cinco filas. A vaga
    // Light só cabe depois da escrita das referências na taxa antiga.
    assert_eq!(cycle().charged_kbps, UPLOAD_BUDGET_KBPS);
    let simulate_relays = |enabled: bool| {
        for (name, peer) in host.lock().iter_mut() {
            peer.video.as_mut().unwrap().selected = Some(enabled && routes[name].1);
        }
    };
    simulate_relays(false);
    for (_, rx) in &mut viewers[..5] {
        for marker in [81, 87, 87] {
            assert_eq!(next_marker(rx).await, marker);
        }
    }
    simulate_relays(true);
    cycle();
    host.send_video(Light, light_idr(40));
    let q = cycle();
    assert_eq!(q.audience.len(), 6);
    assert!(q.charged_kbps <= UPLOAD_BUDGET_KBPS);
    host.close().await;
    for (pc, _) in viewers {
        pc.close().await.unwrap();
    }
}

#[tokio::test]
async fn light_retries_main_with_spare_bandwidth_after_real_loss() {
    use VideoProfile::{Light, Main};
    let rate = 11_000;
    let (tx, mut signals) = mpsc::unbounded_channel();
    let mut host = browser_test::local_host(tx, Arc::default(), OfferCase::R3).await.unwrap();
    Arc::get_mut(&mut host).unwrap().enable_adaptive_delivery();
    let (pc, mut rx) = connect_before_feedback(&host, &mut signals, "a", false, false).await;
    let (other, mut other_rx) =
        connect_before_feedback(&host, &mut signals, "b", false, false).await;
    let routes = host.selected_routes().await;
    assert!(!routes["a"].1);
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let reports = host.lock()["a"].reports.clone();
    cycle(&host, 11_000, &routes, start);
    host.send_video(Main, main_idr(0, rate));
    assert_eq!(next_marker(&mut rx).await, 81);
    assert_eq!(next_marker(&mut other_rx).await, 81);
    // A primeira das quatro janelas com perda, entre dois ciclos inteiros.
    let half = start + Duration::from_millis(500);
    reports.lock().unwrap().record_loss(0.05, half);
    cycle(&host, 11_000, &routes, half);
    for s in 1..=3 {
        reports.lock().unwrap().estimate_at(1_500, at(s));
        reports.lock().unwrap().record_loss(0.05, at(s));
        cycle(&host, 11_000, &routes, at(s));
    }
    let mut light = idr(3_000, 85);
    light.light_generation = Some(0);
    light.bitrate_kbps = 1_500;
    host.send_video(Light, light);
    assert_eq!(next_marker(&mut rx).await, 85);
    // Com 100 kbps de vídeo, o REMB pode ficar muito abaixo de 1,5 Mbps.
    for s in 4..=35 {
        {
            let mut peers = host.lock();
            let v = peers.get_mut("a").unwrap().video.as_mut().unwrap();
            assert!(v.fhd.is_some() && !v.lab.controls_rtp());
            v.live.as_mut().unwrap().economy = s == 33;
        }
        // Uma escrita de uma geração removida ainda ocupa a saída.
        if s == 34 {
            host.writing_kbps.fetch_add(11_000, Ordering::Relaxed);
        }
        host.light_offer.lock().unwrap().record(0, at(s), 12_500);
        reports.lock().unwrap().estimate_at(125, at(s));
        reports.lock().unwrap().record_loss(0.0, at(s));
        let q = cycle(&host, 11_000, &routes, at(s));
        if s == 34 {
            host.writing_kbps.fetch_sub(11_000, Ordering::Relaxed);
        }
        let peers = host.lock();
        let v = peers["a"].video.as_ref().unwrap();
        assert_eq!(v.profile, Light);
        assert_eq!(v.pending.map(|p| p.0), (s == 35).then_some(Main), "s={s}");
        assert_eq!(q.ceilings[0], rate);
        assert!(!v.evidence.qualified(at(s), rate));
    }
    let mut loss = Reports::default();
    loss.record_loss(0.20, at(35));
    assert!(!host.lock()["a"].video.as_ref().unwrap().valid_at(Main, at(35), &Mutex::new(loss)));
    host.send_video(Main, main_idr(35_010, rate));
    assert_eq!(next_marker(&mut rx).await, 81);
    {
        let mut peers = host.lock();
        let v = peers.get_mut("a").unwrap().video.as_mut().unwrap();
        assert_eq!(v.profile, Main);
        // Alinhar o prazo iniciado pelo escritor ao relógio simulado do teste.
        v.main_trial_until = Some(at(40));
    }
    let others = host.lock()["b"].reports.clone();
    for s in 36..=39 {
        others.lock().unwrap().estimate_at(1_500, at(s));
        others.lock().unwrap().record_loss(0., at(s));
        reports.lock().unwrap().record_loss(0.20, at(s));
        let q = cycle(&host, rate, &routes, at(s));
        assert_eq!(q.profiles[0].loss, 0.);
        assert_eq!(q.wants_light, s == 39);
        assert_eq!(host.lock()["b"].video.as_ref().unwrap().reserved, rate);
    }
    host.close().await;
    pc.close().await.unwrap();
    other.close().await.unwrap();
}

#[tokio::test]
async fn a_weak_link_beside_a_clean_one_retries_main_less_and_less() {
    use VideoProfile::{Light, Main};
    const CAP: u32 = 11_000;
    let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(CAP) };
    let (host, mut signals) = priority_host().await;
    let (weak, mut weak_rx) =
        connect_before_feedback(&host, &mut signals, "weak", true, false).await;
    let (clean, mut clean_rx) =
        connect_before_feedback(&host, &mut signals, "clean", true, false).await;
    let start = Instant::now();
    let mut ms = 0;
    // Um segundo de sala: o enlace fraco perde 45% no principal e nada no leve.
    let mut second = |routes: &HashMap<_, _>, s: u64, improved: bool| {
        let now = start + Duration::from_secs(s);
        *host.gate.clock.lock().unwrap() = Some(now);
        for (id, bad) in [("weak", !improved), ("clean", false)] {
            let peers = host.lock();
            let main = peers[id].video.as_ref().unwrap().profile == Main;
            let mut r = peers[id].reports.lock().unwrap();
            r.record_loss(if main && bad { 0.45 } else { 0.0 }, now);
            r.estimate_at(if bad { 5_000 } else { CAP }, now);
        }
        host.feedback_for_routes(CAP, CAP, true, routes, limits, now);
        ms += 20;
        host.send_video(Main, main_idr(ms, CAP));
        host.send_video(Light, light_idr(ms + 10));
        offer_light_window(&host, now);
        let peers = host.lock();
        assert_eq!(peers["clean"].video.as_ref().unwrap().profile, Main);
        peers["weak"].video.as_ref().unwrap().profile
    };
    let mut watch = async |rx: &mut VideoPackets, routes: &HashMap<_, _>, from, to, improved| {
        let mut profile = host.lock()["weak"].video.as_ref().unwrap().profile;
        let mut switches = Vec::new();
        for s in from..to {
            let after = second(routes, s, improved);
            if after != profile {
                switches.push((after, s));
                profile = after;
            }
            // A fila comporta quatro quadros; deixar o escritor esvaziá-la.
            next_marker(&mut clean_rx).await;
            while host.lock().values().any(|p| {
                let v = p.video.as_ref().unwrap();
                v.queue.capacity() < v.queue.max_capacity() || v.in_flight > 0
            }) {
                tokio::task::yield_now().await;
            }
            while rx.markers.try_recv().is_ok() {}
        }
        switches
    };
    let routes = host.selected_routes().await;
    let switches = watch(&mut weak_rx, &routes, 0, 600, false).await;
    let falls: Vec<_> = switches.iter().filter(|(p, _)| *p == Light).map(|&(_, s)| s).collect();
    let waits: Vec<_> =
        switches.as_chunks().0.iter().map(|[(_, fall), (_, back)]| back - fall).collect();
    assert!(falls.len() <= 5, "quedas em {falls:?}");
    assert_eq!(waits, [30, 60, 120, 240], "{switches:?}");
    // A rede melhorou: ele volta em até 300 s depois da última queda e fica.
    let back = watch(&mut weak_rx, &routes, 600, 1_000, true).await;
    let [(Main, returned)] = back[..] else { panic!("{back:?}") };
    assert!(returned - falls.last().unwrap() <= 300, "{falls:?} {back:?}");
    // O minuto estável já zerou a contagem, mesmo que uma pausa recomece a permanência.
    host.lock().get_mut("weak").unwrap().video.as_mut().unwrap().main_since =
        Some(start + Duration::from_secs(1_000));
    let again = watch(&mut weak_rx, &routes, 1_000, 1_040, false).await;
    assert!(matches!(again[..], [(Light, a), (Main, b), (Light, _)] if b - a == 30), "{again:?}");
    // Quem reconecta começa do zero: sem isso, a terceira queda esperaria 120 s.
    host.remove("weak");
    weak.close().await.unwrap();
    let (weak, mut weak_rx) =
        connect_before_feedback(&host, &mut signals, "weak", true, false).await;
    let routes = host.selected_routes().await;
    let fresh = watch(&mut weak_rx, &routes, 1_040, 1_077, false).await;
    assert!(matches!(fresh[..], [(Light, a), (Main, b)] if b - a == 30), "{fresh:?}");
    host.close().await;
    for pc in [weak, clean] {
        pc.close().await.unwrap();
    }
}

/// Sala com WebRTC local, perda e relógio simulados, um passo por segundo.
struct LossRoom {
    host: Arc<Host>,
    members: Vec<(&'static str, RTCPeerConnection, VideoPackets)>,
    routes: HashMap<String, (u64, bool)>,
    start: Instant,
    second: u64,
    cap: u32,
    /// O encoder leve entrega quadros.
    light: bool,
    /// Trocas de perfil de cada um: (nome, novo perfil, segundo).
    switches: Vec<(&'static str, VideoProfile, u64)>,
}

impl LossRoom {
    async fn new(names: &[&'static str], cap: u32) -> Self {
        let (host, mut signals) = priority_host().await;
        let mut members = Vec::new();
        for &name in names {
            let (pc, rx) = connect_before_feedback(&host, &mut signals, name, true, false).await;
            members.push((name, pc, rx));
        }
        let routes = host.selected_routes().await;
        let start = Instant::now();
        let switches = Vec::new();
        Self { host, members, routes, start, second: 0, cap, light: true, switches }
    }

    /// Avança até `end`. `loss` dá a perda por nome, perfil recebido e segundo.
    async fn run(&mut self, end: u64, loss: impl Fn(&str, VideoProfile, u64) -> f32) {
        use VideoProfile::{Light, Main};
        let limits = PolicyLimits { common: UPLOAD_BUDGET_KBPS, ..limits_for(self.cap) };
        while self.second < end {
            let now = self.start + Duration::from_secs(self.second);
            *self.host.gate.clock.lock().unwrap() = Some(now);
            let mut before = Vec::new();
            for (name, ..) in &self.members {
                let peers = self.host.lock();
                let profile = peers[*name].video.as_ref().unwrap().profile;
                before.push(profile);
                let lost = loss(name, profile, self.second);
                let mut r = peers[*name].reports.lock().unwrap();
                r.record_loss(lost, now);
                r.estimate_at(if lost > 0.1 { 5_000 } else { self.cap }, now);
            }
            self.host.feedback_for_routes(self.cap, self.cap, true, &self.routes, limits, now);
            let ms = (self.second + 1) * 20;
            self.host.send_video(Main, main_idr(ms, self.cap));
            if self.light {
                self.host.send_video(Light, light_idr(ms + 10));
                offer_light_window(&self.host, now);
            }
            // As filas comportam poucos quadros; deixar o escritor esvaziá-las.
            for (name, _, rx) in &mut self.members {
                let expected = {
                    let peers = self.host.lock();
                    let v = peers[*name].video.as_ref().unwrap();
                    !v.paused && v.reserved > 0 && (v.profile == Main || self.light)
                };
                if expected {
                    next_marker(rx).await;
                }
            }
            while self.host.lock().values().any(|p| {
                let v = p.video.as_ref().unwrap();
                v.queue.capacity() < v.queue.max_capacity() || v.in_flight > 0
            }) {
                tokio::task::yield_now().await;
            }
            for ((name, _, rx), before) in self.members.iter_mut().zip(before) {
                while rx.markers.try_recv().is_ok() {}
                let mut peers = self.host.lock();
                let v = peers.get_mut(*name).unwrap().video.as_mut().unwrap();
                let after = v.profile;
                if after != before {
                    // Alinhar o prazo iniciado pelo escritor ao relógio simulado.
                    v.main_trial_until = (after == Main).then_some(now + Duration::from_secs(5));
                    self.switches.push((name, after, self.second));
                }
            }
            self.second += 1;
        }
    }

    /// Segundos entre cada queda e a volta seguinte ao principal.
    fn waits(&self, name: &str) -> Vec<u64> {
        let own: Vec<_> = self.switches.iter().filter(|s| s.0 == name).collect();
        own.as_chunks().0.iter().map(|[fall, back]| back.2 - fall.2).collect()
    }

    fn last(&self, name: &str) -> (VideoProfile, u64) {
        let &(_, profile, second) = self.switches.iter().rfind(|s| s.0 == name).unwrap();
        (profile, second)
    }

    async fn close(self) {
        self.host.close().await;
        for (_, pc, _) in self.members {
            pc.close().await.unwrap();
        }
    }
}

/// Perde no principal quem estiver em `names`; o leve chega inteiro.
fn weak_on_main(names: &'static [&str]) -> impl Fn(&str, VideoProfile, u64) -> f32 {
    move |name, profile, _| {
        if profile == VideoProfile::Main && names.contains(&name) { 0.45 } else { 0.0 }
    }
}

#[tokio::test]
async fn loss_on_every_main_copy_keeps_the_shortest_wait() {
    // Envio ocupado por outro programa: todos perdem, com 1 s entre os relatórios, e
    // voltam quase juntos, cada um dentro da própria tentativa.
    let mut room = LossRoom::new(&["a", "b"], 11_000).await;
    let busy = weak_on_main(&["a", "b"]);
    room.run(120, |name, p, s| if name == "b" && s == 0 { 0.0 } else { busy(name, p, s) }).await;
    for name in ["a", "b"] {
        assert_eq!(room.waits(name), [30, 30, 30], "{name}: {:?}", room.switches);
    }
    // O envio melhorou: em 30 s os dois voltam, e ficam.
    room.run(120 + 31, |_, _, _| 0.0).await;
    let settled = room.switches.len();
    room.run(200, |_, _, _| 0.0).await;
    for name in ["a", "b"] {
        assert_eq!(room.last(name).0, VideoProfile::Main, "{:?}", room.switches);
    }
    assert_eq!(room.switches.len(), settled, "{:?}", room.switches);
    room.close().await;

    // Sozinho não há com quem comparar: a perda conta como dele.
    let mut room = LossRoom::new(&["a"], 11_000).await;
    room.run(100, weak_on_main(&["a"])).await;
    assert_eq!(room.waits("a"), [30, 60], "{:?}", room.switches);
    room.close().await;

    // Uma cópia limpa ao lado prova que o envio dava conta: a culpa é de quem perdeu.
    let mut room = LossRoom::new(&["a", "b", "clean"], 11_000).await;
    room.run(230, weak_on_main(&["a", "b"])).await;
    for name in ["a", "b"] {
        assert_eq!(room.waits(name), [30, 60, 120], "{name}: {:?}", room.switches);
    }
    room.close().await;
}

#[tokio::test]
async fn a_lower_room_ceiling_frees_whoever_waits_for_the_old_one() {
    // A internet de "weak" aguenta 15 Mbps: perde a 22, não a 11.
    let mut room = LossRoom::new(&["weak", "clean"], 22_000).await;
    room.run(230, weak_on_main(&["weak"])).await;
    assert_eq!(room.waits("weak"), [30, 60, 120], "{:?}", room.switches);
    assert_eq!(room.last("weak").0, VideoProfile::Light, "{:?}", room.switches);
    // No começo da espera de 240 s, a sala desce um degrau.
    room.cap = 11_000;
    room.run(500, |_, _, _| 0.0).await;
    let (profile, back) = room.last("weak");
    assert_eq!(profile, VideoProfile::Main, "{:?}", room.switches);
    assert!(back <= 230 + 30, "{:?}", room.switches);
    room.close().await;
}

#[tokio::test]
async fn waiting_on_main_for_the_light_copy_does_not_clear_the_failures() {
    for (cap, late) in [
        // Uma troca vencida, ou várias.
        (11_000, 5),
        (11_000, 80),
        // Um principal barato segue no ar durante a troca, e ela não vence.
        (1_500, 3),
    ] {
        let weak = weak_on_main(&["weak"]);
        let mut room = LossRoom::new(&["weak", "clean"], cap).await;
        room.run(98, &weak).await;
        let (profile, back) = room.last("weak");
        assert_eq!(profile, VideoProfile::Main, "{:?}", room.switches);
        // Reprovado pouco antes de completar um minuto no principal.
        let bad = back + 54;
        room.light = false;
        room.run(bad + 4 + late, |n, p, s| if s < bad { 0.0 } else { weak(n, p, s) }).await;
        assert_eq!(room.last("weak"), (VideoProfile::Main, back), "{:?}", room.switches);
        room.light = true;
        room.run(bad + 420, &weak).await;
        let waits = room.waits("weak");
        assert_eq!(waits[..2], [30, 60], "{:?}", room.switches);
        assert_eq!(waits[3], 240, "{cap} kbps, atraso de {late} s: {:?}", room.switches);
        room.close().await;
    }
}

#[tokio::test]
async fn ten_healthy_minutes_on_light_clear_the_failures() {
    let weak = weak_on_main(&["weak"]);
    let mut room = LossRoom::new(&["weak", "clean"], 11_000).await;
    room.run(105, &weak).await;
    assert_eq!(room.waits("weak"), [30, 60], "{:?}", room.switches);
    let (profile, fall) = room.last("weak");
    assert_eq!(profile, VideoProfile::Light, "{:?}", room.switches);
    // Perda leve no leve: não é suspeita, mas adia a volta ao principal.
    let held = |name: &str, _, _| if name == "weak" { 0.03 } else { 0.0 };
    room.run(fall + 610, held).await;
    assert_eq!(room.last("weak"), (VideoProfile::Light, fall), "{:?}", room.switches);
    room.run(fall + 690, &weak).await;
    assert_eq!(room.waits("weak").last(), Some(&30), "{:?}", room.switches);
    room.close().await;
}

#[tokio::test]
async fn priority_low_remb_cancels_pending_main_with_spare_capacity() {
    use VideoProfile::{Light, Main};
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = join(&host, &mut signals, "a").await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    let reports = host.lock()["a"].reports.clone();
    let light = |ms| {
        let mut f = idr(ms, 85);
        f.light_generation = Some(0);
        f.bitrate_kbps = 1500;
        host.send_video(Light, f);
    };
    // O principal inicialmente incompatível passa a caber no receptor.
    host.send_video(Main, invalid_main_idr(0, 8000));
    cycle(&host, 8000, &routes, t);
    light(10);
    assert_eq!(next_marker(&mut rx).await, 85);
    host.send_video(Main, idr(20, 81));
    for s in 1..=15 {
        offer_light_window(&host, at(s));
        reports.lock().unwrap().record_loss(0.0, at(s));
        cycle(&host, 8000, &routes, at(s));
    }
    {
        let peers = host.lock();
        let v = peers["a"].video.as_ref().unwrap();
        assert_eq!(v.pending.map(|p| p.0), Some(Main));
        assert_eq!(v.proof, 0);
        assert!(!v.prefer_light);
    }
    offer_light_window(&host, at(15) + Duration::from_millis(500));
    for ms in [600, 700, 800] {
        reports.lock().unwrap().estimate_at(136, at(15) + Duration::from_millis(ms));
    }
    reports.lock().unwrap().record_loss(0.0, at(16));
    cycle(&host, 8000, &routes, at(16));
    host.send_video(Main, idr(30, 81));
    light(40);
    assert_eq!(next_marker(&mut rx).await, 85);
    {
        let peers = host.lock();
        let v = peers["a"].video.as_ref().unwrap();
        assert_eq!((v.profile, v.pending, v.paused), (Light, None, false));
        assert!(v.evidence.suspect());
    }
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn priority_light_timing_midcycle_remb_suspects_without_pausing() {
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = join(&host, &mut signals, "low").await;
    let routes = host.selected_routes().await;
    let reports = host.lock()["low"].reports.clone();
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    host.send_video(VideoProfile::Main, invalid_main_idr(0, 8000));
    assert!(cycle(&host, 8000, &routes, t).wants_light);
    let mut states = Vec::new();
    for s in 0..3 {
        // 30 quadros de 6.250 bytes por segundo: 93.750 bytes já oferecidos aos 500 ms.
        for i in 1..=30 {
            let ms = s * 1000 + i * 1000 / 30;
            *host.gate.clock.lock().unwrap() = Some(at(ms));
            let mut frame = idr(ms, 85);
            frame.light_generation = Some(0);
            frame.bitrate_kbps = 1500;
            if i != 1 {
                frame.keyframe = false;
                frame.data = vec![0, 0, 1, 0x41, 85];
            }
            frame.data.resize(6250, 85);
            host.send_video(VideoProfile::Light, frame);
            assert_eq!(next_marker(&mut rx).await, 85);
            if i == 15 {
                reports.lock().unwrap().estimate_at(600, at(ms));
            }
        }
        let q = cycle(&host, 8000, &routes, at((s + 1) * 1000));
        let peers = host.lock();
        let v = peers["low"].video.as_ref().unwrap();
        states.push((v.evidence.suspect(), v.paused, q.audience.len()));
    }
    assert_eq!(states, [(true, false, 1); 3]);
    host.close().await;
    pc.close().await.unwrap();
}

#[test]
fn priority_light_timing_prefix_uses_elapsed_time_except_for_isolated_frame() {
    let mut offer = LightOffer::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    assert_eq!(offer.take_window(0, start)(start), 0);
    offer.record(0, start, 12500);
    offer.record(0, at(400), 12500);
    let rate = offer.take_window(0, at(1000));
    assert_eq!(rate(start), 100);
    assert_eq!(rate(at(1)), 100);
    assert_eq!(rate(at(500)), 400);
    assert_eq!(rate(at(800)), 250);
    assert_eq!(rate(at(1000)), 200);
}

#[tokio::test]
async fn priority_light_timing_late_idr_does_not_reprice_rembs() {
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = join(&host, &mut signals, "low").await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    host.send_video(VideoProfile::Main, invalid_main_idr(0, 8000));
    assert!(cycle(&host, 8000, &routes, t).wants_light);
    let send = |ms, bytes, marker| {
        *host.gate.clock.lock().unwrap() = Some(at(ms));
        let mut f = idr(ms, marker);
        f.light_generation = Some(0);
        f.bitrate_kbps = 1500;
        f.data.resize(bytes, marker);
        host.send_video(VideoProfile::Light, f);
    };
    send(100, 12500, 85);
    assert_eq!(next_marker(&mut rx).await, 85);
    let reports = host.lock()["low"].reports.clone();
    for ms in [600, 700, 800] {
        reports.lock().unwrap().estimate_at(131, at(ms));
    }
    send(900, 25000, 86);
    assert_eq!(next_marker(&mut rx).await, 86);
    let q = cycle(&host, 8000, &routes, at(1000));
    assert_eq!(q.audience.len(), 1, "IDR posterior não pode elevar a oferta de 100 para 300");
    assert!(!host.lock()["low"].video.as_ref().unwrap().evidence.suspect());
    send(1100, 12500, 87);
    assert_eq!(next_marker(&mut rx).await, 87);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn priority_light_timing_pre_media_reports_cannot_qualify() {
    let (host, mut signals) = priority_host().await;
    let (a, mut first) = join(&host, &mut signals, "a").await;
    let (b, mut second) = join(&host, &mut signals, "b").await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    host.send_video(VideoProfile::Main, invalid_main_idr(0, 8000));
    assert!(cycle(&host, 8000, &routes, t).wants_light);
    let send = |ms| {
        *host.gate.clock.lock().unwrap() = Some(at(ms));
        let mut f = idr(ms, 85);
        f.light_generation = Some(0);
        f.bitrate_kbps = 1500;
        f.data.resize(12500, 85);
        host.send_video(VideoProfile::Light, f);
    };
    let ra = host.lock()["a"].reports.clone();
    let rb = host.lock()["b"].reports.clone();
    for s in 0..=17 {
        let ms = s * 1000;
        // A relata perda antes da mídia, B envia só os REMBs antes dela.
        if (1..=16).contains(&s) {
            ra.lock().unwrap().record_loss(0., at(ms + 100));
            for offset in [100, 200, 300] {
                rb.lock().unwrap().estimate_at(12000, at(ms + offset));
            }
        }
        send(ms + 500);
        assert_eq!(next_marker(&mut first).await, 85);
        assert_eq!(next_marker(&mut second).await, 85);
        if s > 0 {
            rb.lock().unwrap().record_loss(0., at(ms + 900));
            for offset in [600, 700, 800] {
                ra.lock().unwrap().estimate_at(12000, at(ms + offset));
                // Dois REMBs válidos no ciclo 16 não completam a prova com
                // o anterior ao quadro. O terceiro só chega no ciclo 17.
                if (s == 16 && offset != 800) || (s == 17 && offset == 600) {
                    rb.lock().unwrap().estimate_at(12000, at(ms + offset));
                }
            }
        }
        let now = at(ms + 1000);
        assert_eq!(cycle(&host, 8000, &routes, now).audience.len(), 2);
        let peers = host.lock();
        let a = &peers["a"].video.as_ref().unwrap().evidence;
        let b = &peers["b"].video.as_ref().unwrap().evidence;
        assert_eq!(b.stable(now), s >= 15);
        assert_eq!(
            (a.stable(now), b.qualified(now, 10666)),
            (false, s == 17),
            "relatórios antes da carga não provam estabilidade de A nem banda de B (ciclo {s})"
        );
    }
    host.close().await;
    a.close().await.unwrap();
    b.close().await.unwrap();
}

#[tokio::test]
async fn priority_light_offer_matches_remb_without_pausing_or_promoting() {
    use VideoProfile::{Light, Main};
    let (mut host, mut signals) = priority_host().await;
    Arc::get_mut(&mut host).unwrap().metrics = None;
    let (a, mut first) = join(&host, &mut signals, "a").await;
    let (b, mut second) = join(&host, &mut signals, "b").await;
    let routes = host.selected_routes().await;
    host.send_video(Main, invalid_main_idr(0, 8000));
    let t = Instant::now();
    assert!(cycle(&host, 8000, &routes, t).wants_light);
    let send = |ms, bytes| {
        *host.gate.clock.lock().unwrap() = Some(t + Duration::from_millis(ms - 5));
        let mut f = idr(ms, 85);
        f.light_generation = Some(0);
        f.bitrate_kbps = 1500;
        f.data.resize(bytes, 85);
        host.send_video(Light, f);
    };
    let feedback = |ms, samples: &[u32]| {
        let now = t + Duration::from_millis(ms);
        let reports = host.lock()["a"].reports.clone();
        let mut r = reports.lock().unwrap();
        for (ms, &kbps) in (1..=samples.len() as u64).rev().zip(samples) {
            r.estimate_at(kbps, now - Duration::from_millis(ms));
        }
        r.record_loss(0., now);
        drop(r);
        cycle(&host, 8000, &routes, now)
    };
    // 100 kbps na fonte compartilhada, não 200 pelas duas cópias.
    for s in 1..=16 {
        send(s * 1000, 12500);
        assert_eq!(next_marker(&mut first).await, 85);
        assert_eq!(next_marker(&mut second).await, 85);
        let q = feedback(s * 1000, &[131; 3]);
        assert_eq!(q.audience.len(), 2, "3×131 kbps com oferta de 100, ciclo {s}");
        let peers = host.lock();
        let v = peers["a"].video.as_ref().unwrap();
        assert_eq!((v.profile, v.reserved), (Light, 1500));
        assert!(!v.evidence.suspect());
        assert!(!v.evidence.stable(t + Duration::from_secs(s)));
    }
    // A 200 kbps, o mesmo REMB de 131 já indica suspeita.
    send(16050, 1250);
    assert_eq!(next_marker(&mut first).await, 85);
    assert_eq!(next_marker(&mut second).await, 85);
    assert_eq!(feedback(16050, &[131]).audience.len(), 2);
    assert!(host.lock()["a"].video.as_ref().unwrap().evidence.suspect());
    // A 1.600 kbps, 1.050 é a fronteira inclusiva. Mesmo após três
    // estimativas baixas, a suspeita não deve interromper nenhuma cópia.
    for (i, rate) in [1050, 131, 131, 131, 131].into_iter().enumerate() {
        let ms = 16050 + 50 * (i as u64 + 1);
        send(ms, 10000);
        assert_eq!(next_marker(&mut first).await, 85);
        assert_eq!(next_marker(&mut second).await, 85);
        assert_eq!(feedback(ms, &[rate]).audience.len(), 2);
        let peers = host.lock();
        let v = peers["a"].video.as_ref().unwrap();
        assert_eq!(v.evidence.suspect(), i != 0);
        assert!(!v.evidence.can_promote(t + Duration::from_millis(ms)));
        assert_eq!((v.profile, v.pending, v.paused), (Light, None, false));
    }
    assert!(host.send_audio(vec![0xf8, 0xff, 42], crate::audio::FRAME_DURATION).await);
    for rx in [&mut first, &mut second] {
        let (packet, _) =
            tokio::time::timeout(Duration::from_secs(2), rx.audio.recv()).await.unwrap().unwrap();
        assert_eq!(packet.payload[2], 42);
    }
    host.close().await;
    a.close().await.unwrap();
    b.close().await.unwrap();
}

#[test]
fn priority_light_offer_expires_and_isolates_generations() {
    let mut offer = LightOffer::default();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    assert_eq!(offer.take_window(0, start)(start), 0);
    offer.record(0, start, 187500);
    offer.record(1, start, 5000);
    offer.record(1, at(1), 7500);
    assert_eq!(offer.take_window(1, at(1))(at(1)), 100);
    offer.record(1, at(2), 187500);
    assert_eq!(offer.take_window(2, at(2))(at(2)), 0);
    offer.record(2, at(3), 187500);
    assert_eq!(offer.take_window(2, at(8))(at(8)), 0);
    assert_eq!(offer.take_window(2, at(9))(at(9)), 0);
}

#[test]
fn priority_light_timing_bounded_history_never_anticipates_bytes() {
    let mut offer = LightOffer::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    assert_eq!(offer.take_window(0, start)(start), 0);
    for ms in 1..=300 {
        offer.record(0, at(ms), 125);
    }
    offer.record(0, at(1100), 12500);
    assert!(offer.frames.len() <= 256);
    let first = offer.take_window(0, at(1000));
    assert_eq!(first(start), 0);
    for ms in 1..=300 {
        let offered_bits = ms * 125 * 8;
        assert!(u64::from(first(at(ms))) * ms <= offered_bits);
    }
    assert_eq!(first(at(300)), 1000);
    assert_eq!(first(at(600)), 500);
    assert_eq!(first(at(1000)), 300);
    let next = offer.take_window(0, at(2000));
    assert_eq!(next(at(1099)), 0);
    assert_eq!(next(at(1100)), 100);
}

#[tokio::test]
async fn priority_light_offer_empty_window_gives_no_credit_or_failure() {
    let (host, mut signals) = priority_host().await;
    let (pc, mut rx) = join(&host, &mut signals, "low").await;
    let routes = host.selected_routes().await;
    let t = Instant::now();
    host.send_video(VideoProfile::Main, invalid_main_idr(0, 8000));
    assert!(cycle(&host, 8000, &routes, t).wants_light);
    let mut f = idr(10, 85);
    f.light_generation = Some(0);
    f.bitrate_kbps = 1500;
    f.data.resize(10000, 85);
    host.send_video(VideoProfile::Light, f);
    assert_eq!(next_marker(&mut rx).await, 85);
    cycle(&host, 8000, &routes, t + Duration::from_millis(50));
    let reports = host.lock()["low"].reports.clone();
    for s in 1..=16 {
        let now = t + Duration::from_secs(s);
        let rate = if s == 16 { 131 } else { 12000 };
        for ms in [3, 2, 1] {
            reports.lock().unwrap().estimate_at(rate, now - Duration::from_millis(ms));
        }
        reports.lock().unwrap().record_loss(0., now);
        assert_eq!(cycle(&host, 8000, &routes, now).audience.len(), 1);
        let peers = host.lock();
        let e = &peers["low"].video.as_ref().unwrap().evidence;
        assert!(!e.qualified(now, 10666));
        assert!(!e.stable(now) && !e.suspect());
    }
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn priority_recovery_light_failure_priority_diagnostics() {
    light_failure_recovery(false).await;
}

#[tokio::test]
async fn priority_recovery_light_full_queue_keeps_audio() {
    light_failure_recovery(true).await;
}

async fn light_failure_recovery(full: bool) {
    let (mut host, mut signals) = priority_host().await;
    Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
    let (pc, mut rx) = join(&host, &mut signals, "low").await;
    let (healthy, mut other) = join(&host, &mut signals, "healthy").await;
    let generation = host.lock()["low"].generation;
    let routes = host.selected_routes().await;
    host.send_video(VideoProfile::Main, invalid_main_idr(10, 15000));
    let t = Instant::now();
    let at = |s| t + Duration::from_secs(s);
    assert!(cycle(&host, 15000, &routes, t).wants_light);
    let mut below = idr(19, 84);
    below.light_generation = Some(0);
    below.bitrate_kbps = 1499;
    host.send_video(VideoProfile::Light, below);
    assert_eq!(host.lock()["low"].video.as_ref().unwrap().reserved, 0);
    let light = |ms| {
        let mut f = idr(ms, 85);
        f.bitrate_kbps = 1500;
        f.light_generation = Some(0);
        host.send_video(VideoProfile::Light, f);
    };
    light(20);
    let first = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(next_marker(&mut other).await, 85);
    let queue = host.lock()["low"].video.as_ref().unwrap().queue.clone();
    let cycles = if full { 2 } else { 3 };
    for s in 1..=cycles {
        if full {
            // Sem espaço apenas na fila de vídeo do receptor afetado.
            let slots = queue.try_reserve_many(queue.max_capacity()).unwrap();
            light(20 + s * 10);
            drop(slots);
            assert_eq!(next_marker(&mut other).await, 85);
        } else {
            host.lock()["low"].reports.lock().unwrap().record_loss(0.3, at(s));
        }
        cycle(&host, 15000, &routes, at(s));
        assert_eq!(host.lock()["low"].video.as_ref().unwrap().paused, s == cycles);
    }
    light(60);
    assert_eq!(next_marker(&mut other).await, 85);
    for marker in [41, 42] {
        assert!(host.send_audio(vec![0xf8, 0xff, marker], crate::audio::FRAME_DURATION).await);
        for peer in [&mut rx, &mut other] {
            let (packet, _) = tokio::time::timeout(Duration::from_secs(2), peer.audio.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(packet.payload[2], marker);
        }
    }
    let deadline = at(cycles + 1);
    let failed = cycle(&host, 15000, &routes, deadline - Duration::from_millis(1));
    let copy = copy_for(&failed, generation);
    assert_eq!((copy.reason, copy.audio_packets), ("health", 2));
    let retry = cycle(&host, 15000, &routes, deadline);
    assert_eq!(copy_for(&retry, generation).reason, "wait_idr");
    let mut delta = idr(70, 84);
    delta.keyframe = false;
    delta.light_generation = Some(0);
    delta.bitrate_kbps = 1500;
    delta.data = vec![0, 0, 1, 0x41, 84];
    host.send_video(VideoProfile::Light, delta);
    assert_eq!(next_marker(&mut other).await, 84);
    light(80);
    let next = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
    assert_eq!(next.payload.last(), Some(&85));
    assert_eq!(next.header.ssrc, first.header.ssrc);
    assert_eq!(next.header.timestamp.wrapping_sub(first.header.timestamp), 5400);
    // Após a retomada a estimativa pode demorar a subir. Três REMBs
    // no mesmo ciclo, sem perda, não devem iniciar outra espera.
    offer_light_window(&host, deadline + Duration::from_millis(500));
    {
        let reports = host.lock()["low"].reports.clone();
        let mut r = reports.lock().unwrap();
        for ms in [600, 700, 800] {
            r.estimate_at(136, deadline + Duration::from_millis(ms));
        }
        r.record_loss(0.0, at(cycles + 2));
    }
    let resumed = cycle(&host, 15000, &routes, at(cycles + 2));
    assert_eq!(copy_for(&resumed, generation).reason, "active");
    light(100);
    assert_eq!(next_marker(&mut rx).await, 85);
    assert!(host.send_audio(vec![0xf8, 0xff, 43], crate::audio::FRAME_DURATION).await);
    let (packet, _) =
        tokio::time::timeout(Duration::from_secs(2), rx.audio.recv()).await.unwrap().unwrap();
    assert_eq!(packet.payload[2], 43);
    host.close().await;
    pc.close().await.unwrap();
    healthy.close().await.unwrap();
}

async fn priority_host() -> (Arc<Host>, mpsc::UnboundedReceiver<Value>) {
    let (tx, signals) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    host.ice.lock().await.put(Instant::now(), Vec::new());
    (host, signals)
}

#[tokio::test]
async fn priority_pause_resume() {
    use VideoProfile::{Light, Main};
    tokio::time::timeout(Duration::from_secs(15), async {
        let (host, mut signals) = priority_host().await;
        let (pc, mut rx) = join(&host, &mut signals, "a").await;
        host.send_video(Main, idr(0, 81));
        let first = rx.recv().await.unwrap().header;
        let before = rx.count();
        for i in 1..=5 {
            host.send_video(Main, idr(i * 20, 82));
        }
        {
            let mut peers = host.lock();
            let v = peers.get_mut("a").unwrap().video.as_mut().unwrap();
            assert_eq!(v.queue.capacity(), 0);
            v.pending = Some((Light, Instant::now() + Duration::from_secs(5)));
            v.pause_video();
            assert!(v.pending.is_none());
            assert!(!v.active(&host.light_generation));
            assert_eq!(v.charged_kbps(), 0);
            assert!(!v.request_recovery(Main, Instant::now()));
        }
        let (tx, audio) = mpsc::channel(4);
        let task = tokio::spawn(host.clone().dispatch_audio(audio));
        for i in 1..=2 {
            tx.send((vec![0xf8, 0xff, 0xfe], crate::audio::FRAME_DURATION * i, Instant::now()))
                .await
                .unwrap();
            rx.audio.recv().await.unwrap();
        }
        let light = |ms, marker| {
            let mut f = idr(ms, marker);
            f.light_generation = Some(0);
            f.bitrate_kbps = 2000;
            f
        };
        host.send_video(Main, idr(110, 83));
        host.send_video(Light, light(120, 84));
        {
            let mut peers = host.lock();
            let v = peers.get_mut("a").unwrap().video.as_mut().unwrap();
            assert!(v.router.streams[Light.index()].is_some());
            assert_eq!(v.queue.capacity(), v.queue.max_capacity());
            assert_eq!(rx.count(), before);
            v.grant[1] = 2000;
            v.resume_video(Light);
        }
        host.send_video(Light, light(20, 85));
        let mut incomplete = light(140, 86);
        incomplete.data = vec![0, 0, 1, 0x65, 0xb8, 86];
        host.send_video(Light, incomplete);
        let mut delta = light(160, 87);
        delta.keyframe = false;
        delta.data = vec![0, 0, 1, 0x41, 87];
        host.send_video(Light, delta);
        assert!(!host.lock()["a"].video.as_ref().unwrap().active(&host.light_generation));
        host.send_video(Light, light(180, 88));
        let next = rx.recv().await.unwrap();
        assert_eq!(next.payload.last(), Some(&88));
        assert_eq!(next.header.ssrc, first.ssrc);
        assert_eq!(next.header.timestamp.wrapping_sub(first.timestamp), 16200);
        assert!(host.lock()["a"].video.as_ref().unwrap().active(&host.light_generation));
        task.abort();
        host.close().await;
        pc.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_inflight_round_trip_error() {
    round_trip_in_flight(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_inflight_round_trip_success() {
    round_trip_in_flight(false).await;
}

async fn round_trip_in_flight(fail: bool) {
    use VideoProfile::{Light, Main};
    tokio::time::timeout(Duration::from_secs(15), async {
        let (host, mut signals) = priority_host().await;
        let gate = &host.gate;
        gate.video.store(true, Ordering::Release);
        gate.marker_only.store(true, Ordering::Release);
        let (pc, mut rx) = join(&host, &mut signals, "a").await;
        let switch = |profile, marker: u8| {
            host.lock().get_mut("a").unwrap().video.as_mut().unwrap().grant[1] = 2000;
            host.lock().get_mut("a").unwrap().video.as_mut().unwrap().pending =
                Some((profile, Instant::now() + Duration::from_secs(5)));
            let mut f = idr(u64::from(marker - 80) * 20, marker);
            if profile == Light {
                f.light_generation = Some(0);
                f.bitrate_kbps = 2000;
            }
            host.send_video(profile, f);
        };
        switch(Light, 80);
        let first = rx.recv().await.unwrap().header;
        gate.armed.store(true, Ordering::Release);
        switch(Main, 81);
        gate.entered.notified().await;
        switch(Light, 82);
        switch(Main, 83);
        for marker in [84, 85] {
            let mut delta = idr(u64::from(marker - 80) * 20, marker);
            delta.keyframe = false;
            delta.data = vec![0, 0, 1, 0x41, marker];
            host.send_video(Main, delta);
        }
        switch(Light, 86); // fila cheia: não pode substituir o segundo Main
        {
            let peers = host.lock();
            let v = peers["a"].video.as_ref().unwrap();
            assert_eq!(v.queue.capacity(), 0);
            assert_eq!(v.profile, Main);
            assert!(v.active(&host.light_generation) && v.awaiting_main_trial);
        }
        gate.fail.store(fail, Ordering::Release);
        gate.armed.store(true, Ordering::Release);
        gate.release.notify_one();
        gate.entered.notified().await; // Light 82: só o primeiro Main concluiu
        {
            let peers = host.lock();
            let v = peers["a"].video.as_ref().unwrap();
            assert!(v.active(&host.light_generation));
            assert!(v.awaiting_main_trial);
        }
        gate.release.notify_one();
        for marker in (if fail { 82 } else { 81 })..=85u8 {
            let packet = rx.recv().await.unwrap();
            assert_eq!(packet.payload.last(), Some(&marker));
            assert_eq!(packet.header.ssrc, first.ssrc);
            assert_eq!(
                packet.header.timestamp.wrapping_sub(first.timestamp),
                u32::from(marker - 80) * 1800
            );
        }
        assert!(!host.lock()["a"].video.as_ref().unwrap().awaiting_main_trial);
        host.close().await;
        pc.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_inflight_resume_before_error() {
    change_before_error(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_inflight_switch_before_error() {
    change_before_error(false).await;
}

async fn change_before_error(pause: bool) {
    use VideoProfile::{Light, Main};
    tokio::time::timeout(Duration::from_secs(15), async {
        let (host, mut signals) = priority_host().await;
        let gate = &host.gate;
        gate.video.store(true, Ordering::Release);
        let (pc, mut rx) = join(&host, &mut signals, "a").await;
        gate.armed.store(true, Ordering::Release);
        host.send_video(Main, idr(0, 81));
        gate.entered.notified().await;
        {
            let mut peers = host.lock();
            let v = peers.get_mut("a").unwrap().video.as_mut().unwrap();
            if pause {
                v.pause_video();
                v.grant[1] = 2000;
                v.resume_video(Light);
            } else {
                v.grant[1] = 2000;
                v.pending = Some((Light, Instant::now() + Duration::from_secs(5)));
            }
        }
        let mut f = idr(40, 82);
        f.light_generation = Some(0);
        f.bitrate_kbps = 2000;
        host.send_video(Light, f);
        assert_eq!(host.charged_kbps(&host.lock()), 8000);
        gate.fail.store(true, Ordering::Release);
        gate.release.notify_one();
        assert_eq!(rx.recv().await.unwrap().payload.last(), Some(&82));
        assert!(host.lock()["a"].video.as_ref().unwrap().active(&host.light_generation));
        let mut delta = idr(60, 83);
        delta.light_generation = Some(0);
        delta.bitrate_kbps = 2000;
        delta.keyframe = false;
        delta.data = vec![0, 0, 1, 0x41, 83];
        host.send_video(Light, delta);
        assert_eq!(rx.recv().await.unwrap().payload.last(), Some(&83));
        assert_eq!(host.charged_kbps(&host.lock()), 2000);
        host.close().await;
        pc.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn priority_inflight_priority_diagnostics() {
    use VideoProfile::Main;
    tokio::time::timeout(Duration::from_secs(20), async {
        let (mut host, mut signals) = priority_host().await;
        Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
        let gate = &host.gate;
        gate.video.store(true, Ordering::Release);
        let (pc, _) = join_with_ice(&host, &mut signals, "a", false, false).await;
        host.quality_feedback(16000, 16000, true, limits_for(18000)).await;
        let send = |ms, rate| {
            let mut f = idr(ms, 81);
            f.bitrate_kbps = rate;
            host.send_video(Main, f);
        };
        let cost = || host.charged_kbps(&host.lock());
        gate.armed.store(true, Ordering::Release);
        send(0, 16000);
        gate.entered.notified().await;
        assert_eq!(cost(), 16000);
        let generation = host.lock()["a"].generation;
        assert!(!host.commit_video(&mut host.lock(), "a", generation + 1, Main, 8000));
        assert!(host.commit_video(&mut host.lock(), "a", generation, Main, 18000));
        assert_eq!(cost(), 18000);
        assert!(!host.commit_video(&mut host.lock(), "a", generation, Main, 33000));
        assert_eq!(cost(), 18000);
        assert!(host.commit_video(&mut host.lock(), "a", generation, Main, 8000));
        assert_eq!(cost(), 16000);
        send(20, 8000);
        assert_eq!(cost(), 16000);
        host.lock().get_mut("a").unwrap().video.as_mut().unwrap().pause_video();
        assert_eq!(cost(), 16000);
        gate.fail.store(true, Ordering::Release);
        gate.release.notify_one();
        while cost() != 0 {
            tokio::task::yield_now().await;
        }
        host.quality_feedback(16000, 16000, true, limits_for(16000)).await;
        gate.armed.store(true, Ordering::Release);
        send(40, 16000);
        gate.entered.notified().await;
        let old = host.lock()["a"].generation;
        let (release, hold) = std::sync::mpsc::channel();
        *gate.hold.lock().unwrap() = Some(hold);
        host.remove("a");
        gate.retiring.notified().await;
        assert_eq!(cost(), 16000);
        let retiring = cycle(&host, 16000, &HashMap::new(), Instant::now());
        assert!(retiring.copies.is_empty());
        assert_eq!(retiring.charged_kbps, 16000);
        let (new, mut packets) = join_with_ice(&host, &mut signals, "a", false, false).await;
        assert_ne!(old, host.lock()["a"].generation);
        host.quality_feedback(17000, 17000, true, limits_for(17000)).await;
        send(60, 17000);
        assert_eq!(cost(), 16000);
        assert_eq!(host.lock()["a"].video.as_ref().unwrap().reserved, 0);
        send(80, 16000);
        assert_eq!(cost(), 32000);
        packets.recv().await.unwrap();
        release.send(()).unwrap();
        while cost() != 16000 {
            tokio::task::yield_now().await;
        }
        send(100, 17000);
        assert_eq!(cost(), 17000);
        packets.recv().await.unwrap();
        host.close().await;
        new.close().await.unwrap();
        pc.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_audio_peer_isolated() {
    use crate::audio::FRAME_DURATION as step;
    tokio::time::timeout(Duration::from_secs(20), async {
        let (tx, mut signals) = mpsc::unbounded_channel();
        let host = Host::new(
            Server::new("http://127.0.0.1:9").unwrap(),
            "local00".into(),
            String::new(),
            tx,
            Arc::default(),
        )
        .unwrap();
        host.ice.lock().await.put(Instant::now(), Vec::new());
        let (a, mut slow) = join(&host, &mut signals, "slow").await;
        let (b, mut good) = join(&host, &mut signals, "good").await;
        let fec = |sdp: &str| {
            sdp.lines().any(|l| {
                l.strip_prefix("a=fmtp:111 ")
                    .is_some_and(|params| params.split(';').any(|p| p.trim() == "useinbandfec=1"))
            })
        };
        let negotiated = fec(&b.local_description().await.unwrap().sdp)
            && fec(&b.remote_description().await.unwrap().sdp);
        eprintln!("FEC negotiated={negotiated}");
        let (tx, rx) = mpsc::channel(25);
        let sender = host.clone();
        let task = tokio::spawn(sender.dispatch_audio(rx));
        let offer = |i: u8| {
            let now = Instant::now();
            tx.try_send((vec![0xf8, 0xff, i], step * i as u32, now)).unwrap();
            if i == 0 || i == 5 || i == 10 {
                host.send_video(VideoProfile::Main, idr(i as u64 * 20, 81));
            }
            now
        };
        let mut times = vec![offer(0)];
        let first = slow.audio.recv().await.unwrap().0;
        let mut received = vec![good.audio.recv().await.unwrap()];
        good.video_at.recv().await.unwrap();
        let start = Instant::now();
        let deadline = |i| {
            tokio::task::spawn_blocking(move || {
                std::thread::sleep((start + step * i).saturating_duration_since(Instant::now()))
            })
        };
        for i in 1..=10 {
            deadline(i).await.unwrap();
            if i == 6 {
                host.gate.armed.store(true, Ordering::SeqCst);
            }
            times.push(offer(i as u8));
            if i == 6 {
                host.gate.entered.notified().await;
            }
        }
        deadline(11).await.unwrap();
        let healthy_received = 1 + good.audio.len();
        let sent = times.len();
        eprintln!(
            "before release healthy={healthy_received}/{sent} slow={} queued={} offers={:?}",
            1 + slow.audio.len(),
            25 - tx.capacity(),
            times.iter().map(|t| t.duration_since(times[0]).as_millis()).collect::<Vec<_>>()
        );
        host.gate.release.notify_one();
        let mut control_skew = Duration::ZERO;
        assert!(received[0].0.header.marker && first.header.marker);
        for i in 1..sent {
            let (pkt, at) = good.audio.recv().await.unwrap();
            assert!(!pkt.header.marker);
            assert_eq!(
                pkt.header.sequence_number,
                received[i - 1].0.header.sequence_number.wrapping_add(1)
            );
            assert_eq!(pkt.payload[2], i as u8);
            assert_eq!(pkt.header.timestamp.wrapping_sub(received[i - 1].0.header.timestamp), 960);
            if i % 5 == 0 {
                let v = good.video_at.recv().await.unwrap();
                let skew = at.max(v) - at.min(v);
                assert!(skew < step, "A/V de transporte {skew:?}");
                if i == 5 {
                    control_skew = skew;
                } else {
                    assert!(
                        skew <= control_skew + step / 2,
                        "A/V de transporte {control_skew:?} → {skew:?}"
                    );
                }
                eprintln!("i={i} latency={:?} AV={:?}", at - times[i], at.max(v) - at.min(v));
            }
            received.push((pkt, at));
        }
        eprintln!(
            "intervals={:?}",
            received.windows(2).map(|p| p[1].1 - p[0].1).collect::<Vec<_>>()
        );
        assert_eq!(healthy_received, sent);
        assert!(received.windows(2).all(|w| w[1].1 - w[0].1 < step * 2));
        for i in 1..=6 {
            let p = slow.audio.recv().await.unwrap().0;
            assert_eq!(p.header.timestamp.wrapping_sub(first.header.timestamp), 960 * i);
        }
        drop(tx);
        task.await.unwrap();
        let mut prev = first.header.timestamp.wrapping_add(6 * 960);
        for i in 11..=14 {
            for name in ["slow", "good"] {
                if name == "slow" && i == 12 {
                    host.lock()[name]
                        .audio
                        .as_ref()
                        .unwrap()
                        .tx
                        .try_send((
                            (Bytes::from_static(&[0xf8, 0xff, 0xfe]), step * i),
                            Some(Instant::now() - step * 2),
                        ))
                        .unwrap();
                    continue;
                }
                assert!(host.lock()[name].audio.as_ref().unwrap().try_enqueue(
                    Bytes::from_static(&[0xf8, 0xff, 0xfe]),
                    step * i,
                    Instant::now()
                ));
            }
            let healthy = good.audio.recv().await.unwrap().0;
            assert_eq!(
                healthy.header.timestamp.wrapping_sub(received[0].0.header.timestamp),
                i * 960
            );
            if i != 12 {
                let p = slow.audio.recv().await.unwrap().0;
                assert_eq!(p.header.ssrc, first.header.ssrc);
                let delta = p.header.timestamp.wrapping_sub(prev);
                assert!(!p.header.marker, "descarte não é silêncio");
                assert_eq!(
                    p.header.sequence_number,
                    first.header.sequence_number.wrapping_add(if i == 11 {
                        7
                    } else {
                        i as u16 - 5
                    })
                );
                eprintln!("slow i={i} delta={delta}");
                assert_eq!(
                    delta,
                    match i {
                        11 => 4800,
                        13 => 1920,
                        _ => 960,
                    }
                );
                prev = p.header.timestamp;
            }
        }
        let generation = host.lock()["slow"].generation;
        host.gate.armed.store(true, Ordering::SeqCst);
        let old = host.lock()["slow"].audio.as_ref().unwrap().tx.clone();
        old.try_send(((Bytes::from_static(&[0xf8, 0xff, 0xfe]), step * 15), Some(Instant::now())))
            .unwrap();
        host.gate.entered.notified().await;
        for i in 16..=21 {
            let accepted = host.lock()["slow"].audio.as_ref().unwrap().try_enqueue(
                Bytes::from_static(&[0xf8, 0xff, 0xfe]),
                step * i,
                Instant::now(),
            );
            assert_eq!(accepted, i <= 20);
        }
        let (finish, hold) = std::sync::mpsc::channel();
        *host.gate.hold.lock().unwrap() = Some(hold);
        host.audio_state("slow", generation, false);
        host.audio_state("slow", generation, true);
        host.gate.retiring.notified().await;
        let offer_both =
            |i| host.offer_audio(Bytes::from(vec![0xf8, 0xff, i as u8]), step * i, Instant::now());
        assert!(offer_both(22));
        assert_eq!(good.audio.recv().await.unwrap().0.payload[2], 22);
        let intermediate = host.lock()["slow"].audio.as_ref().unwrap().tx.clone();
        eprintln!("fila intermediária durante cancelamento: {}", 5 - intermediate.capacity());
        assert_eq!(intermediate.capacity(), 4);
        host.audio_state("slow", generation, false);
        host.audio_state("slow", generation, true);
        assert!(offer_both(23));
        assert_eq!(good.audio.recv().await.unwrap().0.payload[2], 23);
        assert_eq!(host.lock()["slow"].audio.as_ref().unwrap().tx.capacity(), 4);
        finish.send(()).unwrap();
        let resumed = slow.audio.recv().await.unwrap().0;
        assert_eq!(resumed.payload[2], 23);
        assert!(resumed.header.marker);
        assert_eq!(resumed.header.sequence_number, first.header.sequence_number.wrapping_add(11));
        assert_eq!(resumed.header.ssrc, first.header.ssrc);
        assert_eq!(resumed.header.timestamp.wrapping_sub(prev), 9 * 960);
        old.closed().await;
        intermediate.closed().await;
        host.gate.armed.store(true, Ordering::SeqCst);
        assert!(offer_both(24));
        host.gate.entered.notified().await;
        assert_eq!(good.audio.recv().await.unwrap().0.payload[2], 24);
        let queued = Instant::now();
        assert!(host.offer_audio(
            Bytes::from_static(&[0xf8, 0xff, 25]),
            step * 25,
            queued - Duration::from_millis(12)
        ));
        assert_eq!(good.audio.recv().await.unwrap().0.payload[2], 25);
        tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(11).saturating_sub(queued.elapsed()))
        })
        .await
        .unwrap();
        assert!(queued.elapsed() < step);
        eprintln!("idade na liberação: 12ms + {:?}", queued.elapsed());
        host.gate.release.notify_one();
        assert_eq!(slow.audio.recv().await.unwrap().0.payload[2], 24);
        assert!(offer_both(26));
        let after = slow.audio.recv().await.unwrap().0;
        assert_eq!(after.payload[2], 26);
        assert!(!after.header.marker);
        assert_eq!(after.header.sequence_number, resumed.header.sequence_number.wrapping_add(2));
        assert_eq!(after.header.timestamp.wrapping_sub(resumed.header.timestamp), 3 * 960);
        host.remove("slow");
        let (replacement, mut fresh) = join(&host, &mut signals, "slow").await;
        host.audio_state("slow", generation, false);
        assert!(host.send_audio(vec![0xf8, 0xff, 0xfe], step).await);
        assert_eq!(fresh.audio.recv().await.unwrap().0.payload[..], [0xf8, 0xff, 0xfe]);
        host.close().await;
        a.close().await.unwrap();
        b.close().await.unwrap();
        replacement.close().await.unwrap();
        if negotiated {
            crate::audio::opus::measure_negotiated_fec();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn one_loss_report_causes_one_cut() {
    let (tx, mut signals) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    host.ice.lock().await.put(Instant::now(), Vec::new());
    let (pc, mut track) = join(&host, &mut signals, "solo").await;
    host.send_video(VideoProfile::Main, idr(0, 81));
    track.recv().await.unwrap();
    let reports = host.lock()["solo"].reports.clone();
    let inject = || reports.lock().unwrap().record_loss(0.30, Instant::now());
    let mut c = crate::bitrate::Controller::new(16_000);
    inject();
    let first = host.quality_feedback(8_000, 8_000, false, limits_for(8_000)).await.profiles[0];
    assert_eq!(first.loss, 0.30);
    let after_first = c.update(first);
    assert_eq!(after_first, 3_400);
    let second = host.quality_feedback(8_000, 8_000, false, limits_for(8_000)).await.profiles[0];
    assert_eq!(second.loss, 0.0);
    assert!(second.hold_increase);
    assert_eq!(c.update(second), after_first);
    reports.lock().unwrap().last_high_loss = Some(Instant::now() - Duration::from_secs(5));
    reports.lock().unwrap().record_loss(0.0, Instant::now());
    let clean = host.quality_feedback(8_000, 8_000, false, limits_for(8_000)).await.profiles[0];
    assert!(!clean.hold_increase);
    // Sem perda, volta depressa à taxa de antes do corte.
    let recovered = c.update(clean);
    assert_eq!(recovered, 4_000);
    inject();
    assert!(
        c.update(host.quality_feedback(8_000, 8_000, false, limits_for(8_000)).await.profiles[0])
            < recovered
    );
    {
        let mut r = reports.lock().unwrap();
        r.estimate(8_000);
        r.estimate(2_000);
        r.record_loss(0.25, Instant::now());
    }
    let suspect = host.quality_feedback(8_000, 8_000, true, limits_for(8_000)).await.profiles[0];
    assert_eq!(suspect.loss, 0.25);
    assert_eq!(suspect.backoff_kbps, Some(2_000));
    let quiet = host.quality_feedback(8_000, 8_000, true, limits_for(8_000)).await.profiles[0];
    assert_eq!(quiet.loss, 0.0);
    assert_eq!(quiet.backoff_kbps, None);
    assert!(quiet.hold_increase);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn late_receiver_is_gated() {
    let (tx, mut signals) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    host.ice.lock().await.put(Instant::now(), Vec::new());
    let (pc, mut packets) = join(&host, &mut signals, "late").await;
    let mut truncated = idr(1, 80);
    truncated.data.drain(8..30);
    truncated.data[7] = 0x80;
    host.send_video(VideoProfile::Main, truncated);
    assert!(host.lock()["late"].video.as_ref().unwrap().last_queued.is_none(), "SPS truncado");
    let mut mismatch = idr(2, 80);
    mismatch.encoder_format.as_mut().unwrap().width = 1280;
    host.send_video(VideoProfile::Main, mismatch);
    assert!(
        host.lock()["late"].video.as_ref().unwrap().last_queued.is_none(),
        "dimensões incoerentes"
    );
    let mut stale = host.selected_routes().await;
    stale.get_mut("late").unwrap().0 += 1;
    for routes in [HashMap::new(), stale] {
        let q = host.feedback_for_routes(
            12000,
            12000,
            true,
            &routes,
            limits_for(12000),
            Instant::now(),
        );
        assert!(!q.profiles[0].relayed);
        assert_eq!(q.ceilings[0], RELAY_CEILING_KBPS);
        let mut excessive = idr(5, 81);
        excessive.bitrate_kbps = 12000;
        host.send_video(VideoProfile::Main, excessive);
        assert!(host.lock()["late"].video.as_ref().unwrap().last_queued.is_none());
    }
    let mut invalid = idr(10, 81);
    invalid.data[34] = 0;
    host.send_video(VideoProfile::Main, invalid);
    assert!(host.lock()["late"].video.as_ref().unwrap().last_queued.is_none());
    let mut unknown_level = idr(100, 82);
    unknown_level.data[6] = 43;
    host.send_video(VideoProfile::Main, unknown_level);
    assert!(tokio::time::timeout(Duration::from_millis(300), packets.recv()).await.is_err());
    let incompatible_main_packets = packets.count();
    assert_eq!(incompatible_main_packets, 0);
    let unavailable = host.quality_feedback(8000, 8000, false, limits_for(8000)).await;
    assert!(!unavailable.wants_light);
    assert!(unavailable.audience.is_empty());
    assert_eq!(unavailable.profiles[0].viewers, 0);
    assert_eq!(host.audience_status(&[]), (1, true));
    assert!(host.quality_feedback(8000, 8000, true, limits_for(8000)).await.wants_light);
    let light = |ms| {
        let mut f = idr(ms, 85);
        f.bitrate_kbps = 2000;
        f.light_generation = Some(0);
        host.send_video(VideoProfile::Light, f);
    };
    light(200);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), packets.recv())
            .await
            .unwrap()
            .unwrap()
            .payload
            .last(),
        Some(&85)
    );
    assert!(host.quality_feedback(8000, 8000, false, limits_for(8000)).await.audience.is_empty());
    light(300);
    assert_eq!(host.audience_status(&[]), (1, true), "quadro tardio de encoder indisponível");
    assert!(host.quality_feedback(8000, 8000, true, limits_for(8000)).await.wants_light);
    light(400);
    assert_eq!(host.quality_feedback(8000, 8000, true, limits_for(8000)).await.audience.len(), 1);
    host.close().await;
    pc.close().await.unwrap();
}

#[tokio::test]
async fn light_sps_does_not_block_the_next_generation() {
    use crate::video::pipeline::LightControl;
    use VideoProfile::{Light, Main};
    let (tx, mut signals) = mpsc::unbounded_channel();
    let mut host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    let control = LightControl::default();
    control.generation.store(1, Ordering::Release);
    Arc::get_mut(&mut host).unwrap().set_light_control(&control);
    host.ice.lock().await.put(Instant::now(), Vec::new());
    let (a, mut healthy) = join_level(&host, &mut signals, "healthy", true).await;
    let (b, mut low) = join(&host, &mut signals, "low").await;
    reject_main_sps(&host, "low");
    let routes = host.selected_routes().await;
    let feedback =
        || host.feedback_for_routes(8000, 8000, true, &routes, limits_for(8000), Instant::now());
    let high = |ms| {
        let mut frame = idr(ms, 81);
        frame.data[6] = 42;
        host.send_video(Main, frame);
    };
    let light = |ms, g, level, marker| {
        let mut frame = idr(ms, marker);
        frame.bitrate_kbps = 2000;
        frame.light_generation = Some(g);
        if level == 0 {
            frame.keyframe = false;
            frame.data = vec![0, 0, 1, 0x41, marker];
        } else {
            frame.data[6] = level;
        }
        host.send_video(Light, frame);
    };
    async fn receive(stream: &mut VideoPackets) -> Packet {
        tokio::time::timeout(Duration::from_secs(2), stream.recv()).await.unwrap().unwrap()
    }
    high(0);
    let first = receive(&mut healthy).await;
    assert!(feedback().wants_light);
    light(10, 1, 42, 82);
    let rejected = feedback();
    assert!(!rejected.wants_light && !rejected.light_demand);
    assert_eq!(rejected.ceilings[0], 8000);
    control.generation.store(2, Ordering::Release);
    let next = feedback();
    assert!(next.light_demand && next.wants_light, "SPS de G bloqueou a demanda em G+1");
    assert_eq!(next.ceilings, [8000, 2000]);
    light(20, 1, 31, 83);
    light(30, 2, 0, 84);
    assert_eq!(feedback().audience.len(), 1);
    assert!(host.lock()["low"].video.as_ref().unwrap().last_queued.is_none());
    light(40, 2, 31, 85);
    assert_eq!(receive(&mut low).await.payload.last(), Some(&85));
    assert_eq!(feedback().audience.len(), 2);
    light(50, 2, 42, 86);
    assert!(!feedback().wants_light);
    control.keyframe_wanted.store(false, Ordering::Release);
    // A desativação por falta de demanda revoga quadros, mas não é uma nova fonte.
    control.deactivate();
    for _ in 0..65 {
        let idle = feedback();
        assert!(!idle.light_demand && !idle.wants_light, "desligamento realimentou a demanda");
        assert_eq!(idle.audience.len(), 1);
        assert!(!control.keyframe_wanted.load(Ordering::Acquire));
    }
    control.generation.fetch_add(1, Ordering::AcqRel);
    assert!(feedback().wants_light);
    light(60, 4, 31, 87);
    assert_eq!(receive(&mut low).await.payload.last(), Some(&87));
    high(100);
    assert_eq!(
        receive(&mut healthy).await.header.timestamp.wrapping_sub(first.header.timestamp),
        9000
    );
    host.close().await;
    a.close().await.unwrap();
    b.close().await.unwrap();
}

#[tokio::test]
async fn light_retry_only_for_compatible_demand_keeps_healthy_main() {
    use crate::{session::LightRecovery, video::pipeline::LightControl};
    use VideoProfile::{Light, Main};
    let (tx, mut signals) = mpsc::unbounded_channel();
    let mut host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    let control = LightControl::default();
    control.retryable.store(true, Ordering::Release);
    Arc::get_mut(&mut host).unwrap().set_light_control(&control);
    host.ice.lock().await.put(Instant::now(), Vec::new());
    let (a, mut healthy) = join_level(&host, &mut signals, "healthy", true).await;
    let (b, mut low) = join(&host, &mut signals, "low").await;
    reject_main_sps(&host, "low");
    let routes = host.selected_routes().await;
    let feedback = || {
        host.feedback_for_routes(
            8000,
            8000,
            !control.unavailable.load(Ordering::Acquire),
            &routes,
            limits_for(8000),
            Instant::now(),
        )
    };
    let main = |ms| {
        let mut high = idr(ms, 81);
        high.data[6] = 42;
        host.send_video(Main, high);
    };
    async fn receive(stream: &mut VideoPackets) -> Packet {
        tokio::time::timeout(Duration::from_secs(2), stream.recv()).await.unwrap().unwrap()
    }
    main(0);
    let first = receive(&mut healthy).await;
    assert!(feedback().wants_light);
    let mut recovery = LightRecovery::default();
    let t = Instant::now();
    control.bitrate_kbps.store(1500, Ordering::Release);
    recovery.watch(&control, t, 0);
    recovery.watch(&control, t + Duration::from_secs(4), 0);
    assert!(control.unavailable.load(Ordering::Acquire));
    for flag in &host.keyframes {
        flag.store(false, Ordering::Release);
    }
    for second in 4..=9 {
        main(second * 100);
        assert_eq!(
            receive(&mut healthy).await.header.timestamp.wrapping_sub(first.header.timestamp),
            second as u32 * 9000
        );
        assert!(host.send_audio(vec![0xf8, 0xff, second as u8], Duration::from_millis(20)).await);
        for stream in [&mut healthy, &mut low] {
            let (pkt, _) = tokio::time::timeout(Duration::from_secs(2), stream.audio.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(pkt.payload[2], second as u8);
            assert_eq!(pkt.header.marker, second == 4);
        }
        let q = feedback();
        assert!(q.light_demand && !q.wants_light);
        assert_eq!(q.audience.len(), 1);
        assert_eq!(q.ceilings[0], 8000);
        recovery.update(&control, t + Duration::from_secs(second), q.light_demand, 0);
        assert_eq!(control.unavailable.load(Ordering::Acquire), second < 9);
        assert!(host.keyframes.iter().all(|f| !f.load(Ordering::Acquire)));
    }
    let ready = feedback();
    assert!(ready.wants_light);
    assert_eq!(ready.ceilings, [8000, 2000]);
    let generation = control.generation.load(Ordering::Acquire);
    assert_ne!(generation, 0);
    let light = |ms, gen_id, key: bool| {
        let mut frame = idr(ms, 85);
        frame.bitrate_kbps = 2000;
        frame.light_generation = Some(gen_id);
        if !key {
            frame.keyframe = false;
            frame.data = vec![0, 0, 1, 0x41, 84];
        }
        host.send_video(Light, frame);
    };
    light(1000, 0, true);
    light(1100, generation, false);
    assert_eq!(feedback().audience.len(), 1);
    assert_eq!(low.count(), 0);
    light(1200, generation, true);
    assert_eq!(receive(&mut low).await.payload.last(), Some(&85));
    assert_eq!(feedback().audience.len(), 2);
    control.suspend();
    let failed = feedback();
    assert!(failed.light_demand);
    recovery.update(&control, t + Duration::from_secs(11), failed.light_demand, 1);
    let generation = host.lock()["low"].generation;
    host.reset_peer_video("low", generation);
    assert!(!control.keyframe_wanted.load(Ordering::Acquire), "sem IDR leve durante suspensão");
    host.remove("low");
    for second in 12..=30 {
        let q = feedback();
        assert!(!q.light_demand);
        recovery.update(&control, t + Duration::from_secs(second), q.light_demand, 1);
        assert!(control.unavailable.load(Ordering::Acquire));
        assert!(!control.keyframe_wanted.load(Ordering::Acquire));
    }
    host.close().await;
    a.close().await.unwrap();
    b.close().await.unwrap();
}

#[tokio::test]
async fn bandwidth_feedback_orders_individual_and_shared_limits() {
    use crate::bitrate::{Controller, FrameRate};
    use VideoProfile::{Light, Main};

    async fn scenario(all: bool, estimates: &[u32], gradual: bool) {
        let (tx, mut signals) = mpsc::unbounded_channel();
        let mut host = Host::new(
            Server::new("http://127.0.0.1:9").unwrap(),
            "local00".into(),
            String::new(),
            tx,
            Arc::default(),
        )
        .unwrap();
        Arc::get_mut(&mut host).unwrap().metrics = Some(Default::default());
        host.ice.lock().await.put(Instant::now(), Vec::new());
        let (a, mut first) = join_level(&host, &mut signals, "a", true).await;
        let (b, mut second) = join_level(&host, &mut signals, "b", true).await;
        let mut controller = Controller::new(4000);
        let mut rate = FrameRate::default();
        let (mut target, mut applied) = (4000, 4000);
        let mut targets = Vec::new();
        for (window, &estimate) in estimates.iter().enumerate() {
            // Um segundo de PTS sintéticos; contar o Main uma vez, não por cópia.
            let start = window as u64 * 1000;
            for i in 0..60 {
                let mut frame = main_idr(start + i * 1000 / 60, applied);
                if i != 0 {
                    frame.keyframe = false;
                    frame.data = vec![0, 0, 1, 0x41, 81];
                }
                frame.data.resize(applied as usize * 2, 81);
                host.send_video(Main, frame);
                for stream in [&mut first, &mut second] {
                    assert_eq!(stream.recv().await.unwrap().payload.last(), Some(&81));
                }
            }
            // O segundo sintético passa em milissegundos; no relógio real pareceria um pico.
            host.main_offer.lock().unwrap().0.clear();
            let sent = host.take_media().bytes[0];
            let (requested, offer) =
                browser_test::feedback_inputs(target, applied, sent, Duration::from_secs(1));
            assert_eq!(offer, applied * 96 / 100);
            for (id, kbps) in [("a", estimate), ("b", if all { estimate } else { 4000 })] {
                let peers = host.lock();
                let mut reports = peers[id].reports.lock().unwrap();
                reports.estimate(kbps);
                // Só a perda repetida (quatro janelas em 13 s) derruba o principal.
                if !gradual && (kbps == 1200 || window == 0 && (id == "a" || all)) {
                    reports.record_loss(0.05, Instant::now());
                }
            }
            let q = host.quality_feedback(requested, offer, true, limits_for(4000)).await;
            let feedback = q.profiles[0];
            assert_eq!(feedback.viewers, if !gradual && window == 3 { u32::from(!all) } else { 2 });
            controller.set_upload_ceiling(if q.ceilings[0] == 0 { 4000 } else { q.ceilings[0] });
            target = controller.update(feedback);
            applied = controller.adjustment(applied).unwrap_or(applied);
            let limit = rate.limit(target, 1920, 1080, 60);
            let switch = !gradual && window == 3;
            assert_eq!(q.wants_light, switch);
            assert_eq!(limit, if gradual && window == 8 { 30 } else { 0 });
            targets.push(target);
            eprintln!(
                "all={all} janela={window} oferta={offer} estimativa={estimate} recuo={:?} alvo={target} limite={limit} light={}",
                feedback.backoff_kbps, q.wants_light
            );
            if !gradual {
                assert_eq!(feedback.backoff_kbps, (all && window == 1).then_some(1200));
            }
        }
        if gradual {
            assert_eq!(targets, [4000, 3200, 2560, 2048, 1640, 1400, 1200, 1296, 1399]);
        } else {
            // Quando todos perdem pacotes, o controlador suspende o aumento.
            assert_eq!(targets, if all { [4000, 2800, 2800, 2800] } else { [4000; 4] });
            let mut frame = idr(4000, 85);
            frame.light_generation = Some(0);
            frame.bitrate_kbps = 1500;
            host.send_video(Light, frame);
            assert_eq!(first.recv().await.unwrap().payload.last(), Some(&85));
            if all {
                assert_eq!(second.recv().await.unwrap().payload.last(), Some(&85));
            } else {
                host.send_video(Main, main_idr(4010, applied));
                assert_eq!(second.recv().await.unwrap().payload.last(), Some(&81));
            }
            let peers = host.lock();
            assert_eq!(peers["a"].video.as_ref().unwrap().profile, Light);
            assert_eq!(peers["b"].video.as_ref().unwrap().profile, if all { Light } else { Main });
        }
        host.close().await;
        a.close().await.unwrap();
        b.close().await.unwrap();
    }
    tokio::time::timeout(Duration::from_secs(45), async {
        for all in [false, true] {
            scenario(all, &[4000, 1200, 1200, 1200], false).await;
        }
        scenario(true, &[4000, 3200, 2560, 2048, 1640, 1400, 1200, 1200, 1200], true).await;
    })
    .await
    .unwrap();
}

async fn report_recovery(host: &Host, id: &str, kbps: u32, estimate: Option<u32>) {
    // Antecipar apenas o fim da carência; a promoção depende dos relatórios.
    {
        let mut peers = host.lock();
        let v = peers.get_mut(id).unwrap().video.as_mut().unwrap();
        v.negative_until = None;
        v.evidence = Evidence::new(VideoProfile::Light);
        v.evidence.promotion_failed(Instant::now() - Duration::from_secs(31));
    }
    for _ in 0..15 {
        offer_light_window(host, Instant::now());
        if let Some(rate) = estimate {
            host.lock()[id].reports.lock().unwrap().estimate(rate);
        }
        host.lock()[id].reports.lock().unwrap().record_loss(0.0, Instant::now());
        host.quality_feedback(kbps, kbps, true, limits_for(kbps)).await;
    }
}

#[tokio::test]
async fn browser_mixed_late_promotion() {
    use VideoProfile::{Light, Main};
    let (tx, mut signals) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    host.ice.lock().await.put(Instant::now(), Vec::new());
    tokio::time::timeout(Duration::from_secs(25), async {
        let (a, mut healthy) = join_level(&host, &mut signals, "healthy", true).await;
        let (b, mut recovering) = join_level(&host, &mut signals, "recovering", true).await;
        let main = |ms, kbps| {
            let mut frame = idr(ms, 81);
            frame.data[6] = 42;
            frame.bitrate_kbps = kbps;
            host.send_video(Main, frame);
        };
        let light = |ms, generation| {
            let mut frame = idr(ms, if generation == 2 { 85 } else { 84 });
            frame.bitrate_kbps = 2000;
            frame.light_generation = Some(generation);
            host.send_video(Light, frame);
        };
        main(0, 8000);
        let first = healthy.recv().await.unwrap().header.timestamp;
        recovering.recv().await.unwrap();
        for _ in 0..4 {
            host.lock()["recovering"].reports.lock().unwrap().record_loss(0.30, Instant::now());
            host.quality_feedback(8000, 8000, true, limits_for(8000)).await;
        }
        host.light_generation.store(2, Ordering::Release);
        light(100, 2);
        assert_eq!(recovering.recv().await.unwrap().payload.last(), Some(&85));
        report_recovery(&host, "recovering", 8000, None).await;
        let promoting =
            || host.lock()["recovering"].video.as_ref().unwrap().pending.map(|(p, _)| p);
        assert_eq!(promoting(), Some(Main));
        let (c, mut limited) = join(&host, &mut signals, "limited").await;
        reject_main_sps(&host, "limited");
        let mut routes = host.selected_routes().await;
        routes.remove("recovering");
        assert_eq!(
            host.feedback_for_routes(
                12000,
                12000,
                true,
                &routes,
                limits_for(12000),
                Instant::now()
            )
            .ceilings[0],
            12000
        );
        main(200, 12000);
        let second = healthy.recv().await.unwrap().header.timestamp;
        assert_eq!(promoting(), None);
        assert!(host.lock()["recovering"].video.as_ref().unwrap().reserved <= 8000);
        assert_eq!(limited.count(), 0);
        host.quality_feedback(8000, 8000, true, limits_for(8000)).await;
        light(250, 1);
        light(300, 2);
        for stream in [&mut limited, &mut recovering] {
            assert_eq!(stream.recv().await.unwrap().payload.last(), Some(&85));
        }
        assert_eq!(host.lock()["limited"].video.as_ref().unwrap().profile, Light);
        host.quality_feedback(8000, 8000, false, limits_for(8000)).await;
        light(350, 2);
        main(400, 8000);
        let third = healthy.recv().await.unwrap().header.timestamp;
        assert_eq!([second.wrapping_sub(first), third.wrapping_sub(second)], [18000; 2]);
        assert_eq!(recovering.recv().await.unwrap().payload.last(), Some(&81));
        assert!(tokio::time::timeout(Duration::from_millis(300), limited.recv()).await.is_err());
        assert_eq!(limited.count(), 2); // STAP-A + IDR do único quadro leve admitido.
        for id in ["healthy", "recovering"] {
            assert_eq!(host.lock()[id].video.as_ref().unwrap().profile, Main);
        }
        host.close().await;
        for pc in [a, b, c] {
            pc.close().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_binding_does_not_compete_and_rebind_requires_idr() {
    use VideoProfile::Main;
    let (tx, mut signals) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    host.ice.lock().await.put(Instant::now(), Vec::new());
    let (a, mut good) = join(&host, &mut signals, "good").await;
    let (b, mut other) = join(&host, &mut signals, "other").await;
    let routes = host.selected_routes().await;
    let feedback =
        || host.feedback_for_routes(8000, 8000, true, &routes, limits_for(8000), Instant::now());
    assert!(feedback().audience.is_empty());
    host.send_video(Main, idr(0, 81));
    good.recv().await.unwrap();
    other.recv().await.unwrap();
    let mut both = feedback().audience;
    both.sort_unstable();
    assert_eq!(both.len(), 2);
    let binding = host.lock()["other"].video.as_ref().unwrap().binding.clone();
    let codec = binding.lock().unwrap().codec.clone().unwrap();
    let mut invalid = codec.clone();
    invalid.payload_type = 0;
    binding.lock().unwrap().set_codec(Some(invalid));
    assert_eq!(host.audience_status(&both), (2, false));
    host.keyframes[0].store(false, Ordering::Release);
    for ms in [100, 200] {
        host.send_video(Main, idr(ms, 82));
        good.recv().await.unwrap();
        let q = feedback();
        assert_eq!(q.audience.len(), 1);
        assert_eq!(q.ceilings[0], 8000);
        assert!(!q.wants_light);
        assert_eq!(host.audience_status(&q.audience), (2, true));
        assert_eq!(host.lock()["other"].video.as_ref().unwrap().reserved, 0);
        assert!(!host.keyframes[0].load(Ordering::Acquire));
    }
    binding.lock().unwrap().set_codec(None);
    assert_eq!(feedback().audience.len(), 1);
    binding.lock().unwrap().set_codec(Some(codec));
    assert_eq!(feedback().audience.len(), 1);
    let mut delta = idr(300, 83);
    delta.keyframe = false;
    delta.data = vec![0, 0, 1, 0x41, 83];
    host.send_video(Main, delta);
    assert!(host.keyframes[0].load(Ordering::Acquire));
    assert_eq!(feedback().audience.len(), 1);
    host.send_video(Main, idr(400, 84));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), other.recv())
            .await
            .unwrap()
            .unwrap()
            .payload
            .last(),
        Some(&84)
    );
    assert_eq!(feedback().audience.len(), 2);
    host.close().await;
    a.close().await.unwrap();
    b.close().await.unwrap();
}

#[tokio::test]
async fn relay_during_promotion() {
    let (tx, mut signals) = mpsc::unbounded_channel();
    let host = Host::new(
        Server::new("http://127.0.0.1:9").unwrap(),
        "local00".into(),
        String::new(),
        tx,
        Arc::default(),
    )
    .unwrap();
    host.ice.lock().await.put(Instant::now(), Vec::new());
    let (pc, mut packets) = join(&host, &mut signals, "relay").await;
    let (direct, mut healthy) = join(&host, &mut signals, "healthy").await;
    let mut routes = host.selected_routes().await;
    let mut initial = host
        .feedback_for_routes(12000, 12000, true, &routes, limits_for(12000), Instant::now())
        .audience;
    initial.sort_unstable();
    assert_eq!(host.audience_status(&initial), (2, true));
    host.send_video(VideoProfile::Main, idr(0, 81));
    let mut healthy_pts = vec![healthy.recv().await.unwrap().header.timestamp];
    packets.recv().await.unwrap();
    let pending = |profile| {
        host.lock().get_mut("relay").unwrap().video.as_mut().unwrap().pending =
            Some((profile, Instant::now() + Duration::from_secs(5)));
    };
    host.lock().get_mut("relay").unwrap().video.as_mut().unwrap().grant[1] = 2000;
    pending(VideoProfile::Light);
    let mut light = idr(50, 83);
    light.light_generation = Some(0);
    light.bitrate_kbps = 2000;
    host.send_video(VideoProfile::Light, light);
    packets.recv().await.unwrap();
    pending(VideoProfile::Main);
    let before = packets.count();
    assert_eq!(host.audience_status(&initial), (2, false));
    let mut direct_feedback =
        host.feedback_for_routes(12000, 12000, true, &routes, limits_for(12000), Instant::now());
    assert_eq!(direct_feedback.ceilings, [12000, 2000]);
    direct_feedback.audience.sort_unstable();
    assert_eq!(host.audience_status(&direct_feedback.audience), (2, true));
    routes.get_mut("relay").unwrap().1 = true;
    let feedback =
        host.feedback_for_routes(12000, 12000, true, &routes, limits_for(12000), Instant::now());
    assert_eq!(host.audience_status(&direct_feedback.audience), (2, false));
    let mut actual: Vec<_> =
        feedback.audience.iter().map(|&(_, profile, relay)| (profile, relay)).collect();
    actual.sort_unstable();
    // Rota nova invalida o leve até um novo IDR, sem perder a reserva de promoção.
    assert_eq!(actual, [(0, Some(false))]);
    assert!(!feedback.profiles[0].relayed);
    assert!(feedback.wants_light);
    let mut high = idr(100, 82);
    high.bitrate_kbps = 12000;
    host.send_video(VideoProfile::Main, high);
    healthy_pts.push(healthy.recv().await.unwrap().header.timestamp);
    assert!(tokio::time::timeout(Duration::from_millis(300), packets.recv()).await.is_err());
    let relay_packets_above_ceiling = packets.count() - before;
    assert_eq!(relay_packets_above_ceiling, 0);
    report_recovery(&host, "relay", 8000, None).await;
    host.send_video(VideoProfile::Main, idr(150, 84));
    assert_eq!(packets.recv().await.unwrap().payload.last(), Some(&84));
    healthy_pts.push(healthy.recv().await.unwrap().header.timestamp);
    assert!(healthy_pts.windows(2).all(|w| w[1] > w[0]));
    host.close().await;
    direct.close().await.unwrap();
    pc.close().await.unwrap();
}

pub(super) fn idr(ms: u64, marker: u8) -> VideoFrame {
    VideoFrame {
        encoder_format: Some(crate::video::encoder::Format {
            width: 960,
            height: 540,
            fps: 30,
            bitrate_kbps: 8000,
        }),
        // Somente estrutura Annex B: este teste inspeciona o RTP, sem decodificar a imagem.
        data: vec![
            0, 0, 1, 103, 66, 192, 31, 149, 160, 60, 4, 95, 188, 5, 168, 8, 8, 10, 0, 0, 7, 208, 0,
            1, 212, 192, 30, 56, 85, 64, 0, 0, 1, 0x68, 0xce, 0, 0, 1, 0x65, 0xb8, marker,
        ],
        time: Duration::from_millis(ms),
        keyframe: true,
        light_generation: None,
        bitrate_kbps: 8_000,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poor_viewer_switches_on_the_same_rtp_track_without_lowering_the_main_profile() {
    use VideoProfile::{Light, Main};
    let test = async {
        let (tx, mut signals) = mpsc::unbounded_channel();
        let host = Host::new(
            Server::new("http://127.0.0.1:9").unwrap(),
            "local00".into(),
            String::new(),
            tx,
            Arc::default(),
        )
        .unwrap();
        host.ice.lock().await.put(Instant::now(), Vec::new());
        let (direct, mut main) = join_with_ice(&host, &mut signals, "normal", false, false).await;
        let (weak, mut other) = join_with_ice(&host, &mut signals, "weak", false, false).await;
        let routes = host.selected_routes().await;
        for id in ["normal", "weak"] {
            assert!(!routes[id].1, "pré-condição de rota direta: {id}");
        }
        host.send_video(Main, idr(0, 0x51));
        let start_main = main.recv().await.unwrap().header;
        let start_other = other.recv().await.unwrap().header;

        // Sem perda, a fila cheia do fraco precisa repetir em quatro ciclos em 13 s.
        for (weak_full, normal_full, switch) in [
            (true, true, false),
            (false, false, false),
            (true, false, false),
            (true, false, false),
            (true, false, true),
        ] {
            for (id, full) in [("weak", weak_full), ("normal", normal_full)] {
                host.lock().get_mut(id).unwrap().video.as_mut().unwrap().full_in_window = full;
            }
            let feedback = host.quality_feedback(8_000, 8_000, true, limits_for(8_000)).await;
            assert_eq!(feedback.profiles[0].sender_drops, if normal_full { 0.025 } else { 0.0 });
            assert_eq!(feedback.wants_light, switch);
        }
        host.lock().get_mut("weak").unwrap().video.as_mut().unwrap().pending =
            Some((Light, Instant::now()));
        // A troca expirada recomeça a evidência: de novo quatro ciclos de fila cheia.
        for (all_full, retry) in
            [(true, false), (false, false), (false, false), (false, false), (false, true)]
        {
            for (id, full) in [("weak", true), ("normal", all_full)] {
                host.lock().get_mut(id).unwrap().video.as_mut().unwrap().full_in_window = full;
            }
            let feedback = host.quality_feedback(8_000, 8_000, true, limits_for(8_000)).await;
            assert_eq!(feedback.profiles[0].sender_drops, if all_full { 0.025 } else { 0.0 });
            assert_eq!(feedback.wants_light, retry);
        }
        host.quality_feedback(8_000, 8_000, false, limits_for(8_000)).await;

        for _ in 0..2 {
            {
                let reports = host.lock().get("weak").unwrap().reports.clone();
                let mut reports = reports.lock().unwrap();
                reports.record_loss(0.30, Instant::now());
            }
            let feedback = host.quality_feedback(8_000, 8_000, true, limits_for(8_000)).await;
            assert_eq!(feedback.profiles[0].loss, 0.0);
            assert!(!feedback.profiles[0].hold_increase);
        }
        host.light_generation.store(2, Ordering::Release);
        let mut stale = idr(80, 0x54);
        stale.light_generation = Some(1);
        host.send_video(Light, stale);
        let mut incomplete = idr(100, 0x55);
        incomplete.light_generation = Some(2);
        incomplete.data = vec![0, 0, 1, 0x65, 0x55];
        host.send_video(Light, incomplete);
        assert_eq!(host.lock()["weak"].video.as_ref().unwrap().profile, Main);
        let mut light = idr(120, 0x52);
        light.bitrate_kbps = 2000;
        light.light_generation = Some(2);
        host.send_video(Light, light);
        host.send_video(Main, idr(150, 0x53));
        let low = other.recv().await.unwrap();
        let high = main.recv().await.unwrap();
        assert_eq!((low.payload.last(), high.payload.last()), (Some(&0x52), Some(&0x53)));
        assert_eq!(low.header.ssrc, start_other.ssrc);
        assert_eq!(high.header.ssrc, start_main.ssrc);
        assert_eq!(low.header.timestamp.wrapping_sub(start_other.timestamp), 10_800);
        assert_eq!(high.header.timestamp.wrapping_sub(start_main.timestamp), 13_500);
        let feedback = host.quality_feedback(8_000, 8_000, true, limits_for(8_000)).await;
        let mut audience: Vec<_> =
            feedback.audience.iter().map(|&(_, profile, relay)| (profile, relay)).collect();
        audience.sort_unstable();
        assert_eq!(audience, [(0, Some(false)), (1, Some(false))]);
        let unavailable = host.quality_feedback(8_000, 8_000, false, limits_for(8_000)).await;
        assert!(!unavailable.wants_light);
        assert_eq!(unavailable.audience.len(), 1);
        assert_eq!(unavailable.ceilings[0], 8000);
        host.send_video(Main, idr(220, 0x56));
        let back = other.recv().await.unwrap();
        assert_eq!(back.payload.last(), Some(&0x56));
        assert_eq!(back.header.ssrc, start_other.ssrc);
        assert_eq!(back.header.timestamp.wrapping_sub(low.header.timestamp), 9_000);
        assert_eq!(
            host.quality_feedback(8000, 8000, false, limits_for(8000)).await.audience.len(),
            2
        );
        host.close().await;
        direct.close().await.unwrap();
        weak.close().await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(15), test).await.unwrap();
}
