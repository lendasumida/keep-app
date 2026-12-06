// Cores dos ícones: letra usada nos esboços → #RRGGBB maiúsculo.
export const ICON_COLORS = {
  K: '#161317',
  k: '#0B090C',
  F: '#EAB56E',
  f: '#C98A4B',
  w: '#F7E1B5',
  C: '#BD7A48',
  c: '#E6A873',
  B: '#955530',
  b: '#5E3118',
  N: '#2A2430',
  n: '#4A444D',
  h: '#8A8199',
  W: '#FFFFFF',
  R: '#9C2332',
  q: '#5E1622',
  r: '#F0D7A1',
};

// Cores extras usadas só no logo.
const LOGO_COLORS = ['#F7D29A', '#7885F5', '#5562D6', '#4752C4', '#2D358A', '#232A70', '#1D2160'];

// Todas as cores permitidas (16 dos ícones + 7 do logo = 23).
export const ALLOWED = new Set([...Object.values(ICON_COLORS), ...LOGO_COLORS]);
