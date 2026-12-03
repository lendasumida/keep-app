//! Leitura mínima de H.264 no formato Annex B.

/// Tipos das unidades NAL, na ordem em que aparecem.
pub fn nal_types(data: &[u8]) -> impl Iterator<Item = u8> {
    data.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 0x1f)
}

pub fn is_keyframe(data: &[u8]) -> bool {
    nal_types(data).any(|t| t == 5)
}

/// SPS e PPS: parâmetros que o decodificador precisa antes de um quadro completo.
pub fn has_parameter_sets(data: &[u8]) -> bool {
    let (mut sps, mut pps) = (false, false);
    for nal in nal_types(data) {
        match nal {
            7 => sps = true,
            8 => pps = true,
            _ => {}
        }
        if sps && pps {
            return true;
        }
    }
    false
}

/// Extrai as unidades SPS (7) e PPS (8), com seus códigos de início Annex B, quando ambas
/// estão presentes. Útil como reserva caso o encoder não informe `MF_MT_MPEG_SEQUENCE_HEADER`.
pub fn extract_parameter_sets(data: &[u8]) -> Option<Vec<u8>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
            if i + 4 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    let mut out = Vec::new();
    let (mut sps, mut pps) = (false, false);
    for (idx, &(start, payload)) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).map_or(data.len(), |&(next, _)| next);
        if payload >= end {
            continue;
        }
        match data[payload] & 0x1f {
            7 => {
                sps = true;
                out.extend_from_slice(&data[start..end]);
            }
            8 => {
                pps = true;
                out.extend_from_slice(&data[start..end]);
            }
            _ => {}
        }
    }
    (sps && pps).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_nal_units_with_both_start_codes() {
        let key = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3];
        assert_eq!(nal_types(&key).collect::<Vec<_>>(), [7, 8, 5]);
        assert!(is_keyframe(&key) && has_parameter_sets(&key));
        assert_eq!(extract_parameter_sets(&key), Some(vec![0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2]));
        let sps_only = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 3];
        assert!(!has_parameter_sets(&sps_only));
        assert_eq!(extract_parameter_sets(&sps_only), None);
        let delta = [0, 0, 0, 1, 0x41, 9];
        assert!(!is_keyframe(&delta) && !has_parameter_sets(&delta));
    }
}
