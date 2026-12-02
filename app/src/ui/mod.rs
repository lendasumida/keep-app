//! A janela do Keep: estado e tarefas em segundo plano. O desenho fica em `view` (a
//! estrutura), `stream` e `settings` (as telas), `sidebar`, `widgets`, `theme` e `assets`.

mod assets;
#[cfg(debug_assertions)]
mod preview;
mod settings;
mod sidebar;
mod stream;
mod theme;
mod view;
mod widgets;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use eframe::egui;
use keep::{
    account::{self, Account},
    audio::{capture::process_loopback_supported, engine::SharedSelection, sessions},
    config::{Config, SavedSource},
    hotkey::Hotkey,
    instance::Instance,
    lives,
    presence::{Activity, Presence},
    server::{RelayReport, RelayUsage, Server, Unauthorized},
    session::{Options, Phase, Session},
    tray::{self, Tray},
    update::{self, Release},
    video::{
        pipeline::SWITCH_FAILED,
        pipeline::VideoSettings,
        sources::{self, Source, SourceId},
    },
};

const APPS_REFRESH: Duration = Duration::from_secs(2);
/// De quanto em quanto tempo a lista de programas confere se está sendo vista.
const APPS_WATCH: Duration = Duration::from_millis(250);
/// Quantas vezes perguntar se o Windows separa o som por app.
const SUPPORT_ATTEMPTS: u32 = 5;
/// A consulta de atualização espera o app terminar de abrir.
const UPDATE_DELAY: Duration = Duration::from_secs(10);
/// Intervalos entre redesenhos durante a transmissão: com a janela em uso, atrás de
/// outra (como um jogo) e minimizada.
const LIVE_FOCUSED: Duration = Duration::from_millis(100);
const LIVE_BACKGROUND: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_secs(1);
/// Espera entre tentativas de gravar as configurações depois de uma falha.
const SAVE_RETRY: Duration = Duration::from_secs(5);
/// Espera entre pedidos do atalho recusado, que outro programa pode soltar logo depois.
const HOTKEY_RETRY: Duration = Duration::from_secs(5);
const SAVE_FAILED: &str = "Não foi possível salvar as configurações. O Keep vai tentar de novo.";
const STORAGE_REFRESH: Duration = Duration::from_secs(2);
/// O servidor também guarda a consulta por um minuto.
const USAGE_REFRESH: Duration = Duration::from_secs(60);
const AVATAR_LIMIT: u64 = 2 * 1024 * 1024;
const TASK_FAILED: &str = "O Windows não conseguiu iniciar a tarefa. Tente de novo.";
const CHECK_FAILED: &str = "Não foi possível consultar atualizações.";
const PREPARE_FAILED: &str = "Não foi possível preparar a atualização.";

enum Event {
    PerAppSupport(bool),
    Apps(Vec<sessions::AudioApp>),
    /// O resultado e a tentativa a que ele pertence.
    Login(Arc<AtomicBool>, Result<Account>),
    Avatar(egui::ColorImage),
    Started(Result<Box<Session>>, Box<Account>),
    Stopped,
    Update(Result<Option<Release>>),
    UpdateProgress(u64),
    UpdatePrepared(Result<update::Prepared>),
    /// Hora da consulta feita sozinha depois de abrir.
    AutoCheck,
    UpdateApplied(Result<()>),
    Tray(tray::Command),
    /// Alguém abriu o Keep de novo.
    Show,
    /// O uso e, para o dono do bot, o consumo por live.
    Usage(Result<(RelayUsage, Option<Result<RelayReport>>)>, Box<Account>),
    /// Novidade da lista de lives, com o servidor e a conta da conexão.
    Lives((String, String), lives::Update),
    Renewed(Box<Account>),
    /// Foto de alguém da lista; `None` se não carregou.
    Photo(String, Option<egui::ColorImage>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Stream,
    Settings,
}

enum Stream {
    Idle,
    Starting,
    Live(Box<Session>),
    Stopping,
}

type Task = Box<dyn FnOnce() + Send>;

fn start_thread(name: &str, task: Task) -> std::io::Result<()> {
    std::thread::Builder::new().name(name.to_owned()).spawn(task).map(drop)
}

/// Envia eventos para a janela e pede que ela se redesenhe.
#[derive(Clone)]
struct Mailbox {
    sender: mpsc::Sender<Event>,
    context: egui::Context,
    /// Cria a thread de uma tarefa; os testes trocam por uma que falha.
    start: fn(&str, Task) -> std::io::Result<()>,
}

impl Mailbox {
    fn post(&self, event: Event) -> bool {
        let delivered = self.sender.send(event).is_ok();
        self.context.request_repaint();
        delivered
    }

    /// `false` quando o Windows não conseguiu criar a tarefa.
    fn spawn(&self, name: &str, work: impl FnOnce(Mailbox) + Send + 'static) -> bool {
        let mailbox = self.clone();
        let spawned = (self.start)(name, Box::new(move || work(mailbox)));
        if let Err(error) = &spawned {
            log::error!("não foi possível criar a tarefa {name}: {error}");
        }
        spawned.is_ok()
    }
}

pub struct KeepApp {
    mailbox: Mailbox,
    events: mpsc::Receiver<Event>,
    screen: Screen,
    config: Config,
    saved: Config,
    /// Quando a gravação das configurações falhou pela última vez.
    save_failed: Option<Instant>,
    /// O aviso dessa falha, separado para não esconder nem ser escondido por outro erro.
    save_warning: bool,
    server_input: String,
    account: Option<Account>,
    avatar: Option<egui::TextureHandle>,
    /// Cache de texturas pixel art e logotipo oficial.
    assets: Arc<assets::PixelAssets>,
    /// Presente enquanto o login está em andamento; ligar cancela.
    login: Option<Arc<AtomicBool>>,
    monitors: Vec<Source>,
    windows: Vec<Source>,
    source: Option<SourceId>,
    /// A última fonte que a pessoa escolheu na lista ou que apareceu com o título
    /// lembrado.
    pinned: Option<SourceId>,
    /// O formato esticado já enviado à transmissão em andamento.
    live_stretch: bool,
    /// Quantas trocas que falharam a tela já acompanhou.
    rejected_seen: u32,
    apps: Vec<sessions::AudioApp>,
    selection: SharedSelection,
    per_app: bool,
    /// A seção de áudio está à vista: só então os programas com som são listados.
    apps_wanted: Arc<AtomicBool>,
    /// Janela minimizada ou só na bandeja.
    away: bool,
    stream: Stream,
    /// Instante do encerramento recente para o mascote exibir a reação correspondente.
    last_stream_ended: Option<Instant>,
    error: Option<String>,
    link_copied: bool,
    release: Option<Release>,
    update_busy: bool,
    update_status: String,
    update_deferred: bool,
    update_ready: Option<update::Prepared>,
    /// A versão nova está sendo aberta; a janela fica parada até ela confirmar.
    restarting: bool,
    /// Presente enquanto a transmissão aparece no status do Discord.
    presence: Option<Presence>,
    /// Tamanho da pasta de dados e quando foi medido.
    storage: Option<(Instant, u64)>,
    /// O lugar deste Keep como o único aberto.
    instance: Option<Instance>,
    /// Ausente se o Windows não criou o ícone.
    tray: Option<Tray>,
    tray_state: tray::State,
    /// Atalho já pedido ao Windows (`None` desligado) e se ele foi aceito.
    hotkey: Option<(Option<Hotkey>, bool)>,
    /// Quando o atalho foi pedido pela última vez.
    hotkey_tried: Option<Instant>,
    /// Esperando a pessoa apertar a nova combinação.
    capturing: bool,
    capture_problem: Option<&'static str>,
    /// Janela fora da barra de tarefas, só com o ícone na bandeja.
    hidden: bool,
    was_minimized: bool,
    /// A pessoa está olhando para o Keep: dispensa os avisos do Windows.
    attentive: bool,
    /// Último aviso sobre a imagem já mostrado.
    notice: Option<&'static str>,
    /// Último problema de som já mostrado.
    audio_notice: Option<String>,
    /// Uso da Cloudflare e quando foi consultado.
    usage: Option<(Instant, Result<RelayUsage, String>)>,
    usage_busy: bool,
    /// Só para o dono: o consumo por live no período escolhido, em dias.
    report: Option<Result<RelayReport, String>>,
    report_days: u32,
    live_list: sidebar::LiveList,
    /// Fotos da lista, por endereço; `None` enquanto carrega ou se falhou.
    photos: HashMap<String, Option<egui::TextureHandle>>,
    #[cfg(debug_assertions)]
    preview: Option<preview::Preview>,
    #[cfg(debug_assertions)]
    preview_live: bool,
}

impl KeepApp {
    /// O aviso fica no site do servidor configurado.
    fn open_privacy(&mut self) {
        let opened = self
            .server()
            .and_then(|server| keep::shell::open_url(&format!("{}/privacidade", server.url())));
        if let Err(error) = opened {
            self.error = Some(capitalize(&format!("{error:#}")));
        }
    }

