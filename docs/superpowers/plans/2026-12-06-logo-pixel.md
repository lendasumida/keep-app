# Nova logo e ícones do Keep em pixel art — Plano de implementação

> **Para quem executa:** use superpowers:subagent-driven-development (recomendado) ou superpowers:executing-plans. Os passos usam caixas de seleção (`- [ ]`).

**Objetivo:** trocar a marca do Keep (ícone `.ico`, bandeja, barra de tarefas, selo, logo da tela de entrada, logo do README) por desenhos feitos pixel a pixel, gerados por um único script Node.

**Arquitetura:** `design/pixel-art.mjs` junta módulos pequenos em `design/pixel/` (paleta, imagem, codificadores PNG/ICO, grades do ícone, gerador da logo) e grava os arquivos. O app Rust só muda em dois pontos: a escala da logo na tela de entrada e o `WM_SETICON` da janela.

**Tecnologias:** Node 26 sem dependências (`node:zlib`, `node:test`), Rust 2024 com eframe 0.37 e crate `windows` 0.62.

**Spec:** `docs/superpowers/specs/2026-12-06-logo-pixel-design.md`. Os desenhos aprovados estão nos esboços em `C:\Users\Lenda\OpenCode\Keep\.superpowers\brainstorm\1722-1796535450\content\`: `simbolo-v5.html` (grades `S.v16`, `S.v24`, `S.v32`) e `logo-fundo.html` (variante `p2`). Esses arquivos ficam fora do repositório.

## Restrições globais

- Só Node, sem pacotes npm, sem Edge e sem PowerShell no gerador.
- Ampliação só inteira e ponto a ponto; nenhum filtro, nenhuma suavização.
- `.ico` com os tamanhos 16, 20, 24, 32, 40, 48, 64 e 256. Derivados por ampliação inteira: 40 = 20×2, 48 = 24×2, 64 = 32×2, 256 = 32×8. O de 20 px é desenhado à mão. Tamanhos menores que 128 em bitmap (DIB); 256 em PNG.
- Paleta fechada (maiúsculas): `#161317 #0B090C #EAB56E #C98A4B #F7E1B5 #BD7A48 #E6A873 #955530 #5E3118 #2A2430 #4A444D #8A8199 #FFFFFF #9C2332 #5E1622 #F0D7A1` (ícone) mais `#F7D29A #7885F5 #5562D6 #4752C4 #2D358A #232A70 #1D2160` (logo).
- Ícone: fundo transparente; cantos de baixo arredondados, raio 2 nos tamanhos 16, 20 e 24 e raio 3 no 32.
- Logo 148×90; `design/keep-logo-pixel.png` é a logo ampliada 4× (592×360).
- Não mudam: mascote, demais `icon_*.png`, o selo de 32 pontos da barra lateral e a pasta `Keep/design/` fora do repositório. `icon_broadcast.png` é regenerado idêntico.
- Rust (rodar dentro de `app`): `cargo fmt` só nos arquivos alterados, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Falhas antigas não são corrigidas; só se informa o que não passou.
- Trabalhar na branch `logo-pixel`. Mensagens de commit em português, como no histórico.

## Foco da revisão

Entradas e condições que a spec implica e nenhum teste de tarefa cobriria por si só, da mais provável à menos:

1. Zoom de 125% e 150%: a bandeja pede os quadros de 20 e 24 px; o `.ico` precisa ter cada um como desenho próprio. (Tarefas 3 e 5.)
2. Máscara do bitmap do `.ico`: linha de máscara de `ceil(size/32)*4` bytes; um erro aqui faz o Windows recusar ou pintar de preto. (Tarefa 1.)
3. "Mesma cara" em todos os tamanhos: olhos, focinho e bandana na mesma altura relativa. (Tarefas 2 e 3.)
4. Logo da tela de entrada com zoom fracionário (125%, 150%, 175%) ou janela estreita: escala inteira em pixels físicos, nunca menor que 1. (Tarefa 6.)
5. Gerar duas vezes dá bytes idênticos (sem ruído nos diffs), e pastas de saída que não existem são criadas. (Tarefa 5.)

Fora dos testes, a verificação final confere o atalho fixado com ícone antigo (cache do Windows). (Tarefa 9.)

---

### Task 1: Paleta, imagem e codificadores PNG/ICO

**Arquivos:**
- Criar: `design/pixel/palette.mjs`, `design/pixel/image.mjs`, `design/pixel/encode.mjs`, `design/pixel/test-support.mjs`, `design/pixel-art.test.mjs`

