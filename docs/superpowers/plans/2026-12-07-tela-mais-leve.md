# Tela mais leve, prática e pixelada — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Reorganizar a janela do Keep na "versão B" aprovada (barra de título própria, seções sem caixa, lista de apps agrupada e elástica, pessoa e iniciar/parar no rodapé, faixa ao vivo acima do Parar), sem mascote, com o tema pixelado mais forte e a janela lembrando o tamanho.

**Architecture:** Tudo em egui 0.37 dentro de `keep-app/app/src/ui`. A barra de título vira um painel egui (`ui/titlebar.rs`) com a janela sem decoração; a primeira tarefa é uma prova isolada com plano B. Funções puras novas (agrupar apps, medir/guardar tamanho da janela, direção de redimensionar, teclas do atalho) carregam a lógica testável; o desenho é verificado pelos testes de acessibilidade existentes (`test_support::{position, shows, texts, click}`) e pela prévia `KEEP_UI_PREVIEW`.

**Tech Stack:** Rust 2024 (MSVC stable), eframe/egui 0.37 (`glow`), crate `windows` 0.62, `toml`/`serde`.

**Spec:** `C:\Users\Lenda\.opencode\plan\2026-12-07-tela-mais-leve-design.md` (copiado para o repo na Task 1). Esboço de referência: `C:\Users\Lenda\.opencode\plan\.superpowers\brainstorm\keep-ui\content\layout-pixel-v7.html` (+ fontes e ícones na mesma pasta).

## Global Constraints

- Repositório: `C:\Users\Lenda\OpenCode\Keep\keep-app`; crate em `app/`. Comandos rodam em `app/`.
- Antes de concluir cada tarefa: `cargo fmt` (só nos arquivos alterados; se ele quiser mudar outros, avisar), `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Não corrigir avisos antigos nem reformatar fora do escopo.
- Comentários e textos em português do Brasil, no estilo dos existentes (frases curtas explicando o porquê).
- Largura mínima da janela: 440 px (`with_min_inner_size([440.0, 560.0])`); tudo precisa caber nela.
- Títulos, rótulos, botões, seletores e selos: uma linha, "…" + texto inteiro na dica. Avisos e explicações quebram linha.
- Nenhuma animação nova pode pedir redesenho sozinha (`request_repaint*`); só aproveita quadros que já acontecem. Única exceção: a transição entre telas (Task 9), que pede quadros só durante seus ≤ 250 ms.
- Todo controle desenhado à mão mantém `widget_info` com nome legível (os testes acham controles por ele).
- Cores só de `ui/theme.rs`; fontes: Silkscreen (`pixel_font`), Pixelify (`body_font`), Jersey (`mono_font`/dígitos).
- Barra de título: 32 px, cor `SIDEBAR`, filete inferior `INK` 2 px, título "KEEP" centralizado na janela, botões 40×30 "Minimizar", "Maximizar"/"Restaurar", "Fechar"; hover `SURFACE_ELEVATED`, no Fechar `RED`; sem ícone à esquerda.
- Foto da conta no rodapé: 42 px (= `sidebar::PHOTO`). Botão "Avisar no chat": 22 px de altura, sem ícone, LED verde quando ligado, na linha do nome.
- Atalho no botão grande: teclinhas embaixo do título; precisa caber com 3 teclas (`Ctrl+Shift+F9`).
- Commits pequenos, mensagem em português no estilo do `git log` (ex.: "Barra de título própria do Keep"). Trabalhar no branch `tela-mais-leve`.

## Review Focus

1. Janela maximizada, minimizada ou escondida na bandeja não pode gravar o tamanho (ao reabrir viria gigante ou zerada) → teste na Task 2.
2. Com o tamanho da interface em 125%/150% (`ui_scale`), reabrir precisa dar o mesmo tamanho na tela, não um tamanho multiplicado → teste na Task 2.
3. Nomes longos (conta, executável, título de janela) na largura de 440 px precisam terminar em "…" sem empurrar o botão "Avisar no chat" nem o selo para fora → testes nas Tasks 4 e 6.
4. Sem nenhum app com som / todos fechados / Windows sem separação por app: a lista mostra o texto vazio e volume e microfone continuam no mesmo lugar → teste na Task 4.
5. Atalho desligado ou longo (`Ctrl+Alt+Shift+F12`): o botão grande continua centralizado, sem teclinhas no primeiro caso, sem sair do botão no segundo → teste na Task 6.
6. Clique ou Esc no meio da transição: não pode acionar um botão da tela que está saindo nem prender a tela → teste `esc_goes_back_with_the_same_transition` e a regra de ignorar cliques na primeira metade (Task 9).

---

### Task 1: Barra de título própria (prova isolada, com plano B)

**Files:**
- Create: `app/src/ui/titlebar.rs`
- Modify: `app/src/main.rs:47-55` (`viewport`), `app/src/ui/mod.rs` (declarar `mod titlebar;`, `logic` em `1273-1278`), `app/src/ui/view.rs:16-105` (`draw`), `app/src/ui/frame.rs` (`apply`)
- Create: `docs/superpowers/specs/2026-12-07-tela-mais-leve-design.md` (cópia do spec) e `docs/superpowers/specs/2026-12-07-tela-mais-leve-esboco/` (`layout-pixel-v7.html`, `layout-config-v2.html`, `transicao.html` + fontes + ícones)
- Test: `app/src/ui/titlebar.rs` (módulo `tests`) e `app/src/ui/tests.rs`

**Interfaces:**
- Produces: `pub(super) const TITLE_BAR: f32 = 32.0;` `pub(super) fn title_bar(ui: &mut Ui, maximized: bool)` (desenha o `egui::Panel::top("title-bar")`); `pub(super) fn resize_direction(pointer: Pos2, window: Rect, grip: f32) -> Option<egui::ResizeDirection>`; `pub(super) const RESIZE_GRIP: f32 = 5.0;`

- [ ] **Step 1:** `git switch -c tela-mais-leve`; copiar o spec e o esboço para os caminhos acima; commit "Spec: tela mais leve".
- [ ] **Step 2: Testes que falham** em `titlebar.rs`:

```rust
#[test]
fn the_edges_and_corners_resize_and_the_middle_does_not() {
    let w = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 700.0));
    assert_eq!(resize_direction(pos2(1.0, 350.0), w, RESIZE_GRIP), Some(ResizeDirection::West));
    assert_eq!(resize_direction(pos2(499.0, 699.0), w, RESIZE_GRIP), Some(ResizeDirection::SouthEast));
    assert_eq!(resize_direction(pos2(250.0, 1.0), w, RESIZE_GRIP), Some(ResizeDirection::North));
    assert_eq!(resize_direction(pos2(250.0, 350.0), w, RESIZE_GRIP), None);
}
```

e em `tests.rs` (módulo da janela), usando `draw`/`click` de `test_support`:

```rust
#[test]
fn the_title_bar_buttons_minimize_maximize_and_close() {
    let mut app = ready();
    for (label, expected) in [("Minimizar", "Minimized(true)"), ("Maximizar", "Maximized(true)"), ("Fechar", "Close")] {
        let output = click_and_output(&mut app, label); // novo helper em test_support: clica e devolve o FullOutput
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(commands.iter().any(|c| format!("{c:?}") == expected), "{label}");
    }
}

