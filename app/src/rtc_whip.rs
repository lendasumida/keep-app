//! Um único escritor RTP de vídeo por publicação WHIP. O áudio tem sua própria fila.
use super::{VideoClock, VideoFrame, h264, keyframe_sps};
use bytes::Bytes;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until},
};
use webrtc::{
    rtp::{
        codecs::h264::H264Payloader,
        extension::{HeaderExtension, abs_send_time_extension::AbsSendTimeExtension},
        header::Header,
        packet::Packet,
        packetizer::Payloader,
    },
    track::track_local::track_local_static_rtp::TrackLocalStaticRTP,
};

const REFRESH: Duration = Duration::from_secs(1);

struct Pacer {
    next: Instant,
}

impl Pacer {
    async fn pace(&mut self, bytes: usize, kbps: u32) {
        // Agrupar alguns pacotes por despertar. Limitar o crédito após uma pausa
        // para não despejar na rede o IDR inteiro quando a tela volta a mudar.
        const BATCH: Duration = Duration::from_millis(2);
        if self.next.saturating_duration_since(Instant::now()) >= BATCH {
            sleep_until(self.next).await;
        }
        // O encoder controla a média. Permitir o dobro no pico deixa espaço para
        // escoar um quadro grande enquanto o encoder produz os próximos.
        let rate = kbps.clamp(crate::bitrate::FLOOR_KBPS, crate::session::VPS_CEILING_KBPS);
        let cost = Duration::from_nanos(bytes as u64 * 8_000_000 / (2 * u64::from(rate)));
        self.next = self.next.max(Instant::now() - BATCH) + cost;
    }
}

pub(super) async fn publish_video(
    track: Arc<TrackLocalStaticRTP>,
    wanted: Arc<AtomicBool>,
    mut frames: mpsc::Receiver<VideoFrame>,
) {
    let mut writer = Writer {
        track,
        sequence: rand::random(),
        timestamp: rand::random(),
        clock: VideoClock::default(),
        pacer: Pacer { next: Instant::now() },
    };
    let mut needs_idr = true;
    let mut refresh = Instant::now() + REFRESH;
    loop {
        let frame = tokio::select! {
            _ = sleep_until(refresh) => {
                // Mesmo sem outra captura. O KeyframeGate agrupa com PLI e FIR.
                wanted.store(true, Ordering::Release);
                refresh = Instant::now() + REFRESH;
                continue;
            }
            next = frames.recv() => match next {
                Some(frame) => frame,
                None => break,
            },
        };
        if needs_idr && !frame.keyframe {
            continue;
        }
        let idr = frame.keyframe;
        let started = Instant::now();
        let bytes = frame.data.len();
        let sent = writer.send(frame).await;
        needs_idr = !sent;
        if !sent {
            wanted.store(true, Ordering::Release);
        } else if idr {
            refresh = Instant::now() + REFRESH;
        }
        if idr || !sent {
            log::debug!(target: "keep::video_diagnostics",
                "VPS idr={idr} completo={sent} bytes={bytes} envio_ms={}", started.elapsed().as_millis());
        }
    }
}

struct Writer {
    track: Arc<TrackLocalStaticRTP>,
    sequence: u16,
    timestamp: u32,
    clock: VideoClock,
    pacer: Pacer,
}

impl Writer {
    async fn send(&mut self, frame: VideoFrame) -> bool {
        if (frame.keyframe && keyframe_sps(&frame).is_none())
            || self.track.all_binding_paused().await
        {
            return false;
        }
        let Ok(payloads) =
            H264Payloader::default().payload(h264::RTP_PAYLOAD, &Bytes::from(frame.data))
        else {
            return false;
        };
        let count = payloads.len();
        self.timestamp = self.timestamp.wrapping_add(self.clock.advance(frame.time) as u32);
        // Sem prazo no meio de um FU-A. Numerar só na hora de escrever:
        // em caso de erro, a cauda não enviada não cria lacunas artificiais.
        for (i, payload) in payloads.into_iter().enumerate() {
            self.pacer.pace(payload.len() + 12, frame.bitrate_kbps).await;
            self.sequence = self.sequence.wrapping_add(1);
            let packet = Packet {
                header: Header {
                    version: 2,
                    marker: i + 1 == count,
                    sequence_number: self.sequence,
                    timestamp: self.timestamp,
                    // SSRC e payload type vêm do vínculo negociado da trilha.
                    ..Default::default()
                },
                payload,
            };
            let sent_at =
                HeaderExtension::AbsSendTime(AbsSendTimeExtension::new(SystemTime::now()));
            let written = self.track.write_rtp_with_extensions(&packet, &[sent_at]).await;
            if !matches!(written, Ok(n) if n > 0) {
                return false;
            }
        }
        count > 0
    }
}
