//! Negociação Constrained Baseline do Keep (RFC 6184 §8).
use super::h264::constrained_baseline;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ReceiverCaps {
    level: u8,
    fs: u32,
    mbps: u32,
}

// Ordem de níveis para os perfis da tabela 5; 1b entre 1 e 1.1.
fn level([profile, flags, id]: [u8; 3]) -> Option<u8> {
    constrained_baseline([profile, flags])
        .then_some(match id {
            10 => 9,
            11 if flags & 16 != 0 => 10,
            _ => id,
        })
        .filter(|_| id >= 10)
}

fn limits(rank: u8) -> Option<(u32, u32)> {
    Some(match rank {
        9 | 10 => (99, 1485),
        11 => (396, 3000),
        12 => (396, 6000),
        13 | 20 => (396, 11880),
        21 => (792, 19800),
        22 => (1620, 20250),
        30 => (1620, 40500),
        31 => (3600, 108000),
        32 => (5120, 216000),
        40 | 41 => (8192, 245760),
        42 => (8704, 522240),
        50 => (22080, 589824),
        51 => (36864, 983040),
        52 => (36864, 2073600),
        _ => return None,
    })
}

struct Format<'a> {
    mid: &'a str,
    profile: [u8; 3],
    asymmetric: bool,
    params: HashMap<String, &'a str>,
}

fn single<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn format(sdp: &str, pt: u8, answer: bool) -> Option<Format<'_>> {
    let mut sections = sdp.split("\nm=");
    let session = sections.next()?;
    let media = single(
        session.strip_prefix("m=").into_iter().chain(sections).filter(|s| s.starts_with("video ")),
    )?;
    let mut lines = media.lines();
    let mut fields = lines.next()?.split_ascii_whitespace();
    let pt = pt.to_string();
    if fields.nth(1)?.parse::<u16>().ok()? == 0 || fields.skip(1).filter(|p| *p == pt).count() != 1
    {
        return None;
    }
    let attr = |key: &str| single(lines.clone().filter_map(|l| l.strip_prefix(key)));
    let mid = attr("a=mid:")?;
    let direction =
        |l: &&str| matches!(*l, "a=sendonly" | "a=recvonly" | "a=sendrecv" | "a=inactive");
    let dir = lines.clone().find(direction).or_else(|| session.lines().find(direction));
    if mid.is_empty()
        || session.lines().filter(direction).count() > 1
        || lines.clone().filter(direction).count() > 1
        || matches!(dir, Some("a=inactive"))
        || dir == Some(if answer { "a=sendonly" } else { "a=recvonly" })
        || !attr(&format!("a=rtpmap:{pt} "))?.trim().eq_ignore_ascii_case("H264/90000")
    {
        return None;
    }
    let mut params = HashMap::new();
    for field in attr(&format!("a=fmtp:{pt} "))?.split(';').filter(|s| !s.trim().is_empty()) {
        let (k, v) = field.split_once('=')?;
        if params.insert(k.trim().to_ascii_lowercase(), v.trim()).is_some() {
            return None;
        }
    }
    if params.get("packetization-mode") != Some(&"1") {
        return None;
    }
    let asymmetric = match params.get("level-asymmetry-allowed").copied().unwrap_or("0") {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let hex = params.get("profile-level-id")?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, a, b, c] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some(Format { mid, profile: [a, b, c], asymmetric, params })
}

impl ReceiverCaps {
    #[cfg(test)]
    pub(super) fn answer_summary(answer: &str, pt: u8) -> Option<serde_json::Value> {
        let f = format(answer, pt, true)?;
        let [a, b, c] = f.profile;
        let number = |key| f.params.get(key).and_then(|s| s.parse::<u32>().ok());
        Some(serde_json::json!({
            "profileLevelId":format!("{a:02x}{b:02x}{c:02x}"), "mode":1,
            "asymmetry":f.asymmetric, "maxFs":number("max-fs"), "maxMbps":number("max-mbps"),
            "maxRecvLevel":f.params.get("max-recv-level").filter(|s|s.len()==4 && s.bytes().all(|b|b.is_ascii_hexdigit()))
        }))
    }

    pub(super) fn bound(
        offer: &str,
        answer: &str,
        codec: &super::RTCRtpCodecParameters,
    ) -> Option<Self> {
        let c = &codec.capability;
        if !c.mime_type.eq_ignore_ascii_case(super::MIME_TYPE_H264) || c.clock_rate != 90000 {
            return None;
        }
        let pt = codec.payload_type;
        let rx = format(answer, pt, true)?;
        let mut params = HashMap::new();
        for field in c.sdp_fmtp_line.split(';').filter(|s| !s.trim().is_empty()) {
            let (k, v) = field.split_once('=')?;
            if params.insert(k.trim().to_ascii_lowercase(), v.trim()).is_some() {
                return None;
            }
        }
        if params != rx.params {
            return None;
        }
        Self::new(offer, answer, pt)
    }

