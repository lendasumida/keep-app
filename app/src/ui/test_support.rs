//! Peças dos testes da janela: um app sem Windows, disco ou rede, com telas, janelas e
//! bandeja inventadas, e um jeito de usar os controles de verdade em quadros sem janela.
//!
//! O que fica de fora, e só se confere à mão: o ícone e o menu da bandeja, o registro do
//! atalho no Windows, a captura e o navegador do login.

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc},
    time::Instant,
};

use anyhow::{Result, anyhow};
use eframe::egui::{self, accesskit};
use keep::{
    account::{Account, Restored},
    config::Config,
    hotkey::Hotkey,
    lives::Watcher,
    presence::Presence,
    server::{Guild, GuildList, KeepState, Server, TurnSource},
    sound::Sound,
    tray,
    video::sources::{Source, SourceId},
};

use super::{KeepApp, Mailbox, System, Task, TrayControl, assets::PixelAssets};

thread_local! {
    /// Nomes das tarefas pedidas neste teste.
    static TASKS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Os sons pedidos neste teste.
    static PLAYED: RefCell<Vec<Sound>> = const { RefCell::new(Vec::new()) };
    /// As janelas que o Windows inventado lista.
    static WINDOWS: RefCell<Vec<Source>> = const { RefCell::new(Vec::new()) };
    static MONITORS: RefCell<Option<Vec<Source>>> = const { RefCell::new(None) };
    /// Como cada janela inventada está: minimizada e escondida.
    static WINDOW_STATE: RefCell<Vec<(SourceId, (bool, bool))>> = const { RefCell::new(Vec::new()) };
}

/// Um app sem disco, rede nem bandeja, em que nenhuma tarefa consegue ser criada.
pub(super) fn app_without_tasks() -> KeepApp {
    fn refuse(_: &str, _: Task) -> std::io::Result<()> {
        Err(std::io::Error::other("sem recursos"))
    }
    app_starting_tasks_with(refuse, Ok(test_config()))
}

/// Como [`app_without_tasks`], mas as tarefas "começam": o nome é anotado e o trabalho,
/// descartado sem rodar.
pub(super) fn app_with_recorded_tasks() -> KeepApp {
    app_starting_tasks_with(record, Ok(test_config()))
}

/// Como [`app_with_recorded_tasks`], mas aberto sem conseguir ler as configurações.
pub(super) fn app_with_unread_settings() -> KeepApp {
    app_starting_tasks_with(record, Err(anyhow!("arquivo preso")))
}

fn record(name: &str, _: Task) -> std::io::Result<()> {
    TASKS.with_borrow_mut(|tasks| tasks.push(name.to_owned()));
    Ok(())
}

fn test_config() -> Config {
    Config { server_url: "https://keep.invalid".to_owned(), ..Config::default() }
}

fn app_starting_tasks_with(
    start: fn(&str, Task) -> std::io::Result<()>,
    config: Result<Config>,
) -> KeepApp {
    let (sender, events) = mpsc::channel();
    let context = egui::Context::default();
    // As fontes do tema precisam estar no contexto antes do primeiro desenho.
    super::theme::install_fonts(&context);
    let assets = Arc::new(PixelAssets::load(&context));
    let mailbox = Mailbox { sender, context, start };
    let mut app = KeepApp::blank(mailbox, events, config, assets);
    app.system = System {
        monitors: || {
            MONITORS.with_borrow(|monitors| monitors.clone().unwrap_or_else(|| vec![monitor()]))
        },
        windows: || WINDOWS.with_borrow(Clone::clone),
        window_minimized: |id| simulated_window_state(id).0,
        window_hidden: |id| simulated_window_state(id).1,
        source_gone: |id| {
            matches!(id, SourceId::Window(_))
                && !simulated_window_state(id).1
                && WINDOWS.with_borrow(|windows| !windows.iter().any(|window| window.id == id))
        },
        // Um caminho que o Windows não aceita: nenhuma pasta é lida.
        data_dir: || Ok(PathBuf::from(r"?:\keep-de-teste")),
        watch_lives: no_lives,
        open_url: |_| Ok(()),
        start_presence: |_| Presence::inert(mpsc::channel().0),
        // A sessão de verdade nunca é lida, gravada nem apagada.
        restore_account: |_| Restored::None,
        save_account: |_| Ok(()),
        forget_account: || Ok(()),
        finish_account: || {},
        // Nada de gravar no config.toml de verdade.
        save_config: |_| Ok(()),
        play: |sound| PLAYED.with_borrow_mut(|played| played.push(sound)),
    };
    app
}