#[test]
fn the_title_bar_shows_on_the_signed_out_screen_too() {
    let mut app = app_with_recorded_tasks();
    assert!(has_button(&mut app, "Fechar"));
    assert!(shows(&mut app, "KEEP"));
}
```

- [ ] **Step 3:** Rodar `cargo test titlebar` e `cargo test title_bar` → FAIL (não existe).
- [ ] **Step 4: Implementar.** `viewport()` ganha `.with_decorations(false)` (o teste do ícone vazio continua). Em `draw`, `titlebar::title_bar(ui, maximized)` é o **primeiro** painel (antes de `self.sidebar(ui)`), em todas as telas; `maximized` vem de `ui.input(|i| i.viewport().maximized == Some(true))`. Na barra: arrastar no fundo → `ViewportCommand::StartDrag`; duplo clique → `Maximized(!maximized)`; botões → `Minimized(true)`, `Maximized(!maximized)` (nome "Restaurar" quando maximizada), `Close` (o pedido passa por `hold_close`, como o X nativo). Ícones dos botões desenhados com retângulos de 2 px (traço de 10 px; "X" em degraus). Redimensionar: antes dos painéis, se o ponteiro está a `RESIZE_GRIP` da borda e a janela não está maximizada, cursor de redimensionar e, no `primary_pressed`, `ViewportCommand::BeginResize(direção)`. `frame::apply` deixa de pintar `CAPTION_COLOR`/`TEXT_COLOR` (mantém modo escuro, cantos retos e cor da borda) — **não apagar** a função. `paint_border` continua.
- [ ] **Step 5:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 6: Prova na janela real** (`cargo run`), conferir e anotar no commit: arrastar até a borda esquerda/direita/topo encaixa; Win+←/→/↑/↓; redimensionar pelas 4 bordas e 4 cantos; duplo clique na barra; arrastar entre monitores; escala do Windows 100% e 150%; minimizar com "minimizar para a bandeja" ligado e desligado; fechar com live no ar (espera a sala, como hoje); a barra de tarefas mostra e restaura a janela.
- [ ] **Step 7: Portão.** Tudo ok → commit "Barra de título própria do Keep". Algo quebrou → **plano B**: `git restore` destes arquivos (volta a barra nativa pintada), registrar o que quebrou em `docs/superpowers/specs/2026-12-07-tela-mais-leve-design.md` (seção "Plano B acionado") e seguir para a Task 2. Nenhuma tarefa seguinte depende desta (as alturas usam `ui.available_*`, não `TITLE_BAR`).

---

### Task 2: A janela lembra o último tamanho

**Files:**
- Modify: `app/src/config.rs` (`Config`, `Default`, `sanitize`), `app/src/main.rs` (`viewport`, `main`), `app/src/ui/mod.rs` (campo novo em `KeepApp`/`blank`, `logic`, `on_exit`)
- Test: `app/src/config.rs` (tests), `app/src/ui/tests.rs`, `app/src/main.rs` (tests)

**Interfaces:**
- Produces: `Config.window_size: Option<[u32; 2]>` (`#[serde(skip_serializing_if = "Option::is_none")]`, em pixels lógicos do Windows, os mesmos de `with_inner_size`); `pub const MIN_WINDOW: [u32; 2] = [440, 560];` em `config.rs`; `fn viewport(saved: Option<[u32; 2]>) -> egui::ViewportBuilder` em `main.rs`; em `ui/mod.rs`: `const WINDOW_SETTLE: Duration = Duration::from_secs(1);`, `pub(super) fn window_size_to_keep(seen: &mut Option<([u32; 2], Instant)>, current: Option<[u32; 2]>, now: Instant) -> Option<[u32; 2]>`, `pub(super) fn logical_size(inner: egui::Vec2, zoom: f32) -> [u32; 2]`, `pub(super) fn fit_window(size: [u32; 2], monitor: Option<egui::Vec2>) -> [u32; 2]`.

