# Tela principal mais leve, prática e pixelada — design

Data: 2026-12-07 · Projeto: `keep-app/app` (Rust, eframe/egui 0.37, Windows)
Esboço de referência aprovado: `C:\Users\Lenda\.opencode\plan\.superpowers\brainstorm\keep-ui\content\layout-pixel-v7.html`
(abre com as fontes e ícones reais copiados para a mesma pasta; medidas tiradas na largura mínima de 440 px).
Ao implementar, copiar este documento para `keep-app/docs/superpowers/specs/` e o esboço para junto dele.

## Intenção

Depois de muito uso, o visual novo do Keep ficou **poluído**: moldura dupla, sombra e textura em
toda seção, um topo de ~120 px com a cabine do mascote, e o volume e o microfone escondidos
embaixo da dobra. Também há incômodos de uso: a lista de apps da mesa de áudio é uma caixa
pequena (152 px fixos) onde é ruim achar o app, e a janela não lembra o tamanho.

A pessoa quer algo **prático, com qualidade de vida, funcional e bonito**: menos coisa na tela,
controles no lugar onde se espera, e o tema pixelado mais forte, não mais fraco.

## Objetivos

1. Tela de transmissão reorganizada na "versão B": sem faixa de topo, seções sem caixa, a lista
   de apps ocupando o espaço livre, o volume e o microfone sempre visíveis, e a pessoa e os
   controles de iniciar/parar no rodapé.
2. Lista de apps ordenada e agrupada: tocando agora → marcados → outros.
3. Janela lembra o último tamanho.
4. Barra de título própria do Keep, contínua com o app (referência: a janela do Discord).
5. Identidade pixelada mais forte: cantos em degrau, contorno preto grosso com realce de 1 px,
   sombras duras, réguas tracejadas, controles desenhados em blocos, medidor em LEDs.
6. Nenhuma linha quebra nem sai do lugar na largura mínima (440 px).

## Não-objetivos

- Volume separado para o microfone (vem depois; este trabalho só deixa o lugar pronto).
- Lembrar a posição da janela ou o estado maximizado.
- Mudar o que cada controle faz (modos de áudio, qualidade, servidor, atalho): só onde e como aparecem.
- Mudar a barra lateral de lives além do necessário para combinar com a barra de título.

## Anti-objetivos (seria fracasso mesmo funcionando)

- Perder o encaixe da janela por arraste até a borda da tela, Win + setas, ou o redimensionar pelas bordas.
- Texto cortado, quebrando linha ou saindo de botão em qualquer largura ≥ 440 px.
- O visual ficar "genérico/flat" — a leveza vem de tirar camadas, não de tirar o pixel.
- Animações novas que redesenham a tela continuamente (o Keep disputa a placa de vídeo com o jogo).
  A única animação nova é a transição de ≤ 250 ms entre telas, que só redesenha enquanto acontece.

## Abordagens consideradas (barra de título)

1. **Escolhida — o Keep desenha a barra inteira** com `ViewportBuilder::with_decorations(false)`:
   arraste (`ViewportCommand::StartDrag`), duplo clique para maximizar/restaurar, botões de
   minimizar/maximizar/fechar e redimensionar pelas bordas (`ViewportCommand::BeginResize`),
   tudo em egui. Mantém o encaixe por arraste e Win + setas. Perde o menu de encaixe do
   Windows 11 que aparece ao parar o mouse no botão maximizar. Escolhida por ser simples e
   de baixo risco.
2. Manter a moldura nativa e desenhar por cima (subclasse da janela, `WM_NCCALCSIZE` /
   `WM_NCHITTEST`, como Discord/Chrome). Mantém tudo, mas é muito código de baixo nível
   disputando a janela com o winit; descartada pelo risco.
3. Só pintar a barra nativa (o que existe hoje em `ui/frame.rs`). Não atende o pedido.

**Plano B (decidido pela pessoa):** a barra própria é a **primeira tarefa, como prova isolada** na
janela real. Se `with_decorations(false)` quebrar o encaixe por arraste, Win + setas ou o
redimensionar pelas bordas, volta-se à barra nativa pintada de hoje (`frame.rs::apply` +
`paint_border`) e entrega-se todo o resto. Por isso nenhuma outra tarefa depende da barra própria,
e `frame.rs::apply` só é apagado depois que a prova passar.

## O que foi decidido (pela pessoa)

### Estrutura geral da janela (de cima para baixo)