fn no_lives(_: Server, _: Account, _: Mailbox, _: (String, String)) -> Result<Watcher> {
    Err(anyhow!("sem rede nos testes"))
}

/// As tarefas pedidas desde a última pergunta, menos as consultas de uso e de servidores,
/// que as telas repetem sozinhas.
pub(super) fn started() -> Vec<String> {
    let mut tasks = TASKS.take();
    tasks.retain(|name| name != "usage" && name != "guilds");
    tasks
}

/// Quantas consultas da lista de servidores começaram; `started` não as conta.
pub(super) fn guild_queries() -> usize {
    TASKS.take().iter().filter(|name| *name == "guilds").count()
}

/// Os sons pedidos desde a última pergunta.
pub(super) fn played() -> Vec<Sound> {
    PLAYED.take()
}

pub(super) fn monitor() -> Source {
    Source {
        id: SourceId::Monitor(1),
        title: "Monitor 1".to_owned(),
        app: String::new(),
        monitor_device: Some("painel-a".to_owned()),
        owner: None,
    }
}

pub(super) fn window(id: isize, title: &str) -> Source {
    Source {
        id: SourceId::Window(id),
        title: title.to_owned(),
        app: "jogo.exe".to_owned(),
        monitor_device: None,
        owner: Some((1, 1)),
    }
}

pub(super) fn plug_monitors(monitors: Vec<Source>) {
    MONITORS.set(Some(monitors));
}

/// As janelas abertas no Windows inventado.
pub(super) fn open_windows(windows: Vec<Source>) {
    WINDOWS.set(windows);
}

pub(super) fn set_window_state(id: SourceId, minimized: bool, hidden: bool) {
    WINDOW_STATE.with_borrow_mut(|states| {
        states.retain(|(window, _)| *window != id);
        states.push((id, (minimized, hidden)));
    });
}

fn simulated_window_state(id: SourceId) -> (bool, bool) {
    WINDOW_STATE.with_borrow(|states| {
        states.iter().find(|(window, _)| *window == id).map_or_default(|(_, state)| *state)
    })
}

pub(super) fn guild(id: &str, name: &str, keep: KeepState, is_admin: bool) -> Guild {
    Guild {
        id: id.to_owned(),
        name: name.to_owned(),
        icon_url: None,
        is_admin,
        keep,
        bot_missing: false,
        announce_channel_id: None,
        turn: TurnSource::None,
        install_url: None,
        requested_by: None,
        requested_at: None,
        legacy: false,
    }
}

pub(super) fn approved(id: &str, name: &str) -> Guild {
    guild(id, name, KeepState::Approved, false)
}

pub(super) fn guild_list(guilds: Vec<Guild>) -> GuildList {
    GuildList { guilds, cloudflare_token_url: "https://keep.invalid/token".to_owned() }
}

/// Como se a lista de servidores tivesse acabado de chegar.
pub(super) fn set_guilds(app: &mut KeepApp, guilds: Vec<Guild>) {
    app.guilds = Some((Instant::now(), Ok(guild_list(guilds))));
}

/// Com a conta de mentira, um servidor com o Keep e o monitor selecionado, como logo
/// depois de entrar.
pub(super) fn sign_in(app: &mut KeepApp) {
    app.account = Some(Account::preview());
    set_guilds(app, vec![approved("1", "Servidor A")]);
    // Já escolhido e gravado: o primeiro desenho não tem o que mudar nas configurações.
    if app.config.guild_id.is_none() {
        app.config.guild_id = Some("1".to_owned());
        app.saved.guild_id = app.config.guild_id.clone();
    }
    app.refresh_sources();
}

/// O que a bandeja inventada recebeu.
#[derive(Default)]
pub(super) struct TrayLog {
    pub states: Vec<tray::State>,
    pub viewers: Vec<Option<usize>>,
    pub icon_missing: bool,
    pub hotkeys: Vec<Option<Hotkey>>,
    pub microphone_hotkeys: Vec<Option<Hotkey>>,
    pub notices: Vec<String>,
    /// Se cada um dos avisos veio sem o som do Windows.
    pub quiet: Vec<bool>,
    /// Outro programa já usa a combinação.
    pub taken: bool,
}

