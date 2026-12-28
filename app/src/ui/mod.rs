//! A janela do Keep: estado e tarefas em segundo plano. O desenho fica em `view` (a
//! estrutura), `stream` e `settings` (as telas), `sidebar`, `widgets`, `theme` e `assets`.

mod assets;
mod auth;
mod choice;
mod frame;
mod guild_admin;
mod guilds;
mod owner;
#[cfg(debug_assertions)]
mod preview;
mod review;
mod server_bar;
mod settings;
mod sidebar;
mod stream;
mod tasks;
mod theme;
mod titlebar;
mod transition;
mod updates;
mod view;
mod widgets;

use auth::{download_avatar, finish_login};
use choice::{StartWarning, screen_notice, window_label};
#[cfg(test)]
use choice::{idle_source, merge_windows, missing_text, start_warning};
use guild_admin::GuildAdmin;
#[cfg(test)]
use guild_admin::{AdminResult, Op};
use guilds::{Adding, GuildNotice};
use owner::OwnerArea;
#[cfg(test)]
use tasks::Task;
use tasks::{Event, Mailbox, start_thread};
use transition::Transition;
use updates::{PREPARE_FAILED, check_failed_text};

use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui;
use keep::{
    account::{Account, Restored},
    audio::{capture::process_loopback_supported, engine::SharedSelection, sessions},
    config::{self, Config, MicrophoneSound},
    hotkey::Hotkey,
    instance::Instance,
    lives,
    presence::{Activity, Presence},
    server::{Guild, GuildList, RelayReport, RelayUsage, Server, Unauthorized},
    session::{Options, Phase, Session, StopReport},
    sound::{self, Sound},
    tray::{self, Tray},
    update::{self, Release},
    video::{
        pipeline::{VideoQuality, VideoSettings},
        sources::{self, Source, SourceId},
    },
};

const APPS_REFRESH: Duration = Duration::from_secs(2);
/// De quanto em quanto tempo a lista de programas confere se está sendo vista.
const APPS_WATCH: Duration = Duration::from_millis(250);
/// Quantas vezes perguntar se o Windows separa o som por app.
const SUPPORT_ATTEMPTS: u32 = 5;
/// A consulta de atualização espera o app terminar de abrir.
const UPDATE_DELAY: Duration = Duration::from_secs(3);
/// Intervalos entre redesenhos durante a transmissão: com a janela em uso, atrás de
/// outra (como um jogo) e minimizada.
const LIVE_FOCUSED: Duration = Duration::from_millis(100);
const LIVE_BACKGROUND: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_secs(1);
const PHOTO_RETRY: Duration = Duration::from_secs(30);
/// Fotos da lista guardadas, e baixadas ao mesmo tempo.
const PHOTO_LIMIT: usize = 64;
const PHOTO_TASKS: usize = 4;
/// Espera entre tentativas de gravar as configurações depois de uma falha.
const SAVE_RETRY: Duration = Duration::from_secs(5);
/// Espera entre pedidos do atalho recusado, que outro programa pode soltar logo depois.
const HOTKEY_RETRY: Duration = Duration::from_secs(5);
const SAVE_FAILED: &str = "Não foi possível salvar as configurações. O Keep vai tentar de novo.";
const SETTINGS_UNREAD: &str = "Não foi possível ler suas configurações, e o Keep abriu com o \
     padrão. O que você mudar agora não será salvo. Feche e abra o Keep para tentar de novo.";
const STORAGE_REFRESH: Duration = Duration::from_secs(2);
/// O servidor também guarda a consulta por um minuto.
const USAGE_REFRESH: Duration = Duration::from_secs(60);
const TASK_FAILED: &str = "O Windows não conseguiu iniciar a tarefa. Tente de novo.";
/// Quanto o fechamento da janela espera a transmissão terminar de iniciar ou de parar.
const CLOSE_LIMIT: Duration = Duration::from_secs(10);
/// Quanto a janela fica parada num tamanho antes de ele ser lembrado.
const WINDOW_SETTLE: Duration = Duration::from_secs(1);
/// Por que não iniciar com a troca de áudio em edição: o que vai ao ar precisa estar decidido.
const EXCLUSION_PENDING: &str =
    "Aplique ou cancele a escolha do app que fica de fora antes de transmitir.";

/// O estado do Keep, para o texto e a cor que o mostram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mood {
    Idle,
    Prep,
    Live,
    Empty,
    Warn,
    Update,
    Ended,
}

pub(super) fn status_color(mood: Mood) -> egui::Color32 {
    match mood {
        Mood::Live | Mood::Update => widgets::GREEN,
        Mood::Warn => widgets::YELLOW,
        Mood::Prep => widgets::ACCENT_GLOW,
        Mood::Ended => widgets::COPPER,
        Mood::Idle | Mood::Empty => widgets::TEXT_SECONDARY,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Stream,
    Settings,
    /// As opções de um servidor, para os admins dele.
    Guild,
}

enum Photo {
    Loading,
    Ready(egui::TextureHandle),
    RetryAt(Instant),
}

/// Uma troca para "Tudo, menos um app" ainda não aplicada. Só Aplicar a grava.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ExclusionDraft {
    /// O executável escolhido, como em `AudioSelection::except`; nunca a posição na lista.
    target: Option<String>,
}

enum Stream {
    Idle,
    Starting,
    Live(Box<Session>),
    /// Sem relatório se o motivo já foi anunciado quando a transmissão caiu.
    Stopping(Option<StopReport>),
}

/// O que a janela usa do ícone na bandeja; os testes colocam um inventado no lugar.
trait TrayControl {
    fn set_state(&self, state: tray::State);
    fn set_viewers(&self, viewers: Option<usize>);
    fn is_available(&self) -> bool;
    /// `false` quando outro programa já usa a combinação.
    fn set_hotkey(&self, hotkey: Option<Hotkey>) -> bool;
    fn set_microphone_hotkey(&self, hotkey: Option<Hotkey>) -> bool;
    /// `silent` tira o som do Windows, quando o Keep já toca o dele.
    fn notify(&self, text: &str, silent: bool);
}

impl TrayControl for Tray {
    fn set_state(&self, state: tray::State) {
        Tray::set_state(self, state);
    }

    fn set_viewers(&self, viewers: Option<usize>) {
        Tray::set_viewers(self, viewers);
    }

    fn is_available(&self) -> bool {
        Tray::is_available(self)
    }

    fn set_hotkey(&self, hotkey: Option<Hotkey>) -> bool {
        Tray::set_hotkey(self, hotkey)
    }

    fn set_microphone_hotkey(&self, hotkey: Option<Hotkey>) -> bool {
        Tray::set_microphone_hotkey(self, hotkey)
    }

    fn notify(&self, text: &str, silent: bool) {
        Tray::notify(self, text, silent);
    }
}

/// O que a janela pede ao Windows e à rede enquanto desenha e atende cliques; os testes
/// trocam por versões inventadas.
#[derive(Clone, Copy)]
struct System {
    monitors: fn() -> Vec<Source>,
    windows: fn() -> Vec<Source>,
    window_minimized: fn(SourceId) -> bool,
    window_hidden: fn(SourceId) -> bool,
    source_gone: fn(SourceId) -> bool,
    /// Onde ficam os arquivos do Keep.
    data_dir: fn() -> Result<PathBuf>,
    watch_lives: fn(Server, Account, Mailbox, (String, String)) -> Result<lives::Watcher>,
    open_url: fn(&str) -> Result<()>,
    start_presence: fn(Server) -> Presence,
    restore_account: fn(&Server) -> Restored,
    save_account: fn(&mut Account) -> Result<()>,
    forget_account: fn() -> Result<()>,
    finish_account: fn(),
    save_config: fn(&Config) -> Result<()>,
    play: fn(Sound),
}

