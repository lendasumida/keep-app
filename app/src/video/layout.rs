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

/// Área do quadro onde a imagem é desenhada, centralizada, com barras no resto.
pub fn letterbox(source: (u32, u32), target: (u32, u32)) -> RECT {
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

    #[test]
    fn centers_with_bars() {
        let wide = letterbox((2000, 500), (1280, 720));
        assert_eq!((wide.left, wide.right, wide.top, wide.bottom), (0, 1280, 200, 520));
        let tall = letterbox((500, 1000), (1280, 720));
        assert_eq!((tall.left, tall.right, tall.top, tall.bottom), (460, 820, 0, 720));
    }
}