struct FakeTray(Rc<RefCell<TrayLog>>);

impl TrayControl for FakeTray {
    fn set_state(&self, state: tray::State) {
        self.0.borrow_mut().states.push(state);
    }

    fn set_viewers(&self, viewers: Option<usize>) {
        self.0.borrow_mut().viewers.push(viewers);
    }

    fn is_available(&self) -> bool {
        !self.0.borrow().icon_missing
    }

    fn set_hotkey(&self, hotkey: Option<Hotkey>) -> bool {
        let mut log = self.0.borrow_mut();
        log.hotkeys.push(hotkey);
        !log.taken
    }

    fn set_microphone_hotkey(&self, hotkey: Option<Hotkey>) -> bool {
        self.0.borrow_mut().microphone_hotkeys.push(hotkey);
        true
    }

    fn notify(&self, text: &str, silent: bool) {
        let mut log = self.0.borrow_mut();
        log.notices.push(text.to_owned());
        log.quiet.push(silent);
    }
}

pub(super) fn add_tray(app: &mut KeepApp) -> Rc<RefCell<TrayLog>> {
    let log = Rc::new(RefCell::new(TrayLog::default()));
    app.tray = Some(Box::new(FakeTray(log.clone())));
    log
}

/// A largura da janela do Keep; alta o bastante para as Configurações caberem sem rolar.
pub(super) const SIZE: egui::Vec2 = egui::vec2(480.0, 1600.0);

/// Desenha um quadro inteiro da janela, entregando `events`.
pub(super) fn draw(app: &mut KeepApp, events: Vec<egui::Event>) -> egui::FullOutput {
    draw_sized(app, events, SIZE)
}

/// Como [`draw`] sem eventos, numa janela de outra largura. A largura vale só para este
/// quadro: quem mede depois deve usar [`spans_at_width`].
pub(super) fn draw_at_width(app: &mut KeepApp, width: f32) -> egui::FullOutput {
    draw_sized(app, Vec::new(), egui::vec2(width, SIZE.y))
}

