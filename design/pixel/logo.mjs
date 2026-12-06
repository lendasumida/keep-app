// Logo 148×90: placa azul em degradê com o nome "Keep" em pixel art.
// Porte fiel do esboço aprovado da logo; o teste do sha256 em pixel-art.test.mjs fixa o resultado.
import { fromHexGrid } from './image.mjs';
import { GRIDS } from './icon.mjs';
import { ICON_COLORS as PAL } from './palette.mjs';

// Glifos das letras: '#' = pixel cheio (ampliado por u).
const GK = [
  '##......', '##......', '##......', '##......', '##......',
  '##....##', '##...##.', '##..##..', '##.##...', '#####...',
  '######..', '##..##..', '##...##.', '##....##', '##....##',
];
const GE = [
  '..#####..', '.#######.', '###...###', '##.....##', '#########',
  '#########', '##.......', '###....##', '.#######.', '..#####..',
];
const GP = [
  '#######..', '########.', '##....###', '##.....##', '##.....##',
  '##.....##', '##.....##', '##....###', '########.', '#######..',
  '##.......', '##.......', '##.......', '##.......',
];

// Focinho do rosto, nas letras da paleta dos ícones.
const NOSE = [
  '...KKKKKKKK...',
  '.KKnnhhNNNNKK.',
  'KNnhhNNNNNNNNK',
  'KNnhNNNNNNNNNK',
  'KkkkNNNNNNkkkK',
  'KNkkNNNNNNkkNK',
  '.KNNNNkkNNNNK.',
  '..KKKKkkKKKK..',
  '......KK......',
  '....KK..KK....',
];

// Cores da placa (tema degradê).
const TOP = '#7885F5';
const BASE = '#5562D6';
const MID = '#4752C4';
const LOW = '#2D358A';
const BOT = '#232A70';
const SHADOW = '#1D2160';

// Cores do volume das letras.
const LETTER_COLORS = {
  fill: PAL.F,
  light: '#F7D29A',
  shade: PAL.f,
  ext: PAL.B,
  extDark: PAL.b,
  depth: 3,
};

// Matriz de pontilhado 4×4 (Bayer) do degradê.
const BAYER = [
  [0, 8, 2, 10],
  [12, 4, 14, 6],
  [3, 11, 1, 9],
  [15, 7, 13, 5],
];

const N4 = [[1, 0], [-1, 0], [0, 1], [0, -1]];

function grid(w, h) {
  return Array.from({ length: h }, () => Array(w).fill(null));
}

// Carimba um glifo ('#') ampliado u vezes em (x0, y0).
function stamp(g, rows, x0, y0, u, val) {
  rows.forEach((r, y) => {
    for (let x = 0; x < r.length; x++) {
      if (r[x] !== '#') continue;
      for (let dy = 0; dy < u; dy++) {
        for (let dx = 0; dx < u; dx++) {
          const X = x0 + x * u + dx;
          const Y = y0 + y * u + dy;
          if (g[Y] && X >= 0 && X < g[0].length) g[Y][X] = val;
        }
      }
    }
  });
}

// Desenha um sprite de letras da paleta; '.' é transparente.
function sprite(g, rows, x0, y0) {
  rows.forEach((r, y) => {
    for (let x = 0; x < r.length; x++) {
      const ch = r[x];
      if (ch === '.' || !PAL[ch]) continue;
      const Y = y0 + y;
      const X = x0 + x;
      if (g[Y] && X >= 0 && X < g[0].length) g[Y][X] = PAL[ch];
    }
  });
}

