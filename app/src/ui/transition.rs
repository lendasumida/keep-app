//! "Dissolver em pixels" entre telas: blocos cobrem a área, a tela troca e eles se desfazem.
//! Só pede quadros enquanto acontece.

use std::ffi::c_void;

use eframe::egui::{Painter, Rect, pos2, vec2};
use windows::{
    Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    },
    core::BOOL,
};

use super::{Screen, widgets::BACKGROUND};

/// Segundos, da primeira à última peça.
pub(super) const DURATION: f64 = 0.24;
/// O lado de cada bloco.
pub(super) const CELL: f32 = 16.0;
/// Quadros para cobrir, e outros tantos para descobrir.
const STEPS: usize = 5;

pub(super) struct Transition {
    /// A tela que fica à vista até a metade.
    pub from: Screen,
    pub started: f64,
}

/// De 0 a 1; `None` quando acabou.
pub(super) fn progress(transition: &Transition, now: f64) -> Option<f32> {
    let progress = (now - transition.started) / DURATION;
    (progress < 1.0).then_some(progress.max(0.0) as f32)
}

pub(super) fn shows_destination(progress: f32) -> bool {
    progress >= 0.5
}

/// Os blocos cobertos, na ordem embaralhada de `seed`. Os primeiros a cobrir são os
/// primeiros a sair.
pub(super) fn covered(cells: usize, progress: f32, seed: u64) -> Vec<usize> {
    let scaled = progress.clamp(0.0, 1.0) * 2.0 * STEPS as f32;
    let frame = scaled as usize;
    let mut order: Vec<usize> = (0..cells).collect();
    order.sort_by_key(|&cell| shuffle(seed ^ cell as u64));
    if frame < STEPS {
        order.truncate(cells * frame / STEPS);
    } else {
        let gone = cells * (frame - STEPS) / STEPS;
        order.drain(..gone);
    }
    order
}

/// O misturador do SplitMix64: espalha números seguidos.
fn shuffle(value: u64) -> u64 {
    let mut z = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Pinta os blocos de agora sobre `area`.
pub(super) fn paint(painter: &Painter, area: Rect, progress: f32, seed: u64) {
    let columns = (area.width() / CELL).ceil() as usize;
    let rows = (area.height() / CELL).ceil() as usize;
    for cell in covered(columns * rows, progress, seed) {
        let at = pos2((cell % columns) as f32, (cell / columns) as f32);
        let min = area.min + vec2(at.x * CELL, at.y * CELL);
        let block = Rect::from_min_size(min, vec2(CELL, CELL)).intersect(area);
        painter.rect_filled(block, 0.0, BACKGROUND);
    }
}

/// "Efeitos de animação" do Windows; sem resposta, valem como ligados.
pub(super) fn animations_enabled() -> bool {
    let mut enabled = BOOL(1);
    // SAFETY: esta consulta só escreve um BOOL no ponteiro, que vive até ela voltar.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_err() || enabled.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dissolve_covers_everything_halfway_and_nothing_at_the_ends() {
        let n = 28 * 45;
        assert!(covered(n, 0.0, 7).is_empty());
        assert_eq!(covered(n, 0.5, 7).len(), n);
        assert!(covered(n, 1.0, 7).is_empty());
        let (a, b) = (covered(n, 0.2, 7), covered(n, 0.4, 7));
        assert!(a.iter().all(|i| b.contains(i)), "na ida, o que cobriu continua coberto");
        let (c, d) = (covered(n, 0.6, 7), covered(n, 0.8, 7));
        assert!(d.len() < c.len() && d.iter().all(|i| c.contains(i)), "na volta, só sai");
        assert_eq!(covered(n, 0.3, 7), covered(n, 0.3, 7));
    }

    #[test]
    fn the_transition_ends_on_time() {
        let transition = Transition { from: Screen::Stream, started: 10.0 };
        assert!(progress(&transition, 10.1).is_some());
        assert_eq!(progress(&transition, 10.0 + DURATION + 0.01), None);
    }
}
