//! Interpreta o ponteiro que o DXGI entrega fora da imagem.

use anyhow::{Context, Result, bail, ensure};
use windows::Win32::{
    Foundation::POINT,
    Graphics::{
        Direct3D11::{D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT, ID3D11ShaderResourceView},
        Dxgi::{
            Common::DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_OUTDUPL_FRAME_INFO,
            DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIOutputDuplication,
        },
    },
};

use super::gpu::Gpu;

const MAX_SHAPE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
enum CursorKind {
    Color = 1,
    MaskedColor = 2,
    Monochrome = 3,
}

struct DecodedCursor {
    width: u32,
    height: u32,
    kind: CursorKind,
    pixels: Vec<u8>,
}

fn decode_shape(shape: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, bytes: &[u8]) -> Result<DecodedCursor> {
    let kind = match shape.Type as i32 {
        value if value == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 => CursorKind::Color,
        value if value == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 => CursorKind::MaskedColor,
        value if value == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 => CursorKind::Monochrome,
        _ => bail!("tipo de ponteiro desconhecido"),
    };
    let monochrome = kind == CursorKind::Monochrome;
    let (width, rows, pitch) = (shape.Width as usize, shape.Height as usize, shape.Pitch as usize);
    let height = if monochrome { rows / 2 } else { rows };
    let row_bytes = if monochrome { width.div_ceil(8) } else { width.saturating_mul(4) };
    ensure!(
        width > 0
            && height > 0
            && (!monochrome || rows.is_multiple_of(2))
            && pitch >= row_bytes
            && pitch.saturating_mul(rows) <= bytes.len()
            && width.saturating_mul(height).saturating_mul(4) <= MAX_SHAPE_BYTES,
        "dados de ponteiro inválidos"
    );

    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = &bytes[y * pitch..y * pitch + row_bytes];
        if monochrome {
            let xor = &bytes[(y + height) * pitch..(y + height) * pitch + row_bytes];
            for x in 0..width {
                let mask = 0x80 >> (x % 8);
                let invert = if xor[x / 8] & mask == 0 { 0 } else { 255 };
                let keep = if row[x / 8] & mask == 0 { 0 } else { 255 };
                pixels.extend_from_slice(&[invert, keep, 0, 0]);
            }
        } else {
            for &[blue, green, red, alpha] in row.as_chunks::<4>().0 {
                pixels.extend_from_slice(&[red, green, blue, alpha]);
            }
        }
    }
    Ok(DecodedCursor { width: shape.Width, height: height as u32, kind, pixels })
}

pub(super) struct CursorImage {
    pub view: ID3D11ShaderResourceView,
    pub size: (u32, u32),
    pub kind: i32,
}

#[derive(Default)]
pub(super) struct DesktopCursor {
    position: Option<POINT>,
    shape: Option<CursorImage>,
    buffer: Vec<u8>,
}

impl DesktopCursor {
    pub fn update(
        &mut self,
        gpu: &Gpu,
        duplication: &IDXGIOutputDuplication,
        info: &DXGI_OUTDUPL_FRAME_INFO,
    ) {
        if info.LastMouseUpdateTime != 0 {
            let position = info.PointerPosition;
            self.position = position.Visible.as_bool().then_some(position.Position);
        }
        if info.PointerShapeBufferSize != 0 {
            self.shape = match self.read_shape(gpu, duplication, info.PointerShapeBufferSize) {
                Ok(shape) => Some(shape),
                Err(error) => {
                    log::warn!("não foi possível desenhar o ponteiro do monitor: {error:#}");
                    None
                }
            };
        }
    }

    pub fn image(&self) -> Option<(POINT, &CursorImage)> {
        Some((self.position?, self.shape.as_ref()?))
    }

    fn read_shape(
        &mut self,
        gpu: &Gpu,
        duplication: &IDXGIOutputDuplication,
        size: u32,
    ) -> Result<CursorImage> {
        ensure!(size as usize <= MAX_SHAPE_BYTES, "ponteiro grande demais");
        self.buffer.resize(size as usize, 0);
        let mut used = 0;
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        unsafe {
            duplication.GetFramePointerShape(
                size,
                self.buffer.as_mut_ptr().cast(),
                &mut used,
                &mut info,
            )?;
        }
        let bytes = self.buffer.get(..used as usize).context("ponteiro incompleto")?;
        let shape = decode_shape(&info, bytes)?;
        let texture = gpu.texture(
            shape.width,
            shape.height,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D11_USAGE_DEFAULT,
            D3D11_BIND_SHADER_RESOURCE.0 as u32,
            0,
        )?;
        let mut view = None;
        unsafe {
            gpu.context.UpdateSubresource(
                &texture,
                0,
                None,
                shape.pixels.as_ptr().cast(),
                shape.width * 4,
                0,
            );
            gpu.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
        }
        Ok(CursorImage {
            view: view.context("a placa não criou a imagem do ponteiro")?,
            size: (shape.width, shape.height),
            kind: shape.kind as i32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_and_masked_shapes_preserve_channels_and_skip_row_padding() {
        for (shape_type, expected_kind) in [
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, CursorKind::Color),
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, CursorKind::MaskedColor),
        ] {
            let shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
                Type: shape_type.0 as u32,
                Width: 1,
                Height: 2,
                Pitch: 8,
                ..Default::default()
            };
            let cursor = decode_shape(
                &shape,
                &[7, 11, 13, 0, 255, 255, 255, 255, 17, 19, 23, 255, 0, 0, 0, 0],
            )
            .unwrap();
            assert_eq!((cursor.width, cursor.height, cursor.kind), (1, 2, expected_kind));
            assert_eq!(cursor.pixels, [13, 11, 7, 0, 23, 19, 17, 255]);
        }
    }

    #[test]
    fn monochrome_shapes_split_and_and_xor_masks() {
        let shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 4,
            Height: 2,
            Pitch: 2,
            ..Default::default()
        };
        let cursor = decode_shape(&shape, &[0b0011_0000, 255, 0b0101_0000, 255]).unwrap();
        assert_eq!((cursor.width, cursor.height, cursor.kind), (4, 1, CursorKind::Monochrome));
        assert_eq!(cursor.pixels, [0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0]);
    }

    #[test]
    fn malformed_shapes_are_rejected() {
        let shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32,
            Width: 2,
            Height: 2,
            Pitch: 8,
            ..Default::default()
        };
        assert!(decode_shape(&shape, &[0; 15]).is_err());
        assert!(
            decode_shape(&DXGI_OUTDUPL_POINTER_SHAPE_INFO { Pitch: 7, ..shape }, &[0; 16]).is_err()
        );
        assert!(
            decode_shape(&DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: 99, ..shape }, &[0; 16]).is_err()
        );
    }
}