**Interfaces — Produz:**
- `palette.mjs`: `ICON_COLORS: Record<string,string>` (letra → `#RRGGBB` em maiúsculas; mapa dos esboços: `K #161317, k #0B090C, F #EAB56E, f #C98A4B, w #F7E1B5, C #BD7A48, c #E6A873, B #955530, b #5E3118, N #2A2430, n #4A444D, h #8A8199, W #FFFFFF, R #9C2332, q #5E1622, r #F0D7A1`) e `ALLOWED: ReadonlySet<string>` com as 23 cores da restrição global.
- `image.mjs`: `type PixelImage = { width: number, height: number, rgba: Uint8Array }`; `fromRows(rows: string[], colors: Record<string,string>, roundBottom?: number): PixelImage` (`.` é transparente; lança erro para letra desconhecida ou linha de largura diferente; com `roundBottom = r`, descarta o pixel `(x,y)` com `y > altura/2` quando `cx = min(x, w-1-x)` e `cy = min(y, h-1-y)` são ambos `< r` e `(r-cx-.5)² + (r-cy-.5)² > r² + .3`); `fromHexGrid(grid: (string|null)[][]): PixelImage`; `enlarge(image: PixelImage, factor: number): PixelImage` (lança erro se `factor` não for inteiro ≥ 1); `colorsOf(image: PixelImage): Set<string>` (cores opacas, maiúsculas).
- `encode.mjs`: `encodePng(image: PixelImage): Buffer` (RGBA 8 bits, filtro 0, determinístico); `encodeIco(images: PixelImage[]): Buffer` (na ordem dada; largura < 128 em DIB 32 bpp com máscara de 1 bit, ≥ 128 em PNG; byte de tamanho 0 para 256).
- `test-support.mjs`: `decodePng(buffer: Buffer): PixelImage` (RGBA 8 bits, os 5 filtros) e `parseIco(buffer: Buffer): { size: number, bytes: number, format: 'dib' | 'png' }[]`.

- [ ] **Passo 1: testes que falham** em `design/pixel-art.test.mjs` (`node --test design/pixel-art.test.mjs`):
  - `encodePng round-trips pixels exactly` — imagem 5×3 com transparentes e opacos; `decodePng(encodePng(x))` igual a `x`.
  - `encodePng is deterministic` — duas chamadas dão `Buffer.equals`.
  - `enlarge repeats each pixel factor×factor` e `enlarge rejects non-integer factors` (1,5 e 0).
  - `fromRows rejects unknown characters and ragged rows`.
  - `fromRows rounds only the bottom corners` — grade 16×16 cheia, `roundBottom = 2`: alfa 0 em `(0,15)` e `(15,15)`, alfa 255 em `(0,0)` e `(15,0)`.
  - `encodeIco writes DIB entries with a mask padded to 4 bytes per row` — para tamanhos 16, 20, 24, 32, 48, 64: `bytes === 40 + size*size*4 + Math.ceil(size/32)*4*size` e formato `dib`; para 256: formato `png` e byte de tamanho 0.
- [ ] **Passo 2:** rodar e ver falhar (módulos ausentes).
- [ ] **Passo 3:** implementar os quatro módulos com `node:zlib` (`deflateSync`) e CRC32 próprio. Para DIB, linhas de baixo para cima, BGRA, seguidas da máscara com todos os bits em 0.
- [ ] **Passo 4:** rodar e ver passar.
- [ ] **Passo 5: commit** — `git add design/pixel design/pixel-art.test.mjs docs/superpowers` e `git commit -m "Gerador de pixel art: paleta, imagem e codificadores PNG e ICO"` (inclui a spec e este plano).

### Task 2: Grades do ícone em 16, 24 e 32 px

**Arquivos:**
- Criar: `design/pixel/icon.mjs`
- Alterar: `design/pixel-art.test.mjs`

**Interfaces — Consome:** `fromRows`, `enlarge`, `ICON_COLORS` (Tarefa 1).
**Interfaces — Produz:** `GRIDS: Record<number, string[]>` (por ora chaves 16, 24, 32); `ICO_SIZES: number[]` = `[16, 20, 24, 32, 40, 48, 64, 256]`; `iconImage(size: number): PixelImage`. Raio de canto: 2 para 16/20/24, 3 para 32. Derivados: 48 = `enlarge(iconImage(24), 2)`, 64 = `enlarge(iconImage(32), 2)`, 256 = `enlarge(iconImage(32), 8)`. Tamanhos 20 e 40 lançam `Error('20 px ainda sem desenho')` até a Tarefa 3.