    fn open_licenses(&mut self) {
        if let Err(error) = show_licenses() {
            self.error = Some(capitalize(&format!("{error:#}")));
        }
    }

    /// Passa a atender quem abrir o Keep de novo.
    fn attach(&mut self, mut instance: Instance) {
        let mailbox = self.mailbox.clone();
        let listening = instance.listen(move || {
            mailbox.post(Event::Show);
        });
        if let Err(error) = listening {
            log::warn!("abrir o Keep de novo não vai mostrar a janela: {error:#}");
        }
        self.instance = Some(instance);
    }

    pub fn new(cc: &eframe::CreationContext<'_>, instance: Option<Instance>) -> Self {
        widgets::theme(&cc.egui_ctx);
        let (sender, events) = mpsc::channel();
        let mailbox = Mailbox { sender, context: cc.egui_ctx.clone(), start: start_thread };
        let assets = Arc::new(assets::PixelAssets::load(&cc.egui_ctx));
        let mut app = Self::blank(mailbox, events, Config::load(), assets);
        #[cfg(debug_assertions)]
        {
            app.preview = preview::Preview::from_env();
        }
        app.restore_account();
        app.start_background();
        app.start_tray();
        if let Some(instance) = instance {
            app.attach(instance);
        }
        update::finish_startup();
        #[cfg(debug_assertions)]
        if app.preview.is_some() {
            // `KEEP_UI_PREVIEW_SIGNED_OUT` mostra a tela de entrada.
            let signed_out = std::env::var_os("KEEP_UI_PREVIEW_SIGNED_OUT").is_some();
            app.account = (!signed_out).then(Account::preview);
            app.refresh_sources();
            if signed_out {
                app.avatar = None;
            }
            // `KEEP_UI_PREVIEW_SETTINGS` abre direto nas Configurações.
            if std::env::var_os("KEEP_UI_PREVIEW_SETTINGS").is_some() {
                app.screen = Screen::Settings;
            }
            // `KEEP_UI_PREVIEW_LIVE` mostra o HUD de transmissão ativa em desenvolvimento.
            if std::env::var_os("KEEP_UI_PREVIEW_LIVE").is_some() && !signed_out {
                app.preview_live = true;
            }
        }
        app
    }

    /// A janela antes de ler a sessão e de ligar as tarefas e o ícone na bandeja.
    fn blank(
        mailbox: Mailbox,
        events: mpsc::Receiver<Event>,
        config: Config,
        assets: Arc<assets::PixelAssets>,
    ) -> Self {
        Self {
            mailbox,
            events,
            screen: Screen::Stream,
            saved: config.clone(),
            save_failed: None,
            save_warning: false,
            server_input: config.server_url.clone(),
            selection: Arc::new(Mutex::new(config.audio.clone())),
            config,
            account: None,
            avatar: None,
            assets,
            login: None,
            monitors: Vec::new(),
            windows: Vec::new(),
            source: None,
            pinned: None,
            live_stretch: false,
            rejected_seen: 0,
            apps: Vec::new(),
            per_app: true,
            apps_wanted: Arc::default(),
            away: false,
            stream: Stream::Idle,
            last_stream_ended: None,
            error: None,
            link_copied: false,
            release: None,
            update_busy: false,
            update_status: String::new(),
            update_deferred: false,
            update_ready: None,
            restarting: false,
            presence: None,
            storage: None,
            instance: None,
            tray: None,
            tray_state: tray::State::default(),
            hotkey: None,
            hotkey_tried: None,
            capturing: false,
            capture_problem: None,
            hidden: false,
            was_minimized: false,
            attentive: true,
            notice: None,
            audio_notice: None,
            usage: None,
            usage_busy: false,
            report: None,
            report_days: 31,
            live_list: sidebar::LiveList::default(),
            photos: HashMap::new(),
            #[cfg(debug_assertions)]
            preview: None,
            #[cfg(debug_assertions)]
            preview_live: false,
        }
    }

    fn start_background(&self) {
        let wanted = self.apps_wanted.clone();
        self.mailbox.spawn("audio-apps", move |mailbox| {
            let mut support = SupportProbe::default();
            let mut next = Instant::now();
            loop {
                std::thread::sleep(APPS_WATCH);
                if !wanted.load(Ordering::Relaxed) {
                    // Ao voltar à vista, a lista é atualizada na hora.
                    next = Instant::now();
                    continue;
                }
                if Instant::now() < next {
                    continue;
                }
                next = Instant::now() + APPS_REFRESH;
                if let Some(found) = support.check(process_loopback_supported) {
                    mailbox.post(Event::PerAppSupport(found));
                }
                match sessions::audio_apps() {
                    Ok(apps) => {
                        if !mailbox.post(Event::Apps(apps)) {
                            break;
                        }
                    }
                    Err(error) => log::warn!("não foi possível listar o áudio: {error:#}"),
                }
            }
        });
        self.mailbox.spawn("update-delay", |mailbox| {
            std::thread::sleep(UPDATE_DELAY);
            mailbox.post(Event::AutoCheck);
        });
    }
    fn check_update(&mut self) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.update_status = "Consultando atualizações…".into();
        self.update_deferred = false;
        let started = self.mailbox.spawn("update-check", |mailbox| {
            mailbox.post(Event::Update(update::check()));
        });
        if !started {
            self.update_busy = false;
            self.update_status = CHECK_FAILED.into();
        }
    }

    fn download_update(&mut self) {
        if self.update_busy || !matches!(self.stream, Stream::Idle) || self.login.is_some() {
            return;
        }
        let Some(release) = self.release.clone() else {
            return;
        };
        self.update_busy = true;
        self.update_status = "Preparando atualização…".into();
        let started = self.mailbox.spawn("update-download", move |mailbox| {
            let mut last = 0;
            let result = update::prepare(&release, |bytes| {
                if bytes - last >= 256 * 1024 {
                    last = bytes;
                    mailbox.post(Event::UpdateProgress(bytes));
                }
            });
            mailbox.post(Event::UpdatePrepared(result));
        });
        if !started {
            self.update_busy = false;
            self.update_status = PREPARE_FAILED.into();
            self.error = Some(TASK_FAILED.into());
        }
    }

    fn start_tray(&mut self) {
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        let mailbox = self.mailbox.clone();
        match Tray::start(move |command| {
            mailbox.post(Event::Tray(command));
        }) {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => log::warn!("sem ícone na bandeja: {error:#}"),
        }
    }

    /// A tela selecionada é a que a pessoa escolheu (ou ela nunca escolheu).
    fn source_matches_choice(&self) -> bool {
        let Some(saved) = &self.config.source else {
            return true;
        };
        self.source.is_some_and(|id| {
            sources::describe(id, &self.monitors, &self.windows).as_ref() == Some(saved)
        })
    }

    /// As listas precisam ser relidas: a escolha lembrada não é a selecionada, ou a
    /// selecionada foi fechada.
    fn needs_refresh(&self) -> bool {
        !self.source_matches_choice() || self.source.is_some_and(SourceId::is_gone)
    }

    /// A escolha lembrada, se ela não está disponível agora.
    fn missing_source(&self) -> Option<&SavedSource> {
        let saved = self.config.source.as_ref()?;
        let found = chosen_source(saved, self.pinned, &self.monitors, &self.windows);
        found.is_none().then_some(saved)
    }

    /// O aviso sobre a janela selecionada, se ela não estiver à vista.
    fn selected_window_warning(&self) -> Option<StartWarning> {
        let window = self.windows.iter().find(|window| Some(window.id) == self.source)?;
        start_warning(&window.title, window.id.is_minimized(), window.id.is_hidden())
    }

    /// Guarda uma escolha feita na lista.
    fn remember_source(&mut self) {
        if let Some(id) = self.source {
            self.config.source = sources::describe(id, &self.monitors, &self.windows);
            self.pinned = Some(id);
        }
    }