impl System {
    const WINDOWS: Self = Self {
        monitors: sources::monitors,
        windows: sources::windows,
        window_minimized: SourceId::is_minimized,
        window_hidden: SourceId::is_hidden,
        source_gone: SourceId::is_gone,
        data_dir: keep::config::data_dir,
        watch_lives: sidebar::watch_lives,
        open_url: keep::shell::open_url,
        start_presence: Presence::start,
        restore_account: Account::restore,
        save_account: Account::save,
        forget_account: Account::forget,
        finish_account: Account::finish_process,
        save_config: Config::save,
        play: sound::play,
    };
}

pub struct KeepApp {
    mailbox: Mailbox,
    system: System,
    events: mpsc::Receiver<Event>,
    screen: Screen,
    /// Presente enquanto uma tela se dissolve na outra.
    transition: Option<Transition>,
    /// Os efeitos de animação do Windows: desligados, a troca é seca.
    animations: bool,
    config: Config,
    saved: Config,
    /// A foto do rodapé foi clicada: as Configurações abrem na conta.
    show_account: bool,
    /// Rolar até o pedido do Keep, aberto pela barra de cima com a tela rolada.
    show_adding: bool,
    /// O último servidor usado e o endereço dele: as chamadas reaproveitam as conexões.
    server_cache: RefCell<Option<(String, Server)>>,
    /// Quando a gravação das configurações falhou pela última vez.
    save_failed: Option<Instant>,
    /// O último volume visto e quando ele mudou: ajustes seguidos viram uma gravação só.
    volume_seen: (u32, Instant),
    microphone_volume_seen: (u32, Instant),
    /// O mesmo para o limite de envio, que também é um controle deslizante.
    limit_seen: (u32, Instant),
    /// O aviso dessa falha, separado para não esconder nem ser escondido por outro erro.
    save_warning: bool,
    /// As configurações salvas não puderam ser lidas: nesta sessão nada é gravado por cima.
    settings_unread: bool,
    /// O aviso disso, até a pessoa fechar.
    unread_warning: bool,
    account: Option<Account>,
    vps_room_password: String,
    vps_mode: bool,
    vps_availability: Option<bool>,
    vps_checked_at: Option<Instant>,
    vps_check_pending: bool,
    /// A consulta da vaga em vigor; respostas de outra são descartadas.
    vps_check_generation: u64,
    /// A sessão salva era antiga demais: a tela de entrada explica por quê.
    relogin_notice: bool,
    avatar: Option<egui::TextureHandle>,
    /// Cache de texturas pixel art e logotipo oficial.
    assets: Arc<assets::PixelAssets>,
    /// Presente enquanto o login está em andamento; ligar cancela.
    login: Option<Arc<AtomicBool>>,
    monitors: Vec<Source>,
    windows: Vec<Source>,
    source: Option<SourceId>,
    /// Fonte que estava no seletor no último quadro; eventos podem atualizar a lista
    /// antes de processarmos o clique que a pessoa deu naquele quadro.
    shown_source: Option<Source>,
    /// A última fonte que a pessoa escolheu na lista ou que apareceu com o título
    /// lembrado.
    pinned: Option<SourceId>,
    /// Ajustes ainda não enviados ao vídeo da live.
    quality_draft: Option<VideoQuality>,
    /// O total da sala ainda não aplicado na live.
    room_draft: Option<u32>,
    /// A escolha do app que fica de fora, enquanto não é aplicada nem cancelada.
    audio_draft: Option<ExclusionDraft>,
    /// Conferir está aberto no corpo da tela de transmissão, no lugar dos controles.
    review_open: bool,
    /// A linha da revisão de onde a pessoa saiu: o foco volta a ela.
    review_focus: Option<review::ReviewRow>,
    /// A seção que a revisão mandou mostrar, uma vez.
    review_jump: Option<review::ReviewRow>,
    /// Escolhas feitas durante a live, ainda por confirmar pela captura.
    source_choices: Vec<(Source, keep::config::SavedSource)>,
    /// Quantas trocas que falharam a tela já acompanhou.
    rejected_seen: u32,
    apps: Vec<sessions::AudioApp>,
    /// O que cada programa aberto leva junto quando é marcado.
    app_tree: sessions::AppTree,
    selection: SharedSelection,
    per_app: bool,
    /// A seção de áudio está à vista: só então os programas com som são listados.
    apps_wanted: Arc<AtomicBool>,
    /// Janela minimizada ou só na bandeja.
    away: bool,
    stream: Stream,
    /// O som de abertura desta transmissão já tocou: ela entrou no ar.
    announced_live: bool,
    audience_growth: u64,
    last_join_sound: Option<Instant>,
    /// Enquanto o som de abertura toca, guarda se alguém já entrou na sala.
    opening_sound: Option<(Instant, bool)>,
    /// Instante do encerramento recente para o estado mostrar "ENCERRADA".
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
    /// Pediram para fechar durante o início ou a parada: desde quando se espera.
    closing: Option<Instant>,
    /// Presente enquanto a transmissão aparece no status do Discord.
    presence: Option<Presence>,
    /// Tamanho da pasta de dados e quando foi medido.
    storage: Option<(Instant, u64)>,
    /// O lugar deste Keep como o único aberto.
    instance: Option<Instance>,
    /// Serviço do ícone e do atalho. O Explorer pode demorar para mostrar o ícone.
    tray: Option<Box<dyn TrayControl>>,
    tray_state: tray::State,
    viewer_count: Option<usize>,
    taskbar_viewers: Option<usize>,
    taskbar_retry_at: Option<Instant>,
    taskbar_button: Option<frame::TaskbarButton>,
    /// Atalho já pedido ao Windows (`None` desligado) e se ele foi aceito.
    hotkey: Option<(Option<Hotkey>, bool)>,
    /// Quando o atalho foi pedido pela última vez.
    hotkey_tried: Option<Instant>,
    microphone_hotkey: Option<(Option<Hotkey>, bool)>,
    microphone_hotkey_tried: Option<Instant>,
    /// Esperando a pessoa apertar a nova combinação.
    capturing: bool,
    capturing_microphone: bool,
    capture_problem: Option<&'static str>,
    /// Janela fora da barra de tarefas, só com o ícone na bandeja.
    hidden: bool,
    /// A pessoa está olhando para o Keep: dispensa os avisos do Windows.
    attentive: bool,
    /// A janela do Windows, para pintar a barra de título e a borda.
    frame_handle: Option<isize>,
    /// Com ou sem foco na última vez em que a moldura foi pintada.
    frame_focus: Option<bool>,
    /// Quadros que faltam para ajustar a janela ao tamanho da interface e à tela.
    fit_window: Option<u8>,
    /// O último tamanho normal da janela e desde quando ela está nele.
    size_seen: Option<([u32; 2], Instant)>,
    /// O tamanho de abertura já foi conferido com a tela.
    size_checked: bool,
    /// Último aviso sobre a imagem já mostrado.
    notice: Option<&'static str>,
    /// Último problema de som já mostrado.
    audio_notice: Option<String>,
    /// Uso da Cloudflare e quando foi consultado.
    usage: Option<(Instant, Result<RelayUsage, String>)>,
    usage_request: Option<Arc<AtomicBool>>,
    /// A última falha da consulta de uso de quem é o dono: a seção dele fica, com o aviso.
    usage_error: Option<String>,
    /// Os servidores da conta e quando foram consultados.
    guilds: Option<(Instant, Result<GuildList, String>)>,
    guilds_request: Option<Arc<AtomicBool>>,
    /// O que o painel do servidor tem a contar: a escolha trocada ou o pedido enviado.
    guild_notice: Option<GuildNotice>,
    /// Presente enquanto o Keep está sendo adicionado a um servidor.
    adding: Option<Adding>,
    /// Presente enquanto as opções de um servidor estão na tela.
    guild_admin: Option<GuildAdmin>,
    /// Só para o dono: o consumo por live no período escolhido, em dias.
    report: Option<Result<RelayReport, String>>,
    report_days: u32,
    live_list: sidebar::LiveList,
    /// Só para o dono do Keep: os servidores cadastrados e o que está sendo decidido.
    owner_guilds: Option<Result<Vec<Guild>, String>>,
    owner: OwnerArea,
    /// Fotos da lista por endereço, com o estado de cada tentativa.
    photos: HashMap<String, Photo>,
    #[cfg(debug_assertions)]
    preview: Option<preview::Preview>,
    #[cfg(debug_assertions)]
    preview_live: bool,
}