- **Barra de título** (32 px, cor `SIDEBAR`, contorno inferior `INK` de 2 px), cobrindo toda a
  largura, inclusive acima da barra lateral, para as duas parecerem uma peça só. Nome "KEEP" em
  Silkscreen centralizado na janela; à direita três botões pixelados (40×30): minimizar,
  maximizar/restaurar, fechar. Hover: fundo `SURFACE_ELEVATED`; no fechar, fundo `RED`. Sem ícone
  à esquerda (o selo do Keep já está na barra lateral).
- **Barra lateral** igual à de hoje (68 px, fotos de 42 px).
- **Corpo** com rolagem, seções Servidor, Tela e Áudio.
- **Rodapé** com a pessoa e o botão grande.

### Seções do corpo (sem caixa em volta)

Cada seção é: ícone 16 px + título em Silkscreen + **régua tracejada** até a direita
(traço 4 px, espaço 4 px, cor `BORDER_STEEL`), com o selo (MONITOR / WASAPI etc.) logo após o título.

- **Servidor**: seletor + botão de opções (engrenagem) para admin, como hoje.
- **Tela**: seletor + atualizar. Abaixo, "▸ QUALIDADE" clicável (abre as opções como hoje) e,
  **na linha de baixo**, o resumo: parado "1080p · 60 fps · até 8 Mbps"; ao vivo
  "1920×1080 · 60 fps · 7,9 Mbps" + selo GPU/CPU, com o nome do encoder ao passar o mouse.
  (Os números técnicos que hoje ficam no HUD ao vivo passam a morar aqui.)
- **Áudio**, com espaçamento extra acima (separar da Qualidade): seletor de modo + ajuda;
  a lista de apps; depois **duas linhas**:
  - "🔊 Transmissão" + fader + "100%".
  - "🎤 Microfone" + chave + "ligado/desligado" — linha própria para receber um fader no futuro.
- Nos modos sem lista ("Tudo, menos um app", "Todo o som do computador", "Nenhum som de apps"),
  as linhas Transmissão e Microfone ficam **no mesmo lugar, no fim da seção Áudio**, para não
  mudarem de posição ao trocar o modo; o espaço da lista fica vazio/ocupado pelo conteúdo do modo.
  "Tudo, menos um app" continua com o seletor "Deixar de fora" de hoje. *(Call do designer.)*

### Lista de apps (modo "Só os apps marcados")

- Ordem: **tocando agora** → **marcados** (inclusive os fechados, com selo FECHADO) → **outros**;
  ordem alfabética do nome exibido dentro de cada grupo.
- Rótulos pequenos de grupo em Silkscreen ("TOCANDO AGORA", "MARCADOS", "OUTROS"); grupo vazio não aparece.
- Altura: cresce até ocupar o espaço livre entre o seletor e as linhas de volume/microfone,
  sem a altura fixa de 152 px; só rola por dentro quando passa disso. Com poucos apps, a caixa
  ainda ocupa o espaço disponível (como no esboço). A tela inteira continua rolando quando a
  janela é baixa demais; nesse caso a lista tem uma altura mínima razoável.
- Linha marcada: fundo azul translúcido + filete de 2 px `ACCENT_GLOW` à esquerda.
  Caixa de marcar pixelada. Apps tocando mostram o mini-equalizador; não precisa animar sozinho.

### Rodapé — parado

- Linha 1: **foto da conta 42 px** (mesmo tamanho das fotos da barra lateral) com moldura pixel e
  LED no canto (cinza parado, vermelho ao vivo); ao lado, o **nome** e, **na mesma linha e
  centralizado na altura do nome**, o botão **"AVISAR NO CHAT"**: botão-chave pixelado de 22 px de
  altura, **sem ícone**, com LED verde aceso quando ligado (substitui a chave + texto de hoje).
  Abaixo do nome, o estado em Silkscreen ("■ EM ESPERA", "VERIFIQUE", "NOVA VERSÃO", "SEM LIVES",
  "ENCERRADA", "PREPARANDO", "CONECTANDO"…) com a cor de hoje.
- Clicar na foto abre Configurações na seção Conta.
- Linha 2: botão grande "INICIAR TRANSMISSÃO" (relevo, sombra dura, como hoje). Ícone 24 px e
  bloco de texto **centralizados juntos**; o atalho aparece **embaixo do título como teclinhas**
  (`CTRL` `+` `SHIFT` `+` `F9`). Precisa caber com atalhos de 3 teclas; no esboço sobram 39 px de cada lado.

### Rodapé — ao vivo