- [ ] **Step 1: Testes que falham.**

```rust
// config.rs
#[test]
fn a_saved_window_size_is_read_back_and_kept_above_the_minimum() {
    let root = fresh_dir("window-size"); // helper existente em config.rs (tests)
    let path = root.join("config.toml");
    fs::write(&path, "window_size = [300, 900]\n").unwrap();
    assert_eq!(Config::load_from(&path).window_size, Some([440, 900]));
    assert_eq!(Config::default().window_size, None);
    let _ = fs::remove_dir_all(&root);
}
// ui/tests.rs
#[test]
fn the_window_size_is_kept_only_after_it_settles() {
    let t0 = Instant::now();
    let mut seen = None;
    assert_eq!(window_size_to_keep(&mut seen, Some([600, 800]), t0), None);
    assert_eq!(window_size_to_keep(&mut seen, Some([620, 800]), t0 + Duration::from_millis(500)), None);
    assert_eq!(window_size_to_keep(&mut seen, Some([620, 800]), t0 + Duration::from_millis(1600)), Some([620, 800]));
    // Maximizada, minimizada ou escondida chega como None e nunca grava.
    assert_eq!(window_size_to_keep(&mut seen, None, t0 + Duration::from_secs(5)), None);
}
#[test]
fn the_kept_size_ignores_the_interface_zoom() {
    assert_eq!(logical_size(egui::vec2(400.0, 560.0), 1.5), [600, 840]);
}
#[test]
fn a_window_never_opens_larger_than_the_monitor() {
    assert_eq!(fit_window([3000, 2000], Some(egui::vec2(1920.0, 1040.0))), [1920, 1040]);
    assert_eq!(fit_window([600, 800], None), [600, 800]);
}
// main.rs
#[test]
fn the_window_opens_with_the_saved_size_or_the_default() {
    assert_eq!(viewport(Some([640, 900])).inner_size, Some(egui::vec2(640.0, 900.0)));
    assert_eq!(viewport(None).inner_size, Some(egui::vec2(500.0, 760.0)));
}
```

- [ ] **Step 2:** `cargo test window` → FAIL.
- [ ] **Step 3: Implementar.** `sanitize` aplica `MIN_WINDOW` e teto de 16384. `main` lê `keep::config::Config::load().window_size` antes do `run_native` e passa para `viewport`. Em `logic`: `current` = `None` se `minimized`, `maximized`, `fullscreen` ou `self.hidden`; senão `logical_size(viewport.inner_rect.size(), context.zoom_factor())`; quando `window_size_to_keep` devolver `Some(size)` e for diferente de `config.window_size`, gravar em `self.config.window_size` (o `persist` existente salva). `on_exit` grava o último tamanho estável antes do `persist(true)`. No primeiro quadro com `viewport.monitor_size` conhecido, se `fit_window` mudar o tamanho, mandar `ViewportCommand::InnerSize`.
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5: Janela real:** redimensionar, fechar, abrir → mesmo tamanho; maximizar e fechar → abre no tamanho normal anterior; `ui_scale` 150% → mesmo tamanho na tela.
- [ ] **Step 6:** Commit "Janela lembra o último tamanho".

---

### Task 3: Base visual pixelada — seção sem caixa e cantos em degrau

**Files:**
- Modify: `app/src/ui/widgets.rs` (`paint_pixel_box`, `pixel_panel`, `pixel_switch`, `help`, `pixel_icon_button`, `button`), `app/src/ui/theme.rs` (visuals de `ComboBox`/`checkbox`: cantos 0, contorno `INK`), `app/src/ui/view.rs` (tirar `paint_dither_rect` dos cabeçalhos), todas as chamadas de `pixel_panel` (`stream.rs`, `guilds.rs`, `settings.rs`, `owner.rs`, `guild_admin.rs`)
- Test: `app/src/ui/tests.rs`

**Interfaces:**
- Produces: `pub fn section<R>(ui: &mut Ui, assets: &PixelAssets, icon: Option<PixelIcon>, title: &str, badge: Option<(&str, Color32)>, content: impl FnOnce(&mut Ui) -> R) -> R` (substitui `pixel_panel`, que é removida; mesma assinatura para a troca ser mecânica). Nome acessível do título: `"{title}"` ou `"{title}, {badge}"` com `Role::Heading` (igual ao de hoje). `pub fn paint_step_box(ui: &Ui, rect: Rect, fill: Color32, border: Color32, highlight: Option<Color32>)` — cantos em degrau de 2 px, contorno 2 px, realce de 1 px em cima. `pub fn paint_dashed_rule(ui: &Ui, from: Pos2, to_x: f32)` — traço 4 px, espaço 4 px, 2 px de altura, `BORDER_STEEL`.

- [ ] **Step 1: Teste que falha** — títulos novos e ordem (substitui `the_quality_row_sits_inside_the_video_source`):

```rust
#[test]
fn the_screen_reads_server_then_screen_then_audio() {
    let mut app = ready();
    let server = position(&mut app, "SERVIDOR").y;
    let screen = position(&mut app, "TELA, MONITOR").y;
    let quality = position(&mut app, "Qualidade: 1080p · 60 fps · até 8 Mbps").y;
    let audio = position(&mut app, "ÁUDIO, WASAPI").y;
    assert!(server < screen && screen < quality && quality < audio);
    assert!(!shows(&mut app, "MESA DE ÁUDIO, WASAPI"));
}
```