- [ ] **Passo 1: testes que falham:**
  - `icon grids are square and use only icon colors` (para 16, 24, 32).
  - `the bottom corners are transparent and the top is not cut` — alfa 0 em `(0, n-1)` e `(n-1, n-1)` para cada tamanho.
  - `the 16 px grid is the approved reference` — sha256 das linhas unidas por `\n` igual ao valor calculado no passo 3.
  - `48, 64 and 256 are whole-number enlargements` — comparam `rgba` com `enlarge` dos tamanhos de origem.
  - `the eye highlight sits at the same relative height in every size` — primeira linha com pixel `W` dividida por `n`, diferença máxima de 0,05 entre todos os tamanhos disponíveis.
- [ ] **Passo 2:** rodar e ver falhar.
- [ ] **Passo 3:** copiar **sem alterar** as grades `S.v16`, `S.v24` e `S.v32` de `simbolo-v5.html` para `GRIDS`; calcular o sha256 do 16 px e fixá-lo no teste; implementar `iconImage`.
- [ ] **Passo 4:** rodar e ver passar.
- [ ] **Passo 5: commit** — `"Grades aprovadas do ícone em 16, 24 e 32 px"`.

### Task 3: Ícone de 20 px desenhado à mão (precisa de aprovação do usuário)

**Arquivos:**
- Alterar: `design/pixel/icon.mjs`, `design/pixel-art.test.mjs`

**Interfaces — Consome:** `GRIDS`, `iconImage` (Tarefa 2). **Produz:** `GRIDS[20]` e `iconImage(20)` / `iconImage(40) = enlarge(iconImage(20), 2)`; os testes da Tarefa 2 passam a incluir o 20.

- [ ] **Passo 1:** incluir 20 nos testes de grade e de altura do brilho do olho; ver falhar.
- [ ] **Passo 2:** desenhar `GRIDS[20]` (20 linhas de 20 letras): as mesmas formas do 16 px (chapéu com aba curvada, olhos com brilho, focinho, boca de um traço, bandana com ponta), com a linha de cada elemento interpolada entre as grades de 16 e de 24. Nada de ampliar o 16 ou reduzir o 24 por filtro.
- [ ] **Passo 3:** rodar e ver passar.
- [ ] **Passo 4:** gerar uma prévia (16, 20, 24 e 32 lado a lado, cada um ampliado para a mesma altura de 240 px) em `C:\Users\Lenda\AppData\Local\Temp\claude\44500f6a2df0f969\7d59abbd-40c4-4e9f-962c-559b0531daf4\scratchpad\icone20.png` e conferir se o 20 parece o mesmo cachorro.
- [ ] **Passo 5: ponto de parada para o usuário.** Quem coordena mostra a prévia ao usuário e só segue com a aprovação; se pedir ajustes, voltar ao passo 2.
- [ ] **Passo 6: commit** — `"Ícone de 20 px desenhado à mão"`.

### Task 4: Gerador da logo 148×90

**Arquivos:**
- Criar: `design/pixel/logo.mjs`
- Alterar: `design/pixel-art.test.mjs`

**Interfaces — Consome:** `GRIDS[32]`, `fromHexGrid`, `ICON_COLORS`, `ALLOWED`. **Produz:** `logoImage(): PixelImage` (148×90, fundo fora da placa transparente).

- [ ] **Passo 1: fixar o desenho aprovado.** Executar o `<script>` de `logo-fundo.html` no Node (trocar `const cache={};` por uma linha que exporte `L`, com `document` falso) e calcular o sha256 dos bytes RGBA de `L.p2` (148×90). Escrever o teste `logo matches the approved sketch` comparando com esse valor; ver falhar (módulo ausente).
- [ ] **Passo 2: testes de apoio que falham:** `logo is 148×90 and the plate corners are transparent`; `logo uses only allowed colors`; `the logo hat is the 32 px icon hat enlarged 2× with a 1 px outline` (as 10 primeiras linhas de `GRIDS[32]` passadas pela mesma função de ampliação com contorno afinado).
- [ ] **Passo 3:** portar para `logo.mjs`, sem mudar números, a lógica da variante `p2` do esboço: glifos `GK`, `GE`, `GP` e `NOSE`, `letters`, `eyes`, `bandana`, `plate('degrade')`, `up2` e `sprite`. O chapéu vem de `GRIDS[32].slice(0, 10)` e não de uma cópia. Exportar só `logoImage`.
- [ ] **Passo 4:** rodar e ver passar, inclusive a igualdade com o esboço.
- [ ] **Passo 5: commit** — `"Gerador da logo com o nome em pixel art"`.

### Task 5: Script de geração, arquivos novos e limpeza

