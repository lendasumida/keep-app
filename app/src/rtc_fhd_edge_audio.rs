//! Gerador de memória exclusivo da bancada RTC local. Sem captura ou monitoramento físico.
use crate::audio::{CHANNELS, FRAME_LEN, SAMPLE_RATE, opus::OpusEncoder};
use anyhow::{Result, bail};

pub(super) struct Pilot {
    encoder: OpusEncoder,
    samples: [f32; FRAME_LEN],
}

impl Pilot {
    pub(super) fn source(requested: Option<&str>, stun: bool) -> Result<Option<Self>> {
        match requested {
            None | Some("0") => return Ok(None),
            Some("1") if !stun => {}
            _ => {
                bail!("KEEP_TEST_AUDIO_PILOT requer 0 ou 1 e o piloto exige STUN externo desligado")
            }
        }
        let period = SAMPLE_RATE as usize / 375;
        let samples = std::array::from_fn(|i| {
            let sample = i / CHANNELS % period;
            0.003 * (std::f32::consts::TAU * sample as f32 / period as f32).sin()
        });
        Ok(Some(Self { encoder: OpusEncoder::new()?, samples }))
    }

    pub(super) fn packet(&mut self) -> Result<Vec<u8>> {
        let packet = self.encoder.encode(&self.samples)?;
        // 375 Hz em blocos de 20 ms equivale a 7,5 ciclos. Preservar a fase
        // sem acumular erro de ponto flutuante durante ensaios longos.
        for sample in &mut self.samples {
            *sample = -*sample;
        }
        Ok(packet)
    }
}

#[test]
fn edge_audio_pilot_never_starts_by_default_or_on_an_external_stun_test() {
    assert!(Pilot::source(None, true).unwrap().is_none());
    assert!(Pilot::source(Some("0"), false).unwrap().is_none());
    assert!(Pilot::source(Some("1"), true).is_err());
    assert!(Pilot::source(Some("yes"), false).is_err());
}

#[test]
fn edge_audio_pilot_keeps_stereo_and_phase_across_twenty_millisecond_packets() {
    let mut source = Pilot::source(Some("1"), false).unwrap().unwrap();
    assert_eq!(SAMPLE_RATE, 48_000);
    for sign in [1.0, -1.0, 1.0] {
        // Os picos em 32 e 96 são separados por meio período (64 amostras).
        assert_eq!(source.samples.len(), 1_920);
        assert!(source.samples.as_chunks::<2>().0.iter().all(|pair| pair[0] == pair[1]));
        assert!((source.samples[32 * 2] - sign * 0.003).abs() < 1e-7);
        assert!((source.samples[96 * 2] + sign * 0.003).abs() < 1e-7);
        assert!((source.samples[928 * 2] - sign * 0.003).abs() < 1e-7);
        assert!(source.packet().unwrap().len() > 3);
    }
}