- [ ] **Step 2:** `cargo test the_screen_reads` → FAIL.
- [ ] **Step 3: Implementar.** `section`: linha com ícone 16 px + título `pixel_font(11.0)` `TEXT_SECONDARY` + selo (fundo `INK`, texto na cor do selo, `pixel_font(9.0)`) + `paint_dashed_rule` até a borda direita; 7 px abaixo, o conteúdo, sem `Frame`, sem sombra, sem dithering, sem rebites. Títulos: "FONTE DE VÍDEO" → "TELA", "MESA DE ÁUDIO" → "ÁUDIO". `paint_pixel_box` passa a desenhar cantos em degrau via `paint_step_box` (sombras dos chamadores continuam onde existem: botão grande, botões pequenos). O resumo da qualidade parado passa a ser "1080p · 60 fps · até 8 Mbps" (`summary`), em linha própria abaixo de "▸ QUALIDADE" (o nome acessível do botão continua `"Qualidade: {summary}"`). Áudio ganha 8 px extras acima. Atualizar os testes que procuravam "FONTE DE VÍDEO…"/"MESA DE ÁUDIO…".
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5: Prévia:** `$env:KEEP_UI_PREVIEW=1; cargo run` (e com `KEEP_UI_PREVIEW_SIGNED_OUT=1`), conferir Configurações e opções do servidor sem caixas, sem pontilhado, cantos em degrau.
- [ ] **Step 6:** Commit "Seções sem caixa e cantos em degrau".

---

### Task 4: Lista de apps agrupada e elástica; volume e microfone em linhas fixas

**Files:**
- Modify: `app/src/ui/stream.rs` (`audio_section`, `app_mixer_list`, `APPS_HEIGHT` sai)
- Test: `app/src/ui/stream.rs` (tests, criar módulo se não houver) e `app/src/ui/tests.rs`

**Interfaces:**
- Consumes: `section` (Task 3).
- Produces: `#[derive(Debug, PartialEq)] pub(super) enum AppGroup { Playing, Marked, Others }`; `pub(super) struct AppRow<'a> { pub exe: &'a str, pub group: AppGroup, pub closed: bool }`; `pub(super) fn app_rows<'a>(apps: &'a [AudioApp], marked: &'a BTreeSet<String>) -> Vec<AppRow<'a>>`; `const APPS_MIN_HEIGHT: f32 = 120.0;`.

- [ ] **Step 1: Testes que falham.**

```rust
#[test]
fn playing_apps_come_first_then_marked_then_the_rest_each_alphabetical() {
    let apps = [app("zoom.exe", false), app("spotify.exe", true), app("discord.exe", false), app("jogo.exe", true)];
    let marked = BTreeSet::from(["jogo.exe".into(), "emulador.exe".into(), "zoom.exe".into()]);
    let rows: Vec<_> = app_rows(&apps, &marked).iter().map(|r| (r.exe, &r.group, r.closed)).collect();
    assert_eq!(rows, [
        ("jogo.exe", &AppGroup::Playing, false), ("spotify.exe", &AppGroup::Playing, false),
        ("emulador.exe", &AppGroup::Marked, true), ("zoom.exe", &AppGroup::Marked, false),
        ("discord.exe", &AppGroup::Others, false),
    ]);
}
// tests.rs
#[test]
fn the_volume_and_microphone_rows_stay_put_in_every_audio_mode() {
    let mut app = ready();
    let in_apps = position(&mut app, "Volume da transmissão").y;
    let mic_apps = position(&mut app, "Incluir meu microfone").y;
    for mode in [AudioMode::System, AudioMode::SystemExcept, AudioMode::Off] {
        app.config.audio.mode = mode;
        assert_eq!(position(&mut app, "Volume da transmissão").y, in_apps, "{mode:?}");
    }
    assert!(mic_apps > in_apps, "o microfone fica na linha de baixo");
}
#[test]
fn with_no_apps_the_list_explains_and_the_volume_is_still_there() {
    let mut app = ready();
    app.apps.clear();
    app.config.audio.apps.clear();
    assert!(shows(&mut app, "Os programas aparecem aqui quando usam o som."));
    assert!(shows(&mut app, "Volume da transmissão"));
}
#[test]
fn a_long_app_name_is_shortened_and_stays_inside_the_window() {
    let long = format!("{}.exe", "programa-com-nome-enorme-".repeat(4));
    let mut app = ready();
    app.apps = vec![app_entry(&long, true)];
    draw_at_width(&mut app, 440.0); // helper criado na Task 6 — se esta tarefa vier antes, criá-lo aqui
    let name = AudioApp::display_name(&long);
    let (_, right) = spans(&mut app, &name)[0];
    assert!(right <= 440.0 - 14.0);
}
```

(`app(exe, playing)` / `app_entry(exe, playing)` é um helper de teste que monta `AudioApp`. Como a Task 4 vem antes da Task 6, **`draw_at_width` nasce aqui**, em `test_support.rs`: igual a `draw`, mas com `screen_rect` de `width × SIZE.y`.)

- [ ] **Step 2:** `cargo test app_rows` / `cargo test volume_and_microphone` → FAIL.
- [ ] **Step 3: Implementar.** Lista: rótulos "TOCANDO AGORA", "MARCADOS", "OUTROS" (`pixel_font(9.0)`, `TEXT_MUTED`; grupo vazio não aparece); linha marcada com fundo `ACCENT` translúcido + filete 2 px `ACCENT_GLOW` à esquerda; caixa de marcar pixelada (nome acessível = nome exibido); selo FECHADO para `closed`; mini-equalizador sem `request_repaint`. Área elástica: altura = `max(APPS_MIN_HEIGHT, fundo_visível − topo_da_área − altura_das_duas_linhas − espaçamentos)`, com `fundo_visível = ui.clip_rect().bottom()`; a mesma área existe nos outros modos (vazia ou com o conteúdo do modo), por isso as linhas ficam no mesmo lugar. Linhas: "Transmissão" (ícone alto-falante + `pixel_fader` + "100%"; nome acessível do fader continua "Volume da transmissão") e, abaixo, "Microfone" (ícone + `pixel_switch` "Incluir meu microfone" + "ligado"/"desligado").
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5:** Commit "Lista de apps agrupada e volume e microfone sempre à vista".

