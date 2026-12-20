//! Leitura mínima de H.264 no formato Annex B.

/// Tipos das unidades NAL, na ordem em que aparecem.
pub fn nal_types(data: &[u8]) -> impl Iterator<Item = u8> {
    data.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 0x1f)
}

pub fn is_keyframe(data: &[u8]) -> bool {
    nal_types(data).any(|t| t == 5)
}

/// SPS e PPS precisam chegar antes da primeira NAL que contém imagem.
pub fn has_parameter_sets(data: &[u8]) -> bool {
    let mut sets = 0;
    for kind in nal_types(data) {
        match kind {
            7 => sets |= 1,
            8 => sets |= 2,
            1..=5 => break,
            _ => {}
        }
    }
    sets == 3
}

/// webrtc 0.17: MTU 1200 menos o cabeçalho RTP, também usado no envio WHIP.
pub(crate) const RTP_PAYLOAD: usize = 1188;

/// O payloader agrega SPS/PPS em um STAP-A; um cabeçalho grande demais é omitido.
pub(crate) fn can_start_track(data: &[u8]) -> bool {
    const STAP_OVERHEAD: usize = 5;
    let mut starts = data
        .windows(3)
        .enumerate()
        .filter_map(|(at, code)| (code == [0, 0, 1]).then_some(at + 3))
        .peekable();
    let (mut sps, mut pps) = (None, None);
    while let Some(start) = starts.next() {
        let Some(header) = data.get(start) else { break };
        let end = starts.peek().map_or(data.len(), |next| next.saturating_sub(3));
        let len = data
            .get(start..end)
            .map_or(0, |nal| nal.len() - nal.iter().rev().take_while(|&&byte| byte == 0).count());
        match header & 0x1f {
            7 => sps = Some(len),
            8 => pps = Some(len),
            5 => return sps.zip(pps).is_some_and(|(a, b)| a + b + STAP_OVERHEAD <= RTP_PAYLOAD),
            1..=4 => break,
            _ => {}
        }
    }
    false
}

struct Bits<I>(I);
impl<I: Iterator<Item = u8>> Bits<I> {
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut value = 0;
        for _ in 0..n {
            value = (value << 1) | u32::from(self.0.next()?);
        }
        Some(value)
    }
    fn flag(&mut self) -> Option<bool> {
        Some(self.0.next()? != 0)
    }
    fn ue(&mut self) -> Option<u32> {
        let n = self.0.by_ref().take(32).position(|b| b == 1)?;
        Some((1u32 << n) - 1 + self.read(n)?)
    }
    fn hrd(&mut self) -> Option<()> {
        let count = self.ue()?;
        if count > 31 {
            return None;
        }
        self.read(8)?;
        for _ in 0..=count {
            self.ue()?;
            self.ue()?;
            self.flag()?;
        }
        self.read(20)?;
        Some(())
    }
    // Percorrer também os opcionais: um prefixo que já contém dimensões
    // ainda pode ser um SPS truncado (H.264, apêndice E).
    fn vui(&mut self) -> Option<()> {
        if self.flag()? && self.read(8)? == 255 {
            self.read(32)?;
        }
        if self.flag()? {
            self.flag()?;
        }
        if self.flag()? {
            self.read(4)?;
            if self.flag()? {
                self.read(24)?;
            }
        }
        if self.flag()? {
            self.ue()?;
            self.ue()?;
        }
        if self.flag()? {
            if self.read(32)? == 0 || self.read(32)? == 0 {
                return None;
            }
            self.flag()?;
        }
        let nal = self.flag()?;
        if nal {
            self.hrd()?;
        }
        let vcl = self.flag()?;
        if vcl {
            self.hrd()?;
        }
        if nal || vcl {
            self.flag()?;
        }
        self.flag()?;
        if self.flag()? {
            self.flag()?;
            for _ in 0..6 {
                self.ue()?;
            }
        }
        Some(())
    }
    fn sps(&mut self, width: u32, height: u32) -> Option<u32> {
        let profile = self.read(8)? as u8;
        let flags = self.read(8)? as u8;
        if !constrained_baseline([profile, flags]) || self.read(8)? == 0 {
            return None;
        }
        let id = self.ue()?;
        if id > 31 || self.ue()? > 12 {
            return None;
        }
        match self.ue()? {
            0 if self.ue()? <= 12 => (),
            1 => {
                self.flag()?;
                self.ue()?;
                self.ue()?;
                let cycle = self.ue()?;
                if cycle > 255 {
                    return None;
                }
                for _ in 0..cycle {
                    self.ue()?;
                }
            }
            2 => (),
            _ => return None,
        }
        if self.ue()? > 16 {
            return None;
        }
        self.flag()?;
        let w = self.ue()?.checked_add(1)?;
        let h = self.ue()?.checked_add(1)?;
        if !self.flag()? || (w, h) != (width.div_ceil(16), height.div_ceil(16)) {
            return None;
        }
        self.flag()?;
        let (mut x, mut y) = (0, 0);
        if self.flag()? {
            x = self.ue()?.checked_add(self.ue()?)?.checked_mul(2)?;
            y = self.ue()?.checked_add(self.ue()?)?.checked_mul(2)?;
        }
        if w.checked_mul(16)?.checked_sub(x)? != width
            || h.checked_mul(16)?.checked_sub(y)? != height
        {
            return None;
        }
        if self.flag()? {
            self.vui()?;
        }
        if !self.flag()? || self.0.by_ref().any(|bit| bit != 0) {
            return None;
        }
        Some(id)
    }
}