/// Como [`draw`], numa janela de qualquer tamanho.
pub(super) fn draw_sized(
    app: &mut KeepApp,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> egui::FullOutput {
    let context = app.mailbox.context.clone();
    context.enable_accesskit();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
    let input = egui::RawInput { events, screen_rect, focused: true, ..Default::default() };
    let mut output = context.run_ui(input, |ui| app.draw(ui));
    output.textures_delta.clear();
    output
}

/// Desenha até a janela assentar e devolve o que um leitor de tela encontra.
fn nodes(app: &mut KeepApp) -> Vec<accesskit::Node> {
    // Painéis e listas medem o conteúdo num quadro e o posicionam no seguinte.
    for _ in 0..3 {
        draw(app, Vec::new());
    }
    let output = draw(app, Vec::new());
    let update = output.platform_output.accesskit_update.expect("árvore para leitores de tela");
    update.nodes.into_iter().map(|(_, node)| node).collect()
}

/// O que um leitor de tela encontra numa janela de outra largura, depois de assentar.
pub(super) fn nodes_at_width(app: &mut KeepApp, width: f32) -> Vec<accesskit::Node> {
    for _ in 0..3 {
        draw_at_width(app, width);
    }
    let output = draw_at_width(app, width);
    let update =
        output.platform_output.accesskit_update.expect("\u{e1}rvore para leitores de tela");
    update.nodes.into_iter().map(|(_, node)| node).collect()
}

fn name(node: &accesskit::Node) -> Option<&str> {
    node.label().or_else(|| node.value())
}

/// Os textos e nomes de controles à vista.
pub(super) fn texts(app: &mut KeepApp) -> Vec<String> {
    nodes(app).iter().filter_map(name).map(str::to_owned).collect()
}

pub(super) fn shows(app: &mut KeepApp, text: &str) -> bool {
    texts(app).iter().any(|found| found == text)
}

pub(super) fn has_button(app: &mut KeepApp, label: &str) -> bool {
    nodes(app)
        .iter()
        .any(|node| node.role() == accesskit::Role::Button && name(node) == Some(label))
}

/// Se o único botão chamado `label` aceita cliques.
pub(super) fn is_enabled(app: &mut KeepApp, label: &str) -> bool {
    let nodes = nodes(app);
    let found: Vec<_> = nodes
        .iter()
        .filter(|node| node.role() == accesskit::Role::Button && name(node) == Some(label))
        .collect();
    let [node] = found.as_slice() else {
        panic!("esperava um botão “{label}”, há {}", found.len());
    };
    !node.is_disabled()
}

/// Se a única chave liga e desliga chamada `label` aceita cliques.
pub(super) fn switch_enabled(app: &mut KeepApp, label: &str) -> bool {
    let nodes = nodes(app);
    let found: Vec<_> = nodes
        .iter()
        .filter(|node| node.role() == accesskit::Role::CheckBox && node.label() == Some(label))
        .collect();
    let [node] = found.as_slice() else {
        panic!("esperava uma chave “{label}”, há {}", found.len());
    };
    !node.is_disabled()
}

/// Se a única chave chamada `label` está ligada.
pub(super) fn switch_on(app: &mut KeepApp, label: &str) -> bool {
    let nodes = nodes(app);
    let found: Vec<_> = nodes
        .iter()
        .filter(|node| node.role() == accesskit::Role::CheckBox && node.label() == Some(label))
        .collect();
    let [node] = found.as_slice() else {
        panic!("esperava uma chave “{label}”, há {}", found.len());
    };
    node.toggled() == Some(accesskit::Toggled::True)
}

/// Onde está o único campo desse tipo.
fn field(app: &mut KeepApp, role: accesskit::Role) -> egui::Pos2 {
    position_of(app, "campo de texto", |node| node.role() == role)
}

/// Onde está o campo do token, que esconde o que é digitado.
pub(super) fn password_field(app: &mut KeepApp) -> egui::Pos2 {
    field(app, accesskit::Role::PasswordInput)
}

pub(super) fn password_field_enabled(app: &mut KeepApp) -> bool {
    let nodes = nodes(app);
    let field = nodes.iter().find(|node| node.role() == accesskit::Role::PasswordInput);
    !field.expect("campo do token").is_disabled()
}

/// O começo do único controle deslizante, onde fica o menor valor.
pub(super) fn slider_start(app: &mut KeepApp) -> egui::Pos2 {
    let nodes = nodes(app);
    let slider = nodes.iter().find(|node| node.role() == accesskit::Role::Slider);
    let bounds = slider.and_then(accesskit::Node::bounds).expect("controle deslizante");
    egui::pos2(bounds.x0 as f32 + 2.0, ((bounds.y0 + bounds.y1) / 2.0) as f32)
}

/// Deixa o tempo da janela passar, quadro a quadro.
pub(super) fn wait(app: &mut KeepApp, seconds: f32) {
    for _ in 0..(seconds * 60.0).ceil() as u32 {
        draw(app, Vec::new());
    }
}

/// Clica no campo e cola, como a pessoa faz.
fn paste(app: &mut KeepApp, at: egui::Pos2, text: &str) {
    click_at(app, at);
    draw(app, vec![egui::Event::Paste(text.to_owned())]);
}

pub(super) fn paste_token(app: &mut KeepApp, text: &str) {
    let at = password_field(app);
    paste(app, at, text);
}

pub(super) fn paste_account_id(app: &mut KeepApp, text: &str) {
    let at = field(app, accesskit::Role::TextInput);
    paste(app, at, text);
}

/// As bordas esquerda e direita de tudo o que se chama `label`.
pub(super) fn spans(app: &mut KeepApp, label: &str) -> Vec<(f32, f32)> {
    nodes(app)
        .iter()
        .filter(|node| name(node) == Some(label))
        .filter_map(accesskit::Node::bounds)
        .map(|bounds| (bounds.x0 as f32, bounds.x1 as f32))
        .collect()
}

/// Os retângulos de tudo o que se chama `label`, numa janela do tamanho `size`.
pub(super) fn rects_at(app: &mut KeepApp, label: &str, size: egui::Vec2) -> Vec<egui::Rect> {
    for _ in 0..3 {
        draw_sized(app, Vec::new(), size);
    }
    let output = draw_sized(app, Vec::new(), size);
    let update = output.platform_output.accesskit_update.expect("árvore para leitores de tela");
    update
        .nodes
        .iter()
        .filter(|(_, node)| name(node) == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .map(|b| {
            egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            )
        })
        .collect()
}

/// Como [`spans`], numa janela de outra largura.
pub(super) fn spans_at_width(app: &mut KeepApp, label: &str, width: f32) -> Vec<(f32, f32)> {
    for _ in 0..3 {
        draw_at_width(app, width);
    }
    rects_at(app, label, egui::vec2(width, SIZE.y)).iter().map(|r| (r.left(), r.right())).collect()
}

/// Cada grupo de opções à vista, com o nome do grupo e os das opções.
pub(super) fn radio_groups(app: &mut KeepApp) -> Vec<(String, Vec<String>)> {
    for _ in 0..3 {
        draw(app, Vec::new());
    }
    let output = draw(app, Vec::new());
    let update = output.platform_output.accesskit_update.expect("árvore para leitores de tela");
    let option = |id: &accesskit::NodeId| {
        let (_, node) = update.nodes.iter().find(|(found, _)| found == id)?;
        (node.role() == accesskit::Role::RadioButton).then(|| name(node).map(str::to_owned))?
    };
    update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == accesskit::Role::RadioGroup)
        .map(|(_, node)| {
            let label = name(node).unwrap_or_default().to_owned();
            (label, node.children().iter().filter_map(option).collect())
        })
        .collect()
}