    /// Consulta o uso da Cloudflare, se estiver desatualizado ou se a pessoa pedir.
    fn refresh_usage(&mut self, force: bool) {
        let fresh = self.usage.as_ref().is_some_and(|(at, _)| at.elapsed() < USAGE_REFRESH);
        if self.usage_busy || (fresh && !force) || self.login.is_some() {
            return;
        }
        let (Some(mut account), Ok(server)) = (self.account.clone(), self.server()) else {
            return;
        };
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        let days = self.report_days;
        self.usage_busy = self.mailbox.spawn("usage", move |mailbox| {
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                let usage = server.relay_usage(&token)?;
                // Na mesma tarefa, para a sessão não ser renovada por duas ao mesmo tempo.
                let report = usage.owner.then(|| server.relay_report(&token, days));
                Ok((usage, report))
            });
            mailbox.post(Event::Usage(result, Box::new(account)));
        });
    }

    fn show_window(&mut self, context: &egui::Context) {
        self.hidden = false;
        context.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        context.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        context.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Aviso do Windows, só quando a pessoa não está olhando para o Keep.
    fn notify(&self, text: &str) {
        if !self.attentive
            && let Some(tray) = &self.tray
        {
            tray.notify(text);
        }
    }

    fn fail(&mut self, message: String) {
        self.notify(&message);
        self.error = Some(message);
    }

    /// Pedido da bandeja ou do atalho para iniciar ou parar.
    fn toggle_stream(&mut self) {
        if self.restarting || self.capturing || self.login.is_some() {
            return;
        }
        match self.stream {
            Stream::Live(_) => self.stop_stream(),
            Stream::Idle => {
                if self.account.is_none() {
                    self.fail("Abra o Keep e entre com o Discord primeiro.".into());
                    return;
                }
                self.refresh_sources();
                // Quem não está olhando a janela não pode transmitir outra coisa sem saber.
                if let Some(text) = self.missing_source().map(missing_text) {
                    self.fail(text);
                    return;
                }
                // Minimizada pode iniciar; o aviso da imagem aparece com a transmissão.
                if let Some(StartWarning::Blocked(reason)) = self.selected_window_warning() {
                    self.fail(reason);
                    return;
                }
                self.start_stream();
            }
            Stream::Starting | Stream::Stopping => {}
        }
    }

    fn run_command(&mut self, command: tray::Command, context: &egui::Context) {
        match command {
            tray::Command::Toggle => self.toggle_stream(),
            tray::Command::Show => self.show_window(context),
            tray::Command::CopyLink => {
                if let Stream::Live(session) = &self.stream {
                    context.copy_text(session.link.clone());
                    self.link_copied = true;
                    self.notify("Link copiado.");
                }
            }
            tray::Command::Quit => {
                if !self.restarting {
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Mantém o menu, o atalho e os avisos de acordo com a situação.
    fn sync_tray(&mut self) {
        let (video, audio) = match &self.stream {
            Stream::Live(session) => (session.video_notice(), session.audio_problem()),
            _ => (None, None),
        };
        if let Some(notice) = newly_shown(&mut self.notice, video) {
            self.notify(notice);
        }
        // Por último: se os dois mudarem juntos, o aviso que fica é o do som.
        if let Some(problem) = newly_shown(&mut self.audio_notice, audio) {
            self.notify(&problem);
        }
        let state = match &self.stream {
            Stream::Live(_) => tray::State::Live,
            Stream::Idle if self.account.is_none() => tray::State::SignedOut,
            Stream::Idle if self.login.is_none() && !self.restarting => tray::State::Idle,
            _ => tray::State::Busy,
        };
        let Some(tray) = &self.tray else {
            return;
        };
        if state != self.tray_state {
            tray.set_state(state);
            self.tray_state = state;
        }
        // Só depois do login; e solto enquanto a pessoa escolhe outra combinação, para
        // que apertá-la não inicie uma transmissão.
        let wanted = (self.config.hotkey && self.account.is_some() && !self.capturing)
            .then_some(self.config.hotkey_keys);
        let now = Instant::now();
        if hotkey_needs_request(self.hotkey, wanted, self.hotkey_tried, now) {
            self.hotkey = Some((wanted, tray.set_hotkey(wanted)));
            self.hotkey_tried = Some(now);
        }
    }

    fn server(&self) -> Result<Server> {
        Server::new(&self.config.server_url)
    }

    fn restore_account(&mut self) {
        self.avatar = None;
        self.usage = None;
        self.account = self.server().ok().and_then(|server| Account::load(&server));
        self.fetch_avatar();
        // Listar as janelas só faz sentido para quem já pode transmitir.
        if self.account.is_some() {
            self.refresh_sources();
        }
    }

    fn fetch_avatar(&self) {
        let Some(url) = self.account.as_ref().and_then(|a| a.user.avatar_url.clone()) else {
            return;
        };
        self.mailbox.spawn("avatar", move |mailbox| match download_avatar(&url) {
            Ok(image) => {
                mailbox.post(Event::Avatar(image));
            }
            Err(error) => log::warn!("foto não carregada: {error:#}"),
        });
    }

    /// Baixa uma foto da lista uma única vez.
    fn fetch_photo(&mut self, url: String) {
        if self.photos.contains_key(&url) {
            return;
        }
        self.photos.insert(url.clone(), None);
        self.mailbox.spawn("photo", move |mailbox| {
            let image = download_avatar(&url)
                .inspect_err(|error| log::warn!("foto não carregada: {error:#}"))
                .ok();
            mailbox.post(Event::Photo(url, image));
        });
    }

    fn refresh_sources(&mut self) {
        self.monitors = sources::monitors();
        // O Windows não lista janelas escondidas. A escolhida continua na lista enquanto
        // existir: sem isso a escolha cairia sozinha no monitor.
        let selected = self.source;
        self.windows = merge_windows(sources::windows(), &self.windows, |id| {
            selected == Some(id) && !id.is_gone()
        });
        self.select_source();
    }

    /// Ajusta a seleção às listas atuais.
    fn select_source(&mut self) {
        // Durante a transmissão a escolha não muda sozinha: a tela passaria a mostrar
        // algo que não está no ar.
        if matches!(self.stream, Stream::Idle) {
            let saved = self.config.source.as_ref();
            let (monitors, windows) = (&self.monitors, &self.windows);
            self.source = idle_source(saved, self.source, self.pinned, monitors, windows);
            // Uma que só entrou no lugar dela, com outro título, não é fixada.
            if self.source_matches_choice() {
                self.pinned = self.source;
            }
        }
    }

    fn apply_server(&mut self) {
        match keep::server::normalize_url(&self.server_input) {
            Ok(url) => {
                self.server_input.clone_from(&url);
                self.config.server_url = url;
                self.error = None;
                self.restore_account();
            }
            Err(error) => self.error = Some(capitalize(&error.to_string())),
        }
    }

    fn log_in(&mut self) {
        let server = match self.server() {
            Ok(server) => server,
            Err(error) => {
                self.error = Some(capitalize(&error.to_string()));
                return;
            }
        };
        self.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.login = Some(cancel.clone());
        let started = self.mailbox.spawn("login", move |mailbox| {
            let result = account::login(&server, &cancel);
            mailbox.post(Event::Login(cancel, result));
        });
        if !started {
            self.login = None;
            self.error = Some(TASK_FAILED.into());
        }
    }

    fn cancel_login(&mut self) {
        if let Some(cancel) = self.login.take() {
            cancel.store(true, Ordering::Release);
        }
    }

    fn log_out(&mut self) {
        // Fecha a conexão da lista antes de apagar a sessão.
        self.live_list = sidebar::LiveList::default();
        Account::forget();
        self.usage = None;
        self.report = None;
        self.account = None;
        self.avatar = None;
        self.screen = Screen::Stream;
    }

    fn start_stream(&mut self) {
        let (Some(mut account), Some(source)) = (self.account.clone(), self.source) else {
            return;
        };
        let server = match self.server() {
            Ok(server) => server,
            Err(error) => {
                self.error = Some(capitalize(&error.to_string()));
                return;
            }
        };
        self.error = None;
        self.last_stream_ended = None;
        self.link_copied = false;
        self.stream = Stream::Starting;
        let (listed, announce) = (self.config.list_me, self.config.announce);
        let options = Options {
            server: server.clone(),
            video: VideoSettings {
                resolution: self.config.resolution,
                fps: self.config.fps,
                stretch: self.config.stretch,
                force_software: false,
            },
            source,
            max_bitrate_kbps: self.config.max_bitrate_kbps,
            audio: self.selection.clone(),
        };
        let started = self.mailbox.spawn("start", move |mailbox| {
            // Renova a sessão antes de preparar a captura.
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                Session::start(options, || server.create_room(&token, listed, announce))
                    .map(Box::new)
            });
            mailbox.post(Event::Started(result, Box::new(account)));
        });
        if !started {
            self.stream = Stream::Idle;
            self.fail(TASK_FAILED.into());
        }
    }

    fn stop_stream(&mut self) {
        // Uma troca que falhou há instantes ainda precisa ser desfeita na tela.
        self.sync_choice();
        if let Stream::Live(session) = std::mem::replace(&mut self.stream, Stream::Stopping) {
            // Encerrar espera a sala ser avisada; fora da thread da janela.
            let started = self.mailbox.spawn("stop", move |mailbox| {
                drop(session);
                mailbox.post(Event::Stopped);
            });
            // Sem a tarefa, a transmissão já foi encerrada aqui mesmo, ao ser descartada.
            if !started {
                self.stopped();
            }
        } else {
            self.stream = Stream::Idle;
        }
    }

    /// A transmissão terminou de encerrar.
    fn stopped(&mut self) {
        self.stream = Stream::Idle;
        self.last_stream_ended = Some(Instant::now());
        // A janela escolhida pode ter sido fechada durante a transmissão.
        self.refresh_sources();
        // Se parou sozinha, o motivo já foi avisado.
        if self.error.is_none() {
            self.notify("Transmissão encerrada.");
        }
    }

    pub(super) fn mascot_state(&self) -> (assets::MascotState, &'static str) {
        use assets::MascotState;
        #[cfg(debug_assertions)]
        if self.preview_live {
            return (MascotState::Live, "NO AR");
        }
        match &self.stream {
            Stream::Live(session) => {
                let status = session.status();
                let problem = matches!(status.phase, Phase::Reconnecting)
                    || status.video.problem.is_some()
                    || status.video.notice.is_some()
                    || status.video.switch_problem.is_some()
                    || status.video.rate_problem.is_some()
                    || status.audio_problem.is_some();
                if problem {
                    (MascotState::Warn, "ATENÇÃO")
                } else if matches!(status.phase, Phase::Connecting) {
                    (MascotState::Prep, "CONECTANDO")
                } else {
                    (MascotState::Live, "NO AR")
                }
            }
            Stream::Starting | Stream::Stopping => (MascotState::Prep, "PREPARANDO"),
            Stream::Idle => {
                if self.login.is_some() {
                    (MascotState::Prep, "CONECTANDO")
                } else if self.error.is_some()
                    || self.selected_window_warning().is_some()
                    || self.missing_source().is_some()
                {
                    (MascotState::Warn, "VERIFIQUE")
                } else if self.release.is_some() && !self.update_deferred {
                    (MascotState::Update, "NOVA VERSÃO")
                } else if self
                    .last_stream_ended
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(8))
                {
                    (MascotState::Ended, "ENCERRADA")
                } else if self.account.is_some() && self.live_list.is_confirmed_empty() {
                    (MascotState::Empty, "SEM LIVES")
                } else {
                    (MascotState::Idle, "EM ESPERA")
                }
            }
        }
    }

    pub(super) fn mascot_frame(&self, ui: &egui::Ui) -> u8 {
        if self.attentive {
            ui.ctx().request_repaint_after(Duration::from_millis(650));
        }
        let ticks = (ui.ctx().input(|i| i.time) * 1.5) as u64;
        (ticks % 2) as u8
    }

    fn receive(&mut self, context: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::PerAppSupport(supported) => self.per_app = supported,
                Event::Apps(apps) => {
                    self.apps = apps;
                    // A escolha lembrada (como a janela de um jogo ou um monitor) pode
                    // ter acabado de aparecer.
                    if matches!(self.stream, Stream::Idle) && self.needs_refresh() {
                        self.refresh_sources();
                    }
                }
                Event::Tray(command) => self.run_command(command, context),
                Event::Show => {
                    self.show_window(context);
                    if let Some(instance) = &self.instance {
                        instance.answer();
                    }
                }
                Event::Lives(owner, update) => self.receive_lives(owner, update),
                Event::Renewed(account) => {
                    if let Some(current) = &mut self.account {
                        current.adopt(*account);
                    }
                }
                Event::Photo(url, image) => {
                    let texture = image.map(|image| {
                        context.load_texture(&url, image, egui::TextureOptions::LINEAR)
                    });
                    self.photos.insert(url, texture);
                }
                Event::Usage(result, account) => {
                    self.usage_busy = false;
                    if let Some(current) = &mut self.account {
                        current.adopt(*account);
                        let describe = |error: anyhow::Error| capitalize(&format!("{error:#}"));
                        let result = result.map(|(usage, report)| {
                            self.report = report.map(|report| report.map_err(describe));
                            usage
                        });
                        self.usage = Some((Instant::now(), result.map_err(describe)));
                    }
                }
                Event::Login(attempt, result) => {
                    match finish_login(&mut self.login, &attempt, result, Account::save) {
                        Some(Ok(account)) => {
                            self.account = Some(account);
                            self.fetch_avatar();
                            self.refresh_sources();
                            context.send_viewport_cmd(egui::ViewportCommand::Focus);
                        }
                        Some(Err(error)) => self.error = Some(capitalize(&format!("{error:#}"))),
                        // Cancelado: nada é gravado nem mostrado.
                        None => {}
                    }
                }
                Event::Avatar(image) => {
                    self.avatar =
                        Some(context.load_texture("avatar", image, egui::TextureOptions::LINEAR));
                }
                Event::Started(result, account) => {
                    // A sessão pode ter sido renovada mesmo que o resto tenha falhado.
                    self.account = Some(*account);
                    match result {
                        Ok(session) => {
                            context.copy_text(session.link.clone());
                            self.link_copied = true;
                            // O que foi escolhido enquanto a transmissão era preparada.
                            if let Some(source) = self.source {
                                session.set_source(source);
                            }
                            session.set_stretch(self.config.stretch);
                            self.live_stretch = self.config.stretch;
                            self.rejected_seen = 0;
                            self.stream = Stream::Live(session);
                            self.notify("Transmissão iniciada. O link foi copiado.");
                        }
                        Err(error) => {
                            log::error!("a transmissão não iniciou: {error:#}");
                            self.stream = Stream::Idle;
                            // A janela escolhida durante a preparação pode ter sido fechada.
                            self.refresh_sources();
                            if error.downcast_ref::<Unauthorized>().is_some() {
                                self.log_out();
                            }
                            self.fail(capitalize(&describe(&error)));
                        }
                    }
                }
                Event::Stopped => self.stopped(),
                Event::AutoCheck => self.check_update(),
                Event::Update(result) => {
                    self.update_busy = false;
                    match result {
                        Ok(release) => {
                            self.update_status = if release.is_some() {
                                "Nova versão disponível.".into()
                            } else {
                                "Você está na versão mais recente.".into()
                            };
                            self.release = release;
                        }
                        Err(error) => {
                            log::warn!("consulta de atualização: {error:#}");
                            self.update_status = CHECK_FAILED.into();
                        }
                    }
                }
                Event::UpdateProgress(bytes) => {
                    self.update_status = format!("Baixando: {:.1} MB…", bytes as f64 / 1048576.0);
                }
                Event::UpdatePrepared(result) => match result {
                    Ok(prepared) => {
                        self.update_status = "Download verificado. Pronto para reiniciar.".into();
                        self.update_ready = Some(prepared);
                    }
                    Err(error) => {
                        self.update_busy = false;
                        self.update_status = PREPARE_FAILED.into();
                        self.error = Some(format!("{error:#}"));
                    }
                },
                Event::UpdateApplied(result) => {
                    self.restarting = false;
                    match result {
                        // A versão nova já abriu.
                        Ok(()) => context.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(error) => self.update_failed(&error),
                    }
                }
            }
        }
        let ended = match &self.stream {
            Stream::Live(session) => match session.phase() {
                Phase::Ended(reason) => Some(reason),
                _ => None,
            },
            _ => None,
        };
        if let Some(reason) = ended {
            self.fail(reason);
            self.stop_stream();
        }
        self.sync_choice();
        self.sync_presence();
        self.sync_tray();
        self.sync_lives(self.away);
        if matches!(self.stream, Stream::Idle)
            && self.login.is_none()
            && let Some(prepared) = self.update_ready.take()
        {
            self.restart_into(prepared);
        }
    }

    /// Abre a versão nova. As configurações são salvas antes, porque ela vai lê-las.
    fn restart_into(&mut self, prepared: update::Prepared) {
        let started = self.config.save().and_then(|()| {
            self.update_status = "Reiniciando…".into();
            let spawned = self.mailbox.spawn("update-apply", move |mailbox| {
                mailbox.post(Event::UpdateApplied(prepared.apply()));
            });
            spawned.then_some(()).ok_or_else(|| anyhow!("o Windows não deixou iniciar a troca"))
        });
        match started {
            Ok(()) => self.restarting = true,
            Err(error) => self.update_failed(&error),
        }
    }

    fn update_failed(&mut self, error: &anyhow::Error) {
        self.update_busy = false;
        self.update_status = "Não foi possível atualizar.".into();
        self.error = Some(capitalize(&format!("{error:#}")));
    }
    /// Desfaz na tela uma troca de fonte ou formato que não deu certo, e avisa.
    fn sync_choice(&mut self) {
        let Stream::Live(session) = &self.stream else {
            return;
        };
        let rejected = session.rejected_switches();
        let requested = session.video_choice();
        let shown = self.source;
        let choice = Choice { source: &mut self.source, stretch: &mut self.config.stretch };
        if !follow_rejected_switch(&mut self.rejected_seen, rejected, requested, choice) {
            return;
        }
        self.live_stretch = self.config.stretch;
        // Lembra a fonte que ficou no ar; se ela já foi fechada, a lembrança não muda.
        // Quando só o formato falhou, a janela lembrada continua a mesma.
        if self.source != shown
            && let Some(saved) =
                self.source.and_then(|id| sources::describe(id, &self.monitors, &self.windows))
        {
            self.config.source = Some(saved);
            self.pinned = self.source;
        }
        self.notify(SWITCH_FAILED);
    }

    /// O status do Discord existe só com a transmissão no ar e a opção ligada.
    fn sync_presence(&mut self) {
        let activity = match &self.stream {
            Stream::Live(session) if self.config.discord_status => {
                let status = session.status();
                matches!(status.phase, Phase::Live | Phase::Reconnecting).then(|| Activity {
                    viewers: status.viewers.len(),
                    started: session.started,
                    link: self.config.discord_watch_button.then(|| session.link.clone()),
                })
            }
            _ => None,
        };
        let Some(activity) = activity else {
            self.presence = None;
            return;
        };
        if self.presence.is_none() {
            self.presence = self.server().ok().map(Presence::start);
        }
        if let Some(presence) = &mut self.presence {
            presence.update(activity);
        }
    }

    /// Tamanho da pasta de dados, medido de novo a cada poucos segundos.
    fn storage_size(&mut self, dir: &std::path::Path) -> u64 {
        match self.storage {
            Some((measured, size)) if measured.elapsed() < STORAGE_REFRESH => size,
            _ => {
                let size = keep::config::dir_size(dir);
                self.storage = Some((Instant::now(), size));
                size
            }
        }
    }

    /// Leva mudanças da tela para o disco e para a transmissão em andamento.
    fn persist(&mut self) {
        // Só quando muda: repetir desfaria a volta de uma troca que falhou.
        if let Stream::Live(session) = &self.stream
            && self.config.stretch != self.live_stretch
        {
            session.set_stretch(self.config.stretch);
            self.live_stretch = self.config.stretch;
        }
        {
            let mut selection = self.selection.lock().unwrap_or_else(|e| e.into_inner());
            if *selection != self.config.audio {
                *selection = self.config.audio.clone();
            }
        }
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        let already_failing = self.save_failed.is_some();
        let result = save_changes(
            &self.config,
            &mut self.saved,
            &mut self.save_failed,
            Instant::now(),
            Config::save,
        );
        match result {
            // Avisa uma vez: quem fechar o aviso não o recebe de novo a cada tentativa.
            Some(Err(error)) if !already_failing => {
                log::warn!("{error:#}");
                self.save_warning = true;
            }
            Some(Ok(())) => self.save_warning = false,
            _ => {}
        }
    }
}

