//! Compõe o cursor e corrige a rotação do DXGI sem ler de volta os pixels da tela.

use std::slice;

use anyhow::{Context, Result, anyhow};
use windows::{
    Win32::{
        Foundation::POINT,
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::*,
            Dxgi::Common::DXGI_MODE_ROTATION,
        },
    },
    core::{PCSTR, s},
};

use super::{desktop_cursor::CursorImage, gpu::Gpu};

pub(super) struct DesktopImage {
    pub texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    pub size: (u32, u32),
}

impl DesktopImage {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let texture = gpu.bgra_texture(size.0, size.1)?;
        let mut view = None;
        unsafe { gpu.device.CreateShaderResourceView(&texture, None, Some(&mut view))? };
        Ok(Self { texture, view: view.context("a placa não abriu a imagem do monitor")?, size })
    }
}

pub(super) struct Compositor {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    output: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    size: (u32, u32),
}

impl Compositor {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let vertex_code = compile(s!("vertex"), s!("vs_4_0"))?;
        let pixel_code = compile(s!("pixel"), s!("ps_4_0"))?;
        let mut vertex = None;
        let mut pixel = None;
        let mut constants = None;
        let output = gpu.bgra_texture(size.0, size.1)?;
        let mut target = None;
        unsafe {
            gpu.device.CreateVertexShader(bytes(&vertex_code), None, Some(&mut vertex))?;
            gpu.device.CreatePixelShader(bytes(&pixel_code), None, Some(&mut pixel))?;
            let description = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<[i32; 8]>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            gpu.device.CreateBuffer(&description, None, Some(&mut constants))?;
            gpu.device.CreateRenderTargetView(&output, None, Some(&mut target))?;
        }
        Ok(Self {
            vertex: vertex.context("a placa não criou o shader de vértices")?,
            pixel: pixel.context("a placa não criou o shader de pixels")?,
            constants: constants.context("a placa não criou os parâmetros de composição")?,
            output,
            target: target.context("a placa não abriu o destino da composição")?,
            size,
        })
    }

    pub fn draw(
        &self,
        gpu: &Gpu,
        image: &DesktopImage,
        rotation: DXGI_MODE_ROTATION,
        cursor: Option<(POINT, &CursorImage)>,
    ) -> ID3D11Texture2D {
        let (position, pointer) = cursor.unzip();
        let position = position.unwrap_or_default();
        let (pointer_width, pointer_height) = pointer.map_or((0, 0), |cursor| cursor.size);
        let constants = [
            image.size.0 as i32,
            image.size.1 as i32,
            rotation.0,
            pointer.map_or(0, |cursor| cursor.kind),
            position.x,
            position.y,
            pointer_width as i32,
            pointer_height as i32,
        ];
        let viewport = D3D11_VIEWPORT {
            Width: self.size.0 as f32,
            Height: self.size.1 as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        let context = &gpu.context;
        unsafe {
            context.UpdateSubresource(&self.constants, 0, None, constants.as_ptr().cast(), 0, 0);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.RSSetViewports(Some(&[viewport]));
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetShaderResources(
                0,
                Some(&[Some(image.view.clone()), pointer.map(|cursor| cursor.view.clone())]),
            );
            context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            context.Draw(3, 0);
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None, None]));
        }
        self.output.clone()
    }
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn compile(entry: PCSTR, profile: PCSTR) -> Result<ID3DBlob> {
    let source = include_bytes!("desktop_composite.hlsl");
    let mut code = None;
    let mut message = None;
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("desktop_composite.hlsl"),
            None,
            None,
            entry,
            profile,
            0,
            0,
            &mut code,
            Some(&mut message),
        )
    }
    .map_err(|error| match message.as_ref() {
        Some(message) => anyhow!("{error}: {}", String::from_utf8_lossy(bytes(message))),
        None => error.into(),
    })
    .context("não foi possível compilar a composição do monitor")?;
    code.context("a compilação não devolveu a composição do monitor")
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_ROTATE90,
        DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
    };

    #[test]
    #[ignore = "usa D3D11 com texturas sintéticas"]
    fn the_gpu_rotates_the_desktop_and_clips_a_cursor_without_flipping_it() {
        let gpu = Gpu::new().unwrap();
        let source = DesktopImage::new(&gpu, (3, 2)).unwrap();
        let pixels = [10u8, 20, 30, 40, 50, 60].map(|gray| [gray, gray, gray, 255]);
        unsafe {
            gpu.context.UpdateSubresource(&source.texture, 0, None, pixels.as_ptr().cast(), 12, 0);
        }
        for (rotation, size, expected) in [
            (DXGI_MODE_ROTATION_IDENTITY, (3, 2), [10, 20, 30, 40, 50, 60]),
            (DXGI_MODE_ROTATION_ROTATE90, (2, 3), [40, 10, 50, 20, 60, 30]),
            (DXGI_MODE_ROTATION_ROTATE180, (3, 2), [60, 50, 40, 30, 20, 10]),
            (DXGI_MODE_ROTATION_ROTATE270, (2, 3), [30, 60, 20, 50, 10, 40]),
        ] {
            let compositor = Compositor::new(&gpu, size).unwrap();
            let rendered = compositor.draw(&gpu, &source, rotation, None);
            assert_eq!(red_pixels(&gpu, &rendered, size), expected);
        }

        let pointer = DesktopImage::new(&gpu, (2, 1)).unwrap();
        let colors = [[0u8, 0, 123, 255], [0, 0, 200, 255]];
        unsafe {
            gpu.context.UpdateSubresource(&pointer.texture, 0, None, colors.as_ptr().cast(), 8, 0);
        }
        let mut cursor = CursorImage { view: pointer.view, size: (2, 1), kind: 1 };
        let compositor = Compositor::new(&gpu, (2, 3)).unwrap();
        let position = POINT { x: -1, y: 1 };
        let rendered =
            compositor.draw(&gpu, &source, DXGI_MODE_ROTATION_ROTATE90, Some((position, &cursor)));
        assert_eq!(red_pixels(&gpu, &rendered, (2, 3)), [40, 10, 200, 20, 60, 30]);
        cursor.kind = 2;
        let rendered =
            compositor.draw(&gpu, &source, DXGI_MODE_ROTATION_ROTATE90, Some((position, &cursor)));
        assert_eq!(red_pixels(&gpu, &rendered, (2, 3)), [40, 10, 250, 20, 60, 30]);
    }

    fn red_pixels(gpu: &Gpu, rendered: &ID3D11Texture2D, size: (u32, u32)) -> Vec<u8> {
        let staging = gpu
            .texture(
                size.0,
                size.1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_USAGE_STAGING,
                0,
                D3D11_CPU_ACCESS_READ.0 as u32,
            )
            .unwrap();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            gpu.context.CopyResource(&staging, rendered);
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            let mut pixels = Vec::new();
            for y in 0..size.1 as usize {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                for x in 0..size.0 as usize {
                    pixels.push(*row.add(x * 4 + 2));
                }
            }
            gpu.context.Unmap(&staging, 0);
            pixels
        }
    }
}
