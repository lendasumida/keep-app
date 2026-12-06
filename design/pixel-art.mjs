// Gera os ícones e a logo em pixel art. Uso: node design/pixel-art.mjs
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { enlarge } from './pixel/image.mjs';
import { encodePng, encodeIco } from './pixel/encode.mjs';
import { ICO_SIZES, iconImage } from './pixel/icon.mjs';
import { logoImage } from './pixel/logo.mjs';

// Ícone de transmitir (24×24, branco): um ponto com ondas dos dois lados.
function broadcastImage() {
  const size = 24;
  const rgba = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const dx = x - 11.5;
      const dy = y - 11.5;
      const d = Math.sqrt(dx * dx + dy * dy);
      const side = Math.abs(dy) <= Math.abs(dx) * 1.05;
      const on = d <= 3.4 || (side && ((d >= 6.1 && d <= 7.7) || (d >= 9.5 && d <= 11.1)));
      if (on) rgba.fill(255, (y * size + x) * 4, (y * size + x) * 4 + 4);
    }
  }
  return { width: size, height: size, rgba };
}

// Grava todos os arquivos e devolve os caminhos gravados.
export async function build({ assetsDir, designDir }) {
  const files = [
    [join(assetsDir, 'keep.ico'), encodeIco(ICO_SIZES.map(iconImage))],
    [join(assetsDir, 'keep.png'), encodePng(iconImage(256))],
    [join(assetsDir, 'pixel', 'keep_badge.png'), encodePng(iconImage(32))],
    [join(assetsDir, 'pixel', 'logo.png'), encodePng(logoImage())],
    [join(assetsDir, 'pixel', 'icon_broadcast.png'), encodePng(broadcastImage())],
    [join(designDir, 'keep-logo-pixel.png'), encodePng(enlarge(logoImage(), 4))],
  ];
  for (const [path, data] of files) {
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, data);
  }
  return files.map(([path]) => path);
}

// Só roda quando é o arquivo principal (comparação robusta em caminhos do Windows).
const here = fileURLToPath(import.meta.url);
if (process.argv[1] && resolve(process.argv[1]).toLowerCase() === resolve(here).toLowerCase()) {
  const designDir = dirname(here);
  const written = await build({ assetsDir: resolve(designDir, '..', 'app', 'assets'), designDir });
  for (const path of written) console.log(path);
}