---

### Task 5: Sem faixa de topo e sem mascote; seção Conta nas Configurações

**Files:**
- Modify: `app/src/ui/view.rs` (tira o `Panel::top("header")`), `app/src/ui/stream.rs` (remove `header`, `mascot_tooltip`, mascote do `welcome`), `app/src/ui/mod.rs` (`mascot_state` → `status`, remove `mascot_frame`), `app/src/ui/assets.rs` (remove `MascotState`, mapa e sprites), `app/src/ui/settings.rs` (seção Conta), `app/src/ui/tests.rs`
- Delete: `app/assets/pixel/mascot_*.png` (14 arquivos)

**Interfaces:**
- Produces: `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub(super) enum Mood { Idle, Prep, Live, Empty, Warn, Update, Ended }` em `mod.rs`; `pub(super) fn status(&self) -> (Mood, &'static str)` (mesma lógica e textos de `mascot_state`); `pub(super) fn status_color(mood: Mood) -> Color32` (cores de hoje em `stream.rs:52-58`).

- [ ] **Step 1: Testes que falham.**

```rust
#[test]
fn signing_out_lives_in_the_account_section_of_the_settings() {
    let mut app = ready();
    assert!(!has_button(&mut app, "Sair da conta"));
    click(&mut app, "Configurações");
    assert!(shows(&mut app, "CONTA"));
    click(&mut app, "Sair da conta");
    assert!(app.account.is_none());
}
#[test]
fn signing_out_waits_for_the_stream_to_stop() {
    let mut app = ready();
    on_air(&mut app);
    click(&mut app, "Configurações");
    assert!(!is_enabled(&mut app, "Sair da conta"));
}
```

Renomear `a_stream_that_dropped_does_not_make_the_mascot_celebrate` → `a_stream_that_dropped_is_not_shown_as_ended`, usando `app.status().0` e `Mood::Ended`. Nos testes que clicam "Sair da conta" na tela principal (`tests.rs` ~873, 921, 953, 1035, 1435), clicar "Configurações" antes.

- [ ] **Step 2:** `cargo test signing_out` → FAIL.
- [ ] **Step 3: Implementar.** Seção "CONTA" no topo de `settings_screen`: `pixel_avatar` 42 px, nome (truncado), "Entrou com Discord" e `pixel_button` "Sair da conta" habilitado só com `Stream::Idle` (regra de hoje em `stream.rs:98-116`). A tela de entrada (`welcome`) fica com a logo (`logo_scale` continua), os textos e o botão de entrar; sai a cabine do mascote.
- [ ] **Step 4:** `cargo test` → PASS (sem referências a mascote: `rg -i mascot app/src` vazio); fmt + clippy.
- [ ] **Step 5:** Commit "Sai o mascote e o topo; conta nas Configurações".

---

### Task 6: Rodapé parado — pessoa, "Avisar no chat" e botão com teclinhas

**Files:**
- Modify: `app/src/ui/stream.rs` (`controls`), `app/src/ui/widgets.rs` (`broadcast_button`, `pixel_avatar`), `app/src/ui/tests.rs`, `app/src/ui/test_support.rs` (helper para desenhar em largura 440)

**Interfaces:**
- Consumes: `status`, `status_color` (Task 5).
- Consumes também: `draw_at_width` (criado na Task 4).
- Produces: `pub fn toggle_chip(ui: &mut Ui, on: &mut bool, label: &str) -> Response` (`Role::CheckBox`, selecionado = `*on`); `pub fn shortcut_keys(text: &str) -> Vec<&str>` (`"Ctrl+Shift+F9"` → `["Ctrl", "Shift", "F9"]`); `broadcast_button` mantém a assinatura atual, mas desenha `shortcut` como teclinhas; `pub fn broadcast_content_width(ui: &Ui, text: &str, shortcut: Option<&str>) -> f32` (largura do bloco ícone + texto/teclas, usada no desenho e no teste).

- [ ] **Step 1: Testes que falham.**

```rust
#[test]
fn the_shortcut_is_split_into_keys() {
    assert_eq!(shortcut_keys("Ctrl+Shift+F9"), ["Ctrl", "Shift", "F9"]);
    assert_eq!(shortcut_keys("F9"), ["F9"]);
}
#[test]
fn the_start_button_fits_a_long_shortcut_at_the_minimum_width() {
    // janela de 440: botão = 440 − 68 (barra lateral) − 28 (margens)
    let ctx = egui::Context::default(); widgets::theme(&ctx);
    ctx.run_ui(Default::default(), |ui| {
        let button = 440.0 - 68.0 - 28.0;
        assert!(broadcast_content_width(ui, "Iniciar transmissão", Some("Ctrl+Alt+Shift+F12")) <= button - 24.0);
        assert!(broadcast_content_width(ui, "Iniciar transmissão", None) <= button - 24.0);
    });
}
#[test]
fn the_footer_shows_who_is_signed_in_with_the_chat_toggle_on_the_same_line() {
    let mut app = ready();
    let name = position(&mut app, "Prévia"); // nome de Account::preview()
    let chip = position(&mut app, "Avisar no chat");
    assert!((name.y - chip.y).abs() < 2.0);
    assert!(position(&mut app, "EM ESPERA").y > name.y);
    assert!(position(&mut app, "Iniciar transmissão (Ctrl+Shift+F9)").y > chip.y);
}
#[test]
fn the_chat_toggle_turns_the_announcement_on_and_off() {
    let mut app = ready();
    let before = app.config.announce;
    click(&mut app, "Avisar no chat");
    assert_eq!(app.config.announce, !before);
}
#[test]
fn clicking_the_photo_opens_the_account_settings() {
    let mut app = ready();
    click(&mut app, "Conta");
    assert_eq!(app.screen, Screen::Settings);
}
#[test]
fn a_long_name_is_shortened_and_the_toggle_stays_inside_at_440() {
    let mut app = ready();
    app.account.as_mut().unwrap().user.name = "Um nome de usuário muito comprido demais".into();
    draw_at_width(&mut app, 440.0);
    let (_, chip_right) = spans(&mut app, "Avisar no chat")[0];
    assert!(chip_right <= 440.0 - 14.0);
}
```