// Os encoders locais emitem um único par. Não adivinhar qual está ativo.
pub(crate) fn active_sps(data: &[u8], width: u32, height: u32) -> Option<[u8; 3]> {
    if !can_start_track(data) {
        return None;
    }
    let mut starts = data
        .windows(3)
        .enumerate()
        .filter_map(|(i, b)| (b == [0, 0, 1]).then_some(i + 3))
        .peekable();
    let mut sps = None;
    let mut pps = None;
    let mut idr = false;
    while let Some(start) = starts.next() {
        let end = starts.peek().map_or(data.len(), |n| n - 3);
        let (&header, bytes) = data.get(start..end)?.split_first()?;
        if header & 128 != 0 {
            return None;
        }
        // Os primeiros campos ue(v) cabem no prefixo; remover prevention bytes.
        let mut zeros = 0;
        let bits = bytes
            .iter()
            .take(if header & 31 == 7 { bytes.len() } else { 32 })
            .copied()
            .filter(|&b| {
                let skip = zeros >= 2 && b == 3;
                zeros = if b == 0 { zeros + 1 } else { 0 };
                !skip
            })
            .flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1));
        let mut bits = Bits(bits);
        match header & 31 {
            7 if sps.is_none() && !idr => {
                sps = Some(bits.sps(width, height)?);
            }
            8 if pps.is_none() && !idr => {
                pps = Some(bits.ue()?);
                if bits.ue()? != sps? {
                    return None;
                }
            }
            5 => {
                bits.ue()?;
                if !matches!(bits.ue()?, 2 | 7) || bits.ue()? != pps? {
                    return None;
                }
                idr = true;
            }
            6 | 9..=12 => (),
            _ => return None,
        }
    }
    if !idr {
        return None;
    }
    sps_triplet(data)
}

pub(crate) fn sps_triplet(data: &[u8]) -> Option<[u8; 3]> {
    let mut units = data.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]);
    let (at, _) = units.find(|(i, _)| data.get(i + 3).is_some_and(|b| b & 31 == 7))?;
    let end = units.next().map_or(data.len(), |(i, _)| i);
    let payload = data.get(at + 4..end)?;
    let bytes = payload.get(..3)?;
    // O zero extra de um prefixo de quatro bytes não é um nível.
    (bytes[2] != 0).then_some([bytes[0], bytes[1], bytes[2]])
}

pub(crate) fn constrained_baseline([profile, constraints]: [u8; 2]) -> bool {
    // RFC 6184, tabela 5: x1xx0000, 1xxx0000 e 11xx0000.
    match profile {
        0x42 => constraints & 0x4f == 0x40,
        0x4d => constraints & 0x8f == 0x80,
        0x58 => constraints & 0xcf == 0xc0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sps_triplet_reads_annex_b() {
        assert_eq!(sps_triplet(&[0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1f]), Some([0x42, 0xe0, 0x1f]));
        assert_eq!(sps_triplet(&[0, 0, 1, 0x67, 0x64, 0, 42]), Some([0x64, 0, 42]));
        assert_eq!(sps_triplet(&[0, 0, 1, 0x67, 0x42, 0xe0]), None);
        assert_eq!(sps_triplet(&[0, 0, 1, 0x67, 0x42, 0xe0, 0, 0, 1, 0x68]), None);
        assert_eq!(sps_triplet(&[0, 0, 1, 0x67, 0x42, 0xe0, 0, 0, 0, 1, 0x68]), None);
    }

    #[test]
    fn constrained_baseline_accepts_equivalent_signatures_only() {
        for pair in [[0x42, 0xc0], [0x42, 0xe0], [0x42, 0x40], [0x4d, 0x80], [0x58, 0xc0]] {
            assert!(constrained_baseline(pair));
        }
        for pair in [[0x42, 0x80], [0x42, 0xc1], [0x4d, 0x40], [0x58, 0x80], [0x64, 0]] {
            assert!(!constrained_baseline(pair));
        }
    }

    #[test]
    fn finds_nal_units_with_both_start_codes() {
        let key = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3];
        assert_eq!(nal_types(&key).collect::<Vec<_>>(), [7, 8, 5]);
        assert!(is_keyframe(&key) && has_parameter_sets(&key));
        let delta = [0, 0, 0, 1, 0x41, 9];
        assert!(!is_keyframe(&delta) && !has_parameter_sets(&delta));
    }

    #[test]
    fn a_switch_point_requires_both_parameter_sets_before_the_idr() {
        assert!(!has_parameter_sets(&[0, 0, 1, 0x67, 0, 0, 1, 0x65]));
        assert!(!has_parameter_sets(&[0, 0, 1, 0x67, 0, 0, 1, 0x65, 0, 0, 1, 0x68]));
        assert!(has_parameter_sets(&[0, 0, 1, 0x67, 0, 0, 1, 0x68, 0, 0, 1, 0x65]));
        assert!(can_start_track(&[0, 0, 1, 0x67, 0, 0, 1, 0x68, 0, 0, 1, 0x65]));
        let mut oversized = vec![0, 0, 1, 0x67];
        oversized.extend(std::iter::repeat_n(0x56, 1188));
        oversized.extend([0, 0, 1, 0x68, 0, 0, 1, 0x65]);
        assert!(!can_start_track(&oversized));
    }
}