- **Faixa ao vivo no topo do rodapé**, logo acima do botão Parar: fundo vermelho-escuro com
  pontilhado vermelho, filete vermelho em cima. Linha 1: LED piscando + "AO VIVO" + tempo
  (dígitos Jersey) + "· N assistindo" (lista de nomes ao passar o mouse, como hoje). Linha 2:
  medidor de som em LEDs ocupando a largura + botão "Copiar link" (o aviso "Link copiado" continua).
- Avisos da live (`live_warnings`) continuam aparecendo, abaixo da faixa.
- Linha final: foto 42 px com borda verde + botão "PARAR TRANSMISSÃO" vermelho, com o mesmo
  alinhamento do Iniciar e o atalho em teclinhas (o atalho liga e desliga, `toggle_stream`).
- Estados "Preparando…/Encerrando…" seguem como hoje, no lugar do botão.

### Mascote

Sai do app inteiro, inclusive da tela de login (que fica com a logo). O estado que ele
representava continua como texto/cor no rodapé. Sprites e código do mascote podem ser removidos.

### Configurações

Esboços aprovados: `layout-config-v2.html` (conteúdo) e `transicao.html` (opção B), na mesma pasta do esboço principal.

- **Cobrem a janela inteira** abaixo da barra de título: somem a barra lateral e o rodapé
  (inclusive durante a live).
- **Cabeçalho**: uma linha simples (sem faixa pontilhada) com a seta "Voltar (Esc)", "CONFIGURAÇÕES"
  e a dica ESC. Durante a live, entre o título e a dica, um selo **"● AO VIVO"** vermelho; clicar
  nele volta à tela principal (com a mesma transição).
- Seções, nesta ordem:
  1. **CONTA** (nova): foto 42 px, nome (com "…"), "Entrou com Discord" e o botão "Sair da conta"
     (que sai da tela principal). Mantém a regra de hoje: sair só com a transmissão parada.
  2. **DISCORD**: as 3 chaves de hoje, cada uma com "?".
  3. **ATALHO** (separada de "Atalho e janela"): chave "Atalho para iniciar e parar"; abaixo, as
     teclas como **teclinhas** (mesmo desenho do botão grande) num campo clicável — clicar espera a
     nova combinação, como hoje ("Clique para mudar" na dica, "Esc cancela" enquanto espera) — e
     "Restaurar" à direita quando não é o padrão. Avisos de combinação ocupada continuam.
  4. **JANELA E SONS**: minimizar para a bandeja, sons da transmissão, "Tamanho da interface" com
     os botões 90/100/125/150% na linha de baixo.
  5. **DONO DO KEEP** (só para o dono, filete cobre à esquerda, selo "SÓ VOCÊ VÊ"): Cloudflare TURN,
     Consumo por live e Servidores do Keep viram **três linhas que abrem ao clicar** (fechadas por
     padrão), cada uma com um resumo à direita: espaço disponível da franquia; período + total do
     consumo; número de pedidos aguardando decisão (ou nada). O conteúdo aberto é o de hoje.
  6. **SOBRE**: igual ao de hoje (selo da versão, verificar atualizações, licenças, arquivos + abrir
     pasta, caminho com "…", texto de 32 dias e aviso de privacidade).

### Transição entre telas (opção B, "dissolver em pixels")

- Ao entrar e sair das Configurações (engrenagem, seta, Esc, foto do rodapé, selo AO VIVO): blocos
  de 16 px na cor `BACKGROUND` cobrem a área abaixo da barra de título em ordem embaralhada em ~5
  quadros, a tela troca, e os blocos se desfazem em ~5 quadros. Total ≤ 250 ms.
- Só pede quadros enquanto acontece; depois, nada. A barra de título não participa.
- Cliques durante a transição valem para a tela de destino (não ficam presos).
- *(Call do designer)*: a tela de opções do servidor (`Screen::Guild`) recebe o mesmo tratamento
  (cobre a janela, cabeçalho simples, mesma transição), por ser uma tela do mesmo tipo.
- *(Call do designer)*: se o Windows estiver com "Efeitos de animação" desligado, troca sem transição.

### Visual leve em todas as telas

Configurações e opções de servidor usam o mesmo estilo de seção (título + régua, sem caixa,
sem sombra dupla, sem pontilhado nos cabeçalhos). Botões, seletores, chaves e caixas de
marcar ficam pixelados (cantos em degrau de 2 px, contorno `INK`, realce de 1 px em cima).
O botão grande mantém o relevo. Somem: moldura dupla dos painéis, sombra dos painéis, textura
pontilhada dos cabeçalhos, a cabine do mascote.