(O nome acessível do botão com atalho continua `"{texto} ({teclas})"`, como hoje.)

- [ ] **Step 2:** `cargo test footer` / `cargo test shortcut` → FAIL.
- [ ] **Step 3: Implementar.** Rodapé parado: linha 1 = `pixel_avatar` 42 px com LED 12 px no canto inferior direito (`TEXT_MUTED` parado), clicável com nome acessível "Conta" (abre `Screen::Settings`); coluna com nome (`body_font(16.0)`, truncado) e, à direita na mesma linha e centralizado na altura do nome, `toggle_chip(&mut self.config.announce, "Avisar no chat")`; abaixo, estado `pixel_font(10.0)` na cor `status_color`. Linha 2 = `broadcast_button` 54 px: ícone 24 px + coluna (título `pixel_font(15.0)` e teclinhas `pixel_font(8.0)` com "+" entre elas), bloco centralizado pela largura de `broadcast_content_width`; sem atalho, só o título centralizado com o ícone. Avisos de `selected_window_warning` continuam acima do botão (quebrando linha). A chave antiga "Avisar no chat do Discord" sai.
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5:** Commit "Rodapé com a pessoa, aviso no chat e atalho em teclas".

---

### Task 7: Ao vivo — faixa acima do Parar e números na Qualidade

**Files:**
- Modify: `app/src/ui/stream.rs` (`controls`, `live_status`, `quality_section`, `quality_line`), `app/src/ui/widgets.rs` (`segmented_vu_meter`), `app/src/ui/tests.rs`

**Interfaces:**
- Consumes: `toggle_chip`, `broadcast_button`, `shortcut_keys` (Task 6).
- Produces: `fn live_summary(status: &Status) -> String` (`"1920×1080 · 60 fps · 7,9 Mbps"`, substitui o uso de `quality_line` no HUD).

- [ ] **Step 1: Testes que falham.**

```rust
#[test]
fn on_air_the_live_strip_sits_right_above_the_stop_button() {
    let mut app = ready();
    on_air(&mut app);
    let live = position(&mut app, "AO VIVO").y;
    let copy = position(&mut app, "Copiar link").y;
    let stop = position(&mut app, STOP).y; // nome sem atalho no teste, ou com, conforme o hotkey do teste
    let audio = position(&mut app, "ÁUDIO, WASAPI").y;
    assert!(audio < live && live < copy && copy < stop);
}
#[test]
fn on_air_the_numbers_move_under_quality() {
    let mut app = ready();
    on_air(&mut app); // com status de vídeo 1920×1080, 60 fps, 7 900 kbps
    let quality = position(&mut app, "QUALIDADE").y;
    let numbers = position(&mut app, "1920×1080 · 60 fps · 7,9 Mbps").y;
    assert!(numbers > quality && numbers < position(&mut app, "ÁUDIO, WASAPI").y);
}
```

(Se `Session::inert` não expõe esses números, testar `live_summary` direto com um `Status` montado como em `preview_live_status`.)

- [ ] **Step 2:** `cargo test on_air` → FAIL.
- [ ] **Step 3: Implementar.** Rodapé ao vivo: faixa que encosta nas bordas do rodapé (margem negativa igual ao `inner_margin` 14/12), fundo vermelho-escuro com pontilhado (reaproveitar `dither_tile` tingido de `RED` ou pontos de 1 px a cada 4 px), filete `RED` 2 px em cima; linha 1: LED (pisca com `i.time`, sem pedir repaint) + "AO VIVO"/"Reconectando…" + tempo (`mono_font`) + "· N assistindo" (truncado, nomes na dica, só com `Phase::Live`); linha 2: `segmented_vu_meter` ocupando o resto + `pixel_button` "Copiar link" (e "Link copiado" ao lado ou como dica). `live_warnings` logo abaixo da faixa. Linha final: avatar 42 px com borda `GREEN` e LED `RED` + `broadcast_button` "Parar transmissão" vermelho com as teclinhas. Na seção Tela, durante a live, a segunda linha da Qualidade mostra `live_summary` + selo GPU/CPU (`video.hardware`), dica com `video.encoder`.
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5: Prévia ao vivo** (o `preview_live` de debug) a 440 px: nada quebra nem sai.
- [ ] **Step 6:** Commit "Ao vivo: faixa acima do Parar e números na Qualidade".

---

### Task 8: Configurações (e opções do servidor) cobrindo a janela

