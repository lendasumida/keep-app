//! Sons do Keep, tocados pela saída padrão do Windows.

use std::{f64::consts::TAU, sync::OnceLock};

use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// A transmissão entrou no ar.
    Opened,
    /// A pessoa encerrou a transmissão.
    Closed,
    /// A transmissão não abriu ou caiu sozinha.
    Failed,
    /// Alguém entrou na sala enquanto a transmissão estava no ar.
    Joined,
    MicrophoneMuted,
    MicrophoneUnmuted,
}

const RATE: u32 = 48_000;

/// Toca sem esperar o som terminar; um novo interrompe o anterior.
pub fn play(sound: Sound) {
    if !start(sound) {
        log::warn!("o Windows não tocou o som da transmissão ({sound:?})");
    }
}

fn start(sound: Sound) -> bool {
    // Com `SND_ASYNC` o Windows continua lendo a memória depois da chamada: os arquivos
    // ficam guardados até o programa fechar.
    static FILES: [OnceLock<Vec<u8>>; 6] = [const { OnceLock::new() }; 6];
    let file = FILES[sound as usize].get_or_init(|| wav(sound));
    let flags = SND_MEMORY | SND_ASYNC | SND_NODEFAULT;
    // SAFETY: com `SND_MEMORY` o ponteiro é o de um arquivo WAV inteiro, e não um texto.
    unsafe { PlaySoundW(PCWSTR(file.as_ptr().cast()), None, flags) }.as_bool()
}

fn samples(seconds: f64) -> usize {
    (f64::from(RATE) * seconds).round() as usize
}

fn add(track: &mut [f64], part: impl Iterator<Item = f64>, at: f64) {
    for (sample, value) in track.iter_mut().skip(samples(at)).zip(part) {
        *sample += value;
    }
}

/// O estalo do encaixe: um ruído agudo e muito curto.
fn click(volume: f64, seed: u32) -> impl Iterator<Item = f64> {
    let (mut state, mut previous) = (seed, 0.0);
    (0..samples(0.012)).map(move |i| {
        // Um ruído sempre igual (xorshift), sem sortear a cada vez.
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let value = f64::from(state) / f64::from(u32::MAX) * 2.0 - 1.0;
        // A diferença entre amostras tira os graves.
        let high = value - previous;
        previous = value;
        high * volume * (-(i as f64) / (f64::from(RATE) * 0.0018)).exp()
    })
}

/// Uma nota que bate e some; `harmonic` dá o brilho.
fn note(freq: f64, seconds: f64, volume: f64, harmonic: f64) -> impl Iterator<Item = f64> {
    let total = samples(seconds);
    (0..total).map(move |i| {
        let t = i as f64 / f64::from(RATE);
        let attack = (t / 0.003).min(1.0);
        let release = ((total - i) as f64 / (f64::from(RATE) * 0.008)).min(1.0);
        let decay = (-t / (seconds * 0.35)).exp();
        let wave = (TAU * freq * t).sin() + harmonic * (3.0 * TAU * freq * t).sin();
        wave * volume * attack * release * decay
    })
}