/// Leva o foco do teclado ao controle chamado `label`, apertando Tab.
pub(super) fn focus(app: &mut KeepApp, label: &str) {
    for _ in 0..40 {
        press(app, egui::Key::Tab, egui::Modifiers::NONE);
        let output = draw(app, Vec::new());
        let update = output.platform_output.accesskit_update.expect("árvore para leitores de tela");
        let focused = update.nodes.iter().find(|(id, _)| *id == update.focus);
        if focused.and_then(|(_, node)| name(node)) == Some(label) {
            return;
        }
    }
    panic!("o Tab não chega em \"{label}\"");
}

/// Onde está o único controle chamado `label`.
pub(super) fn position(app: &mut KeepApp, label: &str) -> egui::Pos2 {
    position_of(app, label, |node| name(node) == Some(label))
}

/// Os centros de todos os botões chamados `label`, de cima para baixo.
pub(super) fn button_positions(app: &mut KeepApp, label: &str) -> Vec<egui::Pos2> {
    let mut found: Vec<_> = nodes(app)
        .iter()
        .filter(|node| node.role() == accesskit::Role::Button && name(node) == Some(label))
        .filter_map(accesskit::Node::bounds)
        .map(|b| egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        .collect();
    found.sort_by(|a, b| a.y.total_cmp(&b.y));
    found
}

pub(super) fn button_position(app: &mut KeepApp, label: &str) -> egui::Pos2 {
    position_of(app, label, |node| {
        node.role() == accesskit::Role::Button && name(node) == Some(label)
    })
}

/// A chave liga e desliga chamada `label`.
pub(super) fn switch_position(app: &mut KeepApp, label: &str) -> egui::Pos2 {
    position_of(app, label, |node| {
        node.role() == accesskit::Role::CheckBox && node.label() == Some(label)
    })
}

fn position_of(
    app: &mut KeepApp,
    label: &str,
    matches: impl Fn(&accesskit::Node) -> bool,
) -> egui::Pos2 {
    let nodes = nodes(app);
    let found: Vec<_> = nodes.iter().filter(|node| matches(node)).collect();
    let [node] = found.as_slice() else {
        let names: Vec<_> = nodes.iter().filter_map(name).collect();
        panic!("esperava um “{label}”, há {}: {names:?}", found.len());
    };
    let bounds = node.bounds().expect("controle sem posição");
    egui::pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32)
}

/// Um clique do mouse naquele ponto, como o Windows o entrega.
pub(super) fn click_at(app: &mut KeepApp, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    draw(app, vec![egui::Event::PointerMoved(pos)]);
    draw(app, vec![button(true)]);
    draw(app, vec![button(false)]);
}

pub(super) fn click(app: &mut KeepApp, label: &str) {
    let pos = position(app, label);
    click_at(app, pos);
}

/// Clica no controle e devolve o que a janela pediu ao Windows no quadro do clique.
pub(super) fn click_and_output(app: &mut KeepApp, label: &str) -> egui::FullOutput {
    let pos = position(app, label);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    draw(app, vec![egui::Event::PointerMoved(pos)]);
    draw(app, vec![button(true)]);
    draw(app, vec![button(false)])
}

/// Aperta e solta uma tecla.
pub(super) fn press(app: &mut KeepApp, key: egui::Key, modifiers: egui::Modifiers) {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    };
    draw(app, vec![event(true)]);
    draw(app, vec![event(false)]);
}
