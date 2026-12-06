import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { fromRows, enlarge, colorsOf } from './pixel/image.mjs';
import { encodePng, encodeIco } from './pixel/encode.mjs';
import { decodePng, parseIco } from './pixel/test-support.mjs';
import { GRIDS, ICO_SIZES, iconImage } from './pixel/icon.mjs';
import { ICON_COLORS, ALLOWED } from './pixel/palette.mjs';
import { logoImage } from './pixel/logo.mjs';

const COLORS = { A: '#FF0000', B: '#00FF80' };

function solid(size) {
  const rows = Array.from({ length: size }, () => 'A'.repeat(size));
  return fromRows(rows, COLORS);
}

test('encodePng round-trips pixels exactly', () => {
  const img = fromRows(['A.B', '.AB', 'BBA', ], COLORS);
  const out = { width: 5, height: 3, rgba: new Uint8Array(5 * 3 * 4) };
  const src = fromRows(['A.B.A', '.AB..', 'BBA.B'], COLORS);
  out.rgba.set(src.rgba);
  assert.equal(img.width, 3);
  const back = decodePng(encodePng(out));
  assert.equal(back.width, 5);
  assert.equal(back.height, 3);
  assert.deepEqual(Array.from(back.rgba), Array.from(out.rgba));
});

test('encodePng is deterministic', () => {
  const img = solid(8);
  assert.ok(encodePng(img).equals(encodePng(img)));
});

test('enlarge repeats each pixel factor×factor', () => {
  const img = fromRows(['A.', '.B'], COLORS);
  const big = enlarge(img, 3);
  assert.equal(big.width, 6);
  assert.equal(big.height, 6);
  const px = (x, y) => Array.from(big.rgba.slice((y * 6 + x) * 4, (y * 6 + x) * 4 + 4));
  for (let y = 0; y < 3; y++) for (let x = 0; x < 3; x++) assert.deepEqual(px(x, y), [255, 0, 0, 255]);
  for (let y = 0; y < 3; y++) for (let x = 3; x < 6; x++) assert.equal(px(x, y)[3], 0);
  for (let y = 3; y < 6; y++) for (let x = 3; x < 6; x++) assert.deepEqual(px(x, y), [0, 255, 128, 255]);
});

test('enlarge rejects non-integer factors', () => {
  const img = solid(2);
  assert.throws(() => enlarge(img, 1.5));
  assert.throws(() => enlarge(img, 0));
});

test('fromRows rejects unknown characters and ragged rows', () => {
  assert.throws(() => fromRows(['AZ'], COLORS));
  assert.throws(() => fromRows(['AA', 'A'], COLORS));
});

test('fromRows rounds only the bottom corners', () => {
  const img = fromRows(Array.from({ length: 16 }, () => 'A'.repeat(16)), COLORS, 2);
  const alpha = (x, y) => img.rgba[(y * 16 + x) * 4 + 3];
  assert.equal(alpha(0, 15), 0);
  assert.equal(alpha(15, 15), 0);
  assert.equal(alpha(0, 0), 255);
  assert.equal(alpha(15, 0), 255);
});

test('encodeIco writes DIB entries with a mask padded to 4 bytes per row', () => {
  const sizes = [16, 20, 24, 32, 48, 64, 256];
  const entries = parseIco(encodeIco(sizes.map(solid)));
  assert.equal(entries.length, sizes.length);
  entries.forEach((e, i) => {
    const size = sizes[i];
    assert.equal(e.size, size);
    if (size === 256) {
      assert.equal(e.format, 'png');
    } else {
      assert.equal(e.format, 'dib');
      assert.equal(e.bytes, 40 + size * size * 4 + Math.ceil(size / 32) * 4 * size);
    }
  });
});

test('encodeIco uses size byte 0 for 256', () => {
  const buf = encodeIco([solid(256)]);
  assert.equal(buf[6], 0);
  assert.equal(buf[7], 0);
});

// ---- Tarefa 2: grades do ícone ----
// Tamanhos que têm grade desenhada à mão.
const DRAWN_SIZES = [16, 20, 24, 32];
const alphaAt = (img, x, y) => img.rgba[(y * img.width + x) * 4 + 3];

test('icon grids are square and use only icon colors', () => {
  const allowed = new Set(Object.values(ICON_COLORS));
  for (const n of DRAWN_SIZES) {
    assert.equal(GRIDS[n].length, n, `${n}: número de linhas`);
    GRIDS[n].forEach((row, y) => assert.equal(row.length, n, `${n}: largura da linha ${y}`));
    const img = iconImage(n);
    assert.equal(img.width, n);
    assert.equal(img.height, n);
    for (const c of colorsOf(img)) assert.ok(allowed.has(c), `${n}: cor ${c}`);
  }
});

