# Nova logo e ícones do Keep em pixel art

Data: 2026-12-06

## Por quê

O visual Pixelcast do app (paleta em `app/src/ui/theme.rs`, fonte Silkscreen, botões chanfrados)
ficou coerente, mas a marca não acompanhou:

- o ícone da bandeja e o de 24–48 px viram ruído: o desenho vetorial é encolhido
  automaticamente e o "ee", o focinho e a aba do chapéu disputam os mesmos pixels;
- a logo grande do README é a de 128×72 ampliada 4×, com letras serrilhadas e genéricas;
- a barra de tarefas ainda mostra o ícone antigo.

O objetivo é que o Keep seja **reconhecível na bandeja e na barra de tarefas** e que a logo do
GitHub pareça uma tela de título de jogo em pixel art moderno (referência: Dead Cells),
mantendo as raízes da logo original: a palavra "keep" com o cachorro da foto (focinho grande,
chapéu de cowboy, bandana).

## Objetivos

- Ícone desenhado pixel a pixel em cada tamanho, todos com a mesma cara.
- Logo com o nome desenhada em grade de pixels, sem conversão automática de vetor.
- Mesmas cores do app; nada de cor fora da paleta combinada abaixo.
- A barra de tarefas, a bandeja, o executável, o selo da barra lateral, a tela de entrada,
  o Discord e o README mostram a marca nova.

## Fora do escopo

- Mascote Keepinho e os demais ícones de interface (`icon_*.png`) não mudam.
- Ícone com estados (por exemplo, bandana vermelho-vivo ao vivo) e luz de borda índigo:
  ideias guardadas para depois.
- A pasta `Keep/design/` fora do repositório não é tocada.

## O que não pode acontecer

- Tamanhos com proporções diferentes entre si (foi o problema das primeiras rodadas).
- Ícone borrado: nenhum tamanho pode ser reduzido ou ampliado com filtro; só ampliação
  inteira, ponto a ponto.
- Windows redimensionando o ícone de 256 px para a barra de tarefas.

## Abordagens consideradas

1. **Tudo desenhado à mão na grade (escolhida).** Cada tamanho é um desenho de pixels; a logo
   é montada de letras em grade e de peças do próprio ícone. Dá mais trabalho, mas cada pixel
   é intencional e os tamanhos ficam fiéis entre si.
2. Refazer os SVG com formas mais simples e manter a conversão automática. Mais barato, mas
   mantém o problema de nitidez nos tamanhos pequenos.
3. Usar o mascote como ícone. Coerente, mas pouco reconhecível a 16 px e longe da escrita
   "keep".

## O que foi decidido (aprovado nas rodadas de esboço)

Os desenhos aprovados estão nos esboços em `Keep/.superpowers/brainstorm/1722-1796535450/content/`:

- **Ícone:** `simbolo-v5.html`, grades `S.v16`, `S.v24` e `S.v32`, com o mapa de cores `P`.
  Direção "focinho na câmera": o rosto dourado ocupa o ícone inteiro, chapéu de cowboy
  inteiro no topo (copa amassada, aba curvada), olhos pretos com brilho, focinho, boca e
  bandana amarrada caindo em triângulo. O **16 px é a referência**: o 32 px é ele ampliado 2×
  com contorno afinado para 1 px e três detalhes mínimos (brilho do olho, sorriso, pontinhos
  da bandana); o 24 px é ele ampliado 1,5× e acertado à mão. Cantos de baixo arredondados
  (raio 2 no 16 e no 24, raio 3 no 32), fundo transparente.
- **Logo com o nome:** `logo-fundo.html`, variante `p2` ("índigo em degradê pontilhado"),
  148×90. Letras "keep" em grade (unidade de 3 px) no dourado do pelo, com topo claro,
  base sombreada, extrusão marrom de 3 px e contorno de 1 px; o miolo de cima de cada "e"
  é um olho preto com brilho; chapéu (o do ícone de 32 px ampliado 2× com contorno afinado)
  por cima dos "ee", focinho entre eles, bandana embaixo. Placa com cantos arredondados
  (raio 6), contorno escuro, brilho no topo, sombra embaixo e degradê de `#5562D6` /
  `#4752C4` / `#2D358A` com pontilhado Bayer 4×4; as letras projetam sombra `#1D2160`
  deslocada 2 px.
