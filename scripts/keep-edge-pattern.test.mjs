import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("./keep-edge-route.cjs", import.meta.url), "utf8");
const local = createRequire(import.meta.url);

// Exercise the real entry's config checks, without Playwright, networking or media.
function controller(env) {
  const imports = name => name === "@playwright/test"
    ? { chromium: { launch() { throw Error("reached-launch"); } } }
    : local(name);
  imports.resolve = name => name;
  const context = { module: { exports: {} }, require: imports, process: { env } };
  runInNewContext(source, context);
  return context;
}

test("reject unknown patterns and static text requests before launch", async () => {
  for (const value of ["", "TEXT", "text ", "0", "javascript:void(0)"]) {
    await assert.rejects(controller({ KEEP_TEST_GOP: "1", KEEP_TEST_PATTERN: value }).run(), /invalid-test-pattern/);
  }
  await assert.rejects(controller({ KEEP_TEST_PATTERN: "text" }).run(), /invalid-test-pattern/);
  await assert.rejects(controller({ KEEP_TEST_PATTERN: "text", KEEP_TEST_GOP: "1" }).run(), /reached-launch/);
  await assert.rejects(controller({}).run(), /reached-launch/);
});

// Run the serialized generator in a new realm and inspect the I420 input.
// Only the WebCodecs boundary is replaced. No codec or real page is created.
async function frames(sequence, profile) {
  const result = [];
  const { width, height } = profile;
  const scale = width / 960;
  const neutral = Buffer.alloc(width * height / 2, 128);
  const render = runInNewContext("(" + sequence + ")", {
    VideoFrame: class {
      constructor(bytes, { timestamp, duration }) {
        const y = (x, y) => bytes[(y * width + x) * scale];
        const band = bytes.subarray(64 * scale * width, (64 * scale + 1) * width);
        const word = [0, 3, 6].map(row => Array.from({ length: 23 }, (_, col) =>
          y(434 + col * 4, 354 + row * 4) > 150 ? "#" : ".").join(""));
        assert.ok(neutral.equals(bytes.subarray(width * height)));
        this.frame = { timestamp, duration, start: band.indexOf(218) / scale,
          end: (band.lastIndexOf(218) + 1) / scale, word, original: bytes[32 * width] };
      }
      close() {}
    },
    VideoEncoder: class {
      constructor({ output }) { this.output = output; }
      configure() {}
      encode(input, { keyFrame }) {
        result.push({ ...input.frame, keyFrame });
        this.output({ byteLength: 0, copyTo() {} });
      }
      flush() {}
      close() {}
    }
  });
  await render(JSON.parse(JSON.stringify(profile)));
  return result;
}

test("text and motion agree at shared presentation times with the original half-second GOP", async () => {
  const { sequence, clipProfiles } = controller({ KEEP_TEST_GOP: "1", KEEP_TEST_PATTERN: "text" });
  const [main, light] = clipProfiles(4320, 1500);
  assert.equal(main.bitrate, 4320000);
  assert.equal(light.bitrate, 1500000);
  const a = await frames(sequence, main), b = await frames(sequence, light);
  assert.equal(a.length, 30);
  assert.equal(b.length, 15);
  const expected = ["#...#.#####.#####.####.", "##....####..####..####.", "#...#.#####.#####.#...."];
  for (const [i, frame] of a.entries()) {
    assert.equal(frame.start, i * 32);
    assert.equal(frame.end, i * 32 + 32);
    assert.deepEqual(frame.word, expected);
    assert.equal(frame.keyFrame, i === 0);
    assert.equal(frame.duration, 16667);
    if (i % 2 === 0) assert.deepEqual(b[i / 2], { ...frame, duration: 33333 });
  }
  assert.equal(b[3].timestamp, 100000);
});

test("omitted pattern preserves the static and moving controls", async () => {
  for (const gop of ["0", "1"]) {
    const { sequence, clipProfiles } = controller({ KEEP_TEST_GOP: gop });
    const [main, light] = clipProfiles(20000, 2000);
    assert.equal(main.bitrate, 20000000);
    assert.equal(light.bitrate, 2000000);
    const pictures = await frames(sequence, light);
    assert.equal(pictures.length, gop === "1" ? 15 : 1);
    assert.equal(pictures[0].original, gop === "1" ? 218 : 126);
    assert.equal(pictures[0].end, gop === "1" ? 48 : 0);
    assert.ok(pictures.every(f => f.word.every(line => !line.includes("#"))));
  }
});