impl KeepApp {
    /// Troca de tela na hora; com as animações ligadas, a anterior se dissolve na nova.
    fn go_to(&mut self, screen: Screen, now: f64) {
        if self.screen == screen {
            return;
        }
        let from = std::mem::replace(&mut self.screen, screen);
        // A troca de áudio em edição e a revisão não sobrevivem à saída da tela.
        if from == Screen::Stream {
            self.cancel_exclusion();
            self.review_open = false;
        }
        // Quem foi da revisão às Configurações volta para ela; ir a outra tela desiste.
        if !matches!(screen, Screen::Settings | Screen::Stream) {
            self.review_focus = None;
        }
        if screen == Screen::Stream
            && self.account.is_some()
            && self.review_focus == Some(review::ReviewRow::Disclosure)
        {
            self.review_open = true;
        }
        if self.animations {
            // O que a tela do servidor mostrava já foi apagado: começa pela metade, com
            // os blocos cobrindo tudo, para não aparecer vazia.
            let skipped = if from == Screen::Guild { transition::DURATION / 2.0 } else { 0.0 };
            self.transition = Some(Transition { from, started: now - skipped });
        }
    }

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

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: Result<Config>,
        instance: Option<Instance>,
    ) -> Self {
        widgets::theme(&cc.egui_ctx);
        // O tamanho da interface é uma opção do app: Ctrl +/- brigaria com ela.
        cc.egui_ctx.options_mut(|options| options.zoom_with_keyboard = false);
        let frame_handle = frame::handle_of(cc);
        if let Some(window) = cc.winit_window() {
            frame::drop_shadow_off(window);
        }
        // Os ícones do executável nos tamanhos do sistema; se falhar, vale o que o winit pôs.
        if let Some(handle) = frame_handle {
            frame::apply_icons(handle);
        }
        let (sender, events) = mpsc::channel();
        let mailbox = Mailbox { sender, context: cc.egui_ctx.clone(), start: start_thread };
        let assets = Arc::new(assets::PixelAssets::load(&cc.egui_ctx));
        let mut app = Self::blank(mailbox, events, config, assets);
        app.frame_handle = frame_handle;
        app.taskbar_button = frame_handle.and_then(frame::TaskbarButton::watch);
        app.animations = transition::animations_enabled();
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
            app.guilds = Some((Instant::now(), Ok(preview::guilds())));
            app.refresh_sources();
            if signed_out {
                app.avatar = None;
            }
            // `KEEP_UI_PREVIEW_SETTINGS` abre direto nas Configurações.
            if std::env::var_os("KEEP_UI_PREVIEW_SETTINGS").is_some() {
                app.screen = Screen::Settings;
            }
            // `KEEP_UI_PREVIEW_SCALE=150` testa o tamanho da interface.
            if let Some(scale) = std::env::var("KEEP_UI_PREVIEW_SCALE")
                .ok()
                .and_then(|text| text.parse::<u32>().ok())
            {
                app.config.ui_scale = scale.clamp(90, 150);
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
        config: Result<Config>,
        assets: Arc<assets::PixelAssets>,
    ) -> Self {
        let settings_unread = config.is_err();
        let config = config.unwrap_or_else(|error| {
            log::warn!("{error:#}; mudanças nelas não serão gravadas até o Keep abrir de novo");
            Config::default()
        });
        Self {
            mailbox,
            system: System::WINDOWS,
            events,
            screen: Screen::Stream,
            transition: None,
            animations: false,
            show_account: false,
            show_adding: false,
            saved: config.clone(),
            server_cache: RefCell::new(None),
            save_failed: None,
            volume_seen: (config.audio.volume, Instant::now()),
            microphone_volume_seen: (config.audio.microphone_volume, Instant::now()),
            limit_seen: (config.max_bitrate_kbps, Instant::now()),
            save_warning: false,
            settings_unread,
            unread_warning: settings_unread,
            selection: Arc::new(Mutex::new(config.audio.clone())),
            config,
            account: None,
            vps_room_password: String::new(),
            vps_mode: false,
            vps_availability: None,
            vps_checked_at: None,
            vps_check_pending: false,
            vps_check_generation: 0,
            relogin_notice: false,
            avatar: None,
            assets,
            login: None,
            monitors: Vec::new(),
            windows: Vec::new(),
            source: None,
            shown_source: None,
            pinned: None,
            quality_draft: None,
            room_draft: None,
            audio_draft: None,
            review_open: false,
            review_focus: None,
            review_jump: None,
            source_choices: Vec::new(),
            rejected_seen: 0,
            apps: Vec::new(),
            app_tree: Default::default(),
            per_app: true,
            apps_wanted: Arc::default(),
            away: false,
            stream: Stream::Idle,
            announced_live: false,
            audience_growth: 0,
            last_join_sound: None,
            opening_sound: None,
            last_stream_ended: None,
            error: None,
            link_copied: false,
            release: None,
            update_busy: false,
            update_status: String::new(),
            update_deferred: false,
            update_ready: None,
            restarting: false,
            closing: None,
            presence: None,
            storage: None,
            instance: None,
            tray: None,
            tray_state: tray::State::default(),
            viewer_count: None,
            taskbar_viewers: None,
            taskbar_retry_at: None,
            taskbar_button: None,
            hotkey: None,
            hotkey_tried: None,
            microphone_hotkey: None,
            microphone_hotkey_tried: None,
            capturing: false,
            capturing_microphone: false,
            capture_problem: None,
            hidden: false,
            attentive: true,
            frame_handle: None,
            frame_focus: None,
            fit_window: Some(FIT_FRAMES),
            size_seen: None,
            size_checked: false,
            notice: None,
            audio_notice: None,
            usage: None,
            usage_request: None,
            usage_error: None,
            guilds: None,
            guilds_request: None,
            guild_notice: None,
            adding: None,
            guild_admin: None,
            report: None,
            report_days: 31,
            owner_guilds: None,
            owner: OwnerArea::default(),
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
                    Ok((apps, tree)) => {
                        if !mailbox.post(Event::Apps(apps, tree)) {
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

    fn start_tray(&mut self) {
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        let mailbox = self.mailbox.clone();
        match Tray::start(move |command| {
            mailbox.post(Event::Tray(command));
        }) {
            Ok(tray) => self.tray = Some(Box::new(tray)),
            Err(error) => log::warn!("sem ícone na bandeja: {error:#}"),
        }
    }

    /// Consulta o uso da Cloudflare, se estiver desatualizado ou se a pessoa pedir.
    fn refresh_usage(&mut self, force: bool) {
        let fresh = self.usage.as_ref().is_some_and(|(at, _)| at.elapsed() < USAGE_REFRESH);
        if self.usage_request.is_some() || (fresh && !force) || self.login.is_some() {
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
        let request = Arc::new(AtomicBool::new(false));
        let pending = request.clone();
        if self.mailbox.spawn("usage", move |mailbox| {
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if pending.load(Ordering::Acquire) {
                    return Err(Unauthorized.into());
                }
                Ok((server.relay_usage(&token)?, token))
            });
            let owner_token = match &result {
                Ok((usage, token)) if usage.owner => Some(token.clone()),
                _ => None,
            };
            // O limite vai para a tela já: o relatório do dono demora mais.
            let usage = result.map(|(usage, _)| usage);
            mailbox.post(Event::Usage(pending.clone(), usage, Box::new(account.clone())));
            if let Some(token) = owner_token
                && !pending.load(Ordering::Acquire)
            {
                let report =
                    account.ensure_current().and_then(|()| server.relay_report(&token, days));
                mailbox.post(Event::Report(pending, report, Box::new(account)));
            }
        }) {
            self.usage_request = Some(request);
        }
    }

    /// Guarda a resposta da consulta de uso. Uma falha de quem já se mostrou dono nesta sessão
    /// não apaga o último uso: a área do dono fica, com o erro e o botão para tentar de novo.
    fn keep_usage(&mut self, result: Result<RelayUsage, String>) {
        let known_owner = matches!(&self.usage, Some((_, Ok(usage))) if usage.owner);
        match result {
            Err(error) if known_owner => {
                self.usage_error = Some(error);
                if let Some((at, _)) = &mut self.usage {
                    // Conta como consulta recente, como qualquer outra resposta.
                    *at = Instant::now();
                }
            }
            result => {
                self.usage_error = None;
                self.usage = Some((Instant::now(), result));
            }
        }
    }

    /// Esquece o que se sabe do uso: o dono de antes não pode aparecer para quem entra depois.
    pub(super) fn forget_usage(&mut self) {
        self.usage = None;
        self.usage_error = None;
        self.report = None;
    }

    fn cancel_usage(&mut self) {
        if let Some(request) = self.usage_request.take() {
            request.store(true, Ordering::Release);
        }
    }

    fn show_window(&mut self, context: &egui::Context) {
        self.hidden = false;
        context.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        context.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        context.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_to_tray(&mut self, context: &egui::Context) -> bool {
        if !self.tray_available() || self.restarting || self.closing.is_some() {
            return false;
        }
        self.hidden = true;
        self.away = true;
        self.attentive = false;
        context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        true
    }

    fn tray_available(&self) -> bool {
        self.tray.as_ref().is_some_and(|tray| tray.is_available())
    }

    /// Aviso do Windows, só quando a pessoa não está olhando para o Keep.
    fn notify(&self, text: &str) {
        self.notify_with(text, false);
    }

    /// Como [`Self::notify`], para o início, o fim e as falhas da transmissão, em que o
    /// som é o do Keep.
    fn notify_stream(&self, text: &str) {
        self.notify_with(text, self.config.sounds);
    }

    fn notify_with(&self, text: &str, silent: bool) {
        if !self.attentive
            && let Some(tray) = &self.tray
        {
            tray.notify(text, silent);
        }
    }

    fn fail(&mut self, message: String) {
        self.notify(&message);
        self.error = Some(message);
    }

    /// Quem está fechando o Keep não precisa ouvir nada.
    fn play(&self, sound: Sound) {
        if self.config.sounds && self.closing.is_none() {
            (self.system.play)(sound);
        }
    }

    /// A transmissão não abriu ou caiu.
    fn fail_stream(&mut self, message: String) {
        self.play(Sound::Failed);
        self.report_stream_failure(message);
    }

    fn report_stream_failure(&mut self, message: String) {
        self.notify_stream(&message);
        self.error = Some(message);
    }

    /// Pedido da bandeja ou do atalho para iniciar ou parar.
    fn toggle_stream(&mut self) {
        if self.restarting || self.closing.is_some() || self.capturing || self.login.is_some() {
            return;
        }
        match self.stream {
            Stream::Live(_) => self.stop_stream(),
            Stream::Idle => {
                if self.account.is_none() {
                    self.fail_stream("Abra o Keep e entre com o Discord primeiro.".into());
                    return;
                }
                if let Err(reason) = self.check_start_source(false) {
                    self.fail_stream(reason);
                    return;
                }
                self.start_stream();
            }
            Stream::Starting | Stream::Stopping(_) => {}
        }
    }

    fn run_command(&mut self, command: tray::Command, context: &egui::Context) {
        match command {
            tray::Command::Toggle => self.toggle_stream(),
            tray::Command::ToggleMicrophone => {
                if self.config.microphone_hotkey
                    && !self.microphone_hotkey_conflicts()
                    && !self.capturing
                    && !self.restarting
                    && self.closing.is_none()
                {
                    self.set_microphone(!self.config.audio.microphone);
                }
            }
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
                    self.closing.get_or_insert_with(Instant::now);
                }
            }
            tray::Command::TaskbarCreated => {
                self.taskbar_viewers = None;
                self.taskbar_retry_at = None;
            }
        }
    }

    fn set_microphone(&mut self, enabled: bool) {
        if self.config.audio.microphone != enabled {
            self.config.audio.microphone = enabled;
            let sound = match (self.config.microphone_sound, enabled) {
                (MicrophoneSound::Off, _) => return,
                (MicrophoneSound::Voice, true) => Sound::VoiceUnmuted,
                (MicrophoneSound::Voice, false) => Sound::VoiceMuted,
                (MicrophoneSound::Pixel, true) => Sound::MicrophoneUnmuted,
                (MicrophoneSound::Pixel, false) => Sound::MicrophoneMuted,
            };
            self.play(sound);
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
        let conflict = self.microphone_hotkey_conflicts();
        // Reserva a configuração de transmissão mesmo antes do login, e libera a
        // combinação se o microfone já a tinha quando o atalho de transmissão foi ligado.
        if conflict && self.microphone_hotkey.is_some_and(|(keys, _)| keys.is_some()) {
            self.microphone_hotkey = Some((None, tray.set_microphone_hotkey(None)));
            self.microphone_hotkey_tried = Some(now);
        }
        if hotkey_needs_request(self.hotkey, wanted, self.hotkey_tried, now) {
            self.hotkey = Some((wanted, tray.set_hotkey(wanted)));
            self.hotkey_tried = Some(now);
        }
        let wanted = (self.config.microphone_hotkey && !self.capturing && !conflict)
            .then_some(self.config.microphone_hotkey_keys);
        if hotkey_needs_request(self.microphone_hotkey, wanted, self.microphone_hotkey_tried, now) {
            self.microphone_hotkey = Some((wanted, tray.set_microphone_hotkey(wanted)));
            self.microphone_hotkey_tried = Some(now);
        }
    }

    fn microphone_hotkey_conflicts(&self) -> bool {
        self.config.hotkey
            && self.config.microphone_hotkey
            && self.config.hotkey_keys == self.config.microphone_hotkey_keys
    }

    fn sync_audience(&mut self, opened: bool, now: Instant) {
        let (count, growth) = match &self.stream {
            Stream::Live(session) => session.audience(),
            _ => (None, 0),
        };
        if self.viewer_count != count {
            self.viewer_count = count;
            if let Some(tray) = &self.tray {
                tray.set_viewers(count);
            }
        }
        let previous = std::mem::replace(&mut self.audience_growth, growth);
        let eligible = count.is_some()
            && self.config.sounds
            && self.config.join_sound
            && self.closing.is_none();
        let mut arrived = eligible && growth > previous;
        if opened {
            self.last_join_sound = None;
            self.opening_sound = Some((now + Duration::from_millis(400), false));
        }
        if let Some((until, pending)) = self.opening_sound {
            if now < until {
                self.opening_sound = Some((until, eligible && (arrived || pending)));
                return;
            }
            self.opening_sound = None;
            arrived |= eligible && pending;
        }
        if arrived && self.last_join_sound.is_none_or(|last| now - last >= Duration::from_secs(1)) {
            self.last_join_sound = Some(now);
            self.play(Sound::Joined);
        }
    }

    fn sync_taskbar_badge(&mut self) {
        if self.taskbar_button.as_ref().is_some_and(frame::TaskbarButton::recreated) {
            self.taskbar_viewers = None;
            self.taskbar_retry_at = None;
        }
        let viewers = self.taskbar_audience();
        let now = Instant::now();
        if let Some(handle) = self.frame_handle
            && self.taskbar_viewers != viewers
            && self.taskbar_retry_at.is_none_or(|retry| now >= retry)
        {
            match tray::set_taskbar_viewers(handle, viewers) {
                Ok(()) => {
                    self.taskbar_viewers = viewers;
                    self.taskbar_retry_at = None;
                }
                Err(error) => {
                    log::debug!("contador da barra de tarefas: {error:#}");
                    self.taskbar_retry_at = Some(now + Duration::from_secs(1));
                }
            }
        }
    }

    fn taskbar_audience(&self) -> Option<usize> {
        self.viewer_count.filter(|&count| count > 0 && !self.hidden)
    }

    /// O servidor do endereço configurado, o mesmo enquanto o endereço não mudar.
    fn server(&self) -> Result<Server> {
        let url = &self.config.server_url;
        let mut cache = self.server_cache.borrow_mut();
        if let Some((_, server)) = cache.as_ref().filter(|(used, _)| used == url) {
            return Ok(server.clone());
        }
        let server = Server::new(url)?;
        *cache = Some((url.clone(), server.clone()));
        Ok(server)
    }

    /// Mantém a foto pronta ou em andamento; tentativas recusadas podem ser repetidas.
    /// Só `PHOTO_TASKS` baixam ao mesmo tempo; as outras esperam a vez.
    fn fetch_photo(&mut self, url: &str, now: Instant) {
        match self.photos.get(url) {
            Some(Photo::Ready(_) | Photo::Loading) => return,
            Some(Photo::RetryAt(at)) if *at > now => return,
            _ => {}
        }
        let loading = self.photos.values().filter(|photo| matches!(photo, Photo::Loading)).count();
        if loading >= PHOTO_TASKS {
            return;
        }
        let requested = url.to_owned();
        let started = self.mailbox.spawn("photo", move |mailbox| {
            let image = download_avatar(&requested)
                .inspect_err(|error| log::warn!("foto não carregada: {error:#}"))
                .ok();
            mailbox.post(Event::Photo(requested, image));
        });
        let state = if started { Photo::Loading } else { Photo::RetryAt(now + PHOTO_RETRY) };
        self.photos.insert(url.to_owned(), state);
    }

    /// Larga as fotos que a lista não mostra mais. Uma que ainda baixa fica até terminar:
    /// ela conta no limite de tarefas, e o resultado só vale para quem a pediu.
    fn keep_photos(&mut self, wanted: &[String]) {
        // Lista vazia é a queda passageira da conexão: as fotos ficam para a volta, sem baixar de novo.
        if wanted.is_empty() {
            return;
        }
        self.photos.retain(|url, photo| matches!(photo, Photo::Loading) || wanted.contains(url));
    }

    fn video_settings(&self) -> VideoSettings {
        VideoSettings {
            resolution: self.config.resolution,
            fps: self.config.sent_fps(),
            monitor_capture: self.config.monitor_capture,
            stretch: true,
            force_software: false,
        }
    }

    fn vps_selected(&self) -> bool {
        self.account.is_some() && self.start_guild().as_deref() == Some(keep::whip::GUILD_ID)
    }

    /// Esquece a vaga consultada: a resposta da consulta em andamento passa a ser
    /// descartada, e a próxima consulta sai já, para o servidor, a conta e a sessão de agora.
    fn forget_vps_check(&mut self) {
        self.vps_check_generation = self.vps_check_generation.wrapping_add(1);
        self.vps_check_pending = false;
        self.vps_availability = None;
        self.vps_checked_at = None;
    }

    fn check_vps_availability(&mut self, context: &egui::Context) {
        let selected = self.vps_selected();
        if !selected || !matches!(self.stream, Stream::Idle) {
            if self.vps_check_pending
                || self.vps_availability.is_some()
                || self.vps_checked_at.is_some()
            {
                self.forget_vps_check();
            }
            if !selected {
                self.vps_mode = false;
                self.vps_room_password.clear();
            }
            return;
        }
        if !self.vps_check_pending
            && self.vps_checked_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(8))
        {
            self.vps_checked_at = Some(Instant::now());
            let generation = self.vps_check_generation;
            self.vps_check_pending = self.mailbox.spawn("vps-status", move |mailbox| {
                let available = keep::whip::VpsRoom::available().ok();
                mailbox.post(Event::VpsAvailability(generation, available));
            });
        }
        context.request_repaint_after(Duration::from_secs(8));
    }

    /// Por que o áudio não pode ir ao ar: uma troca ainda em edição, ou "tudo, menos um
    /// app" salvo sem o app. A única fonte dessa regra para o botão, a bandeja e o atalho.
    fn audio_start_error(&self) -> Option<&'static str> {
        if self.audio_draft.is_some() {
            return Some(EXCLUSION_PENDING);
        }
        let audio = &self.config.audio;
        (audio.mode == config::AudioMode::SystemExcept && audio.valid_exception().is_none())
            .then_some(config::EXCEPT_REQUIRED)
    }

    fn start_stream(&mut self) {
        let (Some(mut account), Some(source)) = (self.account.clone(), self.source) else {
            return;
        };
        if let Some(reason) = self.audio_start_error() {
            self.fail_stream(reason.into());
            return;
        }
        let server = match self.server() {
            Ok(server) => server,
            Err(error) => {
                self.fail_stream(capitalize(&error.to_string()));
                return;
            }
        };
        let guild_id = match self.guild_to_stream() {
            Ok(id) => id,
            Err(reason) => {
                self.fail_stream(reason.into());
                return;
            }
        };
        if self.vps_mode
            && (guild_id != keep::whip::GUILD_ID || self.vps_availability != Some(true))
        {
            self.fail_stream("A VPS está indisponível. Desative o modo VPS para usar P2P.".into());
            return;
        }
        let vps_password = self.vps_mode.then(|| self.vps_room_password.clone());
        self.leave_for_stream();
        self.error = None;
        self.last_stream_ended = None;
        self.link_copied = false;
        self.source_choices.clear();
        self.quality_draft = None;
        self.room_draft = None;
        self.stream = Stream::Starting;
        // O corpo volta ao normal: a revisão não fica aberta durante a transmissão.
        self.review_open = false;
        // A vaga conferida acima vale para este início; a da próxima vem de nova consulta.
        self.forget_vps_check();
        let (listed, announce) = (self.config.list_me, self.config.announce);
        let options = Options {
            server: server.clone(),
            video: self.video_settings(),
            source,
            expected_source: self.selected_source().cloned(),
            max_bitrate_kbps: self.config.max_bitrate_kbps,
            room_limit_kbps: self.config.room_limit_kbps,
            audio: self.selection.clone(),
        };
        let task = if self.vps_mode { "start-vps" } else { "start" };
        let started = self.mailbox.spawn(task, move |mailbox| {
            // Renova a sessão antes de preparar a captura.
            let result = account.access_token(&server).map(str::to_owned).and_then(|token| {
                if let Some(password) = vps_password {
                    Session::start_vps(options, || keep::whip::VpsRoom::create(&token, &password))
                } else {
                    Session::start(options, || {
                        server.create_room(&token, &guild_id, listed, announce)
                    })
                }
                .map(Box::new)
            });
            mailbox.post(Event::Started(result, Box::new(account)));
        });
        if !started {
            self.stream = Stream::Idle;
            self.fail_stream(TASK_FAILED.into());
        }
    }

    fn announce_vps(&mut self) {
        if !self.config.announce {
            return;
        }
        let Stream::Live(session) = &self.stream else { return };
        let Some(room) = session.vps_room.clone() else { return };
        let (Some(mut account), Ok(server)) = (self.account.clone(), self.server()) else { return };
        let link = session.link.clone();
        if !self.mailbox.spawn("vps-announce", move |mailbox| {
            let result = account
                .access_token(&server)
                .map(str::to_owned)
                .and_then(|token| server.announce_vps(&token, &room));
            mailbox.post(Event::VpsAnnounced(link, result, Box::new(account)));
        }) {
            self.fail("A live está no ar. Não foi possível avisar no Discord.".into());
        }
    }

    fn stop_stream(&mut self) {
        self.begin_stop(None);
    }

    fn begin_stop(&mut self, failure: Option<String>) {
        // Uma troca que falhou há instantes ainda precisa ser desfeita na tela.
        if let Stream::Live(session) = &self.stream {
            session.freeze_switches();
        }
        self.sync_choice();
        if let Stream::Live(session) = std::mem::replace(&mut self.stream, Stream::Idle) {
            let report = if let Some(reason) = failure {
                self.announced_live = false;
                self.fail_stream(reason);
                None
            } else {
                Some(session.request_stop())
            };
            self.stream = Stream::Stopping(report);
            // Encerrar espera a sala ser avisada; fora da thread da janela.
            let started = self.mailbox.spawn("stop", move |mailbox| {
                drop(session);
                mailbox.post(Event::Stopped);
            });
            // Sem a tarefa, a transmissão já foi encerrada aqui mesmo, ao ser descartada.
            if !started {
                self.stopped();
            }
        }
    }

    /// A transmissão terminou de encerrar.
    fn stopped(&mut self) {
        self.source_choices.clear();
        self.quality_draft = None;
        self.room_draft = None;
        let previous = std::mem::replace(&mut self.stream, Stream::Idle);
        // A janela escolhida pode ter sido fechada durante a transmissão.
        self.refresh_sources();
        if let Stream::Stopping(report) = previous {
            // Não repita um aviso já dispensado nem anuncie sucesso depois de uma queda.
            let Some(report) = report else { return };
            if let Some(reason) = report.failure() {
                self.announced_live = false;
                self.fail_stream(reason);
                return;
            }
        }
        // Só de uma transmissão que entrou no ar; e depois de a captura terminar, para
        // quem assistia não ouvir.
        if std::mem::take(&mut self.announced_live) {
            self.play(Sound::Closed);
        }
        // Se parou sozinha, o motivo já foi avisado; e uma queda não é "encerrada com
        // sucesso".
        if self.error.is_none() {
            self.last_stream_ended = Some(Instant::now());
            self.notify_stream("Transmissão encerrada.");
        }
    }

    /// Aplica o tamanho da interface e mantém a janela dentro da tela e do tamanho mínimo.
    ///
    /// O tamanho escolhido soma-se à escala do Windows. Como o egui mede a janela em pontos,
    /// aumentar a interface faz a janela caber menos pontos: sem este ajuste, ela ficaria
    /// menor que o mínimo e o conteúdo seria cortado.
    fn sync_scale(&mut self, context: &egui::Context, minimized: bool) {
        let zoom = self.config.ui_scale as f32 / 100.0;
        if (context.zoom_factor() - zoom).abs() > 0.001 {
            context.set_zoom_factor(zoom);
            self.fit_window = Some(FIT_FRAMES);
        }
        let Some(left) = self.fit_window else {
            return;
        };
        if minimized {
            return;
        }
        // O tamanho da janela em pontos só reflete o novo zoom alguns quadros depois.
        if left > FIT_FRAMES - FIT_WAIT {
            self.fit_window = Some(left - 1);
            context.request_repaint();
            return;
        }
        let (inner, monitor, maximized) = context.input(|i| {
            let viewport = i.viewport();
            (viewport.inner_rect, viewport.monitor_size, viewport.maximized == Some(true))
        });
        let (Some(inner), Some(monitor)) = (inner, monitor) else {
            // Desiste depois de algumas tentativas, em vez de redesenhar para sempre.
            self.fit_window = left.checked_sub(1).filter(|left| *left > 0);
            context.request_repaint();
            return;
        };
        let margin = SCREEN_MARGIN / context.pixels_per_point();
        let (min, size) = fit_to_screen(inner.size(), monitor, margin);
        context.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min));
        // Maximizada ou encaixada, a janela já ocupa o que o Windows lhe deu: pedir outro
        // tamanho a tiraria desse estado.
        if !maximized && (size - inner.size()).abs().max_elem() > 1.0 {
            context.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        self.fit_window = None;
    }

    /// Lembra o tamanho da janela para a próxima abertura e, ao abrir, o reduz se ele não
    /// couber na tela de agora.
    fn sync_window_size(&mut self, context: &egui::Context) {
        let (inner, monitor, normal) = context.input(|i| {
            let viewport = i.viewport();
            let normal = viewport.minimized != Some(true)
                && viewport.maximized != Some(true)
                && viewport.fullscreen != Some(true);
            (viewport.inner_rect, viewport.monitor_size, normal)
        });
        let zoom = context.zoom_factor();
        let current =
            inner.filter(|_| normal && !self.hidden).map(|rect| logical_size(rect.size(), zoom));
        if !self.size_checked
            && let (Some(size), Some(monitor)) = (current, monitor)
        {
            self.size_checked = true;
            let fitted = fit_window(size, Some(monitor * zoom));
            if fitted != size {
                // O comando é em pontos, que já contam o tamanho da interface.
                let points = egui::vec2(fitted[0] as f32, fitted[1] as f32) / zoom;
                context.send_viewport_cmd(egui::ViewportCommand::InnerSize(points));
            }
        }
        if let Some(size) = window_size_to_keep(&mut self.size_seen, current, Instant::now()) {
            self.config.window_size = Some(size);
        }
    }

    /// Como o Keep está agora, em uma palavra.
    pub(super) fn status(&self) -> (Mood, &'static str) {
        #[cfg(debug_assertions)]
        if self.preview_live {
            return (Mood::Live, "NO AR");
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
                    (Mood::Warn, "ATENÇÃO")
                } else if matches!(status.phase, Phase::Connecting) {
                    (Mood::Prep, "CONECTANDO")
                } else {
                    (Mood::Live, "NO AR")
                }
            }
            Stream::Starting | Stream::Stopping(_) => (Mood::Prep, "PREPARANDO"),
            Stream::Idle => {
                if self.login.is_some() {
                    (Mood::Prep, "CONECTANDO")
                } else if self.error.is_some()
                    || self.selected_window_warning().is_some()
                    || self.missing_source().is_some()
                {
                    (Mood::Warn, "VERIFIQUE")
                } else if self.release.is_some() && !self.update_deferred {
                    (Mood::Update, "NOVA VERSÃO")
                } else if self
                    .last_stream_ended
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(8))
                {
                    (Mood::Ended, "ENCERRADA")
                } else if self.account.is_some() && self.live_list.is_confirmed_empty() {
                    (Mood::Empty, "SEM LIVES")
                } else {
                    (Mood::Idle, "EM ESPERA")
                }
            }
        }
    }

    fn receive(&mut self, context: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                // Uma consulta de outro servidor, conta ou sessão não decide nada.
                Event::VpsAvailability(generation, _)
                    if generation != self.vps_check_generation => {}
                Event::VpsAvailability(_, available) => {
                    self.vps_check_pending = false;
                    if self.vps_selected() && matches!(self.stream, Stream::Idle) {
                        self.vps_availability = available;
                    }
                }
                Event::VpsAnnounced(link, result, account) => {
                    if let Some(current) = &mut self.account {
                        current.adopt(*account);
                    }
                    if result.is_err()
                        && matches!(&self.stream, Stream::Live(session) if session.link == link)
                    {
                        self.fail("A live está no ar. Não foi possível avisar no Discord.".into());
                    }
                }
                Event::PerAppSupport(supported) => self.per_app = supported,
                Event::Apps(apps, tree) => {
                    self.apps = apps;
                    self.app_tree = tree;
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
                    // Só quem ainda espera a resposta a recebe: uma foto largada não volta.
                    if !matches!(self.photos.get(&url), Some(Photo::Loading)) {
                        continue;
                    }
                    let state = image.map_or_else(
                        || Photo::RetryAt(Instant::now() + PHOTO_RETRY),
                        |image| {
                            Photo::Ready(context.load_texture(
                                &url,
                                image,
                                egui::TextureOptions::LINEAR,
                            ))
                        },
                    );
                    self.photos.insert(url, state);
                }
                Event::Usage(request, result, account) => {
                    if !self
                        .usage_request
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &request))
                    {
                        continue;
                    }
                    // Para o dono, o pedido só termina quando o relatório chegar.
                    if !matches!(&result, Ok(usage) if usage.owner) {
                        self.usage_request = None;
                    }
                    if let Some(current) = &mut self.account
                        && current.same_session(&account)
                    {
                        current.adopt(*account);
                        if matches!(&result, Ok(usage) if !usage.owner) {
                            self.report = None;
                        }
                        let result = result.map_err(|error| capitalize(&format!("{error:#}")));
                        self.keep_usage(result);
                    }
                }
                Event::Report(request, result, account) => {
                    if !self
                        .usage_request
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &request))
                    {
                        continue;
                    }
                    self.usage_request = None;
                    if let Some(current) = &mut self.account
                        && current.same_session(&account)
                    {
                        current.adopt(*account);
                        self.report =
                            Some(result.map_err(|error| capitalize(&format!("{error:#}"))));
                    }
                }
                Event::Guilds(request, result, account) => {
                    self.receive_guilds(request, result, *account);
                }
                Event::GuildRequested(request, guild_id, result, account) => {
                    self.receive_guild_request(request, guild_id, result, *account);
                }
                Event::GuildAdmin(request, result, account) => {
                    self.receive_guild_admin(request, result, *account);
                }
                Event::OwnerGuilds(request, result, account) => {
                    self.receive_owner_guilds(request, result, *account);
                }
                Event::Decided(request, result, account) => {
                    self.receive_decision(request, result, *account);
                }
                Event::Login(attempt, result) => {
                    let save = self.system.save_account;
                    match finish_login(&mut self.login, &attempt, result, save) {
                        Some(Ok(account)) => {
                            self.relogin_notice = false;
                            self.cancel_exclusion();
                            self.review_open = false;
                            self.review_jump = None;
                            self.forget_vps_check();
                            self.forget_usage();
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
                        // A janela está fechando: a sala que acabou de abrir é encerrada.
                        Ok(session) if self.closing.is_some() => {
                            // As trocas contadas são desta sessão, que não teve nenhuma.
                            self.rejected_seen = 0;
                            self.stream = Stream::Live(session);
                            self.stop_stream();
                            // Avisar a sala tem o seu próprio prazo.
                            self.closing = Some(Instant::now());
                        }
                        Ok(session) => {
                            context.copy_text(session.link.clone());
                            self.link_copied = true;
                            // O que foi escolhido enquanto a transmissão era preparada.
                            if let Some((source, _)) = self.source_choices.last() {
                                session.set_verified_source(source.clone());
                            }
                            self.rejected_seen = 0;
                            let vps = session.vps_room.is_some();
                            self.stream = Stream::Live(session);
                            self.announced_live = false;
                            self.audience_growth = 0;
                            if vps {
                                // O aviso sai quando ela conecta: um "conectando" ficaria na
                                // tela com a live já no ar.
                                self.vps_room_password.clear();
                            } else {
                                self.notify_stream("Transmissão iniciada. O link foi copiado.");
                            }
                        }
                        Err(error) => {
                            log::error!("a transmissão não iniciou: {error:#}");
                            self.stream = Stream::Idle;
                            // A última escolha feita durante a preparação vale: sem sessão,
                            // ninguém mais a confirmaria.
                            self.keep_pending_choice();
                            // A janela escolhida durante a preparação pode ter sido fechada.
                            self.refresh_sources();
                            // Antes de sair da conta, que pode interromper o resto.
                            self.play(Sound::Failed);
                            if error.downcast_ref::<Unauthorized>().is_some() && !self.log_out() {
                                continue;
                            }
                            // Quem está fechando não precisa saber que não iniciou.
                            if self.closing.is_none() {
                                self.report_stream_failure(capitalize(&describe(&error)));
                            }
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
                            self.update_status = check_failed_text(&error);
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
                        Ok(()) => {
                            self.closing.get_or_insert_with(Instant::now);
                        }
                        Err(error) => self.update_failed(&error),
                    }
                }
            }
        }
        let phase = match &self.stream {
            Stream::Live(session) => Some(session.phase()),
            _ => None,
        };
        let opened =
            matches!(phase, Some(Phase::Live | Phase::Reconnecting)) && !self.announced_live;
        match phase {
            Some(Phase::Ended(reason)) => self.begin_stop(Some(reason)),
            // Só se reconecta quem já esteve no ar.
            Some(Phase::Live | Phase::Reconnecting) if opened => {
                self.announced_live = true;
                self.play(Sound::Opened);
                if matches!(&self.stream, Stream::Live(session) if session.vps_room.is_some()) {
                    self.notify_stream("Transmissão pela VPS iniciada. O link foi copiado.");
                }
                self.announce_vps();
            }
            _ => {}
        }
        self.sync_choice();
        self.settle_guild();
        self.close_guild_admin_if_away();
        self.leave_owner_area_if_away();
        // Aqui, e não no desenho: a pessoa está no navegador, talvez com o Keep escondido.
        self.step_adding(Instant::now());
        self.step_guilds(Instant::now());
        self.check_vps_availability(context);
        self.sync_presence();
        self.sync_tray();
        self.sync_audience(opened, Instant::now());
        self.sync_lives(self.away);
        if matches!(self.stream, Stream::Idle)
            && self.login.is_none()
            // Quem pediu para fechar não quer a versão nova abrindo agora.
            && self.closing.is_none()
            && !context.input(|i| i.viewport().close_requested())
            && let Some(prepared) = self.update_ready.take()
        {
            self.restart_into(prepared);
        }
    }

    /// O status do Discord existe só com a transmissão no ar e a opção ligada.
    fn sync_presence(&mut self) {
        let activity = match &self.stream {
            Stream::Live(session) if self.config.discord_status => {
                let status = session.status();
                matches!(status.phase, Phase::Live | Phase::Reconnecting).then(|| Activity {
                    // A sala da VPS não informa quem assiste: sem número, nunca "ninguém".
                    viewers: session.vps_room.is_none().then_some(status.viewers.len()),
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
            self.presence = self.server().ok().map(self.system.start_presence);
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

    /// Como gravar as configurações nesta sessão.
    fn save_config(&self) -> fn(&Config) -> Result<()> {
        if self.settings_unread { |_| Ok(()) } else { self.system.save_config }
    }

    /// Leva mudanças da tela para o disco e para a transmissão em andamento.
    fn persist(&mut self, flush: bool) {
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
        // O som já acompanha o controle (acima); só a gravação espera a mão soltar.
        let to_save = if flush {
            Some(self.config.clone())
        } else {
            // Fora de vista o "soltou" pode nunca chegar: um botão preso não segura a gravação.
            let pointer_down = !self.away && self.mailbox.context.input(|i| i.pointer.any_down());
            config_to_write(
                &self.config,
                &self.saved,
                &mut self.volume_seen,
                &mut self.microphone_volume_seen,
                &mut self.limit_seen,
                pointer_down,
                Instant::now(),
            )
        };
        if to_save.as_ref() != Some(&self.config) {
            self.mailbox.context.request_repaint_after(VOLUME_SETTLE);
        }
        let Some(to_save) = to_save else {
            return;
        };
        let already_failing = self.save_failed.is_some();
        let save = self.save_config();
        let result =
            save_changes(&to_save, &mut self.saved, &mut self.save_failed, Instant::now(), save);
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

    /// Segura o pedido de fechar enquanto fechar deixaria algo pela metade.
    fn hold_close(&mut self, context: &egui::Context) {
        let requested = context.input(|i| i.viewport().close_requested());
        // Fechar no meio da troca deixaria a recuperação sem ninguém para fazê-la.
        if self.restarting {
            if requested {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            return;
        }
        if requested && self.closing.is_none() {
            if self.config.minimize_to_tray && self.hide_to_tray(context) {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }
            self.closing = Some(Instant::now());
        }
        // Iniciando ou parando, a sala ainda não sabe que o Keep vai embora.
        let busy = matches!(self.stream, Stream::Starting | Stream::Stopping(_));
        let Some(since) = self.closing else {
            return;
        };
        // Passado o limite, fecha assim mesmo: a janela nunca fica presa.
        if busy && since.elapsed() < CLOSE_LIMIT {
            if requested {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        } else if !requested {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for KeepApp {
    fn logic(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let (minimized, focused) = context.input(|i| {
            let viewport = i.viewport();
            (viewport.minimized == Some(true), viewport.focused != Some(false))
        });
        let away = minimized || self.hidden;
        self.attentive = focused && !away;
        self.sync_scale(context, minimized);
        self.sync_window_size(context);
        // Só quando o foco muda: a barra de título e a borda acompanham a janela em uso.
        if let Some(handle) = self.frame_handle
            && self.frame_focus != Some(focused)
        {
            frame::apply(handle);
            self.frame_focus = Some(focused);
        }
        self.away = away;
        // Quem saiu da janela desistiu de escolher o atalho.
        self.capturing &= focused && !away;
        self.apps_wanted.store(
            !away && self.account.is_some() && self.screen == Screen::Stream,
            Ordering::Relaxed,
        );
        self.receive(context);
        if self.hidden && !self.tray_available() && self.closing.is_none() && !self.restarting {
            self.show_window(context);
        }
        // Também aqui: com a janela escondida `ui` não roda, e uma gravação que falhou
        // precisa ser tentada de novo.
        self.persist(false);
        self.hold_close(context);
        self.sync_taskbar_badge();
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
        self.persist(false);
    }

    /// Fechar a janela encerra a transmissão e espera a sala ser avisada.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Última tentativa, sem esperar o intervalo e sem gravar uma troca que falhou.
        if let Stream::Live(session) = &self.stream {
            session.freeze_switches();
        }
        self.sync_choice();
        self.save_failed = None;
        // Quem redimensiona e fecha em seguida não espera o tamanho assentar.
        if let Some((size, _)) = self.size_seen {
            self.config.window_size = Some(size);
        }
        self.persist(true);
        (self.system.finish_account)();
        // Antes de encerrar a transmissão, que demora: quem reabrir logo não é barrado.
        self.instance = None;
        self.cancel_login();
        self.cancel_usage();
        self.forget_guilds();
        self.cancel_exclusion();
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

/// Quanto tempo um controle deslizante fica parado antes de ser gravado, se a mão não o
/// está segurando.
const VOLUME_SETTLE: Duration = Duration::from_millis(300);

/// Se a gravação deste valor deve esperar: ele mudou e ainda está sendo ajustado, com o
/// ponteiro apertado ou há menos de `VOLUME_SETTLE` da última mudança.
fn still_adjusting(
    value: u32,
    saved: u32,
    seen: &mut (u32, Instant),
    pointer_down: bool,
    now: Instant,
) -> bool {
    if value != seen.0 {
        *seen = (value, now);
    }
    value != saved && (pointer_down || now.saturating_duration_since(seen.1) < VOLUME_SETTLE)
}

/// O que gravar neste redesenho; `None` quando é melhor esperar. Com o ponteiro apertado
/// nada é gravado, porque cada gravação vai até o disco e um arraste muda a cada quadro.
/// Solto, só os controles deslizantes ainda esperam assentar.
fn config_to_write(
    config: &Config,
    saved: &Config,
    volume_seen: &mut (u32, Instant),
    microphone_volume_seen: &mut (u32, Instant),
    limit_seen: &mut (u32, Instant),
    pointer_down: bool,
    now: Instant,
) -> Option<Config> {
    let volume =
        still_adjusting(config.audio.volume, saved.audio.volume, volume_seen, pointer_down, now);
    let microphone_volume = still_adjusting(
        config.audio.microphone_volume,
        saved.audio.microphone_volume,
        microphone_volume_seen,
        pointer_down,
        now,
    );
    let (limit, saved_limit) = (config.max_bitrate_kbps, saved.max_bitrate_kbps);
    let limit = still_adjusting(limit, saved_limit, limit_seen, pointer_down, now);
    if pointer_down && config != saved {
        return None;
    }
    let mut copy = config.clone();
    if volume {
        copy.audio.volume = saved.audio.volume;
    }
    if microphone_volume {
        copy.audio.microphone_volume = saved.audio.microphone_volume;
    }
    if limit {
        copy.max_bitrate_kbps = saved_limit;
    }
    ((!volume && !microphone_volume && !limit) || copy != *saved).then_some(copy)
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

/// Quadros de espera depois de mudar o zoom, até o egui informar o tamanho certo da janela.
const FIT_WAIT: u8 = 3;
/// Quadros em que a janela tenta se ajustar, contando a espera, antes de desistir.
const FIT_FRAMES: u8 = 30;

/// O que a barra de título, as bordas e a barra de tarefas tomam da tela.
const SCREEN_MARGIN: egui::Vec2 = egui::vec2(16.0, 90.0);

/// O tamanho mínimo e o tamanho da janela, em pontos, para a tela e o tamanho de interface
/// de agora: nunca menor que o mínimo, nunca maior que a tela, e o mínimo cede à tela.
fn fit_to_screen(
    current: egui::Vec2,
    monitor: egui::Vec2,
    margin: egui::Vec2,
) -> (egui::Vec2, egui::Vec2) {
    let room = (monitor - margin).max(egui::vec2(320.0, 320.0));
    let [width, height] = config::MIN_WINDOW.map(|side| side as f32);
    let min = egui::vec2(width, height).min(room);
    (min, current.max(min).min(room))
}

/// O tamanho a lembrar: o que está há `WINDOW_SETTLE` sem mudar. `current` é `None` com a
/// janela maximizada, minimizada ou escondida, que nunca são lembradas; o último tamanho
/// normal continua em `seen`.
pub(super) fn window_size_to_keep(
    seen: &mut Option<([u32; 2], Instant)>,
    current: Option<[u32; 2]>,
    now: Instant,
) -> Option<[u32; 2]> {
    let current = current?;
    match *seen {
        Some((size, since)) if size == current => {
            (now.saturating_duration_since(since) >= WINDOW_SETTLE).then_some(size)
        }
        _ => {
            *seen = Some((current, now));
            None
        }
    }
}

/// O tamanho da janela em pixels lógicos do Windows: os pontos do egui já divididos pelo
/// tamanho da interface voltam a ser multiplicados.
pub(super) fn logical_size(inner: egui::Vec2, zoom: f32) -> [u32; 2] {
    let size = inner * zoom;
    [size.x.round() as u32, size.y.round() as u32]
}

/// O tamanho, reduzido ao que cabe na tela quando ela é conhecida.
pub(super) fn fit_window(size: [u32; 2], monitor: Option<egui::Vec2>) -> [u32; 2] {
    match monitor {
        Some(monitor) => [size[0].min(monitor.x as u32), size[1].min(monitor.y as u32)],
        None => size,
    }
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

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod window_tests;