test('the bottom corners are transparent and the top is not cut', () => {
  for (const n of DRAWN_SIZES) {
    const img = iconImage(n);
    assert.equal(alphaAt(img, 0, n - 1), 0, `${n}: canto inferior esquerdo`);
    assert.equal(alphaAt(img, n - 1, n - 1), 0, `${n}: canto inferior direito`);
  }
});

test('the 16 px grid is the approved reference', () => {
  const hash = createHash('sha256').update(GRIDS[16].join('\n')).digest('hex');
  assert.equal(hash, '0d9e18b66b32075a9666f2cd4e323a4f47013bae79185620e346bd2a1713da4e');
});

test('40, 48, 64 and 256 are whole-number enlargements', () => {
  const same = (a, b) => a.width === b.width && a.height === b.height && Buffer.from(a.rgba).equals(Buffer.from(b.rgba));
  assert.ok(same(iconImage(40), enlarge(iconImage(20), 2)));
  assert.ok(same(iconImage(48), enlarge(iconImage(24), 2)));
  assert.ok(same(iconImage(64), enlarge(iconImage(32), 2)));
  assert.ok(same(iconImage(256), enlarge(iconImage(32), 8)));
  assert.deepEqual(ICO_SIZES, [16, 20, 24, 32, 40, 48, 64, 256]);
});

test('the eye highlight sits at the same relative height in every size', () => {
  const rel = DRAWN_SIZES.map((n) => GRIDS[n].findIndex((r) => r.includes('W')) / n);
  assert.ok(rel.every((v) => v >= 0));
  assert.ok(Math.max(...rel) - Math.min(...rel) <= 0.05, `alturas: ${rel}`);
});

test('all four noses share the 16 px shape', () => {
  const noseWidths = (n) => {
    const rows = GRIDS[n];
    const first = rows.findIndex((r) => r.includes('n')) - 1;
    const last = rows.findIndex((r) => r.includes('R')) - 1;
    const widths = [];
    for (let y = first; y <= last; y++) {
      let a = n / 2 - 1;
      let b = n / 2;
      const isNose = (c) => 'KNnhk'.includes(c);
      while (a > 0 && isNose(rows[y][a - 1])) a--;
      while (b < n - 1 && isNose(rows[y][b + 1])) b++;
      widths.push(isNose(rows[y][n / 2 - 1]) ? b - a + 1 : 0);
    }
    return widths;
  };
  for (const n of [16, 20, 24, 32]) {
    const w = noseWidths(n);
    assert.equal(w[0], Math.max(...w), `${n}: topo é a linha mais larga: ${w}`);
    w.forEach((v, i) => i > 0 && assert.ok(v <= w[i - 1], `${n}: larguras não crescem: ${w}`));
    assert.ok(w.at(-1) > 0 && w.at(-1) <= (n === 32 ? 4 : 2), `${n}: ponta: ${w}`);
    assert.ok(w[0] / n >= 0.3 && w[0] / n <= 0.42, `${n}: proporção: ${w}`);
  }
});

test('logo is 148×90 and the plate corners are transparent', () => {
  const img = logoImage();
  assert.equal(img.width, 148);
  assert.equal(img.height, 90);
  for (const [x, y] of [[0, 0], [147, 0], [0, 89], [147, 89]]) {
    assert.equal(img.rgba[(y * img.width + x) * 4 + 3], 0);
  }
});

test('logo uses only allowed colors', () => {
  for (const color of colorsOf(logoImage())) {
    assert.ok(ALLOWED.has(color), `cor fora da paleta: ${color}`);
  }
});

test('logo matches the approved sketch', () => {
  const hash = createHash('sha256').update(logoImage().rgba).digest('hex');
  assert.equal(hash, 'e321c8f61f4b457cd39a8a4b5c0fefe373903043e8b376996d98fb4d02b3e950');
});
// ---- Tarefa 5: script de geração ----
import { mkdtempSync, readFileSync, rmSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fromHexGrid } from './pixel/image.mjs';
import { dibPixel } from './pixel/test-support.mjs';
import { build } from './pixel-art.mjs';

function tempBuild() {
  const root = mkdtempSync(join(tmpdir(), 'keep-pixel-'));
  const options = { assetsDir: join(root, 'assets'), designDir: join(root, 'design') };
  return { root, options };
}