impl eframe::App for KeepApp {
    fn logic(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let (minimized, focused) = context.input(|i| {
            let viewport = i.viewport();
            (viewport.minimized == Some(true), viewport.focused != Some(false))
        });
        if minimized
            && !self.was_minimized
            && self.config.minimize_to_tray
            && self.tray.is_some()
            && !self.restarting
        {
            self.hidden = true;
            context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.was_minimized = minimized;
        let away = minimized || self.hidden;
        self.attentive = focused && !away;
        self.away = away;
        // Quem saiu da janela desistiu de escolher o atalho.
        self.capturing &= focused && !away;
        self.apps_wanted.store(
            !away && self.account.is_some() && self.screen == Screen::Stream,
            Ordering::Relaxed,
        );
        self.receive(context);
        // Também aqui: com a janela escondida `ui` não roda, e uma gravação que falhou
        // precisa ser tentada de novo.
        self.persist();
        // Fechar no meio da troca deixaria a recuperação sem ninguém para fazê-la.
        if self.restarting && context.input(|i| i.viewport().close_requested()) {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        #[cfg(debug_assertions)]
        if let Some(preview) = &mut self.preview {
            preview.step(context);
        }
        // O medidor de áudio precisa de atualizações frequentes só durante a transmissão,
        // e redesenhar disputa a placa de vídeo com o jogo.
        let wait = match self.stream {
            Stream::Live(_) if away => IDLE,
            Stream::Live(_) if focused => LIVE_FOCUSED,
            Stream::Live(_) => LIVE_BACKGROUND,
            _ => IDLE,
        };
        context.request_repaint_after(wait);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        self.persist();
    }

    /// Fechar a janela encerra a transmissão e espera a sala ser avisada.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Última tentativa, sem esperar o intervalo e sem gravar uma troca que falhou.
        self.sync_choice();
        self.save_failed = None;
        self.persist();
        // Antes de encerrar a transmissão, que demora: quem reabrir logo não é barrado.
        self.instance = None;
        self.cancel_login();
        self.presence = None;
        self.live_list = sidebar::LiveList::default();
        self.tray = None;
        self.stream = Stream::Idle;
        // Fechar antes de reiniciar descarta o download, sem deixar a pasta reservada.
        self.update_ready = None;
    }
}

/// Se o Windows separa o som por app. Um "não" pode ser uma falha passageira, então a
/// pergunta é refeita algumas vezes, e o modo escolhido pela pessoa nunca é trocado:
/// capturar tudo no lugar dele transmitiria o que ela quis deixar fora.
#[derive(Default)]
struct SupportProbe {
    answer: Option<bool>,
    asked: u32,
}

impl SupportProbe {
    /// A resposta, quando ela muda.
    fn check(&mut self, probe: impl FnOnce() -> bool) -> Option<bool> {
        if self.answer == Some(true) || self.asked >= SUPPORT_ATTEMPTS {
            return None;
        }
        self.asked += 1;
        let found = Some(probe());
        if found == self.answer {
            return None;
        }
        self.answer = found;
        found
    }
}

/// O que dizer antes de iniciar sobre a janela escolhida.
#[derive(Debug, PartialEq, Eq)]
enum StartWarning {
    /// Não dá para iniciar.
    Blocked(String),
    /// Dá para iniciar, mas ainda não há o que mostrar.
    NoPictureYet(String),
}

fn start_warning(title: &str, minimized: bool, hidden: bool) -> Option<StartWarning> {
    let title = widgets::shorten(title, 40);
    if hidden {
        Some(StartWarning::Blocked(format!(
            "“{title}” está escondida (como em outra área de trabalho). Traga-a de volta para \
             transmitir."
        )))
    } else {
        minimized.then(|| {
            StartWarning::NoPictureYet(format!(
                "“{title}” está minimizada: quem assiste vê uma tela preta até você restaurar a \
                 janela."
            ))
        })
    }
}

/// O nome de uma janela na lista.
fn window_label(title: &str, minimized: bool) -> String {
    let title = widgets::shorten(title, 60);
    if minimized { format!("{title} (minimizada)") } else { title }
}

/// A lista nova de janelas, mais as que já estavam nela e `keep` manda manter.
fn merge_windows(
    mut found: Vec<Source>,
    before: &[Source],
    keep: impl Fn(SourceId) -> bool,
) -> Vec<Source> {
    let missing: Vec<Source> = before
        .iter()
        .filter(|old| !found.iter().any(|new| new.id == old.id) && keep(old.id))
        .cloned()
        .collect();
    found.extend(missing);
    found
}

/// A fonte selecionada fora da transmissão, depois de atualizar as listas. A escolha
/// lembrada volta assim que aparecer. Enquanto uma janela não volta, o primeiro monitor
/// fica no lugar dela, nunca outra janela; um monitor que sumiu não é substituído.
fn idle_source(
    saved: Option<&SavedSource>,
    selected: Option<SourceId>,
    pinned: Option<SourceId>,
    monitors: &[Source],
    windows: &[Source],
) -> Option<SourceId> {
    let Some(saved) = saved else {
        let known = selected.filter(|&id| monitors.iter().chain(windows).any(|s| s.id == id));
        return known.or_else(|| monitors.first().map(|s| s.id));
    };
    chosen_source(saved, pinned, monitors, windows).or_else(|| {
        let window = matches!(saved, SavedSource::Window { .. });
        monitors.first().filter(|_| window).map(|monitor| monitor.id)
    })
}

/// A escolha lembrada, se ela está disponível. A janela escolhida continua valendo
/// enquanto existir, mesmo que mude de título ou que outra passe a ter o título lembrado.
/// Monitores são lembrados pela posição.
fn chosen_source(
    saved: &SavedSource,
    pinned: Option<SourceId>,
    monitors: &[Source],
    windows: &[Source],
) -> Option<SourceId> {
    let kept = match saved {
        SavedSource::Window { app, .. } => {
            pinned.filter(|&id| windows.iter().any(|w| w.id == id && &w.app == app))
        }
        SavedSource::Monitor { .. } => None,
    };
    kept.or_else(|| sources::find(saved, monitors, windows))
}

/// O aviso na tela enquanto a escolha lembrada não está disponível.
fn screen_notice(saved: &SavedSource, selected: Option<SourceId>) -> String {
    match (saved, selected) {
        (SavedSource::Window { .. }, Some(_)) => format!(
            "“{}” não está disponível: o Monitor 1 inteiro está selecionado.",
            saved_name(saved)
        ),
        _ => missing_text(saved),
    }
}

/// O nome da escolha lembrada, curto o bastante para o aviso do Windows.
fn saved_name(saved: &SavedSource) -> String {
    match saved {
        SavedSource::Monitor { index } => format!("Monitor {}", index + 1),
        SavedSource::Window { title, .. } => widgets::shorten(title, 40),
    }
}

/// O que dizer quando a escolha lembrada não está disponível e o atalho não pode valer.
fn missing_text(saved: &SavedSource) -> String {
    let action = match saved {
        SavedSource::Monitor { .. } => "Conecte-o ou escolha outra tela",
        SavedSource::Window { .. } => "Abra a janela ou inicie a transmissão pelo Keep",
    };
    format!("“{}” não está disponível. {action}.", saved_name(saved))
}

/// O que a tela mostra como escolhido enquanto a transmissão está no ar.
struct Choice<'a> {
    source: &'a mut Option<SourceId>,
    stretch: &'a mut bool,
}