### Nada quebra linha

Regra para todo o app: **títulos, rótulos, botões, seletores e selos** nunca quebram; se não
couber, terminam em "…" e o texto inteiro aparece ao passar o mouse. **Avisos e explicações**
(avisos amarelos, `StartWarning`, `live_warnings`, "Pare a transmissão para mudar…", alertas de erro
e de nova versão) continuam quebrando linha normalmente — cortá-los esconderia informação.
Tudo verificado na largura mínima de 440 px. *(Call do designer.)*

### Tamanho da janela

Lembra o **último tamanho** (não a posição). Salvo no `config.toml` junto com o resto.
Só o tamanho "normal": maximizado não sobrescreve. Ao abrir, respeita o mínimo (440×560) e não
abre maior que a área útil do monitor.

## Calls que eu (designer) fiz — a pessoa pode contestar

- Grupos com rótulos na lista de apps (ela não pediu, viu no esboço e não recusou).
- Barra de título sem ícone à esquerda e título centralizado na janela.
- Contorno da janela: mantém a borda interna atual (`paint_border`), que acende quando a janela tem foco.
- Só títulos/rótulos/botões/seletores/selos recebem "…"; avisos quebram linha (ver "Nada quebra linha").
- Volume e microfone fixos no fim da seção Áudio em todos os modos.
- Um app marcado que está tocando aparece em "TOCANDO AGORA" (como no esboço).
- Opções do servidor cobrem a janela e usam a mesma transição das Configurações.
- Sem transição quando o Windows está com os efeitos de animação desligados.
- O mini-equalizador e o LED da faixa piscam só quando a tela já está sendo redesenhada
  (a live já redesenha para o medidor); nenhuma animação nova pede quadros sozinha.

## Restrições técnicas e o que o código faz hoje

- egui 0.37 / eframe 0.37, `glow`. Janela criada em `app/src/main.rs::viewport()`
  (`with_inner_size([500, 760])`, `with_min_inner_size([440, 560])`); o ícone vazio é proposital (teste existente).
- Barra nativa colorida via DWM em `app/src/ui/frame.rs::apply` (chamado em `logic` quando o foco muda);
  com a janela sem decoração, os atributos de barra perdem sentido. A borda interna é `paint_border`.
- `Config` (`app/src/config.rs`, `#[serde(default)]`) é carregada em `KeepApp::new`, **depois** de a
  janela existir; o tamanho precisa ser lido em `main.rs` antes do `run_native`. A gravação passa por
  `KeepApp::persist` com adiamento enquanto o ponteiro está pressionado — arrastar a borda da janela
  não pode gerar uma gravação por quadro.
- Existe a opção `ui_scale` (zoom da interface): o tamanho salvo precisa ser no mesmo espaço de
  medida que `with_inner_size` usa, independente do zoom do egui.
- Layout: `ui/view.rs::draw` (painéis), `ui/stream.rs` (cabeçalho, seções, controles, HUD ao vivo,
  `app_mixer_list`, `APPS_HEIGHT`), `ui/widgets.rs` (`pixel_panel`, `paint_pixel_box`, `broadcast_button`,
  `pixel_switch`, `pixel_fader`, `segmented_vu_meter`), `ui/sidebar.rs`, `ui/settings.rs`, `ui/assets.rs`
  (mascote, `dither_tile`), `ui/theme.rs` (cores e fontes Silkscreen / Pixelify / Jersey / IBM Plex).
- `ui/tests.rs` (grande) testa posições e textos da tela (ex.: "MESA DE ÁUDIO, WASAPI", estado
  do mascote ao encerrar). Os testes que fixam o layout antigo mudam junto; o comportamento que
  eles protegem (ex.: queda não conta como "encerrada") continua testado.
- Acessibilidade: o que for desenhado à mão mantém `widget_info` (já é a regra do código).
- Regras do projeto: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` antes de concluir.

## Deixado para quem constrói

- Como dividir os widgets novos (seção, botão-chave, teclinhas, faixa ao vivo) entre `widgets.rs` e arquivos novos.
- Como desenhar os cantos em degrau no egui (retângulos sobrepostos, malha etc.).
- Como detectar a borda para redimensionar (largura da área de captura, cursores).
- Se a sombra nativa da janela volta via DWM ao ficar sem decoração (desejável, não obrigatório).
- Ordem das tarefas e o que testar automaticamente versus conferir na janela real.
