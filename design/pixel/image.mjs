// Imagem RGBA simples: { width, height, rgba }.

function parseHex(hex) {
  const m = /^#([0-9a-fA-F]{6})$/.exec(hex);
  if (!m) throw new Error(`Cor inválida: ${hex}`);
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function blank(width, height) {
  return { width, height, rgba: new Uint8Array(width * height * 4) };
}

function setPixel(img, x, y, [r, g, b]) {
  const i = (y * img.width + x) * 4;
  img.rgba[i] = r;
  img.rgba[i + 1] = g;
  img.rgba[i + 2] = b;
  img.rgba[i + 3] = 255;
}

// Cantos inferiores arredondados com raio r.
function cutBottomCorner(x, y, w, h, r) {
  if (!(y > h / 2)) return false;
  const cx = Math.min(x, w - 1 - x);
  const cy = Math.min(y, h - 1 - y);
  if (cx >= r || cy >= r) return false;
  return (r - cx - 0.5) ** 2 + (r - cy - 0.5) ** 2 > r * r + 0.3;
}

export function fromRows(rows, colors, roundBottom = 0) {
  const height = rows.length;
  const width = height ? rows[0].length : 0;
  const img = blank(width, height);
  rows.forEach((row, y) => {
    if (row.length !== width) {
      throw new Error(`Linha ${y} tem largura ${row.length}, esperado ${width}`);
    }
    for (let x = 0; x < width; x++) {
      const ch = row[x];
      if (ch === '.') continue;
      const hex = colors[ch];
      if (hex === undefined) throw new Error(`Letra desconhecida '${ch}' na linha ${y}`);
      if (roundBottom > 0 && cutBottomCorner(x, y, width, height, roundBottom)) continue;
      setPixel(img, x, y, parseHex(hex));
    }
  });
  return img;
}

export function fromHexGrid(grid) {
  const height = grid.length;
  const width = height ? grid[0].length : 0;
  const img = blank(width, height);
  grid.forEach((row, y) => {
    if (row.length !== width) {
      throw new Error(`Linha ${y} tem largura ${row.length}, esperado ${width}`);
    }
    row.forEach((hex, x) => {
      if (hex !== null) setPixel(img, x, y, parseHex(hex));
    });
  });
  return img;
}

export function enlarge(image, factor) {
  if (!Number.isInteger(factor) || factor < 1) {
    throw new Error(`Fator inválido: ${factor}`);
  }
  const out = blank(image.width * factor, image.height * factor);
  for (let y = 0; y < out.height; y++) {
    const sy = Math.floor(y / factor);
    for (let x = 0; x < out.width; x++) {
      const si = (sy * image.width + Math.floor(x / factor)) * 4;
      out.rgba.set(image.rgba.subarray(si, si + 4), (y * out.width + x) * 4);
    }
  }
  return out;
}

// Cores opacas da imagem, em #RRGGBB maiúsculo.
export function colorsOf(image) {
  const set = new Set();
  for (let i = 0; i < image.rgba.length; i += 4) {
    if (image.rgba[i + 3] === 0) continue;
    const n = (image.rgba[i] << 16) | (image.rgba[i + 1] << 8) | image.rgba[i + 2];
    set.add('#' + n.toString(16).toUpperCase().padStart(6, '0'));
  }
  return set;
}