/// Depois de uma troca que falhou, a tela volta a mostrar o que o vídeo está pedindo, que
/// é o que está no ar. `true` uma vez por falha.
fn follow_rejected_switch(
    seen: &mut u32,
    rejected: u32,
    requested: (SourceId, bool),
    choice: Choice,
) -> bool {
    if *seen == rejected {
        return false;
    }
    *seen = rejected;
    (*choice.source, *choice.stretch) = (Some(requested.0), requested.1);
    true
}

/// Conclui um login: só a tentativa em andamento grava a sessão. Roda na thread da
/// janela, a mesma do botão Cancelar, então um cancelamento não passa despercebido.
/// `None` quando a resposta é de uma tentativa cancelada.
fn finish_login<A>(
    current: &mut Option<Arc<AtomicBool>>,
    attempt: &Arc<AtomicBool>,
    result: Result<A>,
    save: impl FnOnce(&A) -> Result<()>,
) -> Option<Result<A>> {
    current.as_ref().filter(|waiting| Arc::ptr_eq(waiting, attempt))?;
    *current = None;
    Some(result.and_then(|account| save(&account).map(|()| account)))
}

/// Grava as configurações que mudaram. `saved` só avança quando a gravação dá certo; uma
/// falha é tentada de novo depois de `SAVE_RETRY`, porque isto roda a cada redesenho.
/// `None` quando nada foi decidido nesta vez.
fn save_changes(
    config: &Config,
    saved: &mut Config,
    failed_at: &mut Option<Instant>,
    now: Instant,
    save: impl FnOnce(&Config) -> Result<()>,
) -> Option<Result<()>> {
    if config == saved {
        // A mudança que não pôde ser gravada foi desfeita: não resta nada pendente.
        return failed_at.take().map(|_| Ok(()));
    }
    if failed_at.is_some_and(|at| now.duration_since(at) < SAVE_RETRY) {
        return None;
    }
    let result = save(config);
    match &result {
        Ok(()) => {
            *saved = config.clone();
            *failed_at = None;
        }
        Err(_) => *failed_at = Some(now),
    }
    Some(result)
}