// Amplia um desenho 2× e refaz o contorno 'K' com 1 px.
function up2(rows) {
  const H = rows.length * 2;
  const W = rows[0].length * 2;
  const g = [];
  for (let y = 0; y < H; y++) {
    let s = '';
    for (let x = 0; x < W; x++) s += rows[y >> 1][x >> 1];
    g.push(s.split(''));
  }
  // fora = '.' alcançável pela borda
  const out = grid(W, H).map((r) => r.map(() => false));
  const st = [];
  for (let x = 0; x < W; x++) st.push([x, 0], [x, H - 1]);
  for (let y = 0; y < H; y++) st.push([0, y], [W - 1, y]);
  while (st.length) {
    const [x, y] = st.pop();
    if (x < 0 || y < 0 || x >= W || y >= H || out[y][x] || g[y][x] !== '.') continue;
    out[y][x] = true;
    st.push([x + 1, y], [x - 1, y], [x, y + 1], [x, y - 1]);
  }
  // tira o contorno antigo (2 px) encostado no fora
  const strip = [];
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (g[y][x] !== 'K') continue;
      const touches = N4.some(([dx, dy]) => {
        const X = x + dx;
        const Y = y + dy;
        return X < 0 || Y < 0 || X >= W || Y >= H || out[Y][X];
      });
      if (touches) strip.push([x, y]);
    }
  }
  strip.forEach(([x, y]) => (g[y][x] = '.'));
  // contorno novo de 1 px em volta do que sobrou
  const add = [];
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (g[y][x] !== '.') continue;
      const touches = N4.some(([dx, dy]) => {
        const c = (g[y + dy] || [])[x + dx];
        return c && c !== '.' && c !== 'K';
      });
      if (touches) add.push([x, y]);
    }
  }
  add.forEach(([x, y]) => (g[y][x] = 'K'));
  return g.map((r) => r.join(''));
}

// Letras com volume (topo claro, base escura), extrusão para baixo e contorno.
function letters(W, H, place, u, col) {
  const M = grid(W, H);
  place.forEach(([gl, x, y]) => stamp(M, gl, x, y, u, true));
  const out = grid(W, H);
  const inM = (x, y) => M[y] && M[y][x];
  // fora = alcançável pela borda; os miolos das letras não contam (sem volume dentro do "e")
  const fora = grid(W, H).map((r) => r.map(() => false));
  const st = [];
  for (let x = 0; x < W; x++) st.push([x, 0], [x, H - 1]);
  for (let y = 0; y < H; y++) st.push([0, y], [W - 1, y]);
  while (st.length) {
    const [x, y] = st.pop();
    if (x < 0 || y < 0 || x >= W || y >= H || fora[y][x] || inM(x, y)) continue;
    fora[y][x] = true;
    st.push([x + 1, y], [x - 1, y], [x, y + 1], [x, y - 1]);
  }
  const isFora = (x, y) => y < 0 || y >= H || x < 0 || x >= W || fora[y][x];
  // extrusão: distância (1..depth) até a letra mais próxima acima
  const E = grid(W, H);
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (inM(x, y) || !fora[y][x]) continue;
      for (let d = 1; d <= col.depth; d++) {
        if (inM(x, y - d)) {
          E[y][x] = d;
          break;
        }
      }
    }
  }
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (inM(x, y)) {
        let c = col.fill;
        if (isFora(x, y - 1)) c = col.light;
        else if (isFora(x, y + 1) || !inM(x, y + 1) || isFora(x, y + 2)) c = col.shade;
        out[y][x] = c;
      } else if (E[y][x]) {
        out[y][x] = E[y][x] === col.depth ? col.extDark : col.ext;
      }
    }
  }
  const solid = (x, y) => out[y] && out[y][x];
  const ring = [];
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (!solid(x, y) && (solid(x + 1, y) || solid(x - 1, y) || solid(x, y + 1) || solid(x, y - 1))) {
        ring.push([x, y]);
      }
    }
  }
  ring.forEach(([x, y]) => (out[y][x] = PAL.K));
  return out;
}

