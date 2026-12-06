// Grades do ícone e geração por tamanho. As grades abaixo são a fonte da verdade do ícone:
// foram desenhadas à mão, e o esboço de onde saíram foi editado depois.
import { fromRows, enlarge } from './image.mjs';
import { ICON_COLORS } from './palette.mjs';

export const GRIDS = {
  16: [
    '.....KKKKKK.....',
    '....KcCCCBBK....',
    '.Kc.KKKKKKKK.cK.',
    'KBccCCCCCCCCccBK',
    '.KbBBBBBBBBBBbK.',
    '.KffffffffffffK.',
    'KFFFWKFFFFWKFFFK',
    'KFFFKKFwwFKKFFFK',
    'KFFFwKKKKKKwFFFK',
    'KfFFwKnhNNKwFFfK',
    'KfFwwKkNNkKwwFfK',
    'KffwwwKKKKwwwffK',
    'KffwwwwKKwwwwffK',
    'KfKRRRRRRRRRRKfK',
    'KffKRrRqqRrRKffK',
    'KKKKKKKqqKKKKKKK',
  ],
  20: [
    '......KKKKKKKK......',
    '.....KccCCCCBBK.....',
    '.Kc..KKKKKKKKKK..cK.',
    'KBccCCCCCCCCCCCCccBK',
    '.KbbBBBBBBBBBBBBbbK.',
    '.KffffffffffffffffK.',
    'KFFFFFFFFFFFFFFFFFFK',
    'KFFFFWKFFFFFFWKFFFFK',
    'KFFFFKKFFwwFFKKFFFFK',
    'KFFFFKKFwwwwFKKFFFFK',
    'KFFFFwKKKKKKKKwFFFFK',
    'KfFFFwKnhNNNNKwFFFfK',
    'KfFFwwKkNNNNkKwwFFfK',
    'KffwwwwKKKKKKwwwwffK',
    'KffwwwwwKKKKwwwwwffK',
    'KffwwwwwwKKwwwwwwffK',
    'KffKRRRRRRRRRRRRKffK',
    'KffKRrRRRRRRRRrRKffK',
    'KfffKRrRRqqRRrRKfffK',
    'KKKKKKKKKqqKKKKKKKKK',
  ],
  24: [
    '.......KKKKKKKKKK.......',
    '......KccCCCCCBBBK......',
    '......KcCCCCCCBBBK......',
    '.KcK..KKKKKKKKKKKK..KcK.',
    'KBcccCCCCCCCCCCCCCCcccBK',
    'KBBccCCCCCCCCCCCCCCccBBK',
    '.KbbBBBBBBBBBBBBBBBBbbK.',
    '.KffffffffffffffffffffK.',
    'KFFFFFFFFFFFFFFFFFFFFFFK',
    'KFFFFFWKKFFFFFFWKKFFFFFK',
    'KFFFFFKKKFFwwFFKKKFFFFFK',
    'KFFFFFKKKFwwwwFKKKFFFFFK',
    'KFFFFFFwKKKKKKKKwFFFFFFK',
    'KfFFFFwwKnhhNNNKwwFFFFfK',
    'KfFFFFwwKNhNNNNKwwFFFFfK',
    'KfFFFwwwKkNNNNkKwwwFFFfK',
    'KffFwwwwwKKKKKKwwwwwFffK',
    'KffFwwwwwwKKKKwwwwwwFffK',
    'KffFwwwwwwwKKwwwwwwwFffK',
    'KffKRRRRRRRRRRRRRRRRKffK',
    'KffKRrRRRRRRRRRRRRrRKffK',
    'KffffKRrRRRqqRRRrRKffffK',
    'KfffffKRRrRqqRrRRKfffffK',
    'KKKKKKKKKKKqqKKKKKKKKKKK',
  ],
  32: [
    '..........KKKKKKKKKKKK..........',
    '.........KccCCCCCCBBBBK.........',
    '........KcccCCCCCCCBBBBK........',
    '........KccCCCCCCCCCBBBK........',
    '...Kc...KKKKKKKKKKKKKKKK...cK...',
    '..KBcc..KKKKKKKKKKKKKKKK..ccBK..',
    'KBBBccccCCCCCCCCCCCCCCCCccccBBBK',
    'KBBBccCCCCCCCCCCCCCCCCCCCCccBBBK',
    '..KbbbBBBBBBBBBBBBBBBBBBBBbbbK..',
    '...KbbbbbbbbbbbbbbbbbbbbbbbbK...',
    '..KffffffffffffffffffffffffffK..',
    '.KfFFFFFFFFFFFFFFFFFFFFFFFFFFfK.',
    'KFFFFFFFWWKKFFFFFFFFWWKKFFFFFFFK',
    'KFFFFFFFWKKKFFFFFFFFWKKKFFFFFFFK',
    'KFFFFFFFKKKKFFwwwwFFKKKKFFFFFFFK',
    'KFFFFFFFKKKKFwwwwwwFKKKKFFFFFFFK',
    'KFFFFFFFwwKKKKKKKKKKKKwwFFFFFFFK',
    'KFFFFFFFwwKnnhhNNNNNNKwwFFFFFFFK',
    'KffFFFFFwwKNnhhNNNNNNKwwFFFFFffK',
    'KffFFFFFwwKNnhNNNNNNNKwwFFFFFffK',
    'KffFFFwwwwKkkkNNNNkkkKwwwwFFFffK',
    'KffFFFwwwwKNkkNNNNkkNKwwwwFFFffK',
    'KfffffwwwwwwKKKKKKKKwwwwwwfffffK',
    'KfffffwwwwwwKKKKKKKKwwwwwwfffffK',
    'KfffffwwwwwwwwKKKKwwwwwwwwfffffK',
    'KfffffwwwwwwwwKKKKwwwwwwwwfffffK',
    'KfffKRRRRRRRRRRRRRRRRRRRRRRKfffK',
    'KfffKRRRRRRRRRRRRRRRRRRRRRRKfffK',
    'KfffffKRRRrrRRqqqqRRrrRRRKfffffK',
    'KfffffffKRrrRRqqqqRRrrRKfffffffK',
    'KffffffffffffKqqqqKffffffffffffK',
    'KKKKKKKKKKKKKKKqqKKKKKKKKKKKKKKK',
  ],
};

export const ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 256];

// Raio dos cantos inferiores arredondados, por tamanho de grade.
const ROUND = { 16: 2, 20: 2, 24: 2, 32: 3 };

function drawn(size) {
  const rows = GRIDS[size];
  if (!rows) throw new Error(`Tamanho sem grade: ${size}`);
  return fromRows(rows, ICON_COLORS, ROUND[size]);
}

export function iconImage(size) {
  switch (size) {
    case 16:
    case 20:
    case 24:
    case 32:
      return drawn(size);
    case 40:
      return enlarge(drawn(20), 2);
    case 48:
      return enlarge(drawn(24), 2);
    case 64:
      return enlarge(drawn(32), 2);
    case 256:
      return enlarge(drawn(32), 8);
    default:
      throw new Error(`Tamanho sem suporte: ${size}`);
  }
}