/// Se o atalho deve ser pedido ao Windows agora: quando mudou, ou quando foi recusado e
/// a última tentativa já tem `HOTKEY_RETRY`. Isto roda a cada redesenho.
fn hotkey_needs_request(
    applied: Option<(Option<Hotkey>, bool)>,
    wanted: Option<Hotkey>,
    tried: Option<Instant>,
    now: Instant,
) -> bool {
    match applied {
        None => true,
        Some((current, _)) if current != wanted => true,
        Some((Some(_), false)) => tried.is_none_or(|at| now.duration_since(at) >= HOTKEY_RETRY),
        Some(_) => false,
    }
}

/// O aviso, só na vez em que ele aparece ou muda.
fn newly_shown<T: Clone + PartialEq>(shown: &mut Option<T>, now: Option<T>) -> Option<T> {
    if *shown == now {
        return None;
    }
    shown.clone_from(&now);
    now
}

/// Licenças das bibliotecas usadas, comprimidas na compilação.
const LICENSES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licenses.txt.gz"));

/// Grava as licenças na pasta de dados e abre no editor de texto.
fn show_licenses() -> Result<()> {
    use std::io::Read;
    let mut text = Vec::new();
    flate2::read::GzDecoder::new(LICENSES).read_to_end(&mut text)?;
    let path = keep::config::data_dir()?.join("licencas.txt");
    std::fs::write(&path, text)?;
    keep::shell::open_text_file(&path)
}

