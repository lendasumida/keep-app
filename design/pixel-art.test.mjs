import test from 'node:test';
import assert from 'node:assert/strict';
import { fromRows, enlarge } from './pixel/image.mjs';
import { encodePng, encodeIco } from './pixel/encode.mjs';
import { decodePng, parseIco } from './pixel/test-support.mjs';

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