**Files:**
- Modify: `app/src/ui/view.rs` (`draw`: sem `self.sidebar` e sem rodapé quando `screen != Stream`; cabeçalhos simples), `app/src/ui/settings.rs` (`settings_header`, `settings_screen`, `window_settings` dividido, `hotkey_picker`, `usage_settings`, `report_settings`), `app/src/ui/owner.rs` (`owner_settings`), `app/src/ui/guild_admin.rs` (cabeçalho), `app/src/ui/tests.rs`
- Esboço: `layout-config-v2.html`

**Interfaces:**
- Consumes: `section`, `paint_step_box` (Task 3); `shortcut_keys` e o desenho das teclinhas (Task 6) — extrair `pub fn paint_keys(ui: &Ui, keys: &[&str], left_center: Pos2, font: FontId) -> f32` em `widgets.rs` se a Task 6 ainda não o fez.
- Produces: `pub fn fold_row(ui: &mut Ui, id_salt: &str, title: &str, summary: Option<&str>, body: impl FnOnce(&mut Ui))` (linha "▸ título … resumo" que abre ao clicar; `Role::Button`, nome `"{title}: {summary}"` ou `"{title}"`; fechada por padrão via `CollapsingState`); `fn live_pill(&mut self, ui: &mut Ui)` no cabeçalho.

- [ ] **Step 1: Testes que falham.**

```rust
#[test]
fn the_settings_cover_the_window_without_the_rail_or_the_footer() {
    let mut app = ready();
    click(&mut app, "Configurações");
    assert!(!has_button(&mut app, "Central de Transmissão"));
    assert!(!shows(&mut app, START));
    let order = ["CONTA", "DISCORD", "ATALHO", "JANELA E SONS", "SOBRE, v1.0.1"].map(|t| position(&mut app, t).y);
    assert!(order.windows(2).all(|w| w[0] < w[1]));
}
#[test]
fn on_air_the_settings_show_a_live_badge_that_goes_back() {
    let mut app = ready();
    on_air(&mut app);
    click(&mut app, "Configurações");
    assert!(!shows(&mut app, STOP));
    click(&mut app, "AO VIVO: voltar para a transmissão");
    assert_eq!(app.screen, Screen::Stream);
}
#[test]
fn the_shortcut_keys_are_shown_as_keys_and_still_wait_for_a_new_one() {
    let mut app = ready();
    click(&mut app, "Configurações");
    click(&mut app, "Teclas do atalho: Ctrl+Shift+F9");
    assert!(app.capturing);
    assert!(shows(&mut app, "Esc cancela"));
}
#[test]
fn the_owner_sections_start_closed_with_a_summary() {
    let mut app = owner_app(); // helper: ready() + usage com owner = true (seguir os testes de dono existentes)
    click(&mut app, "Configurações");
    assert!(has_button(&mut app, "Cloudflare TURN: …")); // trocar pelo resumo que o helper produz
    assert!(!shows(&mut app, "Franquia de retransmissão"));
    click(&mut app, "Cloudflare TURN: …");
    assert!(shows(&mut app, "Franquia de retransmissão"));
}
```

(Usar o `version` real em "SOBRE, v…" via `concat!("SOBRE, v", env!("CARGO_PKG_VERSION"))`. Para o dono, reaproveitar o preparo dos testes atuais de "CLOUDFLARE TURN"/"SERVIDORES DO KEEP" e fixar os resumos esperados a partir dos dados de teste: franquia `"{gigabytes(left)} disponíveis"`, consumo `"{report_days} dias · {traffic(total)}"` (24 horas para 1), servidores `"{n} pedido(s)"` só quando n > 0.)

- [ ] **Step 2:** `cargo test settings_cover` / `live_badge` / `owner_sections` / `shortcut_keys_are` → FAIL.
- [ ] **Step 3: Implementar** conforme o design (seção "Configurações"): cabeçalho = `pixel_icon_button` "Voltar (Esc)" + "CONFIGURAÇÕES" `pixel_font(15.0)` + (ao vivo) selo vermelho "● AO VIVO" clicável com nome acessível "AO VIVO: voltar para a transmissão" + dica ESC à direita, sem dithering; o mesmo cabeçalho simples na tela de opções do servidor. "Atalho e janela" vira "ATALHO" e "JANELA E SONS". O campo das teclas desenha teclinhas e tem nome acessível `"Teclas do atalho: {keys}"` (enquanto captura: `"Pressione a combinação…"`). As três seções de dono ficam dentro de um `section("DONO DO KEEP", badge "SÓ VOCÊ VÊ")` com filete `COPPER` 2 px à esquerda, cada uma num `fold_row`; os testes antigos que procuravam "CLOUDFLARE TURN"/"CONSUMO POR LIVE"/"SERVIDORES DO KEEP" passam a abrir a linha antes.
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5:** Commit "Configurações em tela cheia e reorganizadas".

---

### Task 9: Transição "dissolver em pixels" entre telas

**Files:**
- Create: `app/src/ui/transition.rs`
- Modify: `app/src/ui/mod.rs` (campos `transition`, `animations`; `go_to`), `app/src/ui/view.rs` (desenha a tela de origem até a metade; pinta os blocos por cima, abaixo da barra de título), todos os lugares que fazem `self.screen = …` (`rg "self.screen = " app/src/ui`), `app/src/ui/test_support.rs` (`animations = false` nos construtores de teste), `app/src/ui/tests.rs`