fn describe(error: &anyhow::Error) -> String {
    format!("{error:#}")
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Foto do Discord, reduzida. Só aceita o endereço de imagens do próprio Discord.
fn download_avatar(url: &str) -> Result<egui::ColorImage> {
    if !url.starts_with("https://cdn.discordapp.com/") {
        return Err(anyhow!("endereço de foto inesperado"));
    }
    let mut response = keep::server::http_agent().get(url).call()?;
    if !response.status().is_success() {
        return Err(anyhow!("o Discord respondeu {}", response.status()));
    }
    let bytes = response.body_mut().with_config().limit(AVATAR_LIMIT).read_to_vec()?;
    let image = image::load_from_memory(&bytes)?.thumbnail(128, 128).to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, &image))
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::{
        Choice, HOTKEY_RETRY, KeepApp, Mailbox, SAVE_RETRY, StartWarning, Stream, SupportProbe,
        TASK_FAILED, Task, assets::PixelAssets, finish_login, follow_rejected_switch,
        hotkey_needs_request, idle_source, merge_windows, missing_text, newly_shown, save_changes,
        screen_notice, start_warning, window_label,
    };
    use eframe::egui;
    use keep::{
        account::Account,
        config::{Config, SavedSource},
        hotkey::Hotkey,
        instance::{self, Launch},
        update::Release,
        video::sources::{Source, SourceId},
    };
    use std::{
        sync::{Arc, atomic::AtomicBool, mpsc},
        time::{Duration, Instant},
    };

    /// Um app sem disco, rede nem bandeja, em que nenhuma tarefa consegue ser criada.
    pub(super) fn app_without_tasks() -> KeepApp {
        fn refuse(_: &str, _: Task) -> std::io::Result<()> {
            Err(std::io::Error::other("sem recursos"))
        }
        let (sender, events) = mpsc::channel();
        let context = egui::Context::default();
        super::theme::install_fonts(&context);
        let assets = Arc::new(PixelAssets::load(&context));
        let config = Config { server_url: "https://keep.invalid".to_owned(), ..Config::default() };
        let mailbox = Mailbox { sender, context, start: refuse };
        KeepApp::blank(mailbox, events, config, assets)
    }

    /// Um app de teste no lugar do Keep aberto, com um nome só deste teste.
    fn app_as_only_instance(label: &str) -> (KeepApp, String) {
        let name = format!(r"Local\keep-teste-ui-{label}-{}", std::process::id());
        let limit = Duration::from_millis(200);
        let Launch::Proceed(Some(instance)) = instance::launch(&name, "1.0.0", false, limit) else {
            panic!("era o primeiro");
        };
        let mut app = app_without_tasks();
        app.attach(instance);
        (app, name)
    }

    #[test]
    fn a_second_opening_is_answered_by_the_window() {
        let (mut app, name) = app_as_only_instance("abrir");
        let limit = Duration::from_secs(5);
        let second = std::thread::spawn(move || instance::launch(&name, "1.0.0", false, limit));
        let context = egui::Context::default();
        // Sem a janela atender, a segunda abertura desiste e avisa.
        while !second.is_finished() {
            app.receive(&context);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(second.join().unwrap(), Launch::Shown));
    }

    #[test]
    fn closing_lets_another_one_open() {
        let (mut app, name) = app_as_only_instance("sair");
        // `on_exit` grava as configurações; sem mudança, nada vai ao disco.
        app.saved = app.config.clone();
        eframe::App::on_exit(&mut app, None);
        let again = instance::launch(&name, "1.0.0", false, Duration::from_millis(200));
        assert!(matches!(again, Launch::Proceed(Some(_))));
    }

    #[test]
    fn a_login_that_cannot_start_stops_waiting() {
        let mut app = app_without_tasks();
        app.log_in();
        assert!(app.login.is_none());
        assert_eq!(app.error.as_deref(), Some(TASK_FAILED));
    }

    #[test]
    fn a_stream_that_cannot_start_goes_back_to_idle() {
        let mut app = app_without_tasks();
        app.account = Some(Account::preview());
        app.source = Some(SourceId::Monitor(1));
        app.start_stream();
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.error.as_deref(), Some(TASK_FAILED));
    }

    #[test]
    fn an_update_check_that_cannot_start_frees_the_button() {
        let mut app = app_without_tasks();
        app.check_update();
        assert!(!app.update_busy);
        assert_eq!(app.update_status, "Não foi possível consultar atualizações.");
        // A consulta também é feita sozinha: não abre um erro na tela.
        assert!(app.error.is_none());
    }

    #[test]
    fn an_update_download_that_cannot_start_frees_the_button() {
        let mut app = app_without_tasks();
        app.release = Some(Release { version: "v9.9.9".to_owned(), assets: Vec::new() });
        app.download_update();
        assert!(!app.update_busy);
        assert_eq!(app.update_status, "Não foi possível preparar a atualização.");
        assert_eq!(app.error.as_deref(), Some(TASK_FAILED));
    }

    #[test]
    fn a_closed_window_gives_way_to_the_whole_first_monitor() {
        let source = |id, title: &str, app: &str| Source {
            id,
            title: title.to_owned(),
            app: app.to_owned(),
        };
        let monitors = [source(SourceId::Monitor(1), "Monitor 1", "")];
        let first = Some(SourceId::Monitor(1));
        let window = |id, title: &str| source(SourceId::Window(id), title, "jogo.exe");
        let saved = |title: &str| SavedSource::Window {
            app: "jogo.exe".to_owned(),
            title: title.to_owned(),
        };
        let game = saved("Jogo");
        let gone = Some(SourceId::Window(9));

        // Quem nunca escolheu começa no primeiro monitor.
        assert_eq!(idle_source(None, None, None, &monitors, &[]), first);
        assert_eq!(idle_source(Some(&game), None, None, &monitors, &[]), first);
        assert_eq!(idle_source(Some(&game), gone, gone, &monitors, &[]), first);
        // Outra janela do mesmo programa não entra no lugar da fechada.
        let other = [window(2, "Outra página")];
        assert_eq!(idle_source(Some(&game), gone, gone, &monitors, &other), first);
        // Um monitor lembrado que sumiu não é trocado por outro.
        let second_monitor = SavedSource::Monitor { index: 1 };
        assert_eq!(idle_source(Some(&second_monitor), None, None, &monitors, &[]), None);

        let open = [window(2, "Jogo")];
        let back = idle_source(Some(&game), first, None, &monitors, &open);
        assert_eq!(back, Some(SourceId::Window(2)));
        // Entre duas de mesmo título, fica a que a pessoa escolheu.
        let twins = [window(2, "Jogo"), window(3, "Jogo")];
        let second = Some(SourceId::Window(3));
        assert_eq!(idle_source(Some(&game), second, second, &monitors, &twins), second);
        // A escolhida mudou de título: continua sendo a mesma janela.
        let renamed = [window(2, "Jogo - fase 2"), window(3, "Editor")];
        let chosen = Some(SourceId::Window(2));
        assert_eq!(idle_source(Some(&game), chosen, chosen, &monitors, &renamed), chosen);
    }

    #[test]
    fn nothing_unrelated_inherits_the_selection() {
        let source = |id, app: &str| Source { id, title: "Outra".to_owned(), app: app.to_owned() };
        let monitors = [source(SourceId::Monitor(1), "")];
        // O monitor que sobrou não vale pelo segundo, que sumiu.
        let second = SavedSource::Monitor { index: 1 };
        let left = Some(SourceId::Monitor(1));
        assert_eq!(idle_source(Some(&second), left, left, &monitors, &[]), None);
        // O Windows reaproveitou o número da janela para outro programa.
        let game = SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() };
        let reused = Some(SourceId::Window(2));
        let windows = [source(SourceId::Window(2), "banco.exe")];
        let replaced = idle_source(Some(&game), reused, reused, &monitors, &windows);
        assert_eq!(replaced, Some(SourceId::Monitor(1)));
    }

    #[test]
    fn the_shortcut_knows_when_the_monitor_is_only_standing_in() {
        let source = |id, title: &str, app: &str| Source {
            id,
            title: title.to_owned(),
            app: app.to_owned(),
        };
        let mut app = app_without_tasks();
        let saved = SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() };
        app.config.source = Some(saved.clone());
        app.monitors = vec![source(SourceId::Monitor(1), "Monitor 1", "")];
        app.windows = vec![source(SourceId::Window(2), "Jogo", "jogo.exe")];
        app.select_source();
        // A janela escolhida muda de título: continua sendo ela, e o atalho vale.
        app.windows = vec![source(SourceId::Window(2), "Jogo - fase 2", "jogo.exe")];
        app.select_source();
        assert_eq!(app.source, Some(SourceId::Window(2)));
        assert_eq!(app.missing_source(), None);
        // Fechada: o monitor entra no lugar, mas a escolha continua lembrada.
        app.windows = Vec::new();
        app.select_source();
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert_eq!(app.missing_source(), Some(&saved));
        assert_eq!(app.config.source, Some(saved));
    }

    #[test]
    fn a_selected_window_that_closed_is_noticed() {
        let mut app = app_without_tasks();
        app.config.source =
            Some(SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() });
        // Um número que não é de nenhuma janela aberta, mas ainda está na lista antiga.
        app.windows = vec![Source {
            id: SourceId::Window(2),
            title: "Jogo".to_owned(),
            app: "jogo.exe".to_owned(),
        }];
        app.source = Some(SourceId::Window(2));
        assert!(app.needs_refresh());
        app.config.source = None;
        app.source = Some(SourceId::TestPattern);
        assert!(!app.needs_refresh());
    }

    #[test]
    fn the_chosen_window_stays_when_another_takes_its_title() {
        let window = |id, title: &str| Source {
            id: SourceId::Window(id),
            title: title.to_owned(),
            app: "navegador.exe".to_owned(),
        };
        let mut app = app_without_tasks();
        app.config.source = Some(SavedSource::Window {
            app: "navegador.exe".to_owned(),
            title: "Vídeo".to_owned(),
        });
        // Encontrada pelo título, como ao reabrir o Keep.
        app.windows = vec![window(2, "Vídeo"), window(3, "Banco")];
        app.select_source();
        assert_eq!(app.source, Some(SourceId::Window(2)));
        app.windows = vec![window(2, "Outro vídeo"), window(3, "Vídeo")];
        app.select_source();
        assert_eq!(app.source, Some(SourceId::Window(2)));

        // Escolhida na lista, vale a mesma regra.
        app.source = Some(SourceId::Window(3));
        app.remember_source();
        app.windows = vec![window(2, "Vídeo"), window(3, "Extrato")];
        app.select_source();
        assert_eq!(app.source, Some(SourceId::Window(3)));
    }

    #[test]
    fn only_a_hidden_window_keeps_a_stream_from_starting() {
        assert_eq!(start_warning("Jogo", false, false), None);
        assert_eq!(
            start_warning("Jogo", true, false),
            Some(StartWarning::NoPictureYet(
                "“Jogo” está minimizada: quem assiste vê uma tela preta até você restaurar a \
                 janela."
                    .into()
            ))
        );
        let hidden = Some(StartWarning::Blocked(
            "“Jogo” está escondida (como em outra área de trabalho). Traga-a de volta para \
             transmitir."
                .into(),
        ));
        assert_eq!(start_warning("Jogo", false, true), hidden);
        // Minimizada em outra área de trabalho continua escondida.
        assert_eq!(start_warning("Jogo", true, true), hidden);
        // Títulos longos são cortados, para o aviso do Windows caber.
        let Some(StartWarning::Blocked(long)) = start_warning(&"a".repeat(300), false, true) else {
            panic!("esperava o bloqueio");
        };
        assert!(long.chars().count() < 200, "{long}");
    }

    #[test]
    fn says_how_to_get_the_choice_back() {
        let window = |title: &str| SavedSource::Window {
            app: "jogo.exe".to_owned(),
            title: title.to_owned(),
        };
        assert_eq!(
            missing_text(&window("Jogo")),
            "“Jogo” não está disponível. Abra a janela ou inicie a transmissão pelo Keep."
        );
        let first = Some(SourceId::Monitor(1));
        assert_eq!(
            screen_notice(&window("Jogo"), first),
            "“Jogo” não está disponível: o Monitor 1 inteiro está selecionado."
        );
        assert_eq!(screen_notice(&window("Jogo"), None), missing_text(&window("Jogo")));
        assert_eq!(
            missing_text(&SavedSource::Monitor { index: 1 }),
            "“Monitor 2” não está disponível. Conecte-o ou escolha outra tela."
        );
        // Títulos longos são cortados, para o aviso do Windows caber.
        assert!(missing_text(&window(&"a".repeat(300))).chars().count() < 140);
    }

    #[test]
    fn the_list_says_which_windows_are_minimized() {
        assert_eq!(window_label("Counter-Strike 2", false), "Counter-Strike 2");
        assert_eq!(window_label("Counter-Strike 2", true), "Counter-Strike 2 (minimizada)");
        // O corte do título não pode levar a marca junto.
        let long = window_label(&"a".repeat(200), true);
        assert!(long.ends_with("… (minimizada)"), "{long}");
        assert!(long.chars().count() <= 73, "{long}");
    }

    #[test]
    fn a_window_to_keep_stays_in_the_list() {
        let window = |id: isize| Source {
            id: SourceId::Window(id),
            title: format!("janela {id}"),
            app: String::new(),
        };
        let ids = |list: Vec<Source>| list.into_iter().map(|s| s.id).collect::<Vec<_>>();
        let before = [window(1), window(2), window(3)];
        // A lista nova não traz a 1 (escondida) nem a 2 (fechada).
        let hidden = |id| id == SourceId::Window(1);
        let merged = merge_windows(vec![window(3), window(4)], &before, hidden);
        assert_eq!(ids(merged), [3, 4, 1].map(SourceId::Window));
        // Uma janela que voltou à lista não aparece duas vezes.
        let merged = merge_windows(vec![window(1)], &before, hidden);
        assert_eq!(ids(merged), [SourceId::Window(1)]);
    }

    #[test]
    fn settings_that_failed_to_save_are_tried_again_after_a_while() {
        let start = Instant::now();
        let mut saved = Config::default();
        let config = Config { fps: 30, ..Config::default() };
        let mut failed_at = None;
        let disk_full = |_: &Config| -> anyhow::Result<()> { anyhow::bail!("disco cheio") };
        let too_soon = |_: &Config| -> anyhow::Result<()> { panic!("tentou cedo demais") };

        let first = save_changes(&config, &mut saved, &mut failed_at, start, disk_full);
        assert!(first.unwrap().is_err());
        assert_ne!(saved, config, "não está salvo");
        // A janela se redesenha várias vezes por segundo.
        let soon = start + SAVE_RETRY - Duration::from_millis(1);
        assert!(save_changes(&config, &mut saved, &mut failed_at, soon, too_soon).is_none());
        let later = start + SAVE_RETRY;
        let again = save_changes(&config, &mut saved, &mut failed_at, later, |_| Ok(()));
        assert!(again.unwrap().is_ok());
        assert_eq!((&saved, failed_at), (&config, None));
        assert!(save_changes(&config, &mut saved, &mut failed_at, later, too_soon).is_none());
    }

    #[test]
    fn a_hotkey_that_was_refused_is_requested_again_after_a_while() {
        let start = Instant::now();
        let keys = Hotkey::default();
        let other = Hotkey::new(true, false, false, "F8").unwrap();
        let refused = Some((Some(keys), false));
        let accepted = Some((Some(keys), true));

        assert!(hotkey_needs_request(None, Some(keys), None, start), "primeira vez");
        let soon = start + HOTKEY_RETRY - Duration::from_millis(1);
        assert!(!hotkey_needs_request(refused, Some(keys), Some(start), soon));
        assert!(hotkey_needs_request(refused, Some(keys), Some(start), start + HOTKEY_RETRY));
        assert!(!hotkey_needs_request(
            accepted,
            Some(keys),
            Some(start),
            start + HOTKEY_RETRY * 10
        ));
        assert!(hotkey_needs_request(refused, Some(other), Some(start), start), "outra tecla");
        assert!(!hotkey_needs_request(Some((None, true)), None, None, start), "desligado");
        assert!(hotkey_needs_request(refused, None, Some(start), start), "desligado agora");
        assert!(hotkey_needs_request(refused, None, Some(start), start), "logout agora");
        assert!(
            hotkey_needs_request(Some((None, true)), Some(keys), None, start),
            "ligado de novo"
        );
    }

    #[test]
    fn undoing_a_change_that_could_not_be_saved_settles_it() {
        let start = Instant::now();
        let mut saved = Config::default();
        let mut failed_at = Some(start);
        let nothing_to_write =
            |_: &Config| -> anyhow::Result<()> { panic!("não há o que gravar") };
        let config = Config::default();
        let done = save_changes(&config, &mut saved, &mut failed_at, start, nothing_to_write);
        assert!(done.unwrap().is_ok());
        assert_eq!(failed_at, None);
    }

    #[test]
    fn only_the_login_still_waited_for_saves_the_session() {
        let first = Arc::new(AtomicBool::new(false));
        let second = Arc::new(AtomicBool::new(false));
        let must_not_save = |_: &u8| -> anyhow::Result<()> { panic!("gravou a sessão") };

        // Cancelado enquanto o código era trocado.
        let mut current = None;
        assert!(finish_login(&mut current, &first, Ok(1u8), must_not_save).is_none());
        // Cancelado e tentado de novo: a resposta antiga não encerra a tentativa nova.
        let mut current = Some(second.clone());
        assert!(finish_login(&mut current, &first, Ok(1u8), must_not_save).is_none());
        assert!(current.is_some());

        let mut saved = None;
        let done = finish_login(&mut current, &second, Ok(2u8), |account| {
            saved = Some(*account);
            Ok(())
        });
        assert_eq!((done.unwrap().unwrap(), saved, current.is_none()), (2, Some(2), true));

        // Falha ao gravar é um erro do login, não uma conta pela metade.
        let mut current = Some(first.clone());
        let done = finish_login(&mut current, &first, Ok(3u8), |_| anyhow::bail!("disco"));
        assert!(done.unwrap().is_err());
    }

    #[test]
    fn the_screen_goes_back_to_what_is_on_air_after_a_failed_switch() {
        let (old, new) = (SourceId::Monitor(1), SourceId::Window(2));
        let (mut seen, mut source, mut stretch) = (0, Some(new), true);
        let choice = Choice { source: &mut source, stretch: &mut stretch };
        assert!(!follow_rejected_switch(&mut seen, 0, (old, false), choice));
        assert_eq!((source, stretch), (Some(new), true), "sem falha, nada muda");
        let choice = Choice { source: &mut source, stretch: &mut stretch };
        assert!(follow_rejected_switch(&mut seen, 1, (old, false), choice));
        assert_eq!((source, stretch, seen), (Some(old), false, 1));
        // Cada falha vale uma vez: uma escolha nova não é desfeita pela anterior.
        source = Some(new);
        let choice = Choice { source: &mut source, stretch: &mut stretch };
        assert!(!follow_rejected_switch(&mut seen, 1, (old, false), choice));
        assert_eq!(source, Some(new));
    }

    #[test]
    fn the_interface_library_is_built_with_the_system_clipboard() {
        // Sem o recurso, "Copiar link" diz que copiou e o texto não sai do Keep.
        let manifest = include_str!("../../Cargo.toml");
        let eframe = manifest.lines().find(|line| line.starts_with("eframe =")).unwrap();
        assert!(eframe.contains("\"clipboard\""), "{eframe}");
    }

    #[test]
    fn the_interface_library_reads_system_fonts_and_screen_readers() {
        // Sem eles, títulos em japonês viram quadrados e o leitor de tela não vê o Keep.
        let manifest = include_str!("../../Cargo.toml");
        let eframe = manifest.lines().find(|line| line.starts_with("eframe =")).unwrap();
        for feature in ["\"accesskit\"", "\"system_fonts\""] {
            assert!(eframe.contains(feature), "{eframe}");
        }
    }

    #[test]
    fn a_failed_support_check_is_tried_again() {
        let mut probe = SupportProbe::default();
        assert_eq!(probe.check(|| false), Some(false));
        // Sem mudança, não há o que avisar.
        assert_eq!(probe.check(|| false), None);
        assert_eq!(probe.check(|| true), Some(true));
        // Depois de dar certo, não pergunta mais.
        assert_eq!(probe.check(|| panic!("perguntou de novo")), None);
    }

    #[test]
    fn a_windows_without_support_is_not_asked_forever() {
        let mut probe = SupportProbe::default();
        let mut asked = 0;
        for _ in 0..100 {
            probe.check(|| {
                asked += 1;
                false
            });
        }
        // Cada tentativa fica no registro, que tem tamanho limitado.
        assert_eq!(asked, 5);
    }

    #[test]
    fn a_notice_is_shown_once_each_time_it_appears() {
        let mut shown = None;
        assert_eq!(newly_shown(&mut shown, Some("mudo")), Some("mudo"));
        assert_eq!(newly_shown(&mut shown, Some("mudo")), None);
        assert_eq!(newly_shown(&mut shown, Some("outro")), Some("outro"));
        assert_eq!(newly_shown(&mut shown, None), None);
        assert_eq!(newly_shown(&mut shown, Some("outro")), Some("outro"));
    }

    #[test]
    fn embedded_licenses_unpack() {
        let mut text = String::new();
        flate2::read::GzDecoder::new(super::LICENSES).read_to_string(&mut text).unwrap();
        assert!(text.contains("opusic-sys"));
        assert!(text.contains("Xiph.Org"));
    }
}
