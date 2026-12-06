//! Contas de tamanho do vídeo.

use windows::Win32::Foundation::RECT;

/// Menor quadro que os encoders de hardware aceitam com folga.
const MIN_WIDTH: u32 = 320;
const MIN_HEIGHT: u32 = 240;

/// Tamanho do vídeo para uma fonte: cabe na caixa, mantém a proporção, nunca amplia
/// além do mínimo e tem lados pares.
pub fn output_size(source: (u32, u32), bounds: (u32, u32)) -> (u32, u32) {
    let (width, height) = (f64::from(source.0.max(1)), f64::from(source.1.max(1)));
    // Monitor em pé usa a caixa em pé.
    let bounds = if source.1 > source.0 { (bounds.1, bounds.0) } else { bounds };
    let scale = (f64::from(bounds.0) / width).min(f64::from(bounds.1) / height).min(1.0);
    let even = |value: f64, min: u32| ((value.round() as u32).max(min)) & !1;
    (even(width * scale, MIN_WIDTH), even(height * scale, MIN_HEIGHT))
}

/// Formato para o qual a imagem é esticada.
const WIDE: (u32, u32) = (16, 9);

/// Imagem deitada e mais estreita que 16:9, como 4:3, 5:4 e 16:10: a que dá para esticar.
fn narrow((width, height): (u32, u32)) -> bool {
    width > height && u64::from(width) * 9 < u64::from(height) * 16
}

/// Tamanho do vídeo, com a opção de esticar. A imagem esticada vira 16:9 com, no
/// máximo, a mesma quantidade de pixels que teria sem esticar, para não custar mais.
pub fn video_size(source: (u32, u32), bounds: (u32, u32), stretch: bool) -> (u32, u32) {
    let natural = output_size(source, bounds);
    if !(stretch && narrow(source)) {
        return natural;
    }
    let width = (f64::from(natural.0) * f64::from(natural.1) * 16.0 / 9.0).sqrt();
    let even = |value: f64| (value as u32) & !1;
    (even(width), even(width * 9.0 / 16.0))
}

/// Folga para sobras de arredondamento, que não valem um encoder e um keyframe novos.
const SLACK: u32 = 4;

/// Se vale abrir outro vídeo para uma fonte que agora tem o tamanho `source`. Com
/// `stretch`, que preenche o quadro de qualquer jeito, só para ganhar pixels. Sem ele,
/// para a imagem ganhar nitidez ou, abaixo do limite, para tirar as barras de uma
/// proporção nova. Encolher mantendo a proporção nunca conta.
pub fn worth_reopening(
    source: (u32, u32),
    current: (u32, u32),
    bounds: (u32, u32),
    stretch: bool,
) -> bool {
    let wanted = video_size(source, bounds, stretch);
    if stretch {
        return wanted.0 * wanted.1 > current.0 * current.1;
    }
    if wanted == current {
        return false;
    }
    // O que a imagem ocupa hoje no quadro.
    let area = letterbox(source, current);
    let shown = ((area.right - area.left) as u32, (area.bottom - area.top) as u32);
    let sharper = wanted.0 > shown.0 + SLACK || wanted.1 > shown.1 + SLACK;
    let bars = shown.0 + SLACK < current.0 || shown.1 + SLACK < current.1;
    let limit = if current.1 > current.0 { (bounds.1, bounds.0) } else { bounds };
    sharper || (bars && current.0 < limit.0 && current.1 < limit.1)
}

/// Onde desenhar a imagem no quadro. Com `stretch`, uma imagem estreita ocupa a área
/// 16:9 inteira; sem ele, a proporção é mantida.
pub fn placement(source: (u32, u32), frame: (u32, u32), stretch: bool) -> RECT {
    let shown = if stretch && narrow(source) { WIDE } else { source };
    // Sobras de arredondamento não viram filetes pretos quando se pediu a tela cheia.
    let wide = u64::from(shown.0) * u64::from(frame.1);
    let tall = u64::from(shown.1) * u64::from(frame.0);
    if stretch && wide.abs_diff(tall) * 100 <= tall {
        RECT { left: 0, top: 0, right: frame.0 as i32, bottom: frame.1 as i32 }
    } else {
        letterbox(shown, frame)
    }
}

