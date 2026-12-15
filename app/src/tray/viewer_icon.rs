//! Selo pixelado de audiência, usado no ícone da bandeja e sobre o da barra de tarefas.

use anyhow::Result;
use image::{Rgba, RgbaImage, imageops::FilterType};
use windows::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject,
    },
    UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO},
};

const SIZE: u32 = 16;
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];
const PLUS: [u8; 5] = [0b000, 0b010, 0b111, 0b010, 0b000];

/// O total exato vai na descrição; o menor ícone só tem espaço para `9+`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Badge(usize);

impl Badge {
    pub(super) fn for_viewers(viewers: Option<usize>) -> Option<Self> {
        viewers.filter(|&count| count > 0).map(|count| Self(count.min(10)))
    }

    pub(super) fn icon(self, in_tray: bool) -> Result<ViewerIcon> {
        let mut image = if in_tray {
            let dog = image::load_from_memory(include_bytes!("../../assets/keep.png"))?;
            dog.resize_exact(SIZE, SIZE, FilterType::Nearest).to_rgba8()
        } else {
            RgbaImage::new(SIZE, SIZE)
        };
        self.paint(&mut image, in_tray);
        ViewerIcon::new(&image)
    }

    fn paint(self, image: &mut RgbaImage, in_tray: bool) {
        let overflow = self.0 > 9;
        // O Explorer reserva 16 px para o selo. Na bandeja, o número divide o espaço com o cão.
        let scale = if in_tray { 1 } else { 2 };
        let pad_x = if in_tray || overflow { 1 } else { 2 };
        let pad_y = scale;
        let glyph_width = if overflow { 7 } else { 3 };
        let width = glyph_width * scale + 2 * pad_x;
        let height = 5 * scale + 2 * pad_y;
        let (left, top) = if in_tray {
            (SIZE - width, SIZE - height)
        } else {
            ((SIZE - width) / 2, (SIZE - height) / 2)
        };
        for y in 0..height {
            for x in 0..width {
                let edge = x == 0 || x + 1 == width || y == 0 || y + 1 == height;
                let color = if edge { [120, 133, 245, 255] } else { [45, 53, 138, 255] };
                image.put_pixel(left + x, top + y, Rgba(color));
            }
        }
        let mut glyph = |rows: [u8; 5], left| {
            for (row_index, row) in rows.into_iter().enumerate() {
                for x in 0..3 {
                    if row & (0b100 >> x) != 0 {
                        let x = left + x * scale;
                        let y = top + pad_y + row_index as u32 * scale;
                        for dy in 0..scale {
                            for dx in 0..scale {
                                image.put_pixel(x + dx, y + dy, Rgba([241, 242, 250, 255]));
                            }
                        }
                    }
                }
            }
        };
        let text_left = left + pad_x;
        glyph(DIGITS[self.0.min(9)], text_left);
        if overflow {
            glyph(PLUS, text_left + 4 * scale);
        }
    }
}

pub(super) struct ViewerIcon(pub(super) HICON);

impl ViewerIcon {
    fn new(image: &RgbaImage) -> Result<Self> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE as i32,
            biHeight: -(SIZE as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut memory = std::ptr::null_mut();
        let mut mask = [0_u8; (SIZE * SIZE / 8) as usize];
        // SAFETY: o DIB tem SIZE × SIZE pixels de 32 bits; a máscara de 1 bit é alinhada em
        // palavras. CreateIconIndirect copia os dois bitmaps.
        unsafe {
            let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut memory, None, 0)?;
            for (i, source) in image.pixels().enumerate() {
                let [r, g, b, a] = source.0;
                memory.cast::<[u8; 4]>().add(i).write([b, g, r, a]);
                if a == 0 {
                    mask[i / 8] |= 0x80 >> (i % 8);
                }
            }
            let mask = CreateBitmap(SIZE as i32, SIZE as i32, 1, 1, Some(mask.as_ptr().cast()));
            if mask.is_invalid() {
                let error = windows::core::Error::from_thread();
                let _ = DeleteObject(color.into());
                return Err(error.into());
            }
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                hbmMask: mask,
                hbmColor: color,
                ..Default::default()
            });
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            Ok(Self(icon?))
        }
    }
}

impl Drop for ViewerIcon {
    fn drop(&mut self) {
        // SAFETY: é um ícone próprio, sem LR_SHARED.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_digits_are_twice_as_tall_as_tray_digits() {
        let white = Rgba([241, 242, 250, 255]);
        let glyph_height = |badge: Badge, in_tray| {
            let mut image = RgbaImage::new(SIZE, SIZE);
            badge.paint(&mut image, in_tray);
            image.rows().filter(|row| row.clone().any(|pixel| *pixel == white)).count()
        };
        for count in [1, 9, 10] {
            assert_eq!(glyph_height(Badge(count), true), 5);
            assert_eq!(glyph_height(Badge(count), false), 10);
        }
    }

    #[test]
    fn the_taskbar_badge_can_be_created_and_caps_the_visible_count() {
        assert!(Badge::for_viewers(None).is_none());
        assert!(Badge::for_viewers(Some(0)).is_none());
        let render = |viewers| {
            let badge = Badge::for_viewers(Some(viewers)).unwrap();
            let mut image = RgbaImage::new(SIZE, SIZE);
            badge.paint(&mut image, false);
            image
        };
        assert_ne!(render(8), render(9));
        assert_ne!(render(9), render(10));
        assert_eq!(render(10), render(50));
        assert!(Badge::for_viewers(Some(10)).unwrap().icon(true).is_ok());
        assert!(Badge::for_viewers(Some(1)).unwrap().icon(false).is_ok());
    }
}
