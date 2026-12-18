//! Percebe quando a imagem transmitida fica preta por um tempo, como em jogos em tela
//! cheia exclusiva. Copia algumas linhas inteiras a cada dois segundos, sem esperar pela
//! placa.

use std::time::{Duration, Instant};

use anyhow::Result;
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12};

use super::gpu::Gpu;

const EVERY: Duration = Duration::from_secs(2);
/// Telas de carregamento escuras passam; mais que isso vale um aviso.
const BLACK_AFTER: Duration = Duration::from_secs(8);
/// Linhas de altura inteira copiadas, espalhadas de cima a baixo. Poucos pontos isolados
/// caíam só no fundo de temas pretos (Discord, por exemplo) e acusavam tela preta com texto
/// na tela; linhas inteiras e próximas cruzam o texto.
const ROWS: u32 = 48;
/// Brilho do preto em vídeo é 16.
const BLACK: u8 = 18;

#[derive(Default)]
struct Streak(Option<Instant>);

impl Streak {
    fn note(&mut self, now: Instant, black: bool) {
        if black {
            self.0.get_or_insert(now);
        } else {
            self.0 = None;
        }
    }

    fn long(&self, now: Instant) -> bool {
        self.0.is_some_and(|since| now.duration_since(since) >= BLACK_AFTER)
    }
}

/// Alturas pares (exigência do NV12) das linhas copiadas, espalhadas por `height`.
fn rows(height: u32) -> impl Iterator<Item = u32> {
    let count = ROWS.min(height / 2);
    (0..count).map(move |index| (height * (2 * index + 1) / (2 * count)) & !1)
}

/// Preta só se nenhum ponto copiado passa do brilho do preto.
fn all_black<'a>(lines: impl IntoIterator<Item = &'a [u8]>) -> bool {
    lines.into_iter().all(|line| line.iter().all(|&luma| luma <= BLACK))
}

pub struct BlackWatch {
    gpu: Gpu,
    samples: ID3D11Texture2D,
    /// Tamanho do vídeo; o de `samples` acompanha a largura.
    size: (u32, u32),
    /// Há uma cópia pedida e ainda não lida.
    pending: bool,
    checked: Option<Instant>,
    streak: Streak,
}