/// O arquivo WAV inteiro: PCM, mono, 16 bits.
fn wav(sound: Sound) -> Vec<u8> {
    let track = match sound {
        // Dois encaixes, com a nota subindo.
        Sound::Opened => {
            let mut track = vec![0.0; samples(0.36)];
            add(&mut track, click(0.30, 0x1234_5678), 0.000);
            add(&mut track, note(1046.5, 0.07, 0.22, 0.25), 0.004);
            add(&mut track, click(0.40, 0x9E37_79B9), 0.085);
            add(&mut track, note(1568.0, 0.24, 0.30, 0.25), 0.089);
            track
        }
        // Um desencaixe, com a nota descendo.
        Sound::Closed => {
            let mut track = vec![0.0; samples(0.34)];
            add(&mut track, click(0.35, 0x2545_F491), 0.000);
            add(&mut track, note(1318.5, 0.08, 0.24, 0.25), 0.004);
            add(&mut track, note(784.0, 0.22, 0.28, 0.25), 0.095);
            track
        }
        // Duas notas graves, sem estalo.
        Sound::Failed => {
            let mut track = vec![0.0; samples(0.50)];
            add(&mut track, note(311.1, 0.15, 0.34, 0.45), 0.000);
            add(&mut track, note(220.0, 0.30, 0.38, 0.45), 0.170);
            track
        }
        // Uma campainha curta, distinta dos estalos de ligar e desligar.
        Sound::Joined => {
            let mut track = vec![0.0; samples(0.25)];
            add(&mut track, note(659.3, 0.10, 0.25, 0.12), 0.000);
            add(&mut track, note(880.0, 0.16, 0.27, 0.12), 0.080);
            track
        }
        Sound::MicrophoneMuted => {
            return include_bytes!("../assets/sound/microphone-muted.wav").to_vec();
        }
        Sound::MicrophoneUnmuted => {
            return include_bytes!("../assets/sound/microphone-unmuted.wav").to_vec();
        }
    };
    let data = track.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + data as usize);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes()); // PCM
    file.extend_from_slice(&1u16.to_le_bytes()); // mono
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes por segundo
    file.extend_from_slice(&2u16.to_le_bytes()); // bytes por amostra
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for sample in track {
        let value = (sample.clamp(-1.0, 1.0) * f64::from(i16::MAX)) as i16;
        file.extend_from_slice(&value.to_le_bytes());
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(bytes: &[u8]) -> u32 {
        bytes.iter().rev().fold(0, |total, byte| total << 8 | u32::from(*byte))
    }

    /// Para ouvir: `cargo test --lib hear_the_sounds -- --ignored`.
    #[test]
    #[ignore = "toca de verdade pela saída de som"]
    fn hear_the_sounds() {
        for sound in [
            Sound::Opened,
            Sound::Closed,
            Sound::Failed,
            Sound::Joined,
            Sound::MicrophoneMuted,
            Sound::MicrophoneUnmuted,
        ] {
            assert!(start(sound), "{sound:?}");
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }

    #[test]
    fn each_sound_is_a_short_wave_file() {
        let cases = [
            (Sound::Opened, 0.36),
            (Sound::Closed, 0.34),
            (Sound::Failed, 0.50),
            (Sound::Joined, 0.25),
            (Sound::MicrophoneMuted, 0.407),
            (Sound::MicrophoneUnmuted, 0.45825),
        ];
        for (sound, seconds) in cases {
            let file = wav(sound);
            assert_eq!(file.get(0..4), Some(&b"RIFF"[..]), "{sound:?}");
            assert_eq!(&file[8..16], b"WAVEfmt ");
            assert_eq!(number(&file[4..8]) as usize, file.len() - 8);
            // PCM, mono, 48 kHz, 16 bits.
            assert_eq!((number(&file[20..22]), number(&file[22..24])), (1, 1));
            assert_eq!((number(&file[24..28]), number(&file[28..32])), (48_000, 96_000));
            assert_eq!((number(&file[32..34]), number(&file[34..36])), (2, 16));
            assert_eq!(&file[36..40], b"data");
            assert_eq!(number(&file[40..44]) as usize, file.len() - 44);
            assert_eq!((file.len() - 44) / 2, (48_000.0_f64 * seconds).round() as usize);
            let peak = file[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| i16::from_le_bytes(*pair).unsigned_abs())
                .max()
                .unwrap();
            // Audível sem estourar.
            assert!((6_500..26_000).contains(&peak), "{sound:?}: {peak}");
        }
        assert_ne!(wav(Sound::Opened), wav(Sound::Closed));
        assert_ne!(wav(Sound::Closed), wav(Sound::Failed));
        assert_ne!(wav(Sound::MicrophoneMuted), wav(Sound::MicrophoneUnmuted));
    }
}