// (ex, ey) é o canto da letra "e" (u = 3). O miolo de cima vira o olho: preto com brilho.
function eyes(g, ex, ey) {
  for (let y = ey + 6; y < ey + 12; y++) {
    for (let x = ex + 6; x < ex + 21; x++) {
      if (g[y][x] === null) g[y][x] = PAL.K;
    }
  }
  sprite(g, ['WWW', 'WW.'], ex + 10, ey + 7);
  sprite(g, ['W'], ex + 17, ey + 10);
}

// Bandana triangular vermelha com listra escura e pontos claros.
function bandana(g, cx, y0, hw0, rows) {
  const pts = [];
  for (let i = 0; i < rows; i++) {
    const hw = Math.max(1, Math.round(hw0 - (i * hw0) / rows));
    for (let x = cx - hw; x < cx + hw; x++) pts.push([x, y0 + i, i, x - cx]);
  }
  const set = new Set(pts.map((p) => p[0] + ',' + p[1]));
  pts.forEach(([x, y, i, dx]) => {
    let c = PAL.R;
    if (Math.abs(dx + 0.5) < 2.5 && i > 0) c = PAL.q;
    else if (i > 0 && (x * 3 + y * 5) % 11 === 0) c = PAL.r;
    g[y][x] = c;
  });
  pts.forEach(([x, y]) => {
    N4.forEach(([a, b]) => {
      const X = x + a;
      const Y = y + b;
      if (!set.has(X + ',' + Y) && g[Y] && g[Y][X] == null) g[Y][X] = PAL.K;
    });
  });
}

// Letras e rosto (128×72), sem a placa.
function artwork() {
  const W = 128;
  const H = 72;
  const u = 3;
  const yx = 26;
  const hat = up2(GRIDS[32].slice(0, 10));
  const g = letters(
    W,
    H,
    [[GK, 7, yx - 15], [GE, 34, yx], [GE, 64, yx], [GP, 94, yx]],
    u,
    LETTER_COLORS,
  );
  eyes(g, 34, yx);
  eyes(g, 64, yx);
  bandana(g, 63, yx + 30, 18, 12);
  sprite(g, NOSE, 56, yx + 19);
  sprite(g, hat, 31, yx - 19);
  return g;
}

export function logoImage() {
  const W = 148;
  const H = 90;
  const ox = 10;
  const oy = 8;
  const r = 6;
  const A = artwork();
  const g = grid(W, H);
  // placa com cantos arredondados de raio r
  const inside = (x, y) => {
    if (x < 0 || y < 0 || x >= W || y >= H) return false;
    const cx = Math.min(x, W - 1 - x);
    const cy = Math.min(y, H - 1 - y);
    if (cx >= r || cy >= r) return true;
    const dx = r - cx - 0.5;
    const dy = r - cy - 0.5;
    return dx * dx + dy * dy <= r * r + 0.5;
  };
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (!inside(x, y)) continue;
      const edge = !inside(x - 1, y) || !inside(x + 1, y) || !inside(x, y - 1) || !inside(x, y + 1);
      let c;
      if (edge) c = PAL.K;
      else if (!inside(x, y - 2)) c = TOP;
      else if (!inside(x, y + 3) || !inside(x, y + 2)) c = BOT;
      else {
        const t = (y / H) * 3;
        const b = BAYER[y & 3][x & 3] / 16;
        c = t + b < 1 ? BASE : t + b < 2 ? MID : LOW;
      }
      g[y][x] = c;
    }
  }
  // sombra projetada das letras e do rosto sobre a placa
  for (let y = 0; y < A.length; y++) {
    for (let x = 0; x < A[0].length; x++) {
      if (!A[y][x]) continue;
      const X = x + ox + 2;
      const Y = y + oy + 2;
      if (g[Y] && inside(X, Y) && !(A[y + 2] && A[y + 2][x + 2])) g[Y][X] = SHADOW;
    }
  }
  for (let y = 0; y < A.length; y++) {
    for (let x = 0; x < A[0].length; x++) {
      if (A[y][x]) g[y + oy][x + ox] = A[y][x];
    }
  }
  return fromHexGrid(g);
}