**Arquivos:**
- Criar: `design/pixel-art.mjs`
- Alterar (regenerados): `app/assets/keep.ico`, `app/assets/keep.png`, `app/assets/pixel/keep_badge.png`, `app/assets/pixel/logo.png`, `app/assets/pixel/icon_broadcast.png`, `design/keep-logo-pixel.png`
- Remover: `design/build.mjs`, `design/keep-logo.svg`, `design/keep-icone.svg`, `design/keep-icone-pequeno.svg`, `scripts/make-pixel-art.ps1`
- Alterar: `design/pixel-art.test.mjs`

**Interfaces — Consome:** `iconImage`, `ICO_SIZES`, `logoImage`, `encodePng`, `encodeIco`, `enlarge`. **Produz:** `build(options: { assetsDir: string, designDir: string }): Promise<string[]>` (caminhos gravados, criando pastas que faltam); ao rodar `node design/pixel-art.mjs`, usa `app/assets` e `design` relativos ao arquivo. Gravações: `keep.ico` = `encodeIco(ICO_SIZES.map(iconImage))`; `keep.png` = `iconImage(256)`; `pixel/keep_badge.png` = `iconImage(32)`; `pixel/logo.png` = `logoImage()`; `pixel/icon_broadcast.png` = 24×24 branco (centro 11,5; `d` = distância ao centro; aceso se `d ≤ 3,4` ou, quando `|dy| ≤ |dx|·1,05`, se `6,1 ≤ d ≤ 7,7` ou `9,5 ≤ d ≤ 11,1`; regra do `make-pixel-art.ps1`); `keep-logo-pixel.png` = `enlarge(logoImage(), 4)`.

- [ ] **Passo 1: fixar o ícone de transmitir.** Antes de qualquer mudança, decodificar o `app/assets/pixel/icon_broadcast.png` atual com `decodePng` e calcular o sha256 do RGBA; usar no teste `icon_broadcast keeps the pixels it has today`.
- [ ] **Passo 2: testes que falham** (todos chamam `build` numa pasta temporária):
  - `build writes the six files and creates missing folders`.
  - `keep.ico lists 16, 20, 24, 32, 40, 48, 64 and 256` (via `parseIco`).
  - `every written PNG uses only allowed colors` e tem o tamanho esperado (256×256, 32×32, 148×90, 592×360, 24×24).
  - `build twice produces identical bytes`.
  - `the 20 and 24 px frames are not enlargements of the 16 px frame` (quadros do `.ico` decodificados diferem de `enlarge` de qualquer outro tamanho).
- [ ] **Passo 3:** implementar `build` e a entrada de linha de comando; rodar os testes até passarem.
- [ ] **Passo 4:** rodar `node design/pixel-art.mjs`; conferir com `git status` que só os seis arquivos mudaram e que `icon_broadcast.png` não aparece como alterado em pixels; abrir `keep.png`, `logo.png` e `keep-logo-pixel.png` e olhar.
- [ ] **Passo 5:** remover os cinco arquivos antigos (`git rm`).
- [ ] **Passo 6: commit** — `"Ícones e logo regerados em pixel art pelo novo script"`.

### Task 6: Logo da tela de entrada em escala inteira de pixels físicos

**Arquivos:**
- Alterar: `app/src/ui/stream.rs:154-171`, `app/src/ui/tests.rs`

**Interfaces — Produz:** `pub(super) fn logo_scale(logo_width: f32, available_width: f32, pixels_per_point: f32) -> u32` = `min(floor(2·ppp), floor(available_width·ppp / logo_width)).max(1)`.

- [ ] **Passo 1: testes que falham** em `tests.rs`: `logo_scale` com largura 148 devolve 2 para `(500, 1.0)`; 1 para `(200, 1.0)`; 2 para `(500, 1.25)`; 3 para `(500, 1.5)`; 2 para `(200, 1.5)`; 3 para `(500, 1.75)`; e 1 para `(10, 1.0)`.
- [ ] **Passo 2:** rodar `cargo test logo_scale` e ver falhar.
- [ ] **Passo 3:** implementar `logo_scale` e usá-la em `stream.rs`: tamanho em pontos = tamanho da textura × `n` ÷ `pixels_per_point`, com o canto superior esquerdo arredondado à grade de pixels físicos; usar o tamanho da textura (`assets.logo`) em vez de 128×72 fixo; remover o `paint_pixel_box` em volta da logo (a placa já tem contorno e chanfro) e manter o espaço de 12 pontos antes da cabine do mascote.
- [ ] **Passo 4:** `cargo test` completo e `cargo clippy --all-targets -- -D warnings` sem falhas novas; rodar `KEEP_UI_PREVIEW=1 KEEP_UI_PREVIEW_SIGNED_OUT=1 cargo run` e olhar a tela de entrada.
- [ ] **Passo 5: commit** — `"Logo da tela de entrada em escala inteira de pixels físicos"`.