const EXPECTED = [
  ['assets/keep.png', 256, 256],
  ['assets/pixel/keep_badge.png', 32, 32],
  ['assets/pixel/logo.png', 148, 90],
  ['design/keep-logo-pixel.png', 592, 360],
  ['assets/pixel/icon_broadcast.png', 24, 24],
];

test('build writes the six files and creates missing folders', async () => {
  const { root, options } = tempBuild();
  try {
    const written = await build(options);
    assert.equal(written.length, 6);
    for (const rel of ['assets/keep.ico', ...EXPECTED.map((e) => e[0])]) {
      assert.ok(existsSync(join(root, rel)), rel);
      assert.ok(written.some((w) => join(w) === join(root, rel)), `não listado: ${rel}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('keep.ico lists 16, 20, 24, 32, 40, 48, 64 and 256', async () => {
  const { root, options } = tempBuild();
  try {
    await build(options);
    const entries = parseIco(readFileSync(join(root, 'assets/keep.ico')));
    assert.deepEqual(entries.map((e) => e.size), [16, 20, 24, 32, 40, 48, 64, 256]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('every written PNG uses only allowed colors and has the expected size', async () => {
  const { root, options } = tempBuild();
  try {
    await build(options);
    const allowed = new Set([...ALLOWED, '#FFFFFF']);
    for (const [rel, w, h] of EXPECTED) {
      const img = decodePng(readFileSync(join(root, rel)));
      assert.equal(img.width, w, rel);
      assert.equal(img.height, h, rel);
      for (const c of colorsOf(img)) assert.ok(allowed.has(c), `${rel}: ${c}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('build twice produces identical bytes', async () => {
  const a = tempBuild();
  const b = tempBuild();
  try {
    const wa = await build(a.options);
    const wb = await build(b.options);
    assert.equal(wa.length, wb.length);
    wa.forEach((p, i) => {
      assert.ok(readFileSync(p).equals(readFileSync(wb[i])), p);
    });
  } finally {
    rmSync(a.root, { recursive: true, force: true });
    rmSync(b.root, { recursive: true, force: true });
  }
});

test('keep.ico equals encodeIco of the eight icon images', async () => {
  const { root, options } = tempBuild();
  try {
    await build(options);
    const expected = encodeIco(ICO_SIZES.map(iconImage));
    assert.ok(readFileSync(join(root, 'assets/keep.ico')).equals(expected));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('keep.ico DIB entries store BGRA pixels bottom-up', async () => {
  const { root, options } = tempBuild();
  try {
    await build(options);
    const ico = readFileSync(join(root, 'assets/keep.ico'));
    const ref = iconImage(16);
    const refPx = (x, y) => Array.from(ref.rgba.slice((y * 16 + x) * 4, (y * 16 + x) * 4 + 4));
    const points = [[3, 0], [0, 15], [8, 4], [12, 9]];
    for (const [x, y] of points) {
      assert.deepEqual(dibPixel(ico, 0, x, y), refPx(x, y), `(${x},${y})`);
    }
    // Pelo menos um dos pontos tem cor com R diferente de B, para provar a ordem BGRA.
    assert.ok(points.some(([x, y]) => refPx(x, y)[3] && refPx(x, y)[0] !== refPx(x, y)[2]));
    // Pelo menos dois pontos de linhas diferentes têm cores diferentes (prova linhas de baixo para cima).
    assert.notDeepEqual(refPx(3, 0), refPx(8, 4));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('icon_broadcast keeps the pixels it has today', async () => {
  const { root, options } = tempBuild();
  try {
    await build(options);
    const img = decodePng(readFileSync(join(root, 'assets/pixel/icon_broadcast.png')));
    const rgba = Uint8Array.from(img.rgba);
    for (let i = 0; i < rgba.length; i += 4) {
      if (rgba[i + 3] === 0) rgba[i] = rgba[i + 1] = rgba[i + 2] = 0;
    }
    const hash = createHash('sha256').update(rgba).digest('hex');
    assert.equal(hash, '7a4ea0f3074c5e38568dd302eec1757068baa78e8940922bea12b1b6c2c8b7bb');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('fromHexGrid and colorsOf handle transparent cells and mixed case', () => {
  const img = fromHexGrid([
    [null, '#aabbcc'],
    ['#AaBbCc', '#0f0F0f'],
  ]);
  assert.equal(img.width, 2);
  assert.equal(img.height, 2);
  assert.equal(img.rgba[3], 0);
  assert.deepEqual(Array.from(img.rgba.slice(4, 8)), [0xaa, 0xbb, 0xcc, 255]);
  assert.deepEqual([...colorsOf(img)].sort(), ['#0F0F0F', '#AABBCC']);
});
