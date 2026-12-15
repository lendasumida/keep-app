"use strict";

// The half-second loop shares a 960 × 540 grid. Each cell spans 4 × 4
// samples at 540p and 8 × 8 at 1080p. Only numeric rectangles cross to Edge.
const glyphs = {
  K: ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#"],
  E: ["#####", "#....", "#....", "####.", "#....", "#....", "#####"],
  P: ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."]
};

function textPattern({ width, framerate }) {
  const scale = width / 960;
  const rect = (x, y, w, h, value) => [x * scale, y * scale, w * scale, h * scale, value];
  const count = framerate / 2;
  const frames = Array.from({ length: count }, (_, i) => [
    rect(0, 64, 960, 32, 126),
    rect(960 * i / count, 64, 32, 32, 218)
  ]);
  // The input buffer persists between frames. KEEP stays on the dark half.
  for (const [index, letter] of Array.from("KEEP").entries()) {
    for (const [y, row] of glyphs[letter].entries()) {
      for (let x = 0; x < row.length; x++) {
        if (row[x] === "#") frames[0].push(rect(432 + 24 * index + x * 4, 352 + y * 4, 4, 4, 218));
      }
    }
  }
  return frames;
}

module.exports = { textPattern };
