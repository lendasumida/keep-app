//! Sons do Keep, tocados pela saída padrão do Windows.

use windows::{
    Win32::Media::Audio::{
        PlaySoundW, SND_ASYNC, SND_FLAGS, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP,
    },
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
    VoiceMuted,
    VoiceUnmuted,
}

/// Toca sem esperar o som terminar; um novo interrompe o anterior. A exceção são
/// as entradas, que não interrompem uma confirmação ou falha que ainda está tocando.
pub fn play(sound: Sound) {
    if !start(sound) {
        if sound == Sound::Joined {
            log::debug!("entrada sem som: saída ocupada ou indisponível");
        } else {
            log::warn!("o Windows não tocou o som da transmissão ({sound:?})");
        }
    }
}

fn sound_flags(sound: Sound) -> SND_FLAGS {
    let flags = SND_MEMORY | SND_ASYNC | SND_NODEFAULT;
    if sound == Sound::Joined { flags | SND_NOSTOP } else { flags }
}

fn start(sound: Sound) -> bool {
    let file = wav(sound);
    // SAFETY: SND_MEMORY recebe o arquivo WAV inteiro. Os bytes embutidos
    // continuam válidos até depois do fim da reprodução assíncrona.
    unsafe { PlaySoundW(PCWSTR(file.as_ptr().cast()), None, sound_flags(sound)) }.as_bool()
}

fn wav(sound: Sound) -> &'static [u8] {
    match sound {
        Sound::Opened => include_bytes!("../assets/sound/keep-abriu.wav"),
        Sound::Closed => include_bytes!("../assets/sound/keep-encerrou.wav"),
        Sound::Failed => include_bytes!("../assets/sound/keep-falhou.wav"),
        Sound::Joined => include_bytes!("../assets/sound/keep-entrou.wav"),
        Sound::MicrophoneMuted => include_bytes!("../assets/sound/keep-mic-off.wav"),
        Sound::MicrophoneUnmuted => include_bytes!("../assets/sound/keep-mic-on.wav"),
        Sound::VoiceMuted => include_bytes!("../assets/sound/microphone-muted.wav"),
        Sound::VoiceUnmuted => include_bytes!("../assets/sound/microphone-unmuted.wav"),
    }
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
            Sound::VoiceMuted,
            Sound::VoiceUnmuted,
        ] {
            assert!(start(sound), "{sound:?}");
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }

    #[test]
    fn caramelo_only_social_cues_yield_to_an_active_sound() {
        assert!(sound_flags(Sound::Joined).contains(SND_NOSTOP));
        for event in [
            Sound::Failed,
            Sound::MicrophoneMuted,
            Sound::MicrophoneUnmuted,
            Sound::Opened,
            Sound::Closed,
        ] {
            assert!(!sound_flags(event).contains(SND_NOSTOP));
        }
    }

    #[test]
    fn caramelo_leaves_headroom_and_avoids_edges() {
        for sound in [
            Sound::Opened,
            Sound::Closed,
            Sound::Failed,
            Sound::Joined,
            Sound::MicrophoneMuted,
            Sound::MicrophoneUnmuted,
        ] {
            let file = wav(sound);
            let pcm = &file[44..];
            assert!(pcm.starts_with(&[0, 0]) && pcm.ends_with(&[0, 0]), "{sound:?}");
            let peak = pcm
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| i16::from_le_bytes(*s).unsigned_abs())
                .max()
                .unwrap();
            assert!((4000..13000).contains(&peak), "{sound:?}, pico {peak}");
            if matches!(sound, Sound::MicrophoneMuted | Sound::MicrophoneUnmuted) {
                assert!(pcm.len() <= 2 * 48 * 180, "o atalho do mic deve responder brevemente");
            }
        }
    }

    #[test]
    fn each_sound_is_a_short_wave_file() {
        let cases = [
            (Sound::Opened, 0.332),
            (Sound::Closed, 0.244),
            (Sound::Failed, 0.375),
            (Sound::Joined, 0.133),
            (Sound::MicrophoneMuted, 0.108),
            (Sound::MicrophoneUnmuted, 0.161),
            (Sound::VoiceMuted, 0.407),
            (Sound::VoiceUnmuted, 0.45825),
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
            assert!((4_000..26_000).contains(&peak), "{sound:?}: {peak}");
        }
        assert_ne!(wav(Sound::Opened), wav(Sound::Closed));
        assert_ne!(wav(Sound::Closed), wav(Sound::Failed));
        assert_ne!(wav(Sound::MicrophoneMuted), wav(Sound::MicrophoneUnmuted));
    }
}