**Interfaces:**
- Produces: em `transition.rs`: `pub(super) const DURATION: f64 = 0.24;` `pub(super) const CELL: f32 = 16.0;` `pub(super) struct Transition { pub from: Screen, pub started: f64 }`; `pub(super) fn progress(t: &Transition, now: f64) -> Option<f32>` (`None` quando acabou); `pub(super) fn covered(cells: usize, progress: f32, seed: u64) -> Vec<usize>` (índices cobertos; ordem embaralhada fixa por `seed`; quantizada em 5 passos na ida e 5 na volta); `pub(super) fn shows_destination(progress: f32) -> bool` (`progress >= 0.5`); `pub(super) fn animations_enabled() -> bool` (`SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`; erro → `true`). Em `KeepApp`: `pub(super) fn go_to(&mut self, screen: Screen, now: f64)` — muda `self.screen` **na hora** (a lógica e os testes atuais continuam valendo) e, com `self.animations`, guarda `Transition { from: anterior, started: now }`.

- [ ] **Step 1: Testes que falham.**

```rust
#[test]
fn the_dissolve_covers_everything_halfway_and_nothing_at_the_ends() {
    let n = 28 * 45;
    assert!(covered(n, 0.0, 7).is_empty());
    assert_eq!(covered(n, 0.5, 7).len(), n);
    assert!(covered(n, 1.0, 7).is_empty());
    let a = covered(n, 0.2, 7); let b = covered(n, 0.4, 7);
    assert!(a.iter().all(|i| b.contains(i)), "na ida, o que cobriu continua coberto");
    assert_eq!(covered(n, 0.3, 7), covered(n, 0.3, 7));
}
#[test]
fn the_transition_ends_on_time_and_stops_asking_for_frames() {
    let t = Transition { from: Screen::Stream, started: 10.0 };
    assert!(progress(&t, 10.1).is_some());
    assert_eq!(progress(&t, 10.0 + DURATION + 0.01), None);
}
// tests.rs
#[test]
fn opening_the_settings_dissolves_and_lands_on_them() {
    let mut app = ready();
    app.animations = true;
    click(&mut app, "Configurações");
    assert_eq!(app.screen, Screen::Settings);
    assert!(app.transition.is_some());
    wait(&mut app, 0.5);
    assert!(app.transition.is_none());
    assert!(shows(&mut app, "CONTA"));
}
#[test]
fn esc_goes_back_with_the_same_transition() {
    let mut app = ready();
    app.animations = true;
    click(&mut app, "Configurações");
    wait(&mut app, 0.5);
    press(&mut app, Key::Escape, Modifiers::NONE);
    assert_eq!(app.screen, Screen::Stream);
    assert!(app.transition.is_some());
}
```

- [ ] **Step 2:** `cargo test dissolve` / `transition` → FAIL.
- [ ] **Step 3: Implementar.** `draw` decide a tela a desenhar: `transition.from` enquanto `!shows_destination(p)`, senão `self.screen`; os cliques vão para a tela desenhada só na segunda metade — na primeira metade, ignorar cliques no corpo (`ui.disable()` só na área abaixo da barra) para não acionar a tela de origem. Os blocos são `rect_filled` de `CELL` em `BACKGROUND` numa camada `Order::Foreground` abaixo da borda da janela; grade calculada da área abaixo da barra de título; `seed` = `started.to_bits()`. Enquanto `progress` é `Some`, `request_repaint()`; quando vira `None`, `transition = None`. `animations` vem de `animations_enabled()` em `KeepApp::new` e é `false` em `app_without_tasks`/`app_with_recorded_tasks`.
- [ ] **Step 4:** `cargo test` → PASS; fmt + clippy.
- [ ] **Step 5: Janela real:** entrar/sair pela engrenagem, seta, Esc, foto do rodapé e selo AO VIVO; com "Efeitos de animação" do Windows desligado, troca seca.
- [ ] **Step 6:** Commit "Transição em pixels ao entrar e sair das Configurações".

---

### Task 10: Uma linha só em todo o app e conferência final

**Files:**
- Modify: rótulos/botões que ainda quebram em `settings.rs`, `guilds.rs`, `guild_admin.rs`, `owner.rs`, `sidebar.rs` (só os achados pelo teste abaixo)
- Test: `app/src/ui/tests.rs`

**Interfaces:**
- Consumes: `draw_at_width` (Task 4).

- [ ] **Step 1: Teste que falha (ou passa e fica de guarda).**

```rust
#[test]
fn at_the_minimum_width_no_label_or_button_wraps_or_leaves_the_window() {
    for screen in [Screen::Stream, Screen::Settings] {
        let mut app = ready();
        app.screen = screen;
        for node in nodes_at_width(&mut app, 440.0) {           // novo helper em test_support: como `nodes`, mas desenhando com `draw_at_width`
            if matches!(node.role(), Role::Button | Role::CheckBox | Role::Heading | Role::ComboBox) {
                let b = node.bounds().unwrap();
                assert!(b.x1 <= 440.0 && b.y1 - b.y0 < 60.0, "{:?} {:?}", node.label(), node.role());
            }
        }
    }
}
```

- [ ] **Step 2:** `cargo test minimum_width` → corrigir o que falhar com `truncate()` + `on_hover_text` (rótulos) ou `pixel_button_truncated` (botões). Avisos ficam como estão.
- [ ] **Step 3:** `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` — tudo verde; colar a saída final no commit/relatório.
- [ ] **Step 4: Conferência na janela real** (`cargo run --release`): comparar com o esboço v7 parado e ao vivo; 440 px e maximizada; escala 100/125/150; Configurações e opções do servidor; tela de entrada; atalho com 3 teclas; uso de CPU/GPU parado igual ou menor que o da 1.0.1 (Gerenciador de Tarefas, 1 min parado).
- [ ] **Step 5:** Commit "Uma linha só em toda a janela"; seguir para revisão (`requesting-code-review`) antes do merge.