    #[cfg(test)]
    pub(super) fn describe(offer: &str, answer: &str, pt: u8) {
        for (label, sdp, is_answer) in [("oferta", offer, false), ("resposta", answer, true)] {
            let fmt = format(sdp, pt, is_answer).unwrap();
            eprintln!(
                "{label}: H264/90000 modo=1 perfil={:02x?} assimetria={}",
                fmt.profile, fmt.asymmetric
            );
        }
    }

    pub(super) fn new(offer: &str, answer: &str, pt: u8) -> Option<Self> {
        let tx = format(offer, pt, false)?;
        let rx = format(answer, pt, true)?;
        let offered = level(tx.profile)?;
        limits(offered)?;
        let common = level(rx.profile)?;
        limits(common)?;
        let asymmetric = tx.asymmetric && rx.asymmetric;
        if tx.mid != rx.mid || (!asymmetric && common > offered) {
            return None;
        }
        let mut level = common;
        if let Some(value) = rx.params.get("max-recv-level") {
            // RFC 6184 §8.1: profile-iop e level_idc, dois bytes em base 16.
            if value.len() != 4 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let [flags, id] = u16::from_str_radix(value, 16).ok()?.to_be_bytes();
            let rank = match (id, flags & 16) {
                (9, 0) | (11, 16) => 10,
                (10, _) => 9,
                (11.., _) => id,
                _ => return None,
            };
            limits(rank)?;
            if rank <= common {
                return None;
            }
            if asymmetric {
                level = rank
            }
        }
        let (fs, mbps) = limits(level)?;
        let extended = |name: &str, base: u32| match rx.params.get(name) {
            None => Some(base),
            Some(v) => v.parse().ok().filter(|&n| n >= base),
        };
        Some(Self { level, fs: extended("max-fs", fs)?, mbps: extended("max-mbps", mbps)? })
    }

    pub(super) fn accepts(&self, sps: [u8; 3], width: u32, height: u32, fps: u32) -> bool {
        // Navegadores que anunciam 3.1 também decodificam 1080p60.
        // Validar o SPS sem usar o nível da resposta como teto de envio.
        let Some(rank) = level(sps) else { return false };
        limits(rank).is_some() && width > 0 && height > 0 && fps > 0
    }
}

#[cfg(test)]
#[test]
fn receiver_caps_31_delivery_formats() {
    use super::{RTCRtpCodecParameters, h264_capability_for};

    let fmtp = "profile-level-id=42e01f;packetization-mode=1;level-asymmetry-allowed=1";
    for pt in [102, 126] {
        let section = |direction: &str| {
            format!(
                "m=video 9 UDP/TLS/RTP/SAVPF {pt}\na=mid:v\na={direction}\n\
                 a=rtpmap:{pt} H264/90000\na=fmtp:{pt} {fmtp}\n"
            )
        };
        let codec = RTCRtpCodecParameters {
            payload_type: pt,
            capability: h264_capability_for(fmtp),
            ..Default::default()
        };
        let caps = ReceiverCaps::bound(&section("sendonly"), &section("recvonly"), &codec).unwrap();
        assert_eq!(caps, ReceiverCaps { level: 31, fs: 3600, mbps: 108000 });

        // Tripletos SPS hipotéticos compatíveis com cada carga, não extraídos do site.
        for (w, h, fps, level, accepted) in [
            (960, 540, 30, 31, true),
            (1280, 636, 29, 31, true),
            (1280, 636, 30, 31, true),
            (1280, 636, 31, 31, true),
            (1218, 714, 30, 31, true),
            (1220, 714, 30, 31, true),
            (1280, 720, 30, 31, true),
            (1280, 720, 60, 32, true),
            (1920, 1080, 30, 40, true),
            (1920, 1080, 60, 42, true),
            (1920, 1080, 60, 43, false),
            (0, 1080, 60, 42, false),
            (1920, 0, 60, 42, false),
            (1920, 1080, 0, 42, false),
        ] {
            assert_eq!(
                caps.accepts([0x42, 0xc0, level], w, h, fps),
                accepted,
                "PT {pt}: {w}×{h}p{fps}, level_idc={level}"
            );
        }
    }
}