- **Paleta:** a do tema (`INK`, `ACCENT`, `ACCENT_GLOW`, `ACCENT_DARK`, `COPPER`,
  `COPPER_LIGHT`, `BROWN`) mais os tons do cachorro já usados na logo original: pelo
  `#EAB56E`/`#C98A4B`, creme `#F7E1B5`, focinho `#2A2430`/`#4A444D`/`#8A8199`/`#0B090C`,
  sombra do chapéu `#5E3118`, bandana `#9C2332`/`#5E1622`/`#F0D7A1`, branco `#FFFFFF`
  (brilho dos olhos), topo claro das letras `#F7D29A` e a placa da logo (`#7885F5`,
  `#5562D6`, `#4752C4`, `#2D358A`, `#232A70`, sombra `#1D2160`).
  *(Decisão de quem escreveu: o desenho aprovado manda; a paleta do teste é exatamente a de
  cores usadas nos esboços aprovados.)*

Ajuste na execução, pedido pelo usuário: os narizes do 20, 24 e 32 px passaram a seguir o
formato do 16 px (topo reto, laterais retas, afunilamento até a ponta tocar a bandana); no
32 px o sorrisinho saiu e os pontinhos da bandana viraram dois pontos de 2×2, o desenho do
16 px ampliado 2×. As grades de 24 e 32 deixam de ser cópia literal do esboço
`simbolo-v5.html`.

## Como será feito

**Fonte única em pixels.** Um script Node sem dependências, `design/pixel-art.mjs`, guarda as
grades do ícone e o gerador da logo (o mesmo código dos esboços) e grava os PNG e o ICO
(PNG codificado com `node:zlib`). Ele substitui `design/build.mjs`, os SVG
`design/keep-logo.svg`, `design/keep-icone.svg`, `design/keep-icone-pequeno.svg` e
`scripts/make-pixel-art.ps1` (que dependia do Edge para desenhar SVG). O ícone de transmitir
(`icon_broadcast.png`), hoje gerado pelo script antigo, passa para o novo sem mudar.

**Arquivos gerados:**

| Arquivo | Conteúdo |
|---|---|
| `app/assets/keep.ico` | 16, 20, 24, 32, 40, 48, 64 e 256 px. Os tamanhos sem desenho próprio saem por ampliação inteira do desenho mais próximo: 40 = 20×2, 48 = 24×2, 64 = 32×2, 256 = 32×8. O 20 px é desenhado à mão a partir do 16/24 (Windows com zoom de 125%). |
| `app/assets/keep.png` | 256 px (32×8), usado pelo Discord e pela janela. |
| `app/assets/pixel/keep_badge.png` | 32 px, selo da barra lateral. |
| `app/assets/pixel/logo.png` | Logo 148×90 da tela de entrada. |
| `design/keep-logo-pixel.png` | Logo ampliada 4× (592×360) para o README. |

**Barra de tarefas.** Hoje a janela recebe só o `keep.png` de 256 px e o Windows o reduz para a
barra, o que borra o desenho. A janela passa a receber, por `WM_SETICON`, os ícones do
próprio executável nos tamanhos do sistema (`SM_CXICON` e `SM_CXSMICON`), como a bandeja já
faz em `tray.rs`, para o Windows usar os desenhos nativos. Se o ícone antigo continuar
aparecendo num atalho fixado, é o cache de ícones do Windows: a verificação inclui recriar o
atalho ou limpar o cache e anotar isso no README.

**Tela de entrada.** `stream.rs` passa de 128×72 para 148×90. A placa já tem contorno e
chanfro, então a moldura `paint_pixel_box` em volta da logo sai. A escala passa a ser um
múltiplo inteiro em **pixels físicos** (a partir de `pixels_per_point`, o maior que couber) e
o retângulo é alinhado à grade física, para a logo ficar nítida a 125% e 150%.
*(Decisão de quem escreveu: a regra de ampliação inteira vale em pixels físicos para a
bandeja, a barra de tarefas e a logo da tela de entrada. O selo de 32 pontos da barra
lateral continua como está hoje; fazê-lo inteiro em toda escala exigiria mexer no layout da
barra lateral, o que fica fora deste trabalho.)*

**README.** A imagem do topo continua `design/keep-logo-pixel.png`; o parágrafo que cita
`design/build.mjs` e `scripts/make-pixel-art.ps1` passa a citar `design/pixel-art.mjs`.

## Verificação

- Testes do Rust e clippy como de costume.
- Um teste confere que cada PNG gerado só usa cores da paleta e tem o tamanho esperado, e que
  o ICO contém os oito tamanhos.
- Conferência visual: os PNG ampliados lado a lado; o app rodando com a bandeja e a barra de
  tarefas a 100%, 125% e 150%; o README no GitHub claro e escuro.

## Fica a critério de quem implementar

- O desenho do 20 px, seguindo a regra de fidelidade ao 16 px (mostrar antes de fechar).
- Organização interna do `pixel-art.mjs`.
- Como chamar o `WM_SETICON` (na criação da janela pelo `eframe`/`winit` ou logo depois).