### Task 7: Ícones do executável na janela e na barra de tarefas

**Arquivos:**
- Alterar: `app/src/ui/frame.rs`, `app/src/ui/mod.rs:295-300`, `app/src/ui/tests.rs`

**Interfaces — Produz:** `pub(super) fn apply_icons(handle: isize) -> bool` em `frame.rs`: com `handle == 0` devolve `false` sem chamar o Windows; senão carrega o recurso de ícone 1 do executável (`GetModuleHandleW(None)`, `LoadImageW` com `GetSystemMetrics(SM_CXICON)` e `SM_CXSMICON`, como `tray.rs:347-356`) e envia `WM_SETICON` com `ICON_BIG` e `ICON_SMALL`; devolve `true` só se os dois foram definidos, registrando em `log::debug!` o que falhar. É chamada uma vez em `KeepApp::new`, logo depois de `frame::handle_of(cc)`. Segue valendo `with_icon(window_icon())` em `main.rs` como reserva.

- [ ] **Passo 1: testes que falham** em `tests.rs`: `apply_icons refuses a null window handle` (devolve `false`); `a real window gets a big and a small icon` — cria uma janela oculta de classe `STATIC` com `CreateWindowExW`, chama `apply_icons`, confere que `WM_GETICON` com `ICON_BIG` e com `ICON_SMALL` devolve valor não nulo, e a destrói.
- [ ] **Passo 2:** rodar e ver falhar.
- [ ] **Passo 3:** implementar `apply_icons` e chamá-la em `KeepApp::new`.
- [ ] **Passo 4:** `cargo test`, `cargo clippy --all-targets -- -D warnings`.
- [ ] **Passo 5: commit** — `"A janela usa os ícones do executável nos tamanhos do sistema"`.

### Task 8: README e arquivos de apoio

**Arquivos:**
- Alterar: `README.md:1`, `README.md:139`

- [ ] **Passo 1:** na linha 1, trocar `width="512"` por `width="592"` (tamanho natural da imagem; qualquer outra largura redimensiona o pixel art com filtro no GitHub).
- [ ] **Passo 2:** na linha 139, trocar `design\build.mjs` e `scripts\make-pixel-art.ps1` por `design\pixel-art.mjs` (rode `node design/pixel-art.mjs` e `node --test design/pixel-art.test.mjs`), e acrescentar uma frase: se o Windows continuar mostrando o ícone antigo num atalho fixado, recriar o atalho ou rodar `ie4uinit.exe -show` atualiza o cache de ícones.
- [ ] **Passo 3: commit** — `"README com a logo nova e o novo gerador"`.

### Task 9: Verificação final por um subagente independente

Quem verifica é um subagente novo, que **não altera arquivos** e devolve um relatório com a saída de cada comando.

- [ ] **Passo 1:** `node --test design/pixel-art.test.mjs` passa; `node design/pixel-art.mjs` rodado duas vezes não deixa mudanças novas no `git status`.
- [ ] **Passo 2:** em `app`: `cargo fmt --check` nos arquivos alterados, `cargo clippy --all-targets -- -D warnings` e `cargo test`; separar falhas antigas das causadas pela mudança.
- [ ] **Passo 3: janela em execução.** Abrir `KEEP_UI_PREVIEW=1 cargo run` (não interfere no Keep em uso), achar a janela "Keep" por PowerShell, ler os ícones com `WM_GETICON` (`ICON_BIG` e `ICON_SMALL`), converter para bitmap e comparar pixel a pixel com os quadros do `keep.ico` de tamanho `GetSystemMetrics(SM_CXICON)` e `SM_CXSMICON`; fotografar a barra de tarefas e a bandeja e olhar o resultado.
- [ ] **Passo 4:** tela de entrada (`KEEP_UI_PREVIEW_SIGNED_OUT=1`): capturar a janela e confirmar a logo nítida, sem moldura, e a cabine do mascote logo abaixo.
- [ ] **Passo 5:** conferir `design/keep-logo-pixel.png` (592×360) e o README renderizado.
- [ ] **Passo 6:** dizer com franqueza o que não pôde ser verificado (por exemplo, zoom de 125% e 150% numa tela real, coberto só pelos testes de `logo_scale` e pelos quadros do `.ico`) e o que o usuário ainda deve olhar.