impl BlackWatch {
    /// `size` é o tamanho dos quadros NV12 que serão conferidos.
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let lines = rows(size.1).count() as u32;
        anyhow::ensure!(size.0 >= 2 && lines > 0, "vídeo pequeno demais: {size:?}");
        let samples = gpu.texture(
            size.0 & !1,
            2 * lines,
            DXGI_FORMAT_NV12,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_READ.0 as u32,
        )?;
        Ok(Self {
            gpu: gpu.clone(),
            samples,
            size,
            pending: false,
            checked: None,
            streak: Streak::default(),
        })
    }

    /// `image` é o quadro NV12 mais recente. Devolve `true` quando ele está preto há
    /// algum tempo.
    pub fn check(&mut self, now: Instant, image: &ID3D11Texture2D) -> bool {
        if self.checked.is_none_or(|at| now.duration_since(at) >= EVERY) {
            self.checked = Some(now);
            if self.pending
                && let Some(black) = self.read()
            {
                self.pending = false;
                self.streak.note(now, black);
            }
            if !self.pending {
                self.copy(image);
                self.pending = true;
            }
        }
        self.streak.long(now)
    }

    fn copy(&self, image: &ID3D11Texture2D) {
        let width = self.size.0 & !1;
        for (index, top) in rows(self.size.1).enumerate() {
            let area = D3D11_BOX { left: 0, top, front: 0, right: width, bottom: top + 2, back: 1 };
            unsafe {
                self.gpu.context.CopySubresourceRegion(
                    &self.samples,
                    0,
                    0,
                    2 * index as u32,
                    0,
                    image,
                    0,
                    Some(&area),
                );
            }
        }
        // Envia as cópias agora; sem isso a leitura sem espera pode nunca encontrá-las.
        unsafe { self.gpu.context.Flush() };
    }

    /// `None` se a placa ainda não terminou a cópia.
    fn read(&self) -> Option<bool> {
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.gpu
                .context
                .Map(
                    &self.samples,
                    0,
                    D3D11_MAP_READ,
                    D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                    Some(&mut map),
                )
                .ok()?;
            let width = (self.size.0 & !1) as usize;
            let lines = 2 * rows(self.size.1).count();
            // As primeiras linhas do mapa são o brilho; a cor vem depois.
            let black = all_black((0..lines).map(|row| {
                let start = (map.pData as *const u8).add(row * map.RowPitch as usize);
                std::slice::from_raw_parts(start, width)
            }));
            self.gpu.context.Unmap(&self.samples, 0);
            Some(black)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_only_after_a_lasting_black_picture() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut streak = Streak::default();
        streak.note(at(0), true);
        assert!(!streak.long(at(7)));
        assert!(streak.long(at(8)));
        streak.note(at(10), false);
        assert!(!streak.long(at(20)));
        streak.note(at(20), true);
        assert!(!streak.long(at(22)), "a contagem recomeça");
    }

    #[test]
    fn rows_are_even_spread_and_inside() {
        for height in [2, 6, 480, 721, 1080, 1440, 2160] {
            let all: Vec<u32> = rows(height).collect();
            assert!(!all.is_empty());
            assert!(all.len() as u32 <= ROWS);
            assert!(all.iter().all(|&top| top % 2 == 0 && top + 2 <= height), "{height}");
            assert!(all.windows(2).all(|pair| pair[0] < pair[1]), "{height}");
        }
        // Nada de texto escapa entre linhas: o vão fica abaixo de uma linha de chat.
        let all: Vec<u32> = rows(1440).collect();
        assert!(all.windows(2).all(|pair| pair[1] - pair[0] <= 32));
    }

    #[test]
    fn a_single_bright_point_is_not_black() {
        let mut dark = vec![16u8; 2560];
        assert!(all_black([dark.as_slice(), dark.as_slice()]));
        dark[1917] = 200;
        assert!(!all_black([vec![16u8; 2560].as_slice(), dark.as_slice()]));
    }

    /// Quadro NV12 preto, com um retângulo claro (um trecho de texto) se pedido.
    fn frame(gpu: &Gpu, (width, height): (u32, u32), text: Option<D3D11_BOX>) -> ID3D11Texture2D {
        let (w, h) = (width as usize, height as usize);
        let mut data = vec![16u8; w * h];
        data.resize(w * h * 3 / 2, 128);
        if let Some(text) = text {
            for row in text.top..text.bottom {
                let start = row as usize * w;
                data[start + text.left as usize..start + text.right as usize].fill(235);
            }
        }
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            ..Default::default()
        };
        let initial = D3D11_SUBRESOURCE_DATA {
            pSysMem: data.as_ptr().cast(),
            SysMemPitch: width,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe {
            gpu.device.CreateTexture2D(&description, Some(&initial), Some(&mut texture)).unwrap();
        }
        texture.unwrap()
    }

    /// Confere o quadro por 20 segundos simulados.
    fn warned(gpu: &Gpu, size: (u32, u32), image: &ID3D11Texture2D) -> bool {
        let mut watch = BlackWatch::new(gpu, size).unwrap();
        let start = Instant::now();
        let mut warned = false;
        for second in (0..=20).step_by(2) {
            warned = watch.check(start + Duration::from_secs(second), image);
            // Dá tempo à placa de terminar a cópia antes da próxima leitura sem espera.
            unsafe { gpu.context.Flush() };
            std::thread::sleep(Duration::from_millis(30));
        }
        warned
    }

    #[test]
    fn dark_theme_with_text_is_not_a_black_screen() {
        const NAME: &str = "dark_theme_with_text_is_not_a_black_screen";
        let gpu = match Gpu::new() {
            Ok(gpu) => gpu,
            Err(error) => {
                return super::super::skipped(NAME, format!("sem dispositivo: {error:#}"));
            }
        };
        let size = (1280, 720);
        assert!(warned(&gpu, size, &frame(&gpu, size, None)), "tela toda preta avisa");
        // Um trecho de texto longe dos 16 pontos que o aviso olhava antes, como num tema
        // preto do Discord.
        let text = D3D11_BOX { left: 300, top: 95, right: 308, bottom: 105, front: 0, back: 1 };
        assert!(!warned(&gpu, size, &frame(&gpu, size, Some(text))), "texto no fundo preto");
    }
}