/// Área do quadro onde a imagem é desenhada, centralizada, com barras no resto.
fn letterbox(source: (u32, u32), target: (u32, u32)) -> RECT {
    let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (tw, th) = (u64::from(target.0), u64::from(target.1));
    let (width, height) =
        if sw * th >= sh * tw { (tw, (sh * tw / sw).max(2)) } else { ((sw * th / sh).max(2), th) };
    let left = ((tw - width) / 2) as i32 & !1;
    let top = ((th - height) / 2) as i32 & !1;
    RECT { left, top, right: left + (width as i32 & !1), bottom: top + (height as i32 & !1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_down_keeping_proportion() {
        assert_eq!(output_size((2560, 1440), (1920, 1080)), (1920, 1080));
        assert_eq!(output_size((3440, 1440), (1920, 1080)), (1920, 804));
        assert_eq!(output_size((1080, 1920), (1920, 1080)), (1080, 1920));
        assert_eq!(output_size((1280, 720), (1920, 1080)), (1280, 720));
    }

    #[test]
    fn sides_are_even_and_not_tiny() {
        assert_eq!(output_size((801, 601), (1920, 1080)), (800, 600));
        assert_eq!(output_size((100, 50), (1920, 1080)), (320, 240));
    }

    fn sides(rect: RECT) -> (i32, i32, i32, i32) {
        (rect.left, rect.right, rect.top, rect.bottom)
    }

    #[test]
    fn stretching_keeps_the_pixel_count() {
        let full_hd = (1920, 1080);
        for (source, wanted) in [((1280, 960), (1478, 830)), ((1280, 1024), (1526, 858))] {
            assert_eq!(video_size(source, full_hd, false), source);
            assert_eq!(video_size(source, full_hd, true), wanted);
        }
        for source in [(800, 600), (1440, 1080), (1680, 1050), (1920, 1200), (1280, 960)] {
            for bounds in [(1280, 720), full_hd, (3840, 2160)] {
                let natural = output_size(source, bounds);
                let (width, height) = video_size(source, bounds, true);
                assert!(width * height <= natural.0 * natural.1, "{source:?} custa mais");
                assert!(width <= bounds.0 && height <= bounds.1, "{source:?} passa do limite");
                assert!(width % 2 == 0 && height % 2 == 0);
            }
        }
    }

    #[test]
    fn only_narrow_pictures_are_stretched() {
        let full_hd = (1920, 1080);
        for source in [(1920, 1080), (3440, 1440), (1080, 1920), (1024, 1280), (1000, 1000)] {
            assert_eq!(video_size(source, full_hd, true), output_size(source, full_hd));
        }
        // Ultrawide e monitor em pé continuam com barras num quadro 16:9.
        assert_eq!(sides(placement((3440, 1440), full_hd, true)), (0, 1920, 138, 940));
        assert_eq!(sides(placement((1080, 1920), full_hd, true)), (656, 1262, 0, 1080));
    }

    #[test]
    fn stretched_pictures_fill_the_frame() {
        // O jogo mudou para 4:3 depois de a transmissão começar em 16:9.
        assert_eq!(sides(placement((1280, 960), (1920, 1080), true)), (0, 1920, 0, 1080));
        assert_eq!(sides(placement((1280, 960), (1920, 1080), false)), (240, 1680, 0, 1080));
        // Quadros criados já esticados, sem filetes nas bordas.
        for frame in [(1478, 830), (1526, 858)] {
            for source in [(1280, 960), (1280, 1024), (1920, 1080)] {
                let (width, height) = (frame.0 as i32, frame.1 as i32);
                assert_eq!(sides(placement(source, frame, true)), (0, width, 0, height));
            }
        }
    }

    const FULL_HD: (u32, u32) = (1920, 1080);

    fn grows(source: (u32, u32), current: (u32, u32), bounds: (u32, u32)) -> bool {
        worth_reopening(source, current, bounds, false)
    }

    #[test]
    fn a_source_that_grows_is_followed_up_to_the_limit() {
        assert!(grows((1920, 1080), (1280, 720), FULL_HD));
        assert!(grows((1600, 720), (1280, 720), FULL_HD), "só a largura cresceu");
        assert!(grows((2560, 1440), (1920, 804), FULL_HD), "encostava só na largura");
        assert!(grows((1080, 1920), (1920, 1080), FULL_HD), "a janela ficou em pé");
        // No limite do software, nada a ganhar.
        assert!(!grows((2560, 1440), (1280, 720), (1280, 720)));
    }

    #[test]
    fn the_same_output_size_is_not_reopened() {
        assert!(!grows((1280, 720), (1280, 720), FULL_HD));
        assert!(!grows((2560, 1440), (1920, 1080), FULL_HD), "já no limite");
        assert!(!grows((3840, 2160), (1920, 1080), FULL_HD));
        // Abaixo do menor quadro, a saída não muda.
        assert!(!grows((120, 60), (320, 240), FULL_HD));
        // Sobras de arredondamento não valem um encoder novo.
        assert!(!grows((801, 601), (800, 600), FULL_HD));
        assert!(!grows((1282, 721), (1280, 720), FULL_HD));
        assert!(!grows((3440, 1440), (1920, 804), FULL_HD));
    }

    #[test]
    fn shrinking_without_changing_proportion_is_not_reopened() {
        assert!(!grows((1280, 720), (1920, 1080), FULL_HD));
        assert!(!grows((640, 360), (1280, 720), FULL_HD));
        assert!(!grows((200, 100), (600, 300), FULL_HD), "mesmo com o mínimo do quadro");
    }

    #[test]
    fn a_new_proportion_is_followed_only_below_the_limit() {
        assert!(grows((1000, 720), (1280, 720), FULL_HD));
        assert!(grows((800, 900), (1600, 900), FULL_HD));
        // No limite, o quadro com barras já mostra a imagem com toda a nitidez.
        assert!(!grows((1440, 1080), (1920, 1080), FULL_HD));
        assert!(!grows((3440, 1440), (1920, 1080), FULL_HD));
    }

    #[test]
    fn a_stretched_video_only_grows_in_pixels() {
        let stretched = |source, current| worth_reopening(source, current, FULL_HD, true);
        assert!(stretched((1920, 1080), (1478, 830)));
        assert!(!stretched((1280, 960), (1478, 830)));
        assert!(!stretched((800, 600), (1478, 830)));
        assert!(!stretched((1000, 720), (1280, 720)), "só a proporção mudou");
    }

    #[test]
    fn centers_with_bars() {
        let wide = letterbox((2000, 500), (1280, 720));
        assert_eq!((wide.left, wide.right, wide.top, wide.bottom), (0, 1280, 200, 520));
        let tall = letterbox((500, 1000), (1280, 720));
        assert_eq!((tall.left, tall.right, tall.top, tall.bottom), (460, 820, 0, 720));
    }
}
