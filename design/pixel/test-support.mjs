import { inflateSync } from 'node:zlib';

const PNG_SIG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

// Decodifica PNG RGBA 8 bits (suporta os 5 filtros). Só para testes.
export function decodePng(buffer) {
  if (!buffer.subarray(0, 8).equals(PNG_SIG)) throw new Error('Assinatura PNG inválida');
  let pos = 8;
  let width = 0;
  let height = 0;
  const idat = [];
  while (pos < buffer.length) {
    const len = buffer.readUInt32BE(pos);
    const type = buffer.toString('latin1', pos + 4, pos + 8);
    const data = buffer.subarray(pos + 8, pos + 8 + len);
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      if (data[8] !== 8 || data[9] !== 6) throw new Error('Só RGBA 8 bits é suportado');
    } else if (type === 'IDAT') {
      idat.push(data);
    } else if (type === 'IEND') {
      break;
    }
    pos += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * 4;
  const rgba = new Uint8Array(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    for (let i = 0; i < stride; i++) {
      const x = raw[y * (stride + 1) + 1 + i];
      const a = i >= 4 ? rgba[y * stride + i - 4] : 0;
      const b = y > 0 ? rgba[(y - 1) * stride + i] : 0;
      const c = i >= 4 && y > 0 ? rgba[(y - 1) * stride + i - 4] : 0;
      let v;
      switch (filter) {
        case 0: v = x; break;
        case 1: v = x + a; break;
        case 2: v = x + b; break;
        case 3: v = x + ((a + b) >> 1); break;
        case 4: {
          const p = a + b - c;
          const pa = Math.abs(p - a);
          const pb = Math.abs(p - b);
          const pc = Math.abs(p - c);
          v = x + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c);
          break;
        }
        default: throw new Error(`Filtro inválido ${filter}`);
      }
      rgba[y * stride + i] = v & 255;
    }
  }
  return { width, height, rgba };
}

// Lê o diretório de um ICO. size 0 no cabeçalho vale 256.
export function parseIco(buffer) {
  const count = buffer.readUInt16LE(4);
  const out = [];
  for (let i = 0; i < count; i++) {
    const p = 6 + i * 16;
    const bytes = buffer.readUInt32LE(p + 8);
    const offset = buffer.readUInt32LE(p + 12);
    const isPng = buffer.subarray(offset, offset + 8).equals(PNG_SIG);
    out.push({ size: buffer[p] === 0 ? 256 : buffer[p], bytes, format: isPng ? 'png' : 'dib' });
  }
  return out;
}

// Lê um pixel (x, y), contado de cima, de uma entrada DIB 32 bpp do ICO.
// As linhas ficam de baixo para cima e as cores em ordem BGRA.
export function dibPixel(buffer, index, x, y) {
  const p = 6 + index * 16;
  const width = buffer[p] === 0 ? 256 : buffer[p];
  const height = buffer[p + 1] === 0 ? 256 : buffer[p + 1];
  const offset = buffer.readUInt32LE(p + 12);
  const headerSize = buffer.readUInt32LE(offset);
  const at = offset + headerSize + ((height - 1 - y) * width + x) * 4;
  return [buffer[at + 2], buffer[at + 1], buffer[at], buffer[at + 3]];
}
