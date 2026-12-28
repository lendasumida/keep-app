//! Testes da janela.

use std::io::Read;

use super::stream::logo_scale;
use super::updates::{CHECK_FAILED, check_failed_text};
use super::{
    HOTKEY_RETRY, KeepApp, SAVE_RETRY, StartWarning, Stream, SupportProbe, TASK_FAILED,
    VOLUME_SETTLE, config_to_write, finish_login, fit_window, hotkey_needs_request, idle_source,
    logical_size, merge_windows, missing_text, newly_shown, save_changes, screen_notice,
    start_warning,
    test_support::{app_with_recorded_tasks, app_without_tasks, open_windows, started, window},
    window_label, window_size_to_keep,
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
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

#[test]
fn calls_to_the_same_server_reuse_the_connection() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::atomic::{AtomicUsize, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut app = app_without_tasks();
    app.config.server_url = format!("http://{}", listener.local_addr().unwrap());
    let connections = Arc::new(AtomicUsize::new(0));
    let accepted = connections.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            accepted.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut requests = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while requests.read_line(&mut line).is_ok_and(|read| read > 0) {
                    // A linha vazia encerra um pedido sem corpo.
                    if line == "\r\n" {
                        let body = r#"{"clientId":"1","redirectUri":"x"}"#;
                        let length = body.len();
                        let answer =
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}");
                        if stream.write_all(answer.as_bytes()).is_err() {
                            return;
                        }
                    }
                    line.clear();
                }
            });
        }
    });
    for _ in 0..2 {
        app.server().unwrap().oauth_settings().unwrap();
    }
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

#[test]
fn a_new_server_address_is_used_at_once_and_a_bad_one_is_not_kept() {
    let mut app = app_without_tasks();
    app.config.server_url = "https://um.invalid".into();
    assert_eq!(app.server().unwrap().url(), "https://um.invalid");
    app.config.server_url = "http://fora.invalid".into();
    assert!(app.server().is_err());
    assert!(app.server().is_err());
    app.config.server_url = "https://dois.invalid".into();
    assert_eq!(app.server().unwrap().url(), "https://dois.invalid");
}

/// Um app de teste no lugar do Keep aberto, com um nome só deste teste.
fn app_as_only_instance(label: &str) -> (KeepApp, String) {
    let name = format!(r"Local\keep-teste-ui-{label}-{}", std::process::id());
    let limit = Duration::from_millis(200);
    let Launch::Proceed(instance) = instance::launch(&name, "1.0.0", false, limit) else {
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
    let context = app.mailbox.context.clone();
    let second = std::thread::spawn(move || instance::launch(&name, "1.0.0", false, limit));
    let event = app.events.recv_timeout(limit).expect("a mensagem não chegou à janela");
    assert!(matches!(event, super::Event::Show));
    app.mailbox.post(event);
    assert!(!second.is_finished(), "confirmou antes de a janela atender");
    let mut output = context.run_ui(Default::default(), |ui| app.receive(ui.ctx()));
    output.textures_delta.clear();
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(commands.iter().any(|command| matches!(command, egui::ViewportCommand::Visible(true))));
    assert!(
        commands.iter().any(|command| matches!(command, egui::ViewportCommand::Minimized(false)))
    );
    assert!(commands.iter().any(|command| matches!(command, egui::ViewportCommand::Focus)));
    assert!(matches!(second.join().unwrap(), Launch::Shown));
}

#[test]
fn a_photo_whose_task_could_not_start_can_be_requested_again() {
    use std::sync::atomic::Ordering;

    static STARTED: AtomicBool = AtomicBool::new(false);
    let mut app = app_without_tasks();
    let url = "https://keep.invalid/foto.png";
    let now = Instant::now();
    app.fetch_photo(url, now);
    app.mailbox.start = |name, _| {
        assert_eq!(name, "photo");
        STARTED.store(true, Ordering::Relaxed);
        Ok(())
    };
    app.fetch_photo(url, now);
    assert!(!STARTED.load(Ordering::Relaxed));
    app.fetch_photo(url, now + super::PHOTO_RETRY);
    assert!(STARTED.load(Ordering::Relaxed));

    app.mailbox.post(super::Event::Photo(url.into(), None));
    let context = app.mailbox.context.clone();
    app.receive(&context);
    STARTED.store(false, Ordering::Relaxed);
    app.fetch_photo(url, Instant::now());
    assert!(!STARTED.load(Ordering::Relaxed));
    app.fetch_photo(url, Instant::now() + super::PHOTO_RETRY);
    assert!(STARTED.load(Ordering::Relaxed));
}

#[test]
fn closing_lets_another_one_open() {
    let (mut app, name) = app_as_only_instance("sair");
    // `on_exit` grava as configurações; sem mudança, nada vai ao disco.
    app.saved = app.config.clone();
    eframe::App::on_exit(&mut app, None);
    let again = instance::launch(&name, "1.0.0", false, Duration::from_millis(200));
    assert!(matches!(again, Launch::Proceed(_)));
}

#[test]
fn a_login_that_cannot_start_stops_waiting() {
    let mut app = app_without_tasks();
    app.log_in();
    assert!(app.login.is_none());
    assert_eq!(app.error.as_deref(), Some(TASK_FAILED));
}

#[test]
fn stream_video_uses_automatic_stretch_with_new_and_legacy_settings() {
    use keep::config::{MonitorCapture, Resolution};

    let mut app = app_without_tasks();
    assert!(app.video_settings().stretch);
    let settings = "resolution = 'source'\nfps = 30\ncapture_method = 'compatibility'";
    for field in ["stretch = false", "stretch = true", ""] {
        app.config = toml::from_str(&format!("{field}\n{settings}")).unwrap();
        let video = app.video_settings();
        assert!(video.stretch, "{field}");
        assert_eq!((video.resolution, video.fps), (Resolution::P1440, 30));
        assert_eq!(video.monitor_capture, MonitorCapture::Compatibility);
        assert!(!video.force_software);
    }
}

#[test]
fn a_stream_that_cannot_start_goes_back_to_idle() {
    let mut app = app_without_tasks();
    app.account = Some(Account::preview());
    app.source = Some(SourceId::Monitor(1));
    app.config.guild_id = Some("1".to_owned());
    app.start_stream();
    assert!(matches!(app.stream, Stream::Idle));
    assert_eq!(app.error.as_deref(), Some(TASK_FAILED));
}

#[test]
fn a_stream_that_cannot_start_the_stop_task_still_goes_back_to_idle() {
    let mut app = app_without_tasks();
    app.stream = Stream::Live(Box::new(keep::session::Session::inert(
        SourceId::Monitor(1),
        keep::session::Phase::Live,
    )));
    app.stop_stream();
    assert!(matches!(app.stream, Stream::Idle));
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
fn the_check_failure_text_explains_the_github_limit() {
    let limited = |wait| anyhow::Error::new(keep::update::RateLimited { wait });
    let secs = |s| Some(Duration::from_secs(s));
    for (case, wait, expected) in [
        ("549 s", secs(549), "O GitHub limitou as consultas. Tente de novo em 10 min."),
        ("90 s", secs(90), "O GitHub limitou as consultas. Tente de novo em 2 min."),
        ("0 s", secs(0), "O GitHub limitou as consultas. Tente de novo em 1 min."),
        ("sem espera", None, "O GitHub limitou as consultas. Tente de novo mais tarde."),
    ] {
        assert_eq!(check_failed_text(&limited(wait)), expected, "caso {case}");
    }
    assert_eq!(
        check_failed_text(&anyhow::anyhow!("qualquer")),
        CHECK_FAILED,
        "erro que não é limitação"
    );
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
        monitor_device: None,
        owner: None,
    };
    let monitors = [source(SourceId::Monitor(1), "Monitor 1", "")];
    let first = Some(SourceId::Monitor(1));
    let window = |id, title: &str| source(SourceId::Window(id), title, "jogo.exe");
    let saved =
        |title: &str| SavedSource::Window { app: "jogo.exe".to_owned(), title: title.to_owned() };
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
    let second_monitor = SavedSource::Monitor { index: 1, device: Some("painel-b".to_owned()) };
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
    let source = |id, app: &str| Source {
        id,
        title: "Outra".to_owned(),
        app: app.to_owned(),
        monitor_device: None,
        owner: None,
    };
    let monitors = [source(SourceId::Monitor(1), "")];
    // O monitor que sobrou não vale pelo segundo, que sumiu.
    let second = SavedSource::Monitor { index: 1, device: Some("painel-b".to_owned()) };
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
        monitor_device: None,
        owner: None,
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
    // O Windows simulado fecha uma janela que ainda está na lista mostrada.
    app.windows = vec![Source {
        id: SourceId::Window(2),
        title: "Jogo".to_owned(),
        app: "jogo.exe".to_owned(),
        monitor_device: None,
        owner: None,
    }];
    app.source = Some(SourceId::Window(2));
    open_windows(app.windows.clone());
    assert!(!app.needs_refresh());
    open_windows(Vec::new());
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
        monitor_device: None,
        owner: None,
    };
    let mut app = app_without_tasks();
    app.config.source =
        Some(SavedSource::Window { app: "navegador.exe".to_owned(), title: "Vídeo".to_owned() });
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
fn a_window_whose_title_changes_still_starts_from_the_button() {
    let mut app = app_without_tasks();
    app.windows = vec![window(2, "Jogo")];
    app.source = Some(SourceId::Window(2));
    app.config.source = None;
    app.shown_source = app.selected_source().cloned();
    // O título muda sozinho (FPS, aba) entre a lista mostrada e o clique.
    open_windows(vec![window(2, "Jogo - 60 FPS")]);
    assert_eq!(app.check_start_source(true), Ok(()));
    assert_eq!(app.source, Some(SourceId::Window(2)));
    open_windows(vec![window(2, "Jogo - 61 FPS")]);
    assert_eq!(app.check_start_source(false), Ok(()));
    assert_eq!(app.source, Some(SourceId::Window(2)));
}

#[test]
fn a_saved_window_whose_title_changes_still_starts_from_the_button() {
    let mut app = app_without_tasks();
    app.windows = vec![window(2, "Jogo")];
    app.source = Some(SourceId::Window(2));
    app.remember_source();
    assert!(app.config.source.is_some());
    app.shown_source = app.selected_source().cloned();
    open_windows(vec![window(2, "Jogo - 60 FPS")]);
    assert_eq!(app.check_start_source(false), Ok(()));
    assert_eq!(app.source, Some(SourceId::Window(2)));
    // O atalho, com a fonte salva, também segue na mesma janela.
    open_windows(vec![window(2, "Jogo - 61 FPS")]);
    assert_eq!(app.check_start_source(true), Ok(()));
    assert_eq!(app.source, Some(SourceId::Window(2)));
}

#[test]
fn a_window_closed_and_reopened_with_the_same_title_is_not_the_chosen_one() {
    let mut app = app_without_tasks();
    app.windows = vec![window(2, "Jogo")];
    app.source = Some(SourceId::Window(2));
    app.config.source = None;
    app.shown_source = app.selected_source().cloned();
    // Outro id com o mesmo título.
    open_windows(vec![window(3, "Jogo")]);
    assert!(app.check_start_source(true).is_err());
    assert_ne!(app.source, Some(SourceId::Window(3)));
    // O mesmo id, reaproveitado por outro processo.
    let mut app = app_without_tasks();
    app.windows = vec![window(2, "Jogo")];
    app.source = Some(SourceId::Window(2));
    app.config.source = None;
    app.shown_source = app.selected_source().cloned();
    open_windows(vec![Source { owner: Some((7, 7)), ..window(2, "Jogo") }]);
    assert!(app.check_start_source(true).is_err());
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
    let window =
        |title: &str| SavedSource::Window { app: "jogo.exe".to_owned(), title: title.to_owned() };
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
        missing_text(&SavedSource::Monitor { index: 1, device: Some("painel-b".to_owned()) }),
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
        monitor_device: None,
        owner: None,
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
    assert!(!hotkey_needs_request(accepted, Some(keys), Some(start), start + HOTKEY_RETRY * 10));
    assert!(hotkey_needs_request(refused, Some(other), Some(start), start), "outra tecla");
    assert!(!hotkey_needs_request(Some((None, true)), None, None, start), "desligado");
    assert!(hotkey_needs_request(refused, None, Some(start), start), "desligado agora");
    assert!(hotkey_needs_request(refused, None, Some(start), start), "logout agora");
    assert!(hotkey_needs_request(Some((None, true)), Some(keys), None, start), "ligado de novo");
}

#[test]
fn undoing_a_change_that_could_not_be_saved_settles_it() {
    let start = Instant::now();
    let mut saved = Config::default();
    let mut failed_at = Some(start);
    let nothing_to_write = |_: &Config| -> anyhow::Result<()> { panic!("não há o que gravar") };
    let config = Config::default();
    let done = save_changes(&config, &mut saved, &mut failed_at, start, nothing_to_write);
    assert!(done.unwrap().is_ok());
    assert_eq!(failed_at, None);
}

#[test]
fn only_the_login_still_waited_for_saves_the_session() {
    let first = Arc::new(AtomicBool::new(false));
    let second = Arc::new(AtomicBool::new(false));
    let must_not_save = |_: &mut u8| -> anyhow::Result<()> { panic!("gravou a sessão") };

    // Cancelado enquanto o código era trocado.
    let mut current = None;
    assert!(finish_login(&mut current, &first, Ok(1u8), must_not_save).is_none());
    // Cancelado e tentado de novo: a resposta antiga não encerra a tentativa nova.
    let mut current = Some(second.clone());
    assert!(finish_login(&mut current, &first, Ok(1u8), must_not_save).is_none());
    assert!(current.is_some());

    let mut saved = None;
    let done = finish_login(&mut current, &second, Ok(2u8), |account| {
        *account += 1;
        saved = Some(*account);
        Ok(())
    });
    assert_eq!((done.unwrap().unwrap(), saved, current.is_none()), (3, Some(3), true));

    // Falha ao gravar é um erro do login, não uma conta pela metade.
    let mut current = Some(first.clone());
    let done = finish_login(&mut current, &first, Ok(3u8), |_| anyhow::bail!("disco"));
    assert!(done.unwrap().is_err());
}

#[test]
fn the_screen_goes_back_to_what_is_on_air_after_a_failed_switch() {
    use keep::session::{Phase, Session};

    let (old, new) = (SourceId::Monitor(1), SourceId::Window(2));
    let mut app = app_without_tasks();
    let tray = super::test_support::add_tray(&mut app);
    app.attentive = false;
    app.stream = Stream::Live(Box::new(Session::inert(old, Phase::Live)));
    app.source = Some(new);
    app.sync_choice();
    assert_eq!(app.source, Some(new), "sem falha, nada muda");

    let Stream::Live(session) = &app.stream else { unreachable!() };
    session.set_source(new);
    session.finish_inert_switch(false);
    app.sync_choice();
    assert_eq!(app.source, Some(old));
    assert_eq!(tray.borrow().notices.len(), 1);

    // Cada falha vale uma vez: uma escolha nova não é desfeita pela anterior.
    app.source = Some(new);
    app.sync_choice();
    assert_eq!(app.source, Some(new));
    assert_eq!(tray.borrow().notices.len(), 1);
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

/// Usam os controles de verdade em quadros sem janela e conferem o efeito.
mod controls {
    use std::{
        cell::{Cell, RefCell},
        sync::{Arc, atomic::AtomicBool, mpsc},
        time::{Duration, Instant},
    };

    use eframe::egui::{
        self, Key, Modifiers, RawInput, ViewportCommand, ViewportEvent, ViewportId, pos2,
        text_edit::TextEditState,
    };
    use keep::{
        account::{Account, Restored},
        audio::sessions::AudioApp,
        config::{AudioMode, Config, SavedSource},
        hotkey::Hotkey,
        presence::{Activity, Presence},
        server::{
            Channel, CloudflareRefused, Decision, Guild, GuildList, GuildUsage, KeepState,
            RelayReport, RelayState, RelayUsage, TurnSource, Unauthorized,
        },
        session::{Phase, Session},
        sound::Sound,
        tray::{Command, State},
        video::sources::{Source, SourceId},
    };

    use crate::ui::{
        Adding, AdminResult, CLOSE_LIMIT, Event, HOTKEY_RETRY, KeepApp, Op, SETTINGS_UNREAD,
        Screen, Stream, VOLUME_SETTLE,
        test_support::*,
        titlebar::TITLE_BAR,
        widgets::{BACKGROUND, broadcast_content_width, shortcut_keys, theme},
    };

    const START: &str = "Iniciar transmissão";
    const STOP: &str = "Parar transmissão";
    const LIVE_BADGE: &str = "AO VIVO: voltar para a transmissão";
    const TAKEN: &str = "Outro programa já usa essa combinação. Escolha outra.";

    fn ready() -> KeepApp {
        let mut app = app_with_recorded_tasks();
        sign_in(&mut app);
        app
    }

    #[test]
    fn vps_requires_the_selected_guild_and_a_free_slot() {
        let mut app = ready();
        let vps = keep::whip::GUILD_ID;
        let toggle = "Modo VPS";
        let busy = "Modo VPS: VPS em uso";
        let password = "Senha da live (opcional)";
        set_guilds(
            &mut app,
            vec![approved("1", "Servidor A"), approved(vps, "Havaiana com Prego")],
        );
        app.vps_availability = Some(true);
        assert!(has_button(&mut app, START));
        assert!(!shows(&mut app, toggle));
        assert!(!shows(&mut app, password));

        app.config.guild_id = Some(vps.to_owned());
        app.vps_availability = Some(false);
        assert!(has_button(&mut app, START));
        assert!(shows(&mut app, "VPS em uso"));
        assert!(shows(&mut app, busy));
        click(&mut app, busy);
        assert!(!app.vps_mode);
        assert!(!shows(&mut app, password));

        app.vps_availability = Some(true);
        assert!(has_button(&mut app, START));
        assert!(!shows(&mut app, password));
        click(&mut app, toggle);
        assert!(app.vps_mode);
        assert!(shows(&mut app, password));

        app.vps_availability = Some(false);
        assert!(!is_enabled(&mut app, START));
        click(&mut app, busy);
        assert!(!app.vps_mode);
        assert!(!shows(&mut app, password));
    }

    /// O servidor da VPS escolhido, com a vaga livre.
    fn vps_ready() -> KeepApp {
        let mut app = ready();
        let vps = keep::whip::GUILD_ID;
        set_guilds(
            &mut app,
            vec![approved("1", "Servidor A"), approved(vps, "Havaiana com Prego")],
        );
        app.config.guild_id = Some(vps.to_owned());
        app.vps_availability = Some(true);
        app
    }

    #[test]
    fn ux_footer_places_vps_below_announcement() {
        for size in [egui::vec2(440.0, 723.0), egui::vec2(440.0, 560.0), egui::vec2(500.0, 760.0)] {
            let mut app = vps_ready();
            let chat = rects_at(&mut app, "Avisar no chat", size);
            let vps = rects_at(&mut app, "Modo VPS", size);
            assert_eq!((chat.len(), vps.len()), (1, 1), "{size:?}");
            assert!((chat[0].left() - vps[0].left()).abs() <= 1.0, "{size:?}");
            assert!((chat[0].right() - vps[0].right()).abs() <= 1.0, "{size:?}");
            assert!(vps[0].top() > chat[0].bottom(), "{size:?}");
            assert!(vps[0].top() - chat[0].bottom() <= 8.0, "{size:?}");
            // O botão principal continua inteiro, abaixo das chaves.
            let start = rects_at(&mut app, START, size);
            assert_eq!(start.len(), 1, "{size:?}");
            assert!(start[0].top() > vps[0].bottom(), "{size:?}");
            assert!(start[0].bottom() <= size.y, "{size:?}");
        }
    }

    #[test]
    fn ux_footer_crowded_vps_keeps_warning_above_and_start_inside() {
        let size = egui::vec2(440.0, 560.0);
        let mut app = vps_ready();
        app.vps_mode = true;
        app.vps_room_password = "s".repeat(128);
        app.account.as_mut().unwrap().user.name = "Um nome de usuário muito comprido demais".into();
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.except = None;
        let one = |app: &mut KeepApp, label: &str| {
            let found = rects_at(app, label, size);
            assert!(!found.is_empty(), "{label}");
            found.into_iter().reduce(|a, b| a.union(b)).unwrap()
        };
        let chat = one(&mut app, "Avisar no chat");
        let vps = one(&mut app, "Modo VPS");
        let warning = one(&mut app, keep::config::EXCEPT_REQUIRED);
        let vps_line = one(&mut app, "Até 11 Mbps · Com senha");
        let password = one(&mut app, "Senha da live (opcional)");
        let start = one(&mut app, START);
        assert!(chat.bottom() <= vps.top() && vps.bottom() <= warning.top(), "chaves e aviso");
        assert!(warning.bottom() <= vps_line.top(), "o aviso vem antes da linha da VPS");
        assert!(vps_line.bottom() <= password.top(), "linha da VPS e senha");
        assert!(password.bottom() <= start.top(), "senha e botão");
        assert!(start.bottom() <= size.y && start.left() >= 0.0 && start.right() <= size.x);
    }

    #[test]
    fn ux_footer_ignores_stale_vps_check() {
        let mut app = vps_ready();
        app.vps_availability = None;
        let context = egui::Context::default();
        let busy = "VPS em uso";
        let asking = "Consultando a VPS…";
        let switch = |app: &mut KeepApp, from: &str, to: &str| {
            click(app, from);
            click(app, to);
            app.receive(&context);
        };
        started();
        // A: a primeira consulta sai.
        app.receive(&context);
        assert_eq!(started(), ["vps-status"]);
        let first = app.vps_check_generation;
        // A → B → A: a segunda consulta sai; a primeira ainda não respondeu.
        switch(&mut app, "Havaiana com Prego", "Servidor A");
        switch(&mut app, "Servidor A", "Havaiana com Prego");
        assert_eq!(started(), ["vps-status"]);
        let second = app.vps_check_generation;
        assert_ne!(first, second);
        assert!(app.vps_check_pending);
        // A segunda responde primeiro: ocupada. A primeira chega por último, livre.
        app.mailbox.post(Event::VpsAvailability(second, Some(false)));
        app.receive(&context);
        app.mailbox.post(Event::VpsAvailability(first, Some(true)));
        app.receive(&context);
        assert_eq!(app.vps_availability, Some(false));
        assert!(shows(&mut app, busy));
        assert!(!switch_enabled(&mut app, "Modo VPS: VPS em uso"));

        // Uma resposta antiga não apaga a consulta pendente nem libera a chave.
        switch(&mut app, "Havaiana com Prego", "Servidor A");
        switch(&mut app, "Servidor A", "Havaiana com Prego");
        assert_eq!(started(), ["vps-status"]);
        let third = app.vps_check_generation;
        app.mailbox.post(Event::VpsAvailability(second, Some(true)));
        app.receive(&context);
        assert!(app.vps_check_pending);
        assert_eq!(app.vps_availability, None);
        assert!(shows(&mut app, asking));
        assert!(!switch_enabled(&mut app, "Modo VPS: Consultando a VPS…"));
        app.mailbox.post(Event::VpsAvailability(third, Some(true)));
        app.receive(&context);
        assert!(!app.vps_check_pending);
        assert!(switch_enabled(&mut app, "Modo VPS"));

        // Com o modo ligado, uma resposta antiga "livre" não libera o botão principal
        // enquanto a consulta atual está pendente.
        click(&mut app, "Modo VPS");
        assert!(app.vps_mode);
        assert!(is_enabled(&mut app, START));
        app.stream = Stream::Starting;
        app.receive(&context);
        app.stream = Stream::Idle;
        app.receive(&context);
        assert_eq!(started(), ["vps-status"]);
        let fourth = app.vps_check_generation;
        assert_ne!(third, fourth);
        app.mailbox.post(Event::VpsAvailability(third, Some(true)));
        app.receive(&context);
        assert!(app.vps_mode);
        assert!(app.vps_check_pending);
        assert_eq!(app.vps_availability, None);
        assert!(!is_enabled(&mut app, START));
        app.mailbox.post(Event::VpsAvailability(fourth, Some(true)));
        app.receive(&context);
        assert!(is_enabled(&mut app, START));
        click(&mut app, "Modo VPS");
        assert!(!app.vps_mode);

        // A conta e a sessão também invalidam a consulta em andamento.
        for change in [0, 1] {
            app.vps_checked_at = None;
            app.vps_availability = None;
            app.receive(&context);
            let pending = app.vps_check_generation;
            assert!(app.vps_check_pending);
            if change == 0 {
                app.restore_account();
            } else {
                app.stream = Stream::Starting;
                app.receive(&context);
                app.stream = Stream::Idle;
            }
            assert!(!app.vps_check_pending);
            app.mailbox.post(Event::VpsAvailability(pending, Some(true)));
            app.receive(&context);
            assert_eq!(app.vps_availability, None, "mudança {change}");
            // A conta de volta, no mesmo servidor.
            sign_in(&mut app);
            set_guilds(&mut app, vec![approved(keep::whip::GUILD_ID, "Havaiana com Prego")]);
            started();
        }
    }

    #[test]
    fn ux_footer_names_the_unavailable_vps_for_screen_readers() {
        let mut app = vps_ready();
        let named = |app: &mut KeepApp, name: &str| {
            let names: Vec<_> =
                texts(app).into_iter().filter(|text| text.starts_with("Modo VPS")).collect();
            assert_eq!(names, [name]);
        };
        named(&mut app, "Modo VPS");
        app.vps_availability = Some(false);
        named(&mut app, "Modo VPS: VPS em uso");
        app.vps_availability = None;
        app.vps_check_pending = true;
        named(&mut app, "Modo VPS: Consultando a VPS…");
        app.vps_check_pending = false;
        named(&mut app, "Modo VPS: VPS indisponível");
        // Ligado com a VPS ocupada: ainda dá para desligar, e o nome diz por quê.
        app.vps_mode = true;
        app.vps_availability = Some(false);
        named(&mut app, "Modo VPS: VPS em uso");
        assert!(switch_enabled(&mut app, "Modo VPS: VPS em uso"));
    }

    #[test]
    fn ux_footer_shows_the_effective_upload_limit() {
        use keep::config::MAX_BITRATE_KBPS;

        let mut app = vps_ready();
        click(&mut app, "Modo VPS");
        assert!(app.vps_mode);
        assert!(shows(&mut app, "Até 11 Mbps · Sem senha"));
        app.vps_room_password = "segredo".to_owned();
        assert!(shows(&mut app, "Até 11 Mbps · Com senha"));
        // A mesma escala da conexão direta, seguindo a qualidade escolhida.
        click(&mut app, "Qualidade: 1080p · 60 fps · até 11 Mbps");
        for (option, limit) in [("720p", "6"), ("1440p", "18"), ("4K", "22")] {
            click(&mut app, option);
            assert!(shows(&mut app, &format!("Até {limit} Mbps · Com senha")), "{option}");
            assert_eq!(app.config.max_bitrate_kbps, MAX_BITRATE_KBPS);
        }
        click(&mut app, "Modo VPS");
        assert!(!app.vps_mode);
        assert!(shows(&mut app, "Qualidade: 4K · 30 fps · até 22 Mbps"));

        // Um limite pessoal menor vale nos dois modos.
        app.config.max_bitrate_kbps = 5_500;
        click(&mut app, "Modo VPS");
        assert!(shows(&mut app, "Até 5,5 Mbps · Com senha"));
        assert_eq!(app.config.max_bitrate_kbps, 5_500);
    }

    #[test]
    fn four_k_disables_60_fps_and_leaving_it_brings_the_preference_back() {
        let mut app = ready();
        click(&mut app, "Qualidade: 1080p · 60 fps · até 11 Mbps");
        click(&mut app, "4K");
        assert!(shows(&mut app, "Qualidade: 4K · 30 fps · até 22 Mbps"));
        assert!(shows(&mut app, "4K vai só até 30 fps."));
        click(&mut app, "60 fps");
        assert!(shows(&mut app, "Qualidade: 4K · 30 fps · até 22 Mbps"), "60 fps indisponível");
        assert_eq!(app.video_settings().fps, 30);
        click(&mut app, "1440p");
        assert!(shows(&mut app, "Qualidade: 1440p · 60 fps · até 18 Mbps"));
        assert!(!shows(&mut app, "4K vai só até 30 fps."));
    }

    #[test]
    fn a_low_limit_says_which_resolution_will_be_sent() {
        let mut app = ready();
        app.config.resolution = keep::config::Resolution::P1440;
        app.config.max_bitrate_kbps = 8_000;
        click(&mut app, "Qualidade: 1440p · 60 fps · até 8 Mbps");
        let notice = "Com este limite, o envio fica em até 1080p, para não perder nitidez.";
        assert!(shows(&mut app, notice));
        app.config.max_bitrate_kbps = 12_000;
        assert!(!shows(&mut app, notice));
    }

    #[test]
    fn four_k_on_air_keeps_the_saved_60_fps_preference() {
        use keep::config::Resolution;

        let mut app = ready();
        let session = Session::inert(SourceId::Monitor(1), Phase::Live);
        let mut quality = session.quality().0;
        quality.resolution = Resolution::P2160;
        session.set_quality(quality);
        assert_eq!(session.quality().0.fps, 30, "a sessão nunca pede 4K a 60 fps");
        session.finish_inert_switch(true);
        app.config.resolution = Resolution::P2160;
        app.stream = Stream::Live(Box::new(session));
        app.sync_choice();
        assert_eq!((app.config.resolution, app.config.fps), (Resolution::P2160, 60));
    }

    #[test]
    fn ux_footer_vps_session_limit_is_temporary() {
        let mut app = ready();
        app.config.max_bitrate_kbps = 10_500;
        let mut session = Session::inert(SourceId::Monitor(1), Phase::Live);
        session.vps_room = Some(Arc::new(keep::whip::inert_room()));
        app.stream = Stream::Live(Box::new(session));
        click(&mut app, "Qualidade: 1080p · 60 fps · até 8 Mbps");
        let Stream::Live(session) = &app.stream else { unreachable!() };
        let mut quality = session.quality().0;
        quality.max_bitrate_kbps = 9_000;
        session.set_quality(quality);
        session.finish_inert_switch(true);
        app.sync_choice();
        assert!(shows(&mut app, "Qualidade: 1080p · 60 fps · até 9 Mbps"));
        assert_eq!(app.config.max_bitrate_kbps, 10_500);
        app.stop_stream();
        app.stream = Stream::Idle;
        assert_eq!(app.config.max_bitrate_kbps, 10_500);
        assert!(shows(&mut app, "Qualidade: 1080p · 60 fps · até 10,5 Mbps"));
    }

    #[test]
    fn ux_footer_announce_is_shared_by_both_modes() {
        for initial in [true, false] {
            let mut app = vps_ready();
            app.config.announce = initial;
            click(&mut app, "Modo VPS");
            assert!(app.vps_mode);
            assert_eq!(app.config.announce, initial, "ligar a VPS conserva o aviso");
            click(&mut app, "Avisar no chat");
            assert_eq!(app.config.announce, !initial);
            click(&mut app, "Modo VPS");
            assert!(!app.vps_mode);
            assert_eq!(app.config.announce, !initial, "desligar a VPS conserva o aviso");
            click(&mut app, "Avisar no chat");
            assert_eq!(app.config.announce, initial);
        }
    }

    #[test]
    fn ux_review_lists_destinations_independently() {
        use crate::ui::review::disclosure_rows;
        for bits in 0..16u8 {
            let [announce, listed, status, watch] = [0, 1, 2, 3].map(|bit| bits & (1 << bit) != 0);
            let rows = disclosure_rows(announce, listed, status, watch);
            let chat = if announce { "Aviso com link" } else { "Sem aviso" };
            assert_eq!(rows[0], ("Chat do Discord", chat));
            let sidebar = if listed { "Mostra sua foto" } else { "Não aparece" };
            assert_eq!(rows[1], ("Barra lateral do Keep", sidebar));
            let profile = disclosure_rows(announce, listed, status, watch)[2].1;
            assert_eq!(rows[2].0, "Perfil do Discord");
            assert_eq!(
                profile,
                match (status, watch) {
                    (false, _) => "Sem status",
                    (true, false) => "Só o status",
                    (true, true) => "Botão Assistir",
                }
            );

            // Na tela: cada destino na sua linha, e o link vale mesmo com tudo desligado.
            let mut app = ready();
            app.config.announce = announce;
            app.config.list_me = listed;
            app.config.discord_status = status;
            app.config.discord_watch_button = watch;
            click(&mut app, "Conferir");
            let shown = texts(&mut app);
            for (label, value) in rows {
                assert!(shown.iter().any(|text| text == label), "{bits}: {label} {shown:?}");
                assert!(shown.iter().any(|text| text == value), "{bits}: {value} {shown:?}");
            }
            assert!(shown.iter().any(|text| text == "Quem receber o link pode entrar na live."));

            // O destino: as chaves de cada linha, juntas nas Configurações.
            click(&mut app, "Divulgação");
            assert_eq!(app.screen, Screen::Settings, "{bits}");
            assert_eq!(switch_on(&mut app, "Avisar no chat"), announce, "{bits}");
            assert_eq!(switch_on(&mut app, "Aparecer na lista de lives"), listed, "{bits}");
            assert_eq!(switch_on(&mut app, "Mostrar no meu status"), status, "{bits}");
            let button = "Botão \"Assistir\" no status";
            assert_eq!(switch_on(&mut app, button), watch, "{bits}");
            assert_eq!(switch_enabled(&mut app, button), status, "{bits}");
        }
    }

    /// O nome do controle com o foco do teclado.
    fn focused(app: &mut KeepApp) -> Option<String> {
        let output = draw(app, Vec::new());
        let update = output.platform_output.accesskit_update?;
        let (_, node) = update.nodes.iter().find(|(id, _)| *id == update.focus)?;
        node.label().map(str::to_owned)
    }

    #[test]
    fn ux_review_is_optional_and_each_row_opens_the_real_controls() {
        let mut app = ready();
        // Sem abrir a revisão, o início segue a um clique.
        assert!(is_enabled(&mut app, START));
        click(&mut app, "Conferir");
        assert!(shows(&mut app, "O QUE VAI AO AR?"));
        assert!(has_button(&mut app, "Voltar"));
        assert!(!has_button(&mut app, "Conferir"));
        assert!(is_enabled(&mut app, START), "conferir não é obrigatório");

        // Tela: o seletor de verdade; ao voltar, o foco está na linha de onde saiu.
        click(&mut app, "Tela");
        assert!(!app.review_open);
        assert!(has_button(&mut app, "Atualizar a lista"));
        click(&mut app, "Conferir");
        assert_eq!(focused(&mut app).as_deref(), Some("Tela"));

        // Som: os controles de áudio de verdade, com a troca em rascunho.
        click(&mut app, "Som");
        assert!(!app.review_open);
        assert!(texts(&mut app).iter().any(|text| text.starts_with("ÁUDIO")));
        click(&mut app, "Conferir");
        assert_eq!(focused(&mut app).as_deref(), Some("Som"));

        // Divulgação: as chaves nas Configurações; voltar devolve a revisão e o foco.
        click(&mut app, "Divulgação");
        assert_eq!(app.screen, Screen::Settings);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Stream);
        assert!(app.review_open);
        assert_eq!(focused(&mut app).as_deref(), Some("Divulgação"));

        // Esc, a seta e Voltar fecham a revisão sem mudar nada.
        let before = app.config.clone();
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!app.review_open);
        click(&mut app, "Conferir");
        click(&mut app, "Voltar (Esc)");
        assert!(!app.review_open);
        click(&mut app, "Conferir");
        click(&mut app, "Voltar");
        assert!(!app.review_open);
        assert!(has_button(&mut app, "Conferir"));
        assert_eq!(app.config, before);
        assert!(started().is_empty());
    }

    #[test]
    fn ux_review_sound_and_audio_section_share_one_description() {
        let cases = [
            (AudioMode::Apps, None, "Nenhum app", "Em uso · nenhum app"),
            (
                AudioMode::SystemExcept,
                None,
                "Falta escolher o app de fora",
                "Em uso · falta escolher o app de fora",
            ),
            (
                AudioMode::System,
                None,
                "Todo o som do computador",
                "Em uso · todo o som do computador",
            ),
            (AudioMode::Off, None, "Nenhum som de apps", "Em uso · nenhum som de apps"),
            (
                AudioMode::SystemExcept,
                Some("discord.exe"),
                "Tudo, menos Discord",
                "Em uso · tudo, menos Discord",
            ),
        ];
        for (mode, except, review, section) in cases {
            let mut app = ready();
            app.config.audio.mode = mode;
            app.config.audio.apps.clear();
            app.config.audio.except = except.map(str::to_owned);
            click(&mut app, "Conferir");
            assert!(shows(&mut app, review), "{mode:?}: {review}");
            // A seção de áudio, com a troca aberta, diz o mesmo em minúsculas.
            click(&mut app, "Voltar");
            app.audio_draft = Some(crate::ui::ExclusionDraft { target: None });
            assert!(shows(&mut app, section), "{mode:?}: {section}");
        }
    }

    #[test]
    fn ux_review_leaving_through_disclosure_rechecks_the_source() {
        let mut app = with_the_game(false, false);
        click(&mut app, "Conferir");
        open_windows(Vec::new());
        click(&mut app, "Divulgação");
        assert_eq!(app.screen, Screen::Settings);
        assert!(!app.review_open);
        // Relida ao sair: a janela fechada deu lugar ao monitor inteiro.
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert!(app.missing_source().is_some());
    }

    #[test]
    fn ux_review_does_not_reopen_after_logout_or_another_screen() {
        // Saindo da conta pelas Configurações depois de Divulgação.
        let mut app = ready();
        click(&mut app, "Conferir");
        click(&mut app, "Divulgação");
        assert!(app.log_out());
        assert!(!app.review_open);
        sign_in(&mut app);
        click(&mut app, "Configurações");
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Stream);
        assert!(!app.review_open, "a revisão voltou sozinha depois do login");

        // Das Configurações para outra tela e só então para a transmissão.
        let mut app = ready();
        click(&mut app, "Conferir");
        click(&mut app, "Divulgação");
        app.go_to(Screen::Guild, 0.0);
        app.go_to(Screen::Stream, 0.0);
        assert!(!app.review_open);
        click(&mut app, "Configurações");
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!app.review_open, "a revisão voltou sozinha mais tarde");

        // Saindo da conta com a revisão aberta na própria tela da transmissão.
        let mut app = ready();
        click(&mut app, "Conferir");
        app.review_jump = Some(crate::ui::review::ReviewRow::Sound);
        assert!(app.log_out());
        assert!(!app.review_open && app.review_jump.is_none());
        // Sem conta, nada abre a revisão.
        app.open_review();
        assert!(!app.review_open);
        sign_in(&mut app);
        assert!(!app.review_open, "a revisão voltou sozinha depois do login");
        assert!(has_button(&mut app, "Conferir"));

        // Um login que chega com a revisão aberta também a fecha.
        let mut app = ready();
        click(&mut app, "Conferir");
        app.account = None;
        app.review_open = true;
        app.system.save_account = |_| Ok(());
        let attempt = Arc::new(AtomicBool::new(false));
        app.login = Some(attempt.clone());
        app.mailbox.post(Event::Login(attempt, Ok(Account::preview())));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(!app.review_open);
    }

    #[test]
    fn ux_review_closes_when_the_stream_starts() {
        for from_tray in [false, true] {
            let mut app = ready();
            click(&mut app, "Conferir");
            assert!(app.review_open);
            started();
            if from_tray {
                from_the_tray(&mut app);
            } else {
                click(&mut app, START);
            }
            assert_eq!(started(), ["start"], "{from_tray}");
            assert!(matches!(app.stream, Stream::Starting), "{from_tray}");
            assert!(!app.review_open, "a revisão ficou aberta ao iniciar ({from_tray})");
        }
    }

    #[test]
    fn ux_review_only_replaces_the_idle_state_in_the_footer() {
        let mut app = ready();
        // Um erro continua no lugar do estado, e a revisão não aparece.
        app.error = Some("Falhou".to_owned());
        assert!(shows(&mut app, "VERIFIQUE"));
        assert!(!has_button(&mut app, "Conferir"));
        app.error = None;
        assert!(has_button(&mut app, "Conferir"));
        app.stream = Stream::Starting;
        assert!(shows(&mut app, "PREPARANDO"));
        assert!(!has_button(&mut app, "Conferir"));
    }

    #[test]
    fn ux_review_screen_is_checked_again_by_the_button_tray_and_shortcut() {
        let missing =
            "“Jogo” não está disponível. Abra a janela ou inicie a transmissão pelo Keep.";
        let notice = "“Jogo” não está disponível: o Monitor 1 inteiro está selecionado.";
        let mut app = with_the_game(false, false);
        click(&mut app, "Conferir");
        assert!(shows(&mut app, "Jogo"));
        started();

        // A janela fecha com a revisão aberta: o botão não aceita a fonte que mudou.
        open_windows(Vec::new());
        click(&mut app, START);
        assert!(started().is_empty());
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.error.as_deref(), Some(missing));

        // A revisão mostra o monitor inteiro no lugar, com o aviso de que a janela sumiu.
        assert!(app.review_open);
        assert!(shows(&mut app, "Monitor 1"));
        assert!(shows(&mut app, notice));

        // Bandeja e atalho (o mesmo pedido) não aceitam o monitor provisório.
        from_the_tray(&mut app);
        assert_eq!(app.error.as_deref(), Some(missing));
        assert!(started().is_empty());

        // O botão aceita o monitor já mostrado com o aviso certo.
        click(&mut app, START);
        assert_eq!(started(), ["start"]);
    }

    #[test]
    fn ux_review_screen_uses_the_shown_source_and_rechecks_on_leaving() {
        let mut app = with_the_game(false, false);
        click(&mut app, "Conferir");
        assert_eq!(app.shown_source.as_ref().map(|source| source.id), Some(SourceId::Window(2)));
        // Minimizada: a revisão diz que ainda não há imagem.
        set_window_state(SourceId::Window(2), true, false);
        assert!(shows(&mut app, "Jogo (minimizada)"));
        assert!(texts(&mut app).iter().any(|text| text.contains("está minimizada")));
        // Fechada: sair da revisão relê as janelas, e a tela mostra o monitor no lugar.
        open_windows(Vec::new());
        click(&mut app, "Voltar (Esc)");
        assert!(!app.review_open);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert!(app.missing_source().is_some());
    }

    #[test]
    fn ux_review_shows_a_pending_switch_without_moving_the_live_controls() {
        let mut app = ready();
        on_air(&mut app);
        let stop = button_position(&mut app, STOP);
        // Pelas Configurações, a revisão abre também no ar; o rodapé não muda.
        click(&mut app, "Configurações");
        click(&mut app, "Conferir o que vai ao ar");
        assert_eq!(app.screen, Screen::Stream);
        assert!(app.review_open);
        assert!(!has_button(&mut app, "Conferir"));
        assert_eq!(button_position(&mut app, STOP), stop);
        assert!(app.record_pending_source(SourceId::Monitor(1)).is_some());
        assert!(shows(&mut app, "Confirmando a troca de tela…"));
        assert_eq!(button_position(&mut app, STOP), stop);
        click(&mut app, STOP);
        assert_eq!(started(), ["stop"]);
    }

    #[test]
    fn ux_review_sound_names_programs_and_microphone_even_when_silent() {
        let mut app = ready();
        app.config.audio.mode = AudioMode::Apps;
        app.config.audio.apps.clear();
        app.config.audio.microphone = false;
        click(&mut app, "Conferir");
        let shown = texts(&mut app);
        // A mesma descrição do "Em uso" da seção de áudio.
        assert_eq!(texts(&mut app).iter().filter(|text| *text == "Nenhum app").count(), 1);
        for text in ["Nenhum app", "Mic desligado", "A transmissão fica sem som."] {
            assert!(shown.iter().any(|found| found == text), "{text}: {shown:?}");
        }
        app.config.audio.apps.insert("farol.exe".to_owned());
        app.config.audio.volume = 0;
        app.config.audio.microphone = true;
        app.config.audio.microphone_volume = 0;
        let shown = texts(&mut app);
        for text in ["Farol", "Apps em 0% · Mic em 0%", "A transmissão fica sem som."] {
            assert!(shown.iter().any(|found| found == text), "{text}: {shown:?}");
        }
        app.config.audio.volume = 80;
        app.config.audio.microphone_volume = 100;
        assert!(shows(&mut app, "Mic ligado"));
        assert!(!shows(&mut app, "A transmissão fica sem som."));
        // A troca ainda não aplicada aparece como pendente.
        app.audio_draft = Some(crate::ui::ExclusionDraft { target: Some("discord.exe".into()) });
        assert!(shows(&mut app, "Troca pendente: tudo, menos Discord"));
    }

    #[test]
    fn ux_audio_list_says_what_is_playing_on_the_pc() {
        let mut app = ready();
        app.config.audio.mode = AudioMode::Apps;
        app.apps = vec![AudioApp { exe: "farol.exe".into(), playing: true }];
        assert!(shows(&mut app, "TOCANDO NO PC"));
    }

    #[test]
    fn ux_review_vps_says_the_password_only_when_known() {
        let mut app = vps_ready();
        app.config.announce = false;
        app.config.list_me = true;
        app.config.discord_status = true;
        app.config.discord_watch_button = true;
        click(&mut app, "Modo VPS");
        click(&mut app, "Conferir");
        let shown = texts(&mut app);
        let has = |shown: &[String], text: &str| shown.iter().any(|found| found == text);
        // Sem aviso no chat, o perfil ainda oferece Assistir; a VPS fica fora da lista.
        for text in ["Sem aviso", "Fora da lista", "Botão Assistir", "Sala VPS", "Sem senha"] {
            assert!(has(&shown, text), "{text}: {shown:?}");
        }
        assert!(has(&shown, "Quem receber o link pode entrar na live."));
        assert!(!has(&shown, "Mostra sua foto"));

        app.vps_room_password = "segredo".to_owned();
        let shown = texts(&mut app);
        assert!(has(&shown, "Com senha"), "{shown:?}");
        assert!(has(&shown, "Quem receber o link precisará da senha para entrar na live."));
        assert!(!shown.iter().any(|text| text.contains("segredo")), "{shown:?}");

        // Só o status e sem status, com o Discord aberto ou fechado: a escolha é a mesma.
        app.config.discord_watch_button = false;
        assert!(shows(&mut app, "Só o status"));
        app.config.discord_status = false;
        assert!(shows(&mut app, "Sem status"));
        app.config.discord_status = true;
        app.config.discord_watch_button = true;

        // No ar pela VPS: a senha não é mais conhecida e não há contagem.
        let mut session = Session::inert(SourceId::Monitor(1), Phase::Live);
        session.vps_room = Some(Arc::new(keep::whip::inert_room()));
        session.link = format!("{}/assistir", keep::whip::ORIGIN);
        app.stream = Stream::Live(Box::new(session));
        app.vps_room_password.clear();
        let shown = texts(&mut app);
        assert!(has(&shown, "Fora da lista") && has(&shown, "Botão Assistir"), "{shown:?}");
        for text in ["Sala VPS", "Sem senha", "Com senha"] {
            assert!(!has(&shown, text), "{text}: {shown:?}");
        }
        assert!(has(
            &shown,
            "Quem receber o link pode entrar na live. Se a sala tiver senha, precisará dela."
        ));
        assert!(!shown.iter().any(|text| text.contains("assistindo")), "{shown:?}");
    }

    #[test]
    fn ux_settings_group_the_four_discord_choices() {
        let mut app = ready();
        app.config.discord_status = true;
        app.config.discord_watch_button = true;
        click(&mut app, "Configurações");
        let watch = "Botão \"Assistir\" no status";
        for label in ["Avisar no chat", "Aparecer na lista de lives", "Mostrar no meu status"] {
            assert!(switch_enabled(&mut app, label), "{label}");
        }
        // Desligar o status desativa o botão, mas lembra a escolha.
        let status = switch_position(&mut app, "Mostrar no meu status");
        click_at(&mut app, status);
        assert!(!app.config.discord_status);
        assert!(app.config.discord_watch_button);
        assert!(!switch_enabled(&mut app, watch));
        assert!(switch_on(&mut app, watch));
        click_at(&mut app, status);
        assert!(switch_enabled(&mut app, watch) && switch_on(&mut app, watch));

        // A chave do chat é a mesma do rodapé.
        let before = app.config.announce;
        let chat = switch_position(&mut app, "Avisar no chat");
        click_at(&mut app, chat);
        assert_eq!(app.config.announce, !before);

        // Com tudo desligado, o link continua valendo.
        app.config.announce = false;
        app.config.list_me = false;
        app.config.discord_status = false;
        assert!(shows(
            &mut app,
            "Quem receber o link pode entrar, mesmo com os avisos desligados."
        ));

        // A lista só muda em repouso.
        on_air(&mut app);
        assert!(!switch_enabled(&mut app, "Aparecer na lista de lives"));
        app.stream = Stream::Idle;

        // E dá acesso à mesma revisão.
        click(&mut app, "Conferir o que vai ao ar");
        assert_eq!(app.screen, Screen::Stream);
        assert!(shows(&mut app, "O QUE VAI AO AR?"));
    }

    #[test]
    fn ux_review_fits_the_window_sizes_and_scales() {
        for scale in [0.9, 1.0, 1.25, 1.5] {
            for size in
                [egui::vec2(440.0, 560.0), egui::vec2(440.0, 723.0), egui::vec2(500.0, 760.0)]
            {
                let mut app = ready();
                // Servidor sem foto e nome extenso.
                app.account.as_mut().unwrap().user.name =
                    "Um nome de usuário muito comprido demais".into();
                // O tamanho da interface muda os pixels por ponto; a janela, em pontos, nunca
                // fica menor que o mínimo.
                app.mailbox.context.set_zoom_factor(scale);
                let points = size;
                let at = rects_at(&mut app, "Conferir", points);
                assert_eq!(at.len(), 1, "{scale} {size:?}");
                assert!(at[0].right() <= points.x, "{scale} {size:?}: {at:?}");
                app.open_review();
                for label in ["Tela", "Som", "Divulgação", "Voltar", "Avisar no chat", START] {
                    let rects = rects_at(&mut app, label, points);
                    assert_eq!(rects.len(), 1, "{label} {scale} {size:?}");
                    let rect = rects[0];
                    assert!(
                        rect.left() >= 0.0 && rect.right() <= points.x + 0.5,
                        "{label} {scale} {size:?}: {rect:?}"
                    );
                }
                // O rodapé segue inteiro: o botão principal embaixo, abaixo de Voltar e da chave.
                let start = rects_at(&mut app, START, points)[0];
                let back = rects_at(&mut app, "Voltar", points)[0];
                let chat = rects_at(&mut app, "Avisar no chat", points)[0];
                assert!(start.bottom() <= points.y + 0.5, "{scale} {size:?}");
                assert!(start.top() > back.bottom() && start.top() > chat.bottom());
            }
        }
    }

    #[test]
    fn vps_switching_away_resets_selection_and_drops_a_late_availability() {
        let mut app = ready();
        let vps = keep::whip::GUILD_ID;
        set_guilds(&mut app, vec![approved("1", "Servidor A"), approved(vps, "Servidor B")]);
        app.config.guild_id = Some(vps.to_owned());
        app.vps_availability = Some(true);
        click(&mut app, "Modo VPS");
        assert!(app.vps_mode);
        app.vps_room_password = "teste".to_owned();
        app.vps_check_pending = true;
        app.config.guild_id = Some("1".to_owned());
        let generation = app.vps_check_generation;
        app.mailbox.post(Event::VpsAvailability(generation, Some(true)));
        app.receive(&egui::Context::default());
        assert!(!app.vps_mode);
        assert!(app.vps_room_password.is_empty());
        assert_eq!(app.vps_availability, None);
        assert!(!app.vps_check_pending);
        assert!(is_enabled(&mut app, START));
    }

    fn on_air(app: &mut KeepApp) {
        app.stream = Stream::Live(Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
    }

    fn game() -> SavedSource {
        SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() }
    }

    /// O menu da bandeja e o atalho chegam à janela como este mesmo pedido.
    fn from_the_tray(app: &mut KeepApp) {
        app.mailbox.post(Event::Tray(Command::Toggle));
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    fn commands(output: &egui::FullOutput) -> Vec<String> {
        let root = &output.viewport_output[&egui::ViewportId::ROOT];
        root.commands.iter().map(|command| format!("{command:?}")).collect()
    }

    #[test]
    fn the_title_bar_buttons_minimize_maximize_and_close() {
        let mut app = ready();
        for (label, expected) in [
            ("Minimizar", "Minimized(true)"),
            ("Maximizar", "Maximized(true)"),
            ("Fechar", "Close"),
        ] {
            let output = click_and_output(&mut app, label);
            assert!(commands(&output).iter().any(|c| c == expected), "{label}");
        }
    }

    #[test]
    fn the_title_bar_shows_on_every_screen() {
        let mut signed_out = app_with_recorded_tasks();
        assert!(has_button(&mut signed_out, "Fechar"));
        assert!(shows(&mut signed_out, "KEEP"));
        let mut app = ready();
        app.screen = Screen::Settings;
        assert!(has_button(&mut app, "Fechar"));
        assert!(shows(&mut app, "KEEP"));
    }

    #[test]
    fn pressing_an_edge_asks_windows_to_resize() {
        let mut app = ready();
        draw(&mut app, Vec::new());
        let pos = egui::pos2(1.0, 300.0);
        draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
        let press = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::default(),
        };
        let output = draw(&mut app, vec![press]);
        assert!(commands(&output).iter().any(|c| c == "BeginResize(West)"));
        assert_eq!(output.platform_output.cursor_icon, egui::CursorIcon::ResizeWest);
    }

    /// Os pedidos feitos ao Windows ao clicar, ou clicar duas vezes, num ponto.
    fn commands_of_clicks(
        app: &mut KeepApp,
        pos: egui::Pos2,
        times: usize,
        maximized: bool,
    ) -> Vec<String> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        let mut events = vec![egui::Event::PointerMoved(pos)];
        for _ in 0..times {
            events.extend([button(true), button(false)]);
        }
        let context = app.mailbox.context.clone();
        let mut sent = Vec::new();
        for event in [None].into_iter().chain(events.into_iter().map(Some)) {
            let mut input = egui::RawInput {
                events: event.into_iter().collect(),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                focused: true,
                ..Default::default()
            };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(maximized);
            let mut output = context.run_ui(input, |ui| app.draw(ui));
            output.textures_delta.clear();
            sent.extend(commands(&output));
        }
        sent
    }

    #[test]
    fn a_press_on_the_resize_edge_does_not_reach_the_title_bar() {
        let corner = egui::pos2(SIZE.x - 2.0, 2.0);
        let sent = commands_of_clicks(&mut ready(), corner, 1, false);
        assert!(sent.iter().any(|c| c == "BeginResize(NorthEast)"), "{sent:?}");
        assert!(!sent.iter().any(|c| c == "Close"), "{sent:?}");
        let top = egui::pos2(100.0, 2.0);
        let sent = commands_of_clicks(&mut ready(), top, 2, false);
        assert!(!sent.iter().any(|c| c.starts_with("Maximized")), "{sent:?}");
        // Maximizada n\u{e3}o redimensiona: o canto continua sendo do Fechar.
        let sent = commands_of_clicks(&mut ready(), corner, 1, true);
        assert!(sent.iter().any(|c| c == "Close"), "{sent:?}");
    }
    #[test]
    fn the_transition_leaves_the_title_bar_alone() {
        let mut app = ready();
        app.animations = true;
        draw(&mut app, Vec::new());
        app.go_to(Screen::Settings, 0.0);
        app.transition.as_mut().expect("transi\u{e7}\u{e3}o").started =
            app.mailbox.context.input(|i| i.time) - 0.1;
        let output = draw(&mut app, Vec::new());
        let blocks: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape)
                    if shape.fill == BACKGROUND && shape.rect.size().max_elem() <= 16.0 =>
                {
                    Some(shape.rect)
                }
                _ => None,
            })
            .collect();
        assert!(!blocks.is_empty());
        assert!(blocks.iter().all(|rect| rect.top() >= TITLE_BAR), "{blocks:?}");
    }

    /// Cada tela, com nomes compridos e o que costuma aparecer nela.
    fn crowded_screens() -> Vec<(&'static str, KeepApp)> {
        let long = "Um nome comprido demais para caber numa linha da janela estreita do Keep";
        let mut stream = ready();
        set_guilds(&mut stream, vec![guild("1", long, KeepState::Approved, true)]);
        stream.apps = vec![app_entry(&format!("{}.exe", "aplicativo".repeat(8)), true)];

        let mut except = ready();
        except.config.audio.mode = AudioMode::SystemExcept;

        let mut draft = ready();
        let exe = format!("{}.exe", "aplicativo".repeat(8));
        draft.apps = vec![app_entry(&exe, true)];
        draft.config.audio.apps.insert(exe.clone());
        draft.audio_draft = Some(crate::ui::ExclusionDraft { target: Some(exe) });

        let mut live = ready();
        on_air(&mut live);

        let mut owner = owner_area(vec![
            asked_by_someone("5", long),
            seen_as("6", long, KeepState::Approved),
            seen_as("7", long, KeepState::Rejected),
        ]);
        open_fold(&mut owner, "Cloudflare TURN");
        open_fold(&mut owner, "Consumo por live");

        let mut server = mine(TurnSource::Own);
        server.name = long.to_owned();

        vec![
            ("transmiss\u{e3}o", stream),
            ("tudo menos um", except),
            ("troca de áudio", draft),
            ("ao vivo", live),
            ("entrada", app_with_recorded_tasks()),
            ("dono", owner),
            ("servidor", options_of(server)),
            ("servidor sem retransmiss\u{e3}o", options_of(mine(TurnSource::None))),
        ]
    }

    #[test]
    fn at_the_minimum_width_no_label_or_button_wraps_or_leaves_the_window() {
        use egui::accesskit::Role;

        let single_line =
            [Role::Button, Role::CheckBox, Role::Heading, Role::ComboBox, Role::RadioButton];
        let mut problems = Vec::new();
        for (screen, mut app) in crowded_screens() {
            let wide = nodes_at_width(&mut app, 1200.0);
            let narrow = nodes_at_width(&mut app, 440.0);
            // Texto pintado \u{e0} m\u{e3}o pode vazar do bot\u{e3}o sem que o controle cres\u{e7}a.
            let buttons: Vec<_> = narrow
                .iter()
                .filter(|node| node.role() == Role::Button)
                .filter_map(|node| node.bounds())
                .collect();
            for clipped in draw_at_width(&mut app, 440.0).shapes {
                let egui::Shape::Text(text) = &clipped.shape else { continue };
                let rect = text.visual_bounding_rect();
                let said = &text.galley.job.text;
                if rect.right() > 440.5 {
                    problems.push(format!("{screen}: texto {said:?} sai {rect:?}"));
                }
                let (x, y) = (f64::from(rect.center().x), f64::from(rect.center().y));
                for b in &buttons {
                    let inside = b.x0 < x && x < b.x1 && b.y0 < y && y < b.y1;
                    let leaks =
                        f64::from(rect.left()) < b.x0 - 1.0 || f64::from(rect.right()) > b.x1 + 1.0;
                    if inside && leaks {
                        problems.push(format!(
                            "{screen}: texto {said:?} vaza do bot\u{e3}o {b:?} {rect:?}"
                        ));
                    }
                }
            }
            for node in narrow {
                let Some(b) = node.bounds() else { continue };
                let name = node.label().or_else(|| node.value());
                let height = b.y1 - b.y0;
                if b.x1 > 440.5 || b.x0 < -0.5 {
                    problems.push(format!(
                        "{screen}: {:?} {name:?} sai {}..{}",
                        node.role(),
                        b.x0,
                        b.x1
                    ));
                }
                let usual = wide
                    .iter()
                    .filter(|other| other.role() == node.role())
                    .filter(|other| other.label().or_else(|| other.value()) == name)
                    .filter_map(|other| other.bounds())
                    .map(|other| other.y1 - other.y0)
                    .fold(None, |most: Option<f64>, h| Some(most.map_or(h, |most| most.max(h))));
                if single_line.contains(&node.role())
                    && (height >= 60.0 || usual.is_some_and(|usual| height > usual + 1.0))
                {
                    problems.push(format!(
                        "{screen}: {:?} {name:?} quebra {usual:?} {height}",
                        node.role()
                    ));
                }
                if node.role() == Role::Label && usual.is_some_and(|usual| height > usual + 1.0) {
                    eprintln!("quebra (r\u{f3}tulo) {screen}: {name:?}");
                }
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn the_shortcut_is_split_into_keys() {
        assert_eq!(shortcut_keys("Ctrl+Shift+F9"), ["Ctrl", "Shift", "F9"]);
        assert_eq!(shortcut_keys("F9"), ["F9"]);
    }

    #[test]
    fn the_start_button_fits_a_long_shortcut_at_the_minimum_width() {
        // Janela de 440: o botão tem a largura menos a barra lateral (68) e as margens (44).
        let ctx = egui::Context::default();
        theme(&ctx);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let button = 440.0 - 68.0 - 44.0;
            for keys in [Some("Ctrl+Alt+Shift+F12"), None] {
                let width = broadcast_content_width(ui, "Iniciar transmissão", keys);
                assert!(width <= button - 24.0, "{keys:?}: {width}");
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn the_footer_shows_who_is_signed_in_with_the_chat_toggle_on_the_same_line() {
        let mut app = ready();
        app.hotkey = Some((Some(Hotkey::default()), true));
        let name = position(&mut app, "Prévia");
        let chip = position(&mut app, "Avisar no chat");
        assert!((name.y - chip.y).abs() < 2.0, "{name:?} {chip:?}");
        assert!(has_button(&mut app, "Conferir"));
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
        assert!(shows(&mut app, "CONTA"));
    }

    #[test]
    fn a_long_name_is_shortened_and_the_toggle_stays_inside_at_440() {
        let mut app = ready();
        app.account.as_mut().unwrap().user.name = "Um nome de usuário muito comprido demais".into();
        let (_, right) = spans_at_width(&mut app, "Avisar no chat", 440.0)[0];
        assert!(right <= 440.0 - 22.0, "{right}");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn on_air_the_live_strip_sits_right_above_the_stop_button() {
        let mut app = ready();
        app.preview_live = true;
        let audio = position(&mut app, "ÁUDIO, WASAPI").y;
        let live = position(&mut app, "AO VIVO").y;
        let copy = position(&mut app, "Copiar link").y;
        let stop = position(&mut app, STOP).y;
        assert!(audio < live && live < copy && copy < stop, "{audio} {live} {copy} {stop}");
        assert!(shows(&mut app, "·  3  assistindo"));
        assert!(shows(&mut app, "Conta"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn on_air_the_numbers_move_under_quality() {
        let mut app = ready();
        app.preview_live = true;
        let quality = position(&mut app, "QUALIDADE").y;
        let numbers = position(&mut app, "1920×1080 · 60 fps · 7,9 Mbps").y;
        let audio = position(&mut app, "ÁUDIO, WASAPI").y;
        assert!(numbers > quality && numbers < audio);
        assert!(shows(&mut app, "GPU"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn on_air_the_footer_stays_inside_the_smallest_window() {
        let mut app = ready();
        app.preview_live = true;
        app.link_copied = true;
        app.hotkey = Some((Some(Hotkey::default()), true));
        for label in ["Copiar link", "Parar transmissão (Ctrl+Shift+F9)", "·  3  assistindo"] {
            let (left, right) = spans_at_width(&mut app, label, 440.0)[0];
            assert!(left >= 68.0 && right <= 440.0 - 22.0, "{label}: {left}..{right}");
        }
    }

    #[test]
    fn the_screen_reads_server_then_screen_then_audio() {
        let mut app = ready();
        let server = position(&mut app, "Servidor A").y;
        let screen = position(&mut app, "TELA, MONITOR").y;
        let quality = position(&mut app, "Qualidade: 1080p · 60 fps · até 11 Mbps").y;
        let audio = position(&mut app, "ÁUDIO, WASAPI").y;
        assert!(server < screen && screen < quality && quality < audio);
        assert!(!shows(&mut app, "MESA DE ÁUDIO, WASAPI"));
        assert!(!texts(&mut app).iter().any(|text| text.starts_with("Proporção")));
    }
    fn app_entry(exe: &str, playing: bool) -> AudioApp {
        AudioApp { exe: exe.to_owned(), playing }
    }

    /// `exe` está aberto, com ou sem som próprio, e abriu os outros.
    fn carry(app: &mut KeepApp, exe: &str, carries: &[&str]) {
        app.app_tree.open.insert(exe.to_owned());
        let carries = carries.iter().map(|&exe| exe.to_owned()).collect();
        app.app_tree.carries.insert(exe.to_owned(), carries);
    }

    fn mark(app: &mut KeepApp, apps: &[&str]) {
        app.config.audio.apps = apps.iter().map(|&exe| exe.to_owned()).collect();
    }

    #[test]
    fn audio_buttons_stay_above_settings_in_every_audio_mode() {
        let mut app = ready();
        let speaker = "Som dos programas: ligado, 100%";
        let microphone = "Microfone: desligado, 100%";
        let speaker_y = position(&mut app, speaker).y;
        let microphone_y = position(&mut app, microphone).y;
        for mode in [AudioMode::System, AudioMode::SystemExcept, AudioMode::Off] {
            app.config.audio.mode = mode;
            let speaker =
                if mode == AudioMode::Off { "Som dos programas: desligado, 100%" } else { speaker };
            assert_eq!(position(&mut app, speaker).y, speaker_y, "{mode:?}");
            assert_eq!(position(&mut app, microphone).y, microphone_y, "{mode:?}");
        }
        assert!(speaker_y < microphone_y && microphone_y < position(&mut app, "Configurações").y);
        assert!(!shows(&mut app, "Volume da transmissão"));
        assert!(!shows(&mut app, "Incluir meu microfone"));
    }

    #[test]
    fn with_no_apps_the_list_explains_and_the_volume_is_still_there() {
        let mut app = ready();
        app.apps.clear();
        app.config.audio.apps.clear();
        assert!(shows(&mut app, "Os programas aparecem aqui quando usam o som."));
        assert!(shows(&mut app, "Som dos programas: ligado, 100%"));
    }

    fn vps_with_a_lower_limit(phase: Phase) -> KeepApp {
        let mut app = ready();
        app.config.max_bitrate_kbps = 20_000;
        let mut session = Session::inert(SourceId::Monitor(1), phase);
        session.vps_room = Some(Arc::new(keep::whip::inert_room()));
        let mut quality = session.quality().0;
        // Diminuído durante a live: só vale para ela.
        quality.max_bitrate_kbps = 9_000;
        session.set_quality(quality);
        session.finish_inert_switch(true);
        app.stream = Stream::Live(Box::new(session));
        app
    }

    #[test]
    fn vps_does_not_replace_the_next_p2p_limit_even_when_stopped_while_connecting() {
        for phase in [Phase::Connecting, Phase::Live] {
            let mut app = vps_with_a_lower_limit(phase);
            app.sync_choice();
            app.stop_stream();
            assert_eq!(app.config.max_bitrate_kbps, 20_000);
            let session = Session::inert(SourceId::Monitor(1), Phase::Live);
            let mut quality = session.quality().0;
            quality.max_bitrate_kbps = app.config.max_bitrate_kbps;
            session.set_quality(quality);
            session.finish_inert_switch(true);
            app.stream = Stream::Live(Box::new(session));
            app.sync_choice();
            assert_eq!(app.config.max_bitrate_kbps, 20_000);
            let Stream::Live(session) = &app.stream else { unreachable!() };
            quality.max_bitrate_kbps = 12_500;
            session.set_quality(quality);
            session.finish_inert_switch(true);
            app.sync_choice();
            assert_eq!(app.config.max_bitrate_kbps, 12_500);
        }
    }

    #[test]
    fn vps_quality_control_offers_only_publishable_rates() {
        let mut app = vps_with_a_lower_limit(Phase::Live);
        app.sync_choice();
        click(&mut app, "Qualidade: 1080p · 60 fps · até 9 Mbps");
        let nodes = nodes_at_width(&mut app, SIZE.x);
        let slider = nodes.iter().find(|n| n.role() == egui::accesskit::Role::Slider).unwrap();
        assert_eq!(slider.max_numeric_value(), Some(11.0));
        assert!(shows(&mut app, "Limite da VPS"));
        assert!(!shows(&mut app, "Aguardando métricas de vídeo…"));
    }

    #[test]
    fn live_quality_waits_for_apply_and_persists_only_the_accepted_format() {
        let mut app = ready();
        app.stream = Stream::Live(Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
        click(&mut app, "Qualidade: 1080p · 60 fps · até 11 Mbps");
        click(&mut app, "720p");
        click(&mut app, "30 fps");
        let quality = |app: &KeepApp| match &app.stream {
            Stream::Live(session) => session.quality(),
            _ => panic!("a live acabou"),
        };
        assert_eq!(quality(&app).0, quality(&app).1, "mudou antes de aplicar");
        click(&mut app, "Aplicar");
        let (requested, active) = quality(&app);
        assert_eq!(requested.resolution.label(), "720p");
        assert_eq!(requested.fps, 30);
        assert_eq!(active.resolution.label(), "1080p");
        assert_eq!(app.config.fps, 60);
        let Stream::Live(session) = &app.stream else { unreachable!() };
        session.finish_inert_switch(true);
        app.sync_choice();
        assert_eq!(app.config.resolution.label(), "720p");
        assert_eq!(app.config.fps, 30);
    }

    #[test]
    fn the_room_total_waits_for_apply_and_does_not_reopen_the_video() {
        let mut app = ready();
        app.stream = Stream::Live(Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
        click(&mut app, "Qualidade: 1080p · 60 fps · até 11 Mbps");
        assert!(shows(&mut app, "Por pessoa") && shows(&mut app, "Sala inteira"));
        app.room_draft = Some(12_000);
        let notice =
            "Com 12 Mbps para a sala, até 8 pessoas recebem imagem. As outras ficam sem vídeo.";
        assert!(shows(&mut app, notice));
        let room = |app: &KeepApp| match &app.stream {
            Stream::Live(session) => session.room_limit(),
            _ => panic!("a live acabou"),
        };
        assert_eq!((room(&app), app.config.room_limit_kbps), (50_000, 50_000));
        click(&mut app, "Aplicar");
        assert_eq!((room(&app), app.config.room_limit_kbps), (12_000, 12_000));
        assert_eq!(app.room_draft, None);
        let Stream::Live(session) = &app.stream else { unreachable!() };
        assert_eq!(session.quality().0, session.quality().1, "pediu outro vídeo à toa");
    }

    #[test]
    fn the_vps_mode_has_no_room_total() {
        let mut app = vps_ready();
        app.config.room_limit_kbps = 5_000;
        click(&mut app, "Qualidade: 1080p · 60 fps · até 5 Mbps");
        assert!(shows(&mut app, "Sala inteira"));
        click(&mut app, "Modo VPS");
        assert!(!shows(&mut app, "Sala inteira"));
        assert!(shows(&mut app, "Qualidade: 1080p · 60 fps · até 11 Mbps"));
        assert_eq!(app.config.room_limit_kbps, 5_000);

        let mut app = vps_with_a_lower_limit(Phase::Live);
        app.sync_choice();
        click(&mut app, "Qualidade: 1080p · 60 fps · até 9 Mbps");
        assert!(!shows(&mut app, "Sala inteira"));
    }

    #[test]
    fn settings_can_configure_the_microphone_shortcut_independently() {
        let mut app = ready();
        add_tray(&mut app);
        app.screen = Screen::Settings;
        click(&mut app, "Teclas do atalho do microfone: Ctrl+Shift+F10");
        press(&mut app, Key::F8, Modifiers::CTRL);
        assert!(shows(&mut app, "Teclas do atalho do microfone: Ctrl+F8"));
        assert!(shows(&mut app, "Teclas do atalho: Ctrl+Shift+F9"));
    }

    #[test]
    fn settings_offer_audio_controls_before_signing_in() {
        let mut app = app_without_tasks();
        app.screen = Screen::Settings;
        assert!(shows(&mut app, "Som dos programas: ligado, 100%"));
        assert!(shows(&mut app, "Microfone: desligado, 100%"));
    }

    #[test]
    fn double_clicking_the_program_control_mutes_and_closes_its_popup() {
        let mut app = ready();
        let at = position(&mut app, "Som dos programas: ligado, 100%");
        click_at(&mut app, at);
        assert!(shows(&mut app, "Volume dos programas"));
        click_at(&mut app, at);
        assert!(app.config.audio.programs_muted);
        assert_eq!(app.config.audio.volume, 100);
        assert!(!shows(&mut app, "Volume dos programas"));
    }

    #[test]
    fn audio_popups_have_independent_sliders_and_toggles_in_settings_too() {
        let mut app = ready();
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.volume = 175;
        app.config.audio.microphone_volume = 65;
        app.screen = Screen::Settings;

        focus(&mut app, "Som dos programas: ligado, 175%");
        press(&mut app, Key::Enter, Modifiers::NONE);
        assert!(nodes_at_width(&mut app, SIZE.x).iter().any(|node| {
            node.role() == egui::accesskit::Role::Slider
                && node.label() == Some("Volume dos programas")
        }));
        assert!(!shows(&mut app, "Volume do microfone"));
        click(&mut app, "Enviar som dos programas");
        assert!(app.config.audio.programs_muted);
        assert_eq!(app.config.audio.volume, 175);
        assert!(!app.config.audio.microphone);
        assert!(shows(&mut app, "Som dos programas: desligado, 175%"));

        click(&mut app, "Microfone: desligado, 65%");
        assert!(!shows(&mut app, "Volume dos programas"));
        assert!(nodes_at_width(&mut app, SIZE.x).iter().any(|node| {
            node.role() == egui::accesskit::Role::Slider
                && node.label() == Some("Volume do microfone")
        }));
        click(&mut app, "Incluir meu microfone");
        assert!(app.config.audio.microphone);
        assert!(app.config.audio.programs_muted);
        assert_eq!(app.config.audio.microphone_volume, 65);
        assert!(shows(&mut app, "Microfone: ligado, 65%"));

        focus(&mut app, "Volume do microfone");
        press(&mut app, Key::ArrowRight, Modifiers::NONE);
        assert_eq!(app.config.audio.microphone_volume, 70);
        assert_eq!(app.config.audio.volume, 175);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!shows(&mut app, "Volume do microfone"));
        assert_eq!(app.screen, Screen::Settings);
        assert_eq!(app.config.audio.mode, AudioMode::SystemExcept);

        click(&mut app, "Som dos programas: desligado, 175%");
        click(&mut app, "Enviar som dos programas");
        assert!(!app.config.audio.programs_muted);
        assert_eq!(app.config.audio.volume, 175);
    }

    #[test]
    fn enabled_audio_at_zero_is_described_as_silent_in_the_rail_and_popup() {
        let mut app = ready();
        app.config.audio.volume = 0;
        click(&mut app, "Som dos programas: sem som, 0%");
        assert!(shows(&mut app, "Sem som"));
        assert!(!app.config.audio.programs_muted);
    }

    #[test]
    fn the_app_to_exclude_is_aligned_with_its_label() {
        use egui::accesskit::Role;

        let mut app = ready();
        app.config.audio.mode = AudioMode::SystemExcept;
        theme(&app.mailbox.context);
        let size = egui::vec2(440.0, 560.0);
        for _ in 0..3 {
            draw_sized(&mut app, Vec::new(), size);
        }
        let output = draw_sized(&mut app, Vec::new(), size);
        let update = output.platform_output.accesskit_update.unwrap();
        let bounds = |role, text| {
            update
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == role && node.label().or_else(|| node.value()) == Some(text)
                })
                .and_then(|(_, node)| node.bounds())
                .expect("controle sem posição")
        };
        let label = bounds(Role::Label, "Deixar de fora");
        let combo = bounds(Role::ComboBox, "Escolha o app");
        let delta_y = ((label.y0 + label.y1) - (combo.y0 + combo.y1)).abs() / 2.0;
        assert!(label.x1 < combo.x0 && delta_y <= 1.0, "{label:?} {combo:?}");
        let text_center = |name| {
            output
                .shapes
                .iter()
                .find_map(|clipped| {
                    let egui::Shape::Text(text) = &clipped.shape else { return None };
                    (text.galley.job.text == name
                        && clipped.clip_rect.contains_rect(text.visual_bounding_rect()))
                    .then_some(text.pos.y + text.galley.rect.center().y)
                })
                .expect("texto fora do recorte")
        };
        let label_y = text_center("Deixar de fora");
        let combo_y = text_center("Escolha o app");
        assert!((label_y - combo_y).abs() <= 1.0, "{label_y} {combo_y}");
    }

    #[test]
    fn a_long_app_name_is_shortened_and_stays_inside_the_window() {
        let long = format!("{}.exe", "programa-com-nome-enorme-".repeat(4));
        let mut app = ready();
        app.apps = vec![app_entry(&long, true)];
        let name = AudioApp::display_name(&long);
        let (left, right) = spans_at_width(&mut app, &name, 440.0)[0];
        assert!(left >= 0.0 && right <= 440.0 - 22.0, "{left}..{right}");
    }

    #[test]
    fn the_audio_buttons_stay_outside_the_scrollable_list() {
        let size = egui::vec2(500.0, 760.0);
        let mut app = ready();
        app.apps = (0..30).map(|i| app_entry(&format!("app{i:02}.exe"), false)).collect();
        let speaker = "Som dos programas: ligado, 100%";
        let microphone = "Microfone: desligado, 100%";
        let at = |app: &mut KeepApp, label| rects_at(app, label, size)[0];
        for marked in [false, true] {
            if marked {
                app.config.audio.apps.insert("app00.exe".into());
            }
            for mode in [AudioMode::Apps, AudioMode::System, AudioMode::SystemExcept] {
                app.config.audio.mode = mode;
                let speaker = at(&mut app, speaker);
                let mic = at(&mut app, microphone);
                let settings = at(&mut app, "Configurações");
                assert!(speaker.bottom() <= mic.top(), "{speaker:?} {mic:?}");
                assert!(mic.bottom() <= settings.top(), "{mic:?} {settings:?}");
                assert!(speaker.right() < 68.0 && mic.right() < 68.0);
            }
        }
    }

    #[test]
    fn in_the_smallest_window_the_app_list_keeps_a_usable_height() {
        let size = egui::vec2(440.0, 560.0);
        let mut app = ready();
        app.apps = (0..30).map(|i| app_entry(&format!("app{i:02}.exe"), false)).collect();
        let first = rects_at(&mut app, "App00", size)[0];
        let warning = rects_at(&mut app, "Nenhum app marcado para transmitir som.", size)[0];
        assert!(warning.top() - first.top() >= 75.0, "{first:?} {warning:?}");
    }

    #[test]
    fn the_list_says_what_goes_along_with_a_marked_app() {
        let warning = "Chrome também transmite: Discord";
        let mut app = ready();
        app.apps = vec![app_entry("chrome.exe", true), app_entry("discord.exe", true)];
        carry(&mut app, "chrome.exe", &["discord.exe"]);
        assert!(!shows(&mut app, warning), "nada marcado");
        mark(&mut app, &["chrome.exe"]);
        assert!(shows(&mut app, warning));
        mark(&mut app, &["chrome.exe", "discord.exe"]);
        assert!(!shows(&mut app, warning), "os dois marcados");
        mark(&mut app, &["discord.exe"]);
        assert!(!shows(&mut app, warning), "só o que foi aberto");
        // Fora desse modo, a lista de marcados não vale.
        mark(&mut app, &["chrome.exe"]);
        app.config.audio.mode = AudioMode::System;
        assert!(!shows(&mut app, warning));
    }

    #[test]
    fn a_silent_marked_app_warns_too_and_is_not_called_closed() {
        for (exe, name) in [("chrome.exe", "Chrome"), ("explorer.exe", "Explorer")] {
            let mut app = ready();
            // Marcado ontem; hoje está aberto, mas quem toca é o Discord que ele abriu.
            app.apps = vec![app_entry("discord.exe", true)];
            mark(&mut app, &[exe]);
            assert!(shows(&mut app, "FECHADO"), "{name} fechado de verdade");
            carry(&mut app, exe, &["discord.exe"]);
            assert!(shows(&mut app, &format!("{name} também transmite: Discord")));
            assert!(shows(&mut app, name));
            assert!(!shows(&mut app, "FECHADO"), "{name}");
        }
    }

    #[test]
    fn with_the_programs_muted_nothing_goes_along() {
        let warning = "Chrome também transmite: Discord";
        let mut app = ready();
        carry(&mut app, "chrome.exe", &["discord.exe"]);
        mark(&mut app, &["chrome.exe"]);
        for _ in 0..2 {
            app.config.audio.programs_muted = true;
            assert!(!shows(&mut app, warning));
            app.config.audio.programs_muted = false;
            assert!(shows(&mut app, warning));
            // Na revisão vale o mesmo.
            app.open_review();
        }
    }

    #[test]
    fn the_review_says_what_goes_along_with_a_marked_app() {
        let warning = "Chrome também transmite: Discord";
        let mut app = ready();
        carry(&mut app, "chrome.exe", &["discord.exe"]);
        mark(&mut app, &["chrome.exe"]);
        click(&mut app, "Conferir");
        assert!(shows(&mut app, "O QUE VAI AO AR?"));
        assert!(shows(&mut app, "Chrome") && shows(&mut app, warning));
        // O aviso não tira o clique da linha.
        let at = position(&mut app, warning);
        click_at(&mut app, at);
        assert!(!app.review_open);
        // Com uma troca pendente, a linha já fala de outro som.
        app.open_review();
        app.audio_draft = Some(crate::ui::ExclusionDraft { target: Some("discord.exe".into()) });
        assert!(!shows(&mut app, warning));
        app.audio_draft = None;
        app.config.audio.mode = AudioMode::System;
        assert!(!shows(&mut app, warning));
    }

    #[test]
    fn a_helper_of_the_marked_app_is_not_another_program() {
        let mut app = ready();
        carry(&mut app, "steam.exe", &["steamwebhelper.exe"]);
        carry(&mut app, "explorer.exe", &["steam.exe", "steamwebhelper.exe"]);
        carry(&mut app, "launcher.exe", &["steamwebhelper.exe"]);
        let warned = |app: &mut KeepApp| texts(app).iter().any(|text| text.contains("transmite"));
        mark(&mut app, &["steam.exe"]);
        assert!(!warned(&mut app));
        // Continua sendo da Steam, já marcada, quando outro marcado abriu os dois.
        mark(&mut app, &["steam.exe", "explorer.exe"]);
        assert!(!warned(&mut app));
        // O que não é dela segue avisado.
        carry(&mut app, "steam.exe", &["jogo.exe", "steamwebhelper.exe"]);
        mark(&mut app, &["steam.exe"]);
        assert!(shows(&mut app, "Steam também transmite: Jogo"));
        // Para quem não é a Steam, ele é outro programa.
        mark(&mut app, &["launcher.exe"]);
        assert!(shows(&mut app, "Launcher também transmite: Steamwebhelper"));
        // Um programa cujo nome só começa igual é outro programa.
        carry(&mut app, "obs.exe", &["obsidian.exe"]);
        mark(&mut app, &["obs.exe"]);
        assert!(shows(&mut app, "Obs também transmite: Obsidian"));
        // O nome igual ao de um marcado não basta: precisa ter sido aberto por ele.
        carry(&mut app, "steam.exe", &[]);
        mark(&mut app, &["steam.exe", "launcher.exe"]);
        assert!(shows(&mut app, "Launcher também transmite: Steamwebhelper"));
    }

    #[test]
    fn several_marked_apps_share_one_warning() {
        let mut app = ready();
        carry(&mut app, "chrome.exe", &["discord.exe", "whatsapp.root.exe"]);
        carry(&mut app, "steam.exe", &["discord.exe", "jogo.exe"]);
        carry(&mut app, "epic.exe", &["musica.exe", "steam.exe"]);
        mark(&mut app, &["chrome.exe", "steam.exe"]);
        assert!(shows(&mut app, "Chrome e Steam também transmitem: Discord, Jogo, Whatsapp"));
        // Um app já marcado não é novidade.
        mark(&mut app, &["chrome.exe", "steam.exe", "epic.exe"]);
        assert!(shows(
            &mut app,
            "3 apps marcados também transmitem: Discord, Jogo, Musica, Whatsapp"
        ));
    }

    /// Tudo o que está pintado na tela, neste tamanho.
    fn painted(app: &mut KeepApp, size: egui::Vec2) -> Vec<(String, bool)> {
        for _ in 0..3 {
            draw_sized(app, Vec::new(), size);
        }
        let shapes = draw_sized(app, Vec::new(), size).shapes;
        let texts = shapes.iter().filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((text.galley.job.text.clone(), text.galley.elided)),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn a_long_warning_keeps_two_lines_and_moves_no_control() {
        let size = egui::vec2(440.0, 560.0);
        let mut app = ready();
        app.apps = many_apps();
        let line = rects_at(&mut app, "Nenhum app marcado para transmitir som.", size)[0].height();
        let start = rects_at(&mut app, START, size)[0];
        let carried: Vec<_> = (1..30).map(|i| format!("app{i:02}.exe")).collect();
        app.apps[0] = app_entry("explorer.exe", true);
        carry(&mut app, "explorer.exe", &carried.iter().map(String::as_str).collect::<Vec<_>>());
        mark(&mut app, &["explorer.exe"]);
        let names: Vec<_> = (1..30).map(|i| format!("App{i:02}")).collect();
        // O texto inteiro continua valendo para leitores de tela.
        let full = format!("Explorer também transmite: {}", names.join(", "));
        let warning = rects_at(&mut app, &full, size)[0];
        assert!(warning.height() <= line * 2.0 + 1.0, "{warning:?}, linha de {line}");
        assert!(warning.bottom() <= start.top() && warning.right() <= 440.0, "{warning:?}");
        assert_eq!(rects_at(&mut app, START, size)[0], start);
        let first = rects_at(&mut app, "Explorer", size)[0];
        assert!(warning.top() - first.top() >= 60.0, "{first:?} {warning:?}");
        // À vista, em vez de reticências, quantos ficaram sem nome.
        for review in [false, true] {
            app.review_open = review;
            let shown = painted(&mut app, size);
            let (text, elided) =
                shown.iter().find(|(text, _)| text.starts_with("Explorer também")).unwrap();
            let (listed, missing) = text.rsplit_once(" e mais ").expect(text);
            let listed = listed.split(", ").count();
            assert!(listed > 1 && !elided, "{text}");
            assert_eq!(listed + missing.parse::<usize>().unwrap(), 29, "{text}");
        }
    }

    #[test]
    fn names_too_long_for_the_warning_are_counted() {
        let size = egui::vec2(440.0, 560.0);
        let mut app = ready();
        let long = |first: &str| format!("{first}{}.exe", "comprido".repeat(20));
        carry(&mut app, "explorer.exe", &[&long("a"), &long("b")]);
        mark(&mut app, &["explorer.exe"]);
        let shown = painted(&mut app, size);
        let expected = ("Explorer também transmite: 2 programas".to_owned(), false);
        assert!(shown.contains(&expected), "{shown:?}");
    }

    #[test]
    fn scrolling_the_smallest_window_does_not_stretch_the_app_list() {
        let size = egui::vec2(440.0, 560.0);
        let mut app = ready();
        let height = |app: &mut KeepApp| {
            let heading = rects_at(app, "\u{c1}UDIO, WASAPI", size)[0];
            let warning = "Nenhum app marcado para transmitir som.";
            rects_at(app, warning, size)[0].top() - heading.top()
        };
        let before = height(&mut app);
        let over_the_page = egui::pos2(250.0, 200.0);
        draw_sized(&mut app, vec![egui::Event::PointerMoved(over_the_page)], size);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::default(),
        };
        draw_sized(&mut app, vec![wheel], size);
        for _ in 0..60 {
            draw_sized(&mut app, Vec::new(), size);
        }
        assert_eq!(height(&mut app), before);
    }

    /// Leva o foco do teclado à linha do app, como um leitor de tela faria.
    fn focus_app(app: &mut KeepApp, name: &str, size: egui::Vec2) {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        for _ in 0..3 {
            draw_sized(app, Vec::new(), size);
        }
        let output = draw_sized(app, Vec::new(), size);
        let update = output.platform_output.accesskit_update.expect("árvore");
        let (target, _) =
            update.nodes.iter().find(|(_, node)| node.label() == Some(name)).expect("o app");
        let focus = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: *target,
            data: None,
        });
        draw_sized(app, vec![focus], size);
    }

    fn many_apps() -> Vec<AudioApp> {
        (0..30).map(|i| app_entry(&format!("app{i:02}.exe"), false)).collect()
    }

    #[test]
    fn the_keyboard_stays_on_the_same_app_when_the_list_reorders() {
        let mut app = ready();
        app.apps = vec![app_entry("alfa.exe", false), app_entry("beta.exe", false)];
        focus_app(&mut app, "Beta", SIZE);
        press(&mut app, Key::Space, Modifiers::NONE);
        assert_eq!(Vec::from_iter(&app.config.audio.apps), ["beta.exe"]);
        // Marcado, o Beta subiu para cima do Alfa; o foco vai junto.
        press(&mut app, Key::Space, Modifiers::NONE);
        assert!(app.config.audio.apps.is_empty(), "{:?}", app.config.audio.apps);
    }

    #[test]
    fn the_wheel_scrolls_away_from_the_focused_app() {
        let size = egui::vec2(500.0, 760.0);
        let mut app = ready();
        app.apps = many_apps();
        focus_app(&mut app, "App00", size);
        let before = rects_at(&mut app, "App00", size)[0];
        draw_sized(&mut app, vec![egui::Event::PointerMoved(before.center())], size);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -300.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::default(),
        };
        draw_sized(&mut app, vec![wheel], size);
        for _ in 0..60 {
            draw_sized(&mut app, Vec::new(), size);
        }
        let after = rects_at(&mut app, "App00", size);
        assert!(
            after.first().is_none_or(|after| after.top() < before.top() - 100.0),
            "a lista voltou para o app focado: {before:?} {after:?}"
        );
    }

    #[test]
    fn a_focused_app_that_moves_is_scrolled_back_into_sight() {
        let size = egui::vec2(500.0, 760.0);
        let mut app = ready();
        app.apps = many_apps();
        focus_app(&mut app, "App29", size);
        for _ in 0..60 {
            draw_sized(&mut app, Vec::new(), size);
        }
        let bottom = rects_at(&mut app, "App29", size)[0];
        press(&mut app, Key::Space, Modifiers::NONE);
        for _ in 0..60 {
            draw_sized(&mut app, Vec::new(), size);
        }
        // Foi para o topo, em MARCADOS: precisa continuar à vista, abaixo do seletor.
        let moved = rects_at(&mut app, "App29", size)[0];
        let heading = rects_at(&mut app, "ÁUDIO, WASAPI", size)[0];
        assert!(moved.top() > heading.bottom() && moved.top() < bottom.top(), "{moved:?}");
    }

    #[test]
    fn marking_an_app_in_the_list_keeps_it_in_the_selection() {
        let mut app = ready();
        app.apps = vec![app_entry("jogo.exe", true)];
        click(&mut app, "Jogo");
        assert!(app.config.audio.apps.contains("jogo.exe"));
        click(&mut app, "Jogo");
        assert!(app.config.audio.apps.is_empty());
    }

    #[test]
    fn a_webview_mark_from_an_older_version_can_be_removed() {
        let mut app = ready();
        app.apps = vec![app_entry("whatsapp.root.exe", true)];
        app.config.audio.apps = ["msedgewebview2.exe".to_owned()].into();
        assert!(shows(&mut app, "Whatsapp"));
        assert!(shows(&mut app, "FECHADO"));
        click(&mut app, "Msedgewebview2");
        assert!(app.config.audio.apps.is_empty());
        assert!(!shows(&mut app, "Msedgewebview2"));
    }

    #[test]
    fn the_start_button_starts_once_and_gives_way_to_the_wait() {
        let mut app = ready();
        let button = position(&mut app, START);
        click_at(&mut app, button);
        assert_eq!(started(), ["start"]);
        assert!(matches!(app.stream, Stream::Starting));
        assert!(shows(&mut app, "Preparando a transmissão…"));
        assert!(!shows(&mut app, START));
        // Outro clique no mesmo lugar não pede uma segunda.
        click_at(&mut app, button);
        assert!(started().is_empty());
    }

    #[test]
    fn the_settings_keep_the_rail_but_not_the_footer_or_the_server_bar() {
        let mut app = ready();
        click(&mut app, "Configurações");
        assert!(has_button(&mut app, "Central de Transmissão"));
        assert!(has_button(&mut app, "Configurações"));
        assert!(!shows(&mut app, START));
        assert!(!shows(&mut app, "Servidor A"), "a barra do servidor é da tela inicial");
        // O cabeçalho é uma barra de largura toda, por cima da barra lateral, com a seta na
        // coluna das fotos.
        let back = rects_at(&mut app, "Voltar (Esc)", SIZE)[0];
        assert_eq!(back.center().x, 36.0, "{back:?}");
        let home = rects_at(&mut app, "Central de Transmissão", SIZE)[0];
        assert!(back.bottom() < home.top(), "{back:?} {home:?}");
        let about = concat!("SOBRE, v", env!("CARGO_PKG_VERSION"));
        let order = ["CONTA", "DISCORD", "ATALHO", "JANELA E SONS", about]
            .map(|title| position(&mut app, title).y);
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
        click(&mut app, "Central de Transmissão");
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn a_long_shortcut_does_not_run_under_the_restore_button() {
        let mut app = ready();
        add_tray(&mut app);
        app.config.hotkey = true;
        app.config.hotkey_keys = "Ctrl+Shift+PageDown".parse().unwrap();
        click(&mut app, "Configurações");
        let size = eframe::egui::vec2(440.0, SIZE.y);
        let label = format!("Teclas do atalho: {}", app.config.hotkey_keys);
        let keys = rects_at(&mut app, &label, size)[0];
        let restore = rects_at(&mut app, "Restaurar", size)[0];
        assert!(!keys.intersects(restore), "{keys:?} {restore:?}");
        assert!(restore.right() <= 440.0, "{restore:?}");
    }

    #[test]
    fn the_settings_text_starts_where_the_stream_screen_text_does() {
        let mut app = ready();
        let stream = rects_at(&mut app, "TELA, MONITOR", SIZE)[0];
        click(&mut app, "Configurações");
        let settings = rects_at(&mut app, "CONTA", SIZE)[0];
        assert_eq!((settings.left(), settings.right()), (stream.left(), stream.right()));
    }

    #[test]
    fn the_settings_button_opens_and_closes_the_settings() {
        let mut app = ready();
        click(&mut app, "Configurações");
        assert_eq!(app.screen, Screen::Settings);
        click(&mut app, "Configurações");
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn the_settings_button_is_announced_as_selected_while_in_them() {
        let mut app = ready();
        assert_eq!(settings_button_toggled(&mut app), Some(false));
        click(&mut app, "Configurações");
        assert_eq!(settings_button_toggled(&mut app), Some(true));
    }

    fn settings_button_toggled(app: &mut KeepApp) -> Option<bool> {
        for _ in 0..3 {
            draw(app, Vec::new());
        }
        let output = draw(app, Vec::new());
        let update = output.platform_output.accesskit_update.expect("árvore para leitores de tela");
        let button = update.nodes.iter().find(|(_, node)| node.label() == Some("Configurações"));
        let toggled = button.expect("o botão").1.toggled();
        toggled.map(|state| state == eframe::egui::accesskit::Toggled::True)
    }

    #[test]
    fn the_restore_button_below_the_keys_still_restores() {
        let mut app = ready();
        add_tray(&mut app);
        app.config.hotkey = true;
        app.config.hotkey_keys = "Ctrl+Shift+PageDown".parse().unwrap();
        click(&mut app, "Configurações");
        let size = eframe::egui::vec2(440.0, SIZE.y);
        let at = rects_at(&mut app, "Restaurar", size)[0].center();
        let button = |pressed| eframe::egui::Event::PointerButton {
            pos: at,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw_sized(&mut app, vec![eframe::egui::Event::PointerMoved(at)], size);
        draw_sized(&mut app, vec![button(true)], size);
        draw_sized(&mut app, vec![button(false)], size);
        assert_eq!(app.config.hotkey_keys, Hotkey::default());
    }

    #[test]
    fn the_settings_button_is_as_big_as_the_avatars() {
        let mut app = ready();
        let button = rects_at(&mut app, "Configurações", SIZE)[0];
        assert_eq!((button.width(), button.height()), (42.0, 42.0));
    }

    #[test]
    fn on_air_the_settings_show_a_live_badge_that_goes_back() {
        let mut app = ready();
        click(&mut app, "Configurações");
        assert!(!has_button(&mut app, LIVE_BADGE));
        on_air(&mut app);
        assert!(!shows(&mut app, STOP));
        click(&mut app, LIVE_BADGE);
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn the_shortcut_keys_are_shown_as_keys_and_still_wait_for_a_new_one() {
        let mut app = ready();
        add_tray(&mut app);
        app.config.hotkey = true;
        click(&mut app, "Configurações");
        click(&mut app, "Teclas do atalho: Ctrl+Shift+F9");
        assert!(app.capturing);
        assert!(shows(&mut app, "Esc cancela"));
    }

    #[test]
    fn the_owner_sections_start_closed_with_a_summary() {
        let mut app = settings_of(true);
        app.usage = Some((
            Instant::now(),
            Ok(RelayUsage {
                state: RelayState::Ok,
                used_bytes: Some(20_000_000_000),
                limit_bytes: 1_000_000_000_000,
                window_days: 31,
                owner: true,
            }),
        ));
        app.report = Some(Ok(RelayReport {
            state: RelayState::Ok,
            days: 31,
            total_bytes: 41_000_000_000,
            unattributed_bytes: 0,
            hosts: Vec::new(),
        }));
        shows(&mut app, OWNER_PANEL);
        owner_answers(&mut app, Ok(vec![asked_by_someone("5", "Servidor E")]));
        assert!(shows(&mut app, OWNER_PANEL));
        assert!(has_button(&mut app, "Cloudflare TURN: 980 GB disponíveis"));
        assert!(has_button(&mut app, "Consumo por live: 31 dias · 41,0 GB"));
        assert!(has_button(&mut app, "Servidores do Keep: 1 pedido"));
        assert!(!shows(&mut app, "Franquia de retransmissão"));
        assert!(!has_button(&mut app, APPROVE));
        click(&mut app, "Cloudflare TURN: 980 GB disponíveis");
        assert!(shows(&mut app, "Franquia de retransmissão"));
        click(&mut app, "Cloudflare TURN: 980 GB disponíveis");
        assert!(!shows(&mut app, "Franquia de retransmissão"));
    }

    #[test]
    fn the_server_options_cover_the_window_too() {
        let mut app = options_of(mine(TurnSource::None));
        assert!(!has_button(&mut app, "Central de Transmissão"));
        assert!(!has_button(&mut app, "Configurações"));
        assert!(!shows(&mut app, START));
        on_air(&mut app);
        click(&mut app, LIVE_BADGE);
        assert_eq!(app.screen, Screen::Stream);
        assert!(app.guild_admin.is_none());
    }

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

    #[test]
    fn a_click_in_the_first_half_does_not_reach_the_screen_that_is_leaving() {
        let mut app = ready();
        let chip = position(&mut app, "Avisar no chat");
        let before = app.config.announce;
        app.animations = true;
        click(&mut app, "Configurações");
        click_at(&mut app, chip);
        assert_eq!(app.config.announce, before);
        wait(&mut app, 0.5);
        assert!(app.transition.is_none());
        assert_eq!(app.screen, Screen::Settings);
    }

    #[test]
    fn the_screen_that_is_leaving_is_not_greyed_out() {
        let mut app = ready();
        app.animations = true;
        click(&mut app, "Configurações");
        assert!(is_enabled(&mut app, "Conta"));
        assert!(app.transition.is_some());
    }

    #[test]
    fn a_key_in_the_first_half_does_not_reach_the_screen_that_is_leaving() {
        let mut app = ready();
        focus(&mut app, "Avisar no chat");
        let before = app.config.announce;
        app.animations = true;
        let now = app.mailbox.context.input(|input| input.time);
        app.go_to(Screen::Settings, now);
        press(&mut app, Key::Space, Modifiers::NONE);
        assert_eq!(app.config.announce, before);
    }

    #[test]
    fn leaving_the_server_options_never_shows_them_empty() {
        let mut app = options_of(mine(TurnSource::None));
        paste_token(&mut app, "segredo");
        app.animations = true;
        click(&mut app, "Voltar (Esc)");
        assert!(app.guild_admin.is_none() && !field_remembers(&app));
        assert!(app.transition.is_some());
        assert!(!has_button(&mut app, "Voltar (Esc)"), "já é a tela de destino");
    }

    #[test]
    fn leaving_with_the_transition_does_not_ask_the_owner_list_again() {
        let mut app = owner_area(Vec::new());
        app.animations = true;
        click(&mut app, "Voltar (Esc)");
        wait(&mut app, 0.5);
        assert!(started().is_empty());
    }

    #[test]
    fn the_settings_open_and_close_with_the_buttons_and_esc() {
        let mut app = ready();
        click(&mut app, "Configurações");
        assert_eq!(app.screen, Screen::Settings);
        assert!(!shows(&mut app, START), "iniciar é só na tela principal");
        click(&mut app, "Voltar (Esc)");
        assert_eq!(app.screen, Screen::Stream);
        click(&mut app, "Configurações");
        assert_eq!(app.screen, Screen::Settings);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn esc_closes_an_open_explanation_before_leaving_the_settings() {
        let explanation = "Quem abrir o seu perfil consegue entrar na sala.";
        let mut app = ready();
        click(&mut app, "Configurações");
        click(&mut app, &format!("Ajuda: {explanation}"));
        assert!(shows(&mut app, explanation));
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!shows(&mut app, explanation));
        assert_eq!(app.screen, Screen::Settings);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn while_a_shortcut_is_being_chosen_the_keys_belong_to_it() {
        let mut app = ready();
        add_tray(&mut app);
        let before = app.config.hotkey_keys;
        app.config.hotkey = true;
        click(&mut app, "Configurações");
        let field = format!("Teclas do atalho: {before}");
        click(&mut app, &field);
        assert!(shows(&mut app, "Esc cancela"));
        // O Esc desiste da escolha e fica nas Configurações.
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!app.capturing);
        assert_eq!((app.screen, app.config.hotkey_keys), (Screen::Settings, before));
        click(&mut app, &field);
        press(&mut app, Key::F8, Modifiers::CTRL);
        assert!(!app.capturing);
        assert_eq!(app.config.hotkey_keys, Hotkey::new(true, false, false, "F8").unwrap());
        assert_eq!(app.screen, Screen::Settings);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn a_remembered_window_that_is_not_open_is_said_on_screen() {
        let notice = "“Jogo” não está disponível: o Monitor 1 inteiro está selecionado.";
        let mut app = app_with_recorded_tasks();
        app.config.source = Some(game());
        sign_in(&mut app);
        assert!(shows(&mut app, notice));
        open_windows(vec![window(2, "Jogo")]);
        click(&mut app, "Atualizar a lista");
        assert_eq!(app.source, Some(SourceId::Window(2)));
        assert!(!shows(&mut app, notice));
    }

    #[test]
    fn a_stream_is_stopped_from_the_settings_through_the_live_badge() {
        let mut app = ready();
        on_air(&mut app);
        click(&mut app, "Configurações");
        click(&mut app, LIVE_BADGE);
        click(&mut app, STOP);
        assert_eq!(started(), ["stop"]);
        assert!(matches!(app.stream, Stream::Stopping(_)));
        assert!(shows(&mut app, "Encerrando…"));
    }

    #[test]
    fn the_tray_and_the_shortcut_start_and_stop_like_the_buttons() {
        let mut app = ready();
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
        assert!(matches!(app.stream, Stream::Starting));
        from_the_tray(&mut app);
        assert!(started().is_empty(), "já está começando");
        on_air(&mut app);
        from_the_tray(&mut app);
        assert_eq!(started(), ["stop"]);
        assert!(matches!(app.stream, Stream::Stopping(_)));
    }

    #[test]
    fn ux_exclusion_start_checks_all_paths() {
        let reason = keep::config::EXCEPT_REQUIRED;
        for except in [None, Some(""), Some("   ")] {
            // Botão: a seleção salva sem alvo desabilita o início e diz por quê.
            let mut app = ready();
            app.config.audio.mode = AudioMode::SystemExcept;
            app.config.audio.except = except.map(str::to_owned);
            assert!(!is_enabled(&mut app, START), "{except:?}");
            assert!(shows(&mut app, reason), "{except:?}");
            assert!(started().is_empty());

            // Bandeja e atalho: o mesmo pedido recusa com o mesmo texto.
            from_the_tray(&mut app);
            assert_eq!(app.error.as_deref(), Some(reason), "{except:?}");
            assert!(matches!(app.stream, Stream::Idle));
            assert!(started().is_empty(), "{except:?}");

            // Qualquer chamada direta a start_stream também recusa.
            app.error = None;
            app.start_stream();
            assert_eq!(app.error.as_deref(), Some(reason), "{except:?}");
            assert!(matches!(app.stream, Stream::Idle));
            assert!(started().is_empty(), "{except:?}");
        }

        // A configuração válida ainda inicia, pelo botão e pela bandeja.
        let mut app = ready();
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.except = Some("discord.exe".to_owned());
        assert!(is_enabled(&mut app, START));
        assert!(!shows(&mut app, reason));
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
        assert!(matches!(app.stream, Stream::Starting));

        // Durante a live, Parar segue disponível mesmo com a seleção inválida.
        let mut app = ready();
        on_air(&mut app);
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.except = None;
        assert!(is_enabled(&mut app, STOP));
        from_the_tray(&mut app);
        assert_eq!(started(), ["stop"]);
        assert!(matches!(app.stream, Stream::Stopping(_)));
    }

    /// A seleção que o motor lê, copiada com a trava já solta.
    fn shared_selection(app: &KeepApp) -> keep::config::AudioSelection {
        app.selection.lock().unwrap().clone()
    }

    /// Escolhe uma opção numa lista suspensa: abre pelo valor à vista e clica no item.
    fn pick(app: &mut KeepApp, shown: &str, option: &str) {
        click(app, shown);
        let at = button_position(app, option);
        click_at(app, at);
    }

    /// Abre a escolha provisória pela lista de modos.
    fn open_exclusion(app: &mut KeepApp, shown: &str) {
        pick(app, shown, "Tudo, menos um app");
    }

    /// Desliga o som dos programas e liga o microfone pela barra lateral, fechando o
    /// balão com Esc: o primeiro Esc é da lista aberta, não do rascunho.
    fn mute_and_turn_on_the_microphone(app: &mut KeepApp) {
        let audio = &app.config.audio;
        let speaker = format!("Som dos programas: ligado, {}%", audio.volume);
        let microphone = format!("Microfone: desligado, {}%", audio.microphone_volume);
        click(app, &speaker);
        click(app, "Enviar som dos programas");
        click(app, &microphone);
        click(app, "Incluir meu microfone");
        press(app, Key::Escape, Modifiers::NONE);
    }

    fn with_apps(app: &mut KeepApp) {
        app.apps = ["farol.exe", "discord.exe", "spotify.exe"]
            .into_iter()
            .map(|exe| app_entry(exe, true))
            .collect();
    }

    #[test]
    fn ux_exclusion_draft_preserves_current_selection() {
        let mut app = ready();
        with_apps(&mut app);
        app.config.audio.mode = AudioMode::Apps;
        app.config.audio.apps.insert("farol.exe".to_owned());
        app.persist(false);

        open_exclusion(&mut app, "Só os apps marcados");
        app.persist(false);
        assert_eq!(app.config.audio.mode, AudioMode::Apps, "abrir não troca o modo");
        assert_eq!(shared_selection(&app).mode, AudioMode::Apps);
        assert!(shows(&mut app, "Em uso · Farol"));

        pick(&mut app, "Escolha o app", "Discord");
        app.persist(false);
        assert_eq!(app.config.audio.mode, AudioMode::Apps, "escolher não aplica");
        assert_eq!(app.config.audio.except, None);
        assert!(shows(&mut app, "Ao aplicar, entra o som do PC, exceto Discord."));

        mute_and_turn_on_the_microphone(&mut app);
        app.persist(false);
        assert!(has_button(&mut app, "Aplicar"), "o Esc fechou o balão, não o rascunho");
        let shared = shared_selection(&app);
        assert_eq!(shared.mode, AudioMode::Apps);
        assert!(shared.programs_muted && shared.microphone, "mudo e mic valem na hora");

        click(&mut app, "Cancelar");
        app.persist(false);
        assert_eq!(app.config.audio.mode, AudioMode::Apps);
        assert_eq!(app.config.audio.except, None);
        assert!(app.config.audio.programs_muted);
        assert!(app.config.audio.microphone);
        assert!(!has_button(&mut app, "Aplicar"));
        let shared = shared_selection(&app);
        assert_eq!(shared, app.config.audio);
    }

    #[test]
    fn ux_exclusion_only_apply_publishes_the_new_mode_and_target() {
        let mut app = ready();
        with_apps(&mut app);
        app.config.audio.mode = AudioMode::Apps;
        app.config.audio.apps.insert("farol.exe".to_owned());
        app.config.audio.except = Some("discord.exe".to_owned());
        app.config.audio.volume = 140;
        app.persist(false);

        // O alvo lembrado é só uma sugestão.
        open_exclusion(&mut app, "Só os apps marcados");
        app.persist(false);
        let shared = shared_selection(&app);
        assert_eq!((shared.mode, shared.except.as_deref()), (AudioMode::Apps, Some("discord.exe")));

        pick(&mut app, "Discord", "Spotify");
        app.persist(false);
        let shared = shared_selection(&app);
        assert_eq!((shared.mode, shared.except.as_deref()), (AudioMode::Apps, Some("discord.exe")));

        mute_and_turn_on_the_microphone(&mut app);
        app.persist(false);
        let shared = shared_selection(&app);
        assert_eq!((shared.mode, shared.except.as_deref()), (AudioMode::Apps, Some("discord.exe")));
        assert!(shared.programs_muted && shared.microphone);

        click(&mut app, "Cancelar");
        app.persist(false);
        let shared = shared_selection(&app);
        assert_eq!((shared.mode, shared.except.as_deref()), (AudioMode::Apps, Some("discord.exe")));
        assert!(shared.apps.contains("farol.exe"));
        assert!(shared.programs_muted && shared.microphone);

        // Reabrir parte de novo do que está gravado, não do rascunho descartado.
        open_exclusion(&mut app, "Só os apps marcados");
        app.persist(false);
        pick(&mut app, "Discord", "Spotify");
        app.persist(false);
        assert_eq!(shared_selection(&app).mode, AudioMode::Apps);
        click(&mut app, "Aplicar");
        app.persist(false);
        let shared = shared_selection(&app);
        assert_eq!(shared.mode, AudioMode::SystemExcept);
        assert_eq!(shared.except.as_deref(), Some("spotify.exe"));
        assert!(shared.apps.contains("farol.exe"));
        assert!(shared.programs_muted && shared.microphone);
        assert_eq!(shared.volume, 140);
        assert_eq!(shared, app.config.audio);
        assert!(!has_button(&mut app, "Aplicar"));

        // Trocar o app de fora avisa quem volta à transmissão, e só aplica no clique.
        pick(&mut app, "Spotify", "Discord");
        app.persist(false);
        assert!(shows(&mut app, "Ao aplicar, Spotify volta à transmissão e Discord fica de fora."));
        assert_eq!(shared_selection(&app).except.as_deref(), Some("spotify.exe"));
        click(&mut app, "Aplicar");
        app.persist(false);
        let shared = shared_selection(&app);
        assert_eq!(
            (shared.mode, shared.except.as_deref()),
            (AudioMode::SystemExcept, Some("discord.exe"))
        );
    }

    #[test]
    fn ux_exclusion_pending_draft_blocks_start_until_cancel() {
        let pending = "Aplique ou cancele a escolha do app que fica de fora antes de transmitir.";
        // Antes válido: a edição bloqueia; Cancelar devolve o início.
        let mut app = ready();
        with_apps(&mut app);
        open_exclusion(&mut app, "Só os apps marcados");
        assert!(!is_enabled(&mut app, START));
        assert!(shows(&mut app, pending));
        from_the_tray(&mut app);
        assert_eq!(app.error.as_deref(), Some(pending));
        assert!(matches!(app.stream, Stream::Idle));
        assert!(started().is_empty());
        click(&mut app, "Cancelar");
        app.error = None;
        assert!(is_enabled(&mut app, START));
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);

        // Antes inválido: Cancelar volta ao bloqueio de antes, até uma escolha válida.
        let required = keep::config::EXCEPT_REQUIRED;
        let mut app = ready();
        with_apps(&mut app);
        app.config.audio.mode = AudioMode::SystemExcept;
        open_exclusion(&mut app, "Tudo, menos um app");
        assert!(!is_enabled(&mut app, "Aplicar"), "sem alvo");
        assert!(shows(&mut app, "Escolha qual app fica de fora para aplicar."));
        assert_eq!(
            app.apply_exclusion(),
            Err("Escolha qual app fica de fora para aplicar.".into())
        );
        click(&mut app, "Cancelar");
        assert!(!is_enabled(&mut app, START));
        assert!(shows(&mut app, required));
        from_the_tray(&mut app);
        assert_eq!(app.error.as_deref(), Some(required));
        pick(&mut app, "Escolha o app", "Discord");
        assert_eq!(app.config.audio.except, None, "a lista só abre o rascunho");
        click(&mut app, "Aplicar");
        assert_eq!(app.config.audio.except.as_deref(), Some("discord.exe"));
        app.error = None;
        assert!(is_enabled(&mut app, START));
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
    }

    #[test]
    fn a_saved_webview_exclusion_asks_for_a_new_choice() {
        let required = keep::config::EXCEPT_REQUIRED;
        let webview = keep::audio::sessions::WEBVIEW_HOST;
        let mut app = ready();
        // O WebView2 sem dono ainda aparece com o nome comum.
        app.apps = vec![app_entry(webview, true), app_entry("whatsapp.root.exe", true)];
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.except = Some(webview.to_owned());
        assert!(!is_enabled(&mut app, START));
        assert!(shows(&mut app, required));
        from_the_tray(&mut app);
        assert_eq!(app.error.as_deref(), Some(required));
        assert!(started().is_empty());
        app.error = None;

        // Escolher de novo o nome comum é recusado, com o motivo.
        let refused = "Msedgewebview2 não pode ficar de fora: vários apps usam esse mesmo \
                       processo. Escolha outro app.";
        pick(&mut app, "Escolha o app", "Msedgewebview2");
        assert!(shows(&mut app, refused));
        assert!(!is_enabled(&mut app, "Aplicar"));
        assert_eq!(app.apply_exclusion(), Err(refused.to_owned()));

        pick(&mut app, "Msedgewebview2", "Whatsapp");
        click(&mut app, "Aplicar");
        assert_eq!(app.config.audio.except.as_deref(), Some("whatsapp.root.exe"));
        assert!(!shows(&mut app, required));
        assert!(is_enabled(&mut app, START));
    }

    #[test]
    fn ux_exclusion_target_is_checked_again_when_applying() {
        let mut app = ready();
        with_apps(&mut app);
        app.config.audio.mode = AudioMode::SystemExcept;
        app.config.audio.except = Some("discord.exe".to_owned());
        app.persist(false);

        // O mesmo app já gravado não tem o que aplicar.
        open_exclusion(&mut app, "Tudo, menos um app");
        assert!(shows(&mut app, "Discord já fica de fora. Escolha outro app ou cancele."));
        assert!(!is_enabled(&mut app, "Aplicar"));

        // O app escolhido fechou antes do clique: nada é gravado e pede outra escolha.
        pick(&mut app, "Discord", "Spotify");
        assert!(is_enabled(&mut app, "Aplicar"));
        app.apps.retain(|entry| entry.exe != "spotify.exe");
        assert_eq!(
            app.apply_exclusion(),
            Err("Spotify não está mais na lista. Escolha outro app.".into())
        );
        assert!(shows(&mut app, "Spotify não está mais na lista. Escolha outro app."));
        assert!(!is_enabled(&mut app, "Aplicar"));
        app.persist(false);
        assert_eq!(shared_selection(&app).except.as_deref(), Some("discord.exe"));

        // Sem separação por app neste Windows, também não aplica.
        with_apps(&mut app);
        app.per_app = false;
        assert!(app.apply_exclusion().is_err());
        assert_eq!(app.config.audio.except.as_deref(), Some("discord.exe"));
    }

    #[test]
    fn ux_exclusion_escape_closes_the_list_then_the_draft() {
        let mut app = ready();
        with_apps(&mut app);
        open_exclusion(&mut app, "Só os apps marcados");
        pick(&mut app, "Escolha o app", "Discord");
        click(&mut app, "Discord");
        assert!(has_button(&mut app, "Spotify"), "a lista abriu");
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!has_button(&mut app, "Spotify"), "o primeiro Esc fecha a lista");
        assert!(has_button(&mut app, "Aplicar"), "o rascunho continua");
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!has_button(&mut app, "Aplicar"));
        assert_eq!(app.config.audio.mode, AudioMode::Apps);
        assert_eq!(app.screen, Screen::Stream);
    }

    #[test]
    fn ux_exclusion_draft_is_dropped_on_server_account_screen_and_exit() {
        // Troca de servidor.
        let mut app = two_servers();
        with_apps(&mut app);
        open_exclusion(&mut app, "Só os apps marcados");
        click(&mut app, "Servidor A");
        assert!(app.audio_draft.is_some(), "abrir a lista não troca o servidor");
        click(&mut app, "Servidor B");
        assert!(app.audio_draft.is_none());
        assert!(is_enabled(&mut app, START));
        assert_eq!(app.config.audio.mode, AudioMode::Apps);

        // Saída da tela.
        open_exclusion(&mut app, "Só os apps marcados");
        click(&mut app, "Configurações");
        assert!(app.audio_draft.is_none());

        // Troca de conta: sair e a sessão restaurada.
        let mut app = ready();
        with_apps(&mut app);
        open_exclusion(&mut app, "Só os apps marcados");
        assert!(app.log_out());
        assert!(app.audio_draft.is_none());
        app.audio_draft = Some(crate::ui::ExclusionDraft::default());
        app.restore_account();
        assert!(app.audio_draft.is_none());

        // Encerramento.
        let mut app = ready();
        with_apps(&mut app);
        open_exclusion(&mut app, "Só os apps marcados");
        eframe::App::on_exit(&mut app, None);
        assert!(app.audio_draft.is_none());
        assert_eq!(app.config.audio.mode, AudioMode::Apps);
    }

    #[test]
    fn ux_exclusion_stop_works_during_the_edit() {
        let mut app = ready();
        with_apps(&mut app);
        on_air(&mut app);
        open_exclusion(&mut app, "Só os apps marcados");
        assert!(has_button(&mut app, "Aplicar"));
        assert!(is_enabled(&mut app, STOP));
        from_the_tray(&mut app);
        assert_eq!(started(), ["stop"]);
        assert!(matches!(app.stream, Stream::Stopping(_)));
        assert_eq!(app.config.audio.mode, AudioMode::Apps);
    }

    #[test]
    fn the_tray_and_the_shortcut_say_why_they_cannot_start() {
        // Ninguém entrou: o aviso do Windows aparece, porque a janela não está à vista.
        let mut app = app_with_recorded_tasks();
        let tray = add_tray(&mut app);
        app.attentive = false;
        from_the_tray(&mut app);
        let sign_in_first = "Abra o Keep e entre com o Discord primeiro.";
        assert_eq!(app.error.as_deref(), Some(sign_in_first));
        assert_eq!(tray.borrow().notices, [sign_in_first]);

        // A janela escolhida está fechada: o monitor que entrou no lugar não vai ao ar.
        let mut app = ready();
        app.config.source = Some(game());
        from_the_tray(&mut app);
        assert_eq!(
            app.error.as_deref(),
            Some("“Jogo” não está disponível. Abra a janela ou inicie a transmissão pelo Keep.")
        );

        // Durante um login ou a escolha do atalho, o pedido é ignorado.
        let mut app = ready();
        app.login = Some(Arc::new(AtomicBool::new(false)));
        from_the_tray(&mut app);
        app.login = None;
        app.capturing = true;
        from_the_tray(&mut app);
        assert!(app.error.is_none());
        assert!(matches!(app.stream, Stream::Idle));
        assert!(started().is_empty());
    }

    #[test]
    fn a_refused_shortcut_is_asked_again_later_and_let_go_while_choosing() {
        let mut app = ready();
        app.config.hotkey = true;
        let tray = add_tray(&mut app);
        tray.borrow_mut().taken = true;
        let keys = Some(app.config.hotkey_keys);
        app.sync_tray();
        app.sync_tray();
        assert_eq!(tray.borrow().hotkeys, [keys], "recusado há pouco");
        click(&mut app, "Configurações");
        assert!(shows(&mut app, TAKEN));

        // O outro programa soltou a combinação; passado o intervalo, o pedido se repete.
        tray.borrow_mut().taken = false;
        app.hotkey_tried = Instant::now().checked_sub(HOTKEY_RETRY);
        app.sync_tray();
        assert_eq!(tray.borrow().hotkeys, [keys, keys]);
        assert!(!shows(&mut app, TAKEN));

        // Enquanto se escolhe outra, o atalho é solto: apertá-lo não pode transmitir.
        let current = format!("Teclas do atalho: {}", app.config.hotkey_keys);
        click(&mut app, &current);
        app.sync_tray();
        assert_eq!(tray.borrow().hotkeys.last(), Some(&None));
    }

    #[test]
    fn receive_updates_the_tray_and_only_registers_an_enabled_shortcut_after_login() {
        let mut app = app_with_recorded_tasks();
        let tray = add_tray(&mut app);
        let context = app.mailbox.context.clone();
        app.config.hotkey = true;
        app.receive(&context);
        assert_eq!(tray.borrow().hotkeys, [None]);

        app.config.hotkey = false;
        sign_in(&mut app);
        app.receive(&context);
        assert_eq!(tray.borrow().hotkeys, [None]);
        app.config.hotkey = true;
        app.receive(&context);
        assert_eq!(tray.borrow().hotkeys, [None, Some(app.config.hotkey_keys)]);
        assert_eq!(tray.borrow().states, [State::SignedOut, State::Idle]);

        from_the_tray(&mut app);
        on_air(&mut app);
        app.receive(&context);
        assert_eq!(tray.borrow().states, [State::SignedOut, State::Idle, State::Busy, State::Live]);
    }

    #[test]
    fn receive_shows_a_failure_to_open_the_live_list_for_a_signed_in_user() {
        let mut app = app_with_recorded_tasks();
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.live_list.problem.is_none());
        sign_in(&mut app);
        app.receive(&context);
        assert_eq!(
            app.live_list.problem.as_deref(),
            Some("Não foi possível abrir a lista de lives.")
        );
    }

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

    #[test]
    fn signing_out_forgets_the_session_through_the_window_system() {
        thread_local! { static FORGOTTEN: Cell<bool> = const { Cell::new(false) }; }
        let mut app = ready();
        app.system.forget_account = || {
            FORGOTTEN.set(true);
            Ok(())
        };
        click(&mut app, "Configurações");
        click(&mut app, "Sair da conta");
        assert!(FORGOTTEN.get());
        assert!(app.account.is_none());
        assert!(shows(&mut app, "Entrar com Discord"));
    }
    #[test]
    fn an_outdated_session_asks_to_sign_in_again() {
        const NOTICE: &str = "Entre de novo para ver seus servidores.";
        let mut app = app_with_recorded_tasks();
        assert!(!shows(&mut app, NOTICE));
        app.system.restore_account = |_| Restored::Outdated;
        app.system.save_account = |_| Ok(());
        app.restore_account();
        assert!(shows(&mut app, NOTICE));
        assert!(shows(&mut app, "Entrar com Discord"));
        assert!(app.error.is_none());

        let attempt = Arc::<AtomicBool>::default();
        app.login = Some(attempt.clone());
        app.mailbox.post(Event::Login(attempt, Ok(Account::preview())));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.account.is_some());
        assert!(!app.relogin_notice);
    }

    #[test]
    fn the_welcome_screen_says_everything_the_login_reads() {
        let mut app = app_with_recorded_tasks();
        assert!(shows(&mut app, "O Keep lê o seu nome, a sua foto e a lista dos seus servidores."));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_ui_preview_never_touches_the_saved_session() {
        let mut app = app_with_recorded_tasks();
        // Restaurar apaga uma sessão antiga demais.
        app.system.restore_account = |_| panic!("a prévia procurou a sessão de verdade");
        app.preview = Some(crate::ui::preview::Preview::new("previa.png".into()));
        app.restore_account();
        assert!(app.account.is_none());
    }

    #[test]
    fn signing_out_reports_if_the_session_cannot_be_removed_from_disk() {
        let mut app = ready();
        app.system.forget_account = || anyhow::bail!("arquivo inacessível");
        click(&mut app, "Configurações");
        click(&mut app, "Sair da conta");
        assert!(app.account.is_none());
        assert!(shows(
            &mut app,
            "Não foi possível remover a sessão salva. Ela pode voltar ao reabrir o Keep."
        ));
    }

    #[test]
    fn a_usage_response_from_a_previous_account_does_not_reach_the_current_screen() {
        let mut app = ready();
        let mut previous = app.account.clone().unwrap();
        previous.user.id = "usuario-anterior".to_owned();
        app.refresh_usage(true);
        let request = app.usage_request.clone().unwrap();
        app.mailbox.post(Event::Usage(
            request,
            Err(anyhow::anyhow!("resposta antiga")),
            Box::new(previous),
        ));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.usage.is_none());
        assert!(app.report.is_none());
    }

    #[test]
    fn the_same_discord_can_sign_back_in_without_waiting_for_the_old_usage_request() {
        let mut app = ready();
        app.refresh_usage(true);
        let request = app.usage_request.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        click(&mut app, "Configurações");
        click(&mut app, "Sair da conta");
        assert!(app.usage_request.is_none());
        assert!(request.load(std::sync::atomic::Ordering::Acquire));
        sign_in(&mut app);
        app.refresh_usage(true);
        let next = app.usage_request.clone().unwrap();
        let context = app.mailbox.context.clone();
        app.mailbox.post(Event::Usage(
            request,
            Err(anyhow::anyhow!("resposta antiga")),
            account.clone(),
        ));
        app.receive(&context);
        assert!(Arc::ptr_eq(app.usage_request.as_ref().unwrap(), &next));
        assert!(app.usage.is_none());
        app.mailbox.post(Event::Usage(next, Err(anyhow::anyhow!("resposta atual")), account));
        app.receive(&context);
        assert!(app.usage_request.is_none());
        assert_eq!(app.usage.unwrap().1.unwrap_err(), "Resposta atual");
    }

    fn owner_usage() -> RelayUsage {
        RelayUsage {
            state: RelayState::Ok,
            used_bytes: Some(20_000_000_000),
            limit_bytes: 750_000_000_000,
            window_days: 31,
            owner: true,
        }
    }

    fn empty_report() -> RelayReport {
        RelayReport {
            state: RelayState::Ok,
            days: 31,
            total_bytes: 0,
            unattributed_bytes: 0,
            hosts: Vec::new(),
        }
    }

    #[test]
    fn the_relay_limit_shows_before_the_report_arrives() {
        let mut app = ready();
        app.refresh_usage(true);
        let request = app.usage_request.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        let context = app.mailbox.context.clone();
        app.mailbox.post(Event::Usage(request.clone(), Ok(owner_usage()), account.clone()));
        app.receive(&context);
        assert!(app.usage.as_ref().unwrap().1.is_ok());
        assert!(app.report.is_none());
        assert!(app.usage_request.is_some(), "o relatório ainda vem");
        app.mailbox.post(Event::Report(request, Ok(empty_report()), account));
        app.receive(&context);
        assert!(app.report.as_ref().unwrap().is_ok());
        assert!(app.usage_request.is_none());
    }

    #[test]
    fn someone_who_is_not_the_owner_waits_for_no_report() {
        let mut app = ready();
        app.refresh_usage(true);
        let request = app.usage_request.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        let context = app.mailbox.context.clone();
        let usage = RelayUsage { owner: false, ..owner_usage() };
        app.mailbox.post(Event::Usage(request, Ok(usage), account));
        app.receive(&context);
        assert!(app.usage_request.is_none());
        assert!(app.report.is_none());
    }

    #[test]
    fn a_report_that_arrives_after_signing_out_is_ignored() {
        let mut app = ready();
        app.refresh_usage(true);
        let request = app.usage_request.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        let context = app.mailbox.context.clone();
        app.mailbox.post(Event::Usage(request.clone(), Ok(owner_usage()), account.clone()));
        app.receive(&context);
        click(&mut app, "Configurações");
        click(&mut app, "Sair da conta");
        app.mailbox.post(Event::Report(request, Ok(empty_report()), account));
        app.receive(&context);
        assert!(app.report.is_none());
    }

    #[test]
    fn a_failed_report_keeps_the_relay_limit_on_screen() {
        let mut app = ready();
        app.refresh_usage(true);
        let request = app.usage_request.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        let context = app.mailbox.context.clone();
        app.mailbox.post(Event::Usage(request.clone(), Ok(owner_usage()), account.clone()));
        app.mailbox.post(Event::Report(request, Err(anyhow::anyhow!("sem rede")), account));
        app.receive(&context);
        assert!(app.usage.as_ref().unwrap().1.is_ok());
        assert_eq!(app.report.as_ref().unwrap().as_ref().unwrap_err(), "Sem rede");
        assert!(app.usage_request.is_none());
    }

    #[test]
    fn a_live_uses_the_configured_presence_and_drops_it_when_disabled() {
        thread_local! {
            static ACTIVITIES: RefCell<Option<mpsc::Receiver<Activity>>> = const { RefCell::new(None) };
        }
        let mut app = ready();
        app.system.start_presence = |_| {
            let (sender, receiver) = mpsc::channel();
            ACTIVITIES.set(Some(receiver));
            Presence::inert(sender)
        };
        app.config.discord_status = true;
        app.config.discord_watch_button = true;
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(ACTIVITIES.with_borrow(Option::is_none));
        on_air(&mut app);
        app.receive(&context);
        let receiver = ACTIVITIES.take().expect("status foi iniciado");
        assert_eq!(
            receiver.try_recv().unwrap(),
            Activity {
                viewers: Some(0),
                started: 0,
                link: Some("https://keep.invalid/s/teste?v=1".to_owned())
            }
        );
        app.config.discord_status = false;
        app.receive(&context);
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn ux_presence_on_the_vps_has_no_audience_count() {
        thread_local! {
            static ACTIVITIES: RefCell<Option<mpsc::Receiver<Activity>>> = const { RefCell::new(None) };
        }
        let mut app = ready();
        app.system.start_presence = |_| {
            let (sender, receiver) = mpsc::channel();
            ACTIVITIES.set(Some(receiver));
            Presence::inert(sender)
        };
        app.config.discord_status = true;
        app.config.discord_watch_button = true;
        // A sala da VPS não conta quem assiste: a ausência não vira "ninguém".
        let mut session = Session::inert(SourceId::Monitor(1), Phase::Live);
        session.vps_room = Some(Arc::new(keep::whip::inert_room()));
        app.stream = Stream::Live(Box::new(session));
        let context = app.mailbox.context.clone();
        started();
        app.receive(&context);
        let receiver = ACTIVITIES.take().expect("status foi iniciado");
        let activity = receiver.try_recv().unwrap();
        assert_eq!(activity.viewers, None);
        assert_eq!(activity.link.as_deref(), Some("https://keep.invalid/s/teste?v=1"));
        // Só o aviso no chat que já existia; o status não pede nada à rede.
        assert_eq!(started(), ["vps-announce"]);
    }

    /// Com a janela "Jogo" escolhida e aberta, no estado dado.
    fn with_the_game(minimized: bool, hidden: bool) -> KeepApp {
        open_windows(vec![window(2, "Jogo")]);
        set_window_state(SourceId::Window(2), minimized, hidden);
        let mut app = app_with_recorded_tasks();
        app.config.source = Some(game());
        sign_in(&mut app);
        assert_eq!(app.source, Some(SourceId::Window(2)));
        app
    }

    #[test]
    fn a_hidden_window_keeps_the_button_the_tray_and_the_shortcut_from_starting() {
        let reason = "“Jogo” está escondida (como em outra área de trabalho). Traga-a de volta \
                      para transmitir.";
        let mut app = with_the_game(false, true);
        assert!(shows(&mut app, reason));
        click(&mut app, START);
        assert!(started().is_empty());
        assert!(matches!(app.stream, Stream::Idle));
        from_the_tray(&mut app);
        assert_eq!(app.error.as_deref(), Some(reason));
        assert!(started().is_empty());
    }

    #[test]
    fn a_minimized_window_is_warned_about_and_can_start() {
        let warning = "“Jogo” está minimizada: quem assiste vê uma tela preta até você restaurar \
                       a janela.";
        let mut app = with_the_game(true, false);
        assert!(shows(&mut app, warning));
        click(&mut app, START);
        assert_eq!(started(), ["start"]);
        let mut app = with_the_game(true, false);
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
        assert!(app.error.is_none());
    }

    #[test]
    fn the_selected_window_label_follows_its_simulated_minimize_and_restore() {
        let mut app = with_the_game(false, false);
        assert!(!shows(&mut app, "Jogo (minimizada)"));
        set_window_state(SourceId::Window(2), true, false);
        assert!(shows(&mut app, "Jogo (minimizada)"));
        set_window_state(SourceId::Window(2), false, false);
        assert!(!shows(&mut app, "Jogo (minimizada)"));
    }

    #[test]
    fn the_source_menu_labels_an_unselected_minimized_window() {
        let mut app = with_the_game(false, false);
        open_windows(vec![window(2, "Jogo"), window(3, "Outra janela")]);
        set_window_state(SourceId::Window(3), true, false);
        click(&mut app, "Jogo");
        assert!(shows(&mut app, "Outra janela (minimizada)"));
    }

    #[test]
    fn the_monitor_capture_preference_lives_in_the_settings() {
        use keep::config::MonitorCapture;

        let mut app = ready();
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert_eq!(app.config.monitor_capture, MonitorCapture::Auto);
        assert!(!shows(&mut app, "Captura do monitor"));
        assert!(!shows(&mut app, "Compatibilidade"));

        click(&mut app, "Configurações");
        assert!(texts(&mut app).iter().any(|t| t.starts_with("Neste PC o automático usa: ")));
        click(&mut app, "Compatibilidade");
        assert_eq!(app.config.monitor_capture, MonitorCapture::Compatibility);
        click(&mut app, "Automático");
        assert_eq!(app.config.monitor_capture, MonitorCapture::Auto);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
    }

    #[test]
    fn each_set_of_options_is_a_named_group() {
        let group = |name: &str, options: &[&str]| {
            (name.to_owned(), options.iter().map(|&option| option.to_owned()).collect::<Vec<_>>())
        };
        let mut app = ready();
        let summary = texts(&mut app)
            .into_iter()
            .find(|text| text.starts_with("Qualidade: "))
            .expect("a linha de qualidade");
        click(&mut app, &summary);
        let groups = radio_groups(&mut app);
        assert_eq!(groups.len(), 2, "{groups:?}");
        for expected in [
            group("Resolução", &["720p", "1080p", "1440p", "4K"]),
            group("Fluidez", &["30 fps", "60 fps"]),
        ] {
            assert!(groups.contains(&expected), "{expected:?} em {groups:?}");
        }
        click(&mut app, "1440p");
        assert!(shows(&mut app, "Qualidade: 1440p · 60 fps · até 18 Mbps"));

        click(&mut app, "Configurações");
        let groups = radio_groups(&mut app);
        let sizes = keep::config::UI_SCALES.map(|scale| format!("{scale}%"));
        let sizes: Vec<&str> = sizes.iter().map(String::as_str).collect();
        assert_eq!(groups.len(), 3, "{groups:?}");
        for expected in [
            group("Som do microfone", &["Pixel", "Voz", "Sem som"]),
            group("Tamanho da interface", &sizes),
            group("Captura do monitor", &["Automático", "Padrão", "Compatibilidade"]),
        ] {
            assert!(groups.contains(&expected), "{expected:?} em {groups:?}");
        }
    }

    const NO_SERVER: &str = "Você ainda não está em nenhum servidor com Keep.";
    const ASK_AN_ADMIN: &str = "Peça a um admin do seu servidor para adicionar o Keep.";
    const GONE: &str = "O servidor escolhido não está mais disponível; usando Servidor A.";

    fn two_servers() -> KeepApp {
        let mut app = ready();
        set_guilds(
            &mut app,
            vec![
                approved("1", "Servidor A"),
                approved("2", "Servidor B"),
                guild("3", "Servidor C", KeepState::Pending, true),
            ],
        );
        app
    }

    /// A resposta da consulta de servidores chega à janela.
    fn guilds_arrive(app: &mut KeepApp, result: anyhow::Result<GuildList>) {
        app.refresh_guilds(true);
        let request = app.guilds_request.clone().expect("a consulta começou");
        let account = Box::new(app.account.clone().unwrap());
        app.mailbox.post(Event::Guilds(request, result, account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    #[test]
    fn the_stream_screen_offers_the_approved_servers() {
        let mut app = two_servers();
        assert!(!shows(&mut app, "Servidor B"));
        click(&mut app, "Servidor A");
        assert!(shows(&mut app, "Servidor B"));
        assert!(!shows(&mut app, "Servidor C"), "pedido pendente não transmite");
    }

    #[test]
    fn the_choice_is_saved_and_used_to_create_the_room() {
        let mut app = two_servers();
        click(&mut app, "Servidor A");
        click(&mut app, "Servidor B");
        assert_eq!(app.config.guild_id.as_deref(), Some("2"));
        assert_eq!(app.start_guild().as_deref(), Some("2"));
        click(&mut app, START);
        assert_eq!(started(), ["start"]);
        assert_eq!(app.config.guild_id.as_deref(), Some("2"));
    }

    #[test]
    fn a_missing_choice_falls_back_to_the_first_server_and_says_so() {
        let mut app = ready();
        let tray = add_tray(&mut app);
        app.attentive = false;
        app.config.guild_id = Some("9".to_owned());
        guilds_arrive(&mut app, Ok(guild_list(vec![approved("1", "Servidor A")])));
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
        assert_eq!(tray.borrow().notices, [GONE]);
        assert!(shows(&mut app, GONE));
    }

    #[test]
    fn the_first_choice_ever_is_made_without_a_warning() {
        let mut app = ready();
        app.config.guild_id = None;
        guilds_arrive(&mut app, Ok(guild_list(vec![approved("1", "Servidor A")])));
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
        assert!(!shows(&mut app, GONE));
    }

    #[test]
    fn the_selector_is_locked_while_streaming() {
        let mut app = two_servers();
        app.config.guild_id = Some("2".to_owned());
        on_air(&mut app);
        click(&mut app, "Servidor B");
        assert!(!shows(&mut app, "Servidor A"), "a lista não abre no ar");
        // A explicação é a dica da barra, com o mouse parado em cima.
        let bar = position(&mut app, "Servidor B");
        draw(&mut app, vec![eframe::egui::Event::PointerMoved(bar)]);
        wait(&mut app, 1.0);
        assert!(shows(&mut app, "Pare a transmissão para trocar de servidor."));
        // O Keep saiu do servidor da live: a escolha só muda depois de parar.
        guilds_arrive(&mut app, Ok(guild_list(vec![approved("1", "Servidor A")])));
        assert_eq!(app.config.guild_id.as_deref(), Some("2"));
        assert!(!shows(&mut app, GONE));
        app.stop_stream();
        app.stopped();
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
        assert!(shows(&mut app, GONE));
    }

    /// Envelhece a lista até a hora de consultar de novo.
    fn age_guilds(app: &mut KeepApp) {
        let old = Instant::now().checked_sub(Duration::from_secs(5 * 60)).unwrap();
        app.guilds.as_mut().expect("há uma lista").0 = old;
    }

    /// A lista boa continua lá, contando como recém-consultada.
    fn keeps_a_fresh_list(app: &KeepApp) -> bool {
        matches!(&app.guilds, Some((at, Ok(_))) if at.elapsed() < Duration::from_secs(60))
    }

    #[test]
    fn a_server_list_left_open_cannot_change_the_choice_of_a_live() {
        let mut app = two_servers();
        click(&mut app, "Servidor A");
        let other = position(&mut app, "Servidor B");
        let mouse = |pressed| eframe::egui::Event::PointerButton {
            pos: other,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(&mut app, vec![eframe::egui::Event::PointerMoved(other)]);
        draw(&mut app, vec![mouse(true)]);
        // O atalho começa a transmissão com a lista aberta e o botão apertado.
        on_air(&mut app);
        draw(&mut app, vec![mouse(false)]);
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
        assert!(!shows(&mut app, "Servidor B"), "a lista fecha");
    }

    #[test]
    fn a_failed_periodic_refresh_keeps_the_good_list() {
        let mut app = two_servers();
        age_guilds(&mut app);
        guilds_arrive(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(keeps_a_fresh_list(&app));
        assert!(shows(&mut app, "Servidor A"));
        assert!(!shows(&mut app, "Tentar de novo"));
        assert!(app.guilds_request.is_none(), "espera o próximo intervalo");
    }

    #[test]
    fn a_refresh_that_cannot_start_waits_for_the_next_interval() {
        let mut app = app_without_tasks();
        app.account = Some(Account::preview());
        set_guilds(&mut app, vec![approved("1", "Servidor A")]);
        age_guilds(&mut app);
        app.refresh_guilds(false);
        assert!(keeps_a_fresh_list(&app));
    }

    #[test]
    fn the_shortcut_asks_again_when_an_old_list_has_no_server() {
        let mut app = ready();
        set_guilds(&mut app, Vec::new());
        from_the_tray(&mut app);
        assert!(app.guilds_request.is_none(), "a lista é nova");
        age_guilds(&mut app);
        from_the_tray(&mut app);
        assert!(app.guilds_request.is_some());
        assert_eq!(app.error.as_deref(), Some(NO_SERVER));
        assert!(started().is_empty());
    }

    #[test]
    fn without_servers_an_admin_is_offered_to_add_keep() {
        let mut app = ready();
        set_guilds(&mut app, vec![guild("3", "Servidor C", KeepState::None, true)]);
        assert!(shows(&mut app, NO_SERVER));
        assert!(shows(&mut app, "Adicionar Keep a um servidor"));
        assert!(!shows(&mut app, ASK_AN_ADMIN));
        click(&mut app, START);
        assert!(started().is_empty(), "sem servidor não há onde transmitir");
        assert!(matches!(app.stream, Stream::Idle));
    }

    #[test]
    fn without_servers_a_member_is_told_to_ask_an_admin() {
        let mut app = ready();
        app.config.guild_id = Some("9".to_owned());
        guilds_arrive(&mut app, Ok(guild_list(Vec::new())));
        assert!(shows(&mut app, NO_SERVER));
        assert!(shows(&mut app, ASK_AN_ADMIN));
        assert!(!shows(&mut app, "Adicionar Keep a um servidor"));
        assert_eq!(app.config.guild_id.as_deref(), Some("9"), "pode voltar depois");
        from_the_tray(&mut app);
        assert_eq!(app.error.as_deref(), Some(NO_SERVER));
        assert!(started().is_empty());
        assert!(matches!(app.stream, Stream::Idle));
    }

    #[test]
    fn a_failed_server_list_can_be_asked_again_and_keeps_the_choice() {
        let mut app = ready();
        app.config.guild_id = Some("2".to_owned());
        app.guilds = None;
        guilds_arrive(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, "Sem rede"));
        assert_eq!(app.config.guild_id.as_deref(), Some("2"));
        assert!(app.guilds_request.is_none(), "não pede de novo sozinho logo em seguida");
        click(&mut app, "Tentar de novo");
        assert!(app.guilds_request.is_some());
        // Sem a lista, vale a escolha salva.
        click(&mut app, START);
        assert_eq!(started(), ["start"]);
    }

    #[test]
    fn the_server_list_is_asked_when_the_screen_needs_it_and_again_after_a_while() {
        let mut app = ready();
        texts(&mut app);
        assert!(app.guilds_request.is_none(), "a lista é nova");
        app.guilds = None;
        texts(&mut app);
        assert!(app.guilds_request.is_some());
        app.guilds_request = None;
        set_guilds(&mut app, vec![approved("1", "Servidor A")]);
        let old = Instant::now().checked_sub(Duration::from_secs(5 * 60)).unwrap();
        app.guilds.as_mut().unwrap().0 = old;
        texts(&mut app);
        assert!(app.guilds_request.is_some());
    }

    #[test]
    fn a_dropped_live_list_keeps_the_photos_even_with_a_server_icon() {
        const ICON: &str = "https://cdn.discordapp.com/icons/1/a.png?size=128";
        const FACE: &str = "https://cdn.discordapp.com/7.png";
        let mut app = ready();
        let with_icon = Guild { icon_url: Some(ICON.to_owned()), ..approved("1", "Servidor A") };
        set_guilds(&mut app, vec![with_icon]);
        app.live_list.lives = vec![super::live_with_photo(7)];
        let later = Instant::now() + Duration::from_secs(600);
        app.photos.insert(FACE.to_owned(), crate::ui::Photo::RetryAt(later));
        texts(&mut app);
        // A conexão cai: a lista de lives fica vazia por um instante.
        app.live_list.lives.clear();
        texts(&mut app);
        assert!(app.photos.contains_key(FACE));
    }

    #[test]
    fn the_server_list_does_not_replace_a_request_in_progress() {
        let mut app = ready();
        let mine = guild("1", "Servidor A", KeepState::Approved, true);
        set_guilds(&mut app, vec![mine, addable("3", "Servidor C")]);
        app.system.open_url = |_| Ok(());
        app.adding = Some(Adding::Choosing);
        click(&mut app, "Servidor C");
        click(&mut app, "Servidor A");
        assert!(!shows(&mut app, ADD_ITEM));
        wait_state(&app);
    }

    #[test]
    fn adding_from_the_bar_brings_the_steps_into_view() {
        let size = eframe::egui::vec2(480.0, 520.0);
        let mut app = ready();
        let mine = guild("1", "Servidor A", KeepState::Approved, true);
        set_guilds(&mut app, vec![mine, addable("3", "Servidor C")]);
        let bar = rects_at(&mut app, "Servidor A", size)[0];
        let wheel = eframe::egui::Event::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Point,
            delta: eframe::egui::vec2(0.0, -2000.0),
            source: eframe::egui::MouseWheelSource::Wheel,
            phase: eframe::egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        };
        let over =
            eframe::egui::Event::PointerMoved(eframe::egui::pos2(300.0, bar.bottom() + 40.0));
        draw_sized(&mut app, vec![over, wheel], size);
        for _ in 0..60 {
            draw_sized(&mut app, Vec::new(), size);
        }
        assert!(rects_at(&mut app, "TELA, MONITOR", size)[0].top() < bar.bottom(), "rolou");
        app.start_adding();
        for _ in 0..60 {
            draw_sized(&mut app, Vec::new(), size);
        }
        let heading = rects_at(&mut app, "ADICIONAR KEEP", size)[0];
        assert!(heading.top() >= bar.bottom() && heading.bottom() <= size.y, "{heading:?}");
    }

    #[test]
    fn without_a_server_to_choose_the_bar_says_why() {
        let mut app = ready();
        app.guilds = None;
        assert!(shows(&mut app, "Consultando os servidores…"));
        app.guilds = Some((Instant::now(), Err("Sem rede".to_owned())));
        assert!(shows(&mut app, "Servidores indisponíveis"));
        set_guilds(&mut app, Vec::new());
        assert!(shows(&mut app, "Nenhum servidor com Keep"));
    }

    #[test]
    fn the_server_bar_spans_the_window_above_the_live_list() {
        let mut app = ready();
        let bar = rects_at(&mut app, "Servidor A", SIZE)[0];
        assert!(bar.left() < 1.0, "a barra começa na borda, sobre a barra lateral: {bar:?}");
        assert!(bar.right() > SIZE.x - 1.0, "o seletor vai até o fim: {bar:?}");
        assert!(bar.bottom() < position(&mut app, "TELA, MONITOR").y);
        assert!(!shows(&mut app, "SERVIDOR"), "o título antigo saiu do conteúdo");
    }

    #[test]
    fn the_server_bar_of_an_admin_also_goes_to_the_end() {
        let mut app = ready();
        let mine = guild("1", "Servidor A", KeepState::Approved, true);
        set_guilds(&mut app, vec![mine]);
        let bar = rects_at(&mut app, "Servidor A", SIZE)[0];
        assert!(bar.right() > SIZE.x - 1.0, "{bar:?}");
    }

    #[test]
    fn the_server_icons_are_downloaded_and_kept_with_the_live_photos() {
        const ICON: &str = "https://cdn.discordapp.com/icons/1/a.png?size=128";
        let mut app = ready();
        let with_icon = Guild { icon_url: Some(ICON.to_owned()), ..approved("1", "Servidor A") };
        set_guilds(&mut app, vec![with_icon]);
        texts(&mut app);
        assert!(app.photos.contains_key(ICON), "o ícone é pedido");
        // Uma live com foto não pode tirar o ícone do servidor.
        app.live_list.lives = vec![super::live_with_photo(7)];
        texts(&mut app);
        assert!(app.photos.contains_key(ICON), "o ícone fica");
    }

    #[test]
    fn the_shortcut_uses_the_saved_server_before_the_list_arrives() {
        let mut app = ready();
        app.guilds = None;
        app.config.guild_id = Some("7".to_owned());
        assert_eq!(app.start_guild().as_deref(), Some("7"));
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);

        let mut app = ready();
        app.guilds = None;
        app.config.guild_id = None;
        from_the_tray(&mut app);
        assert!(started().is_empty());
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(
            app.error.as_deref(),
            Some(
                "Ainda não sei em qual servidor transmitir. Abra o Keep e confira a lista de \
                 servidores."
            )
        );
        assert!(app.guilds_request.is_some(), "aproveita para buscar a lista");
    }

    #[test]
    fn a_server_list_from_a_previous_account_is_ignored() {
        let mut app = ready();
        app.guilds = None;
        app.refresh_guilds(true);
        let request = app.guilds_request.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        click(&mut app, "Configurações");
        click(&mut app, "Sair da conta");
        assert!(app.guilds_request.is_none() && app.guilds.is_none());
        assert!(request.load(std::sync::atomic::Ordering::Acquire));
        sign_in(&mut app);
        app.guilds = None;
        app.refresh_guilds(true);
        app.mailbox.post(Event::Guilds(request, Err(anyhow::anyhow!("antiga")), account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.guilds.is_none());
        assert!(app.guilds_request.is_some());
    }

    #[test]
    fn an_expired_session_seen_by_the_server_list_signs_out() {
        let mut app = ready();
        guilds_arrive(&mut app, Err(Unauthorized.into()));
        assert!(app.account.is_none() && app.guilds.is_none());
        assert_eq!(app.error.as_deref(), Some("Entre com o Discord novamente."));

        // No ar, sair tiraria da tela o botão de parar.
        let mut app = ready();
        on_air(&mut app);
        guilds_arrive(&mut app, Err(Unauthorized.into()));
        assert!(app.account.is_some());
        assert!(shows(&mut app, STOP));
        assert!(shows(&mut app, "Entre com o Discord novamente."));
    }

    const ADD: &str = "Adicionar Keep a um servidor";
    const ADD_ITEM: &str = "+ Adicionar Keep a um servidor";
    const AUTHORIZE: &str = "Autorize o bot no navegador e volte aqui.";
    const SENT: &str =
        "Pedido enviado. Você recebe uma mensagem no Discord quando o dono do Keep responder.";
    const NOT_THERE: &str = "O bot ainda não entrou no servidor. Tente de novo.";
    const INSTALL: &str = "https://discord.com/oauth2/authorize?client_id=100000000000000001&scope=bot+applications.commands&permissions=19456&guild_id=3&disable_guild_select=true";

    thread_local! {
        static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn addable(id: &str, name: &str) -> Guild {
        Guild { install_url: Some(INSTALL.to_owned()), ..guild(id, name, KeepState::None, true) }
    }

    /// Um admin sem nenhum servidor com Keep, com o painel de adicionar aberto.
    fn choosing(guilds: Vec<Guild>) -> KeepApp {
        let mut app = ready();
        app.system.open_url = |url| {
            OPENED.with_borrow_mut(|opened| opened.push(url.to_owned()));
            Ok(())
        };
        OPENED.take();
        set_guilds(&mut app, guilds);
        click(&mut app, ADD);
        app
    }

    fn waiting() -> KeepApp {
        let mut app = choosing(vec![addable("3", "Servidor C")]);
        click(&mut app, "Servidor C");
        app
    }

    /// Desde quando se espera e o pedido em andamento.
    fn wait_state(app: &KeepApp) -> (Instant, Option<Arc<AtomicBool>>) {
        match &app.adding {
            Some(Adding::Waiting { since, request, .. }) => (*since, request.clone()),
            _ => panic!("esperava estar aguardando o bot"),
        }
    }

    fn answer(app: &mut KeepApp, result: anyhow::Result<Guild>) {
        let request = wait_state(app).1.expect("há um pedido em andamento");
        let account = Box::new(app.account.clone().unwrap());
        app.mailbox.post(Event::GuildRequested(request, "3".to_owned(), result, account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    fn after(app: &mut KeepApp, seconds: u64) {
        let since = wait_state(app).0;
        app.step_adding(since + Duration::from_secs(seconds));
    }

    fn not_there() -> anyhow::Result<Guild> {
        Err(anyhow::anyhow!(NOT_THERE))
    }

    #[test]
    fn adding_opens_the_install_page_of_the_chosen_server() {
        let mut app = choosing(vec![addable("3", "Servidor C")]);
        assert!(shows(&mut app, "ADICIONAR KEEP"));
        assert!(OPENED.with_borrow(Vec::is_empty));
        click(&mut app, "Servidor C");
        assert_eq!(OPENED.take(), [INSTALL]);
        assert!(shows(&mut app, AUTHORIZE));
        assert!(started().is_empty(), "o primeiro pedido espera a pessoa autorizar");
    }

    #[test]
    fn the_server_list_offers_to_add_keep_to_admins_only() {
        let mut app = two_servers();
        click(&mut app, "Servidor A");
        click(&mut app, ADD_ITEM);
        assert!(matches!(app.adding, Some(Adding::Choosing)));
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));

        let mut app = ready();
        click(&mut app, "Servidor A");
        assert!(!shows(&mut app, ADD_ITEM));
    }

    #[test]
    fn only_servers_where_keep_can_be_added_are_listed() {
        let mut app = ready();
        set_guilds(
            &mut app,
            vec![
                // Com o bot fora, o endereço vem, mas repor o bot não é adicionar.
                Guild { keep: KeepState::Approved, bot_missing: true, ..addable("1", "Aprovado") },
                guild("2", "Bloqueado", KeepState::Blocked, true),
                Guild { is_admin: false, ..addable("4", "Sem poder") },
            ],
        );
        app.adding = Some(Adding::Choosing);
        assert!(shows(&mut app, "Não há servidor seu para adicionar o Keep."));
        for hidden in ["Bloqueado", "Sem poder"] {
            assert!(!shows(&mut app, hidden), "{hidden}");
        }
        // O aprovado aparece só na barra de cima, não entre os que se pode adicionar.
        assert_eq!(texts(&mut app).iter().filter(|text| *text == "Aprovado").count(), 1);
    }

    #[test]
    fn hidden_servers_leave_no_gap_above_the_list() {
        let mut alone = choosing(vec![addable("3", "Servidor C")]);
        let expected = position(&mut alone, "Servidor C");

        let mut app = ready();
        set_guilds(
            &mut app,
            vec![
                guild("1", "Aprovado", KeepState::Approved, true),
                guild("2", "Bloqueado", KeepState::Blocked, true),
                addable("3", "Servidor C"),
            ],
        );
        // Com um servidor aprovado o painel abre pelo seletor, não pelo botão.
        app.adding = Some(Adding::Choosing);
        assert_eq!(position(&mut app, "Servidor C"), expected);
    }

    #[test]
    fn a_pending_server_is_shown_without_a_button() {
        let mut app = choosing(vec![guild("3", "Servidor C", KeepState::Pending, true)]);
        assert!(shows(&mut app, "Servidor C"));
        assert!(shows(&mut app, "Aguardando aprovação"));
        assert!(!has_button(&mut app, "Servidor C"));
        assert!(has_button(&mut app, "Cancelar"));
    }

    #[test]
    fn waiting_retries_until_the_bot_arrives() {
        let mut app = waiting();
        after(&mut app, 4);
        assert!(started().is_empty());
        after(&mut app, 5);
        assert_eq!(started(), ["request-guild"]);
        after(&mut app, 11);
        assert!(started().is_empty(), "um pedido por vez");
        answer(&mut app, not_there());
        assert!(wait_state(&app).1.is_none());
        after(&mut app, 9);
        assert!(started().is_empty());
        after(&mut app, 10);
        assert_eq!(started(), ["request-guild"]);
        answer(&mut app, Ok(guild("3", "Servidor C", KeepState::Pending, true)));
        assert!(app.adding.is_none());
    }

    #[test]
    fn the_wait_wakes_the_window_for_the_next_try() {
        let mut app = waiting();
        let context = app.mailbox.context.clone();
        let mut output = context.run_ui(RawInput::default(), |_| app.step_adding(Instant::now()));
        let delay = output.viewport_output.remove(&ViewportId::ROOT).unwrap().repaint_delay;
        output.textures_delta.clear();
        assert!(delay <= Duration::from_secs(5), "{delay:?}");
    }

    #[test]
    fn the_authorized_button_asks_right_away() {
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        assert_eq!(started(), ["request-guild"]);
        click(&mut app, "Já autorizei");
        assert!(started().is_empty(), "um pedido por vez");
    }

    #[test]
    fn waiting_gives_up_after_two_minutes() {
        let mut app = waiting();
        let since = wait_state(&app).0;
        app.step_adding(since + Duration::from_secs(120));
        assert!(matches!(app.adding, Some(Adding::Failed { .. })));
        assert!(started().is_empty());
        assert!(shows(&mut app, NOT_THERE));
        click(&mut app, "Tentar de novo");
        assert_eq!(OPENED.take(), [INSTALL, INSTALL]);
        assert!(wait_state(&app).0 > since);
    }

    #[test]
    fn a_refused_request_shows_why_and_stops() {
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        answer(&mut app, Err(anyhow::anyhow!("Este servidor não pode usar o Keep.")));
        assert!(shows(&mut app, "Este servidor não pode usar o Keep."));
        assert!(shows(&mut app, "Tentar de novo"));
        started();
        app.step_adding(Instant::now() + Duration::from_secs(60));
        assert!(started().is_empty());
    }

    #[test]
    fn trying_again_without_an_install_page_asks_right_away() {
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        answer(&mut app, Err(anyhow::anyhow!("Sem rede.")));
        set_guilds(&mut app, vec![guild("3", "Servidor C", KeepState::Pending, true)]);
        started();
        OPENED.take();
        click(&mut app, "Tentar de novo");
        assert_eq!(started(), ["request-guild"]);
        assert!(OPENED.with_borrow(Vec::is_empty));
    }

    #[test]
    fn a_browser_that_does_not_open_is_reported() {
        let mut app = choosing(vec![addable("3", "Servidor C")]);
        app.system.open_url = |_| Err(anyhow::anyhow!("não foi possível abrir o navegador"));
        click(&mut app, "Servidor C");
        assert!(shows(&mut app, "Não foi possível abrir o navegador"));
        assert!(matches!(app.adding, Some(Adding::Failed { .. })));
    }

    #[test]
    fn a_sent_request_says_what_happens_next() {
        let mut app = waiting();
        let tray = add_tray(&mut app);
        app.attentive = false;
        // Uma consulta começada antes do pedido não o conhece.
        app.refresh_guilds(true);
        let older = app.guilds_request.clone().unwrap();
        click(&mut app, "Já autorizei");
        app.attentive = false;
        answer(&mut app, Ok(guild("3", "Servidor C", KeepState::Pending, true)));
        assert!(app.adding.is_none());
        assert!(older.load(std::sync::atomic::Ordering::Acquire));
        let newer = app.guilds_request.clone().expect("a lista é consultada de novo");
        assert!(!Arc::ptr_eq(&older, &newer));
        assert!(tray.borrow().notices.iter().any(|notice| notice == SENT));
        assert!(shows(&mut app, SENT));
    }

    #[test]
    fn an_already_approved_server_does_not_say_a_request_was_sent() {
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        answer(&mut app, Ok(approved("3", "Servidor C")));
        assert!(shows(&mut app, "O Keep já está liberado neste servidor."));
        assert!(!shows(&mut app, SENT));
    }

    #[test]
    fn cancel_leaves_every_step_and_drops_the_pending_request() {
        let mut app = choosing(vec![addable("3", "Servidor C")]);
        click(&mut app, "Cancelar");
        assert!(app.adding.is_none());

        let mut app = waiting();
        click(&mut app, "Já autorizei");
        let request = wait_state(&app).1.unwrap();
        let account = Box::new(app.account.clone().unwrap());
        click(&mut app, "Cancelar");
        assert!(app.adding.is_none());
        assert!(request.load(std::sync::atomic::Ordering::Acquire));
        // A resposta antiga não vale nem para uma nova espera do mesmo servidor.
        click(&mut app, ADD);
        click(&mut app, "Servidor C");
        let result = Ok(approved("3", "Servidor C"));
        app.mailbox.post(Event::GuildRequested(request, "3".to_owned(), result, account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(matches!(app.adding, Some(Adding::Waiting { .. })));

        let since = wait_state(&app).0;
        app.step_adding(since + Duration::from_secs(120));
        click(&mut app, "Cancelar");
        assert!(app.adding.is_none());
    }

    #[test]
    fn signing_out_or_changing_account_stops_the_wait() {
        for restore in [false, true] {
            let mut app = waiting();
            click(&mut app, "Já autorizei");
            let request = wait_state(&app).1.unwrap();
            if restore {
                app.restore_account();
            } else {
                assert!(app.log_out());
            }
            assert!(app.adding.is_none());
            assert!(request.load(std::sync::atomic::Ordering::Acquire));
        }
    }

    #[test]
    fn an_expired_session_seen_by_the_request_signs_out() {
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        answer(&mut app, Err(Unauthorized.into()));
        assert!(app.account.is_none() && app.adding.is_none());
        assert_eq!(app.error.as_deref(), Some("Entre com o Discord novamente."));

        let mut app = waiting();
        click(&mut app, "Já autorizei");
        on_air(&mut app);
        answer(&mut app, Err(Unauthorized.into()));
        assert!(app.account.is_some());
        assert!(shows(&mut app, "Entre com o Discord novamente."));
    }

    #[test]
    fn a_request_that_cannot_start_says_so() {
        let mut app = app_without_tasks();
        app.account = Some(Account::preview());
        set_guilds(&mut app, vec![addable("3", "Servidor C")]);
        app.adding = Some(Adding::Choosing);
        click(&mut app, "Servidor C");
        click(&mut app, "Já autorizei");
        assert!(shows(&mut app, "O Windows não conseguiu iniciar a tarefa. Tente de novo."));
    }

    fn fits_the_window(app: &mut KeepApp, label: &str) {
        let found = spans(app, label);
        assert!(!found.is_empty(), "{label} não está na tela");
        for (left, right) in found {
            assert!(left >= 0.0 && right <= SIZE.x, "{label}: de {left} a {right}");
        }
    }

    #[test]
    fn a_very_long_server_name_stays_inside_the_window() {
        // O Discord aceita 100 caracteres; sem espaços é o pior caso.
        let long = "W".repeat(100);
        let mut app = choosing(vec![addable("3", &long)]);
        fits_the_window(&mut app, &long);
        fits_the_window(&mut app, "Cancelar");
        let pos = position(&mut app, &long);
        draw(&mut app, vec![eframe::egui::Event::PointerMoved(pos)]);
        // A dica espera o ponteiro parar; sem relógio de verdade, o tempo passa nos quadros.
        for _ in 0..90 {
            draw(&mut app, Vec::new());
        }
        assert_eq!(spans(&mut app, &long).len(), 2, "o botão e a dica com o nome inteiro");
        fits_the_window(&mut app, &long);

        // Com a dica aberta o nome está duas vezes na tela: clica no botão.
        click_at(&mut app, pos);
        draw(&mut app, vec![eframe::egui::Event::PointerGone]);
        fits_the_window(&mut app, &long);
        after(&mut app, 120);
        fits_the_window(&mut app, &long);

        set_guilds(&mut app, vec![guild("3", &long, KeepState::Pending, true)]);
        app.adding = Some(Adding::Choosing);
        fits_the_window(&mut app, &long);

        app.adding = None;
        set_guilds(&mut app, vec![Guild { is_admin: true, ..approved("1", &long) }]);
        click(&mut app, &long);
        fits_the_window(&mut app, &long);
        fits_the_window(&mut app, ADD_ITEM);
    }

    fn sent_request() -> KeepApp {
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        answer(&mut app, Ok(guild("3", "Servidor C", KeepState::Pending, true)));
        app
    }

    #[test]
    fn the_sent_notice_lasts_while_the_server_is_pending() {
        let mut app = sent_request();
        let pending = guild("3", "Servidor C", KeepState::Pending, true);
        guilds_arrive(&mut app, Ok(guild_list(vec![pending])));
        assert!(shows(&mut app, SENT));
        guilds_arrive(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, SENT), "uma falha não diz nada sobre o pedido");
        guilds_arrive(&mut app, Ok(guild_list(vec![approved("3", "Servidor C")])));
        assert!(!shows(&mut app, SENT));

        let mut app = sent_request();
        guilds_arrive(&mut app, Ok(guild_list(Vec::new())));
        assert!(!shows(&mut app, SENT), "recusado, o servidor pode nem vir na lista");
    }

    #[test]
    fn the_already_approved_notice_leaves_when_a_stream_starts() {
        const APPROVED: &str = "O Keep já está liberado neste servidor.";
        let mut app = waiting();
        click(&mut app, "Já autorizei");
        answer(&mut app, Ok(approved("3", "Servidor C")));
        let both = vec![approved("1", "Servidor A"), approved("3", "Servidor C")];
        guilds_arrive(&mut app, Ok(guild_list(both)));
        assert!(shows(&mut app, APPROVED));
        started();
        click(&mut app, START);
        assert_eq!(started(), ["start"]);
        assert!(!shows(&mut app, APPROVED));
    }

    #[test]
    fn starting_a_stream_closes_the_choice_and_the_failure_but_not_the_wait() {
        for failed in [false, true] {
            let mut app = ready();
            set_guilds(&mut app, vec![approved("1", "Servidor A"), addable("3", "Servidor C")]);
            app.adding = Some(if failed {
                Adding::Failed { guild_id: "3".to_owned(), message: NOT_THERE.to_owned() }
            } else {
                Adding::Choosing
            });
            click(&mut app, START);
            assert_eq!(started(), ["start"]);
            assert!(app.adding.is_none());
            assert!(!shows(&mut app, "ADICIONAR KEEP"));
        }

        let mut app = ready();
        set_guilds(&mut app, vec![approved("1", "Servidor A"), addable("3", "Servidor C")]);
        app.adding = Some(Adding::Choosing);
        click(&mut app, "Servidor C");
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
        assert!(matches!(app.adding, Some(Adding::Waiting { .. })));
    }

    #[test]
    fn the_wait_goes_on_without_drawing_the_window() {
        let mut app = waiting();
        app.hidden = true;
        let Some(Adding::Waiting { since, .. }) = &mut app.adding else { panic!("esperando") };
        *since = since.checked_sub(Duration::from_secs(5)).unwrap();
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert_eq!(started(), ["request-guild"]);
    }

    /// Um servidor liberado e outro com o pedido esperando a resposta do dono.
    fn awaiting_approval() -> (KeepApp, Instant) {
        let mut app = ready();
        let pending = guild("3", "Servidor C", KeepState::Pending, true);
        set_guilds(&mut app, vec![approved("1", "Servidor A"), pending]);
        started();
        let at = app.guilds.as_ref().unwrap().0;
        (app, at)
    }

    #[test]
    fn a_pending_request_is_checked_again_soon() {
        let (mut app, at) = awaiting_approval();
        app.step_guilds(at + Duration::from_secs(19));
        assert_eq!(guild_queries(), 0);
        app.step_guilds(at + Duration::from_secs(20));
        assert_eq!(guild_queries(), 1);
        app.step_guilds(at + Duration::from_secs(40));
        assert_eq!(guild_queries(), 0, "uma consulta por vez");
    }

    #[test]
    fn nothing_extra_is_asked_without_a_pending_request_or_out_of_sight() {
        let (mut app, at) = awaiting_approval();
        app.away = true;
        app.step_guilds(at + Duration::from_secs(60));
        assert_eq!(guild_queries(), 0);

        let mut app = ready();
        set_guilds(&mut app, vec![approved("1", "Servidor A")]);
        started();
        app.step_guilds(Instant::now() + Duration::from_secs(60));
        assert_eq!(guild_queries(), 0);
    }

    #[test]
    fn the_pending_check_does_not_depend_on_the_panel_being_drawn() {
        let (mut app, at) = awaiting_approval();
        app.guilds.as_mut().unwrap().0 = at.checked_sub(Duration::from_secs(20)).unwrap();
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert_eq!(guild_queries(), 1);
    }

    #[test]
    fn a_newly_approved_server_reopens_the_live_list() {
        let (mut app, _) = awaiting_approval();
        let arrive = |app: &mut KeepApp, guilds: Vec<Guild>| {
            app.live_list.problem = Some("conexão de antes".to_owned());
            app.refresh_guilds(true);
            let request = app.guilds_request.clone().unwrap();
            let account = app.account.clone().unwrap();
            app.receive_guilds(request, Ok(guild_list(guilds)), account);
        };
        let pending = guild("3", "Servidor C", KeepState::Pending, true);
        arrive(&mut app, vec![pending, approved("1", "Servidor A")]);
        assert!(app.live_list.problem.is_some(), "os mesmos servidores, a mesma conexão");
        arrive(&mut app, vec![approved("1", "Servidor A"), approved("3", "Servidor C")]);
        assert!(app.live_list.problem.is_none());
    }

    #[test]
    fn settings_no_longer_show_the_server_field() {
        let mut app = ready();
        click(&mut app, "Configurações");
        assert!(shows(&mut app, "CONFIGURAÇÕES"));
        for gone in ["AVANÇADO", "Servidor Keep", "https://keep.invalid"] {
            assert!(!shows(&mut app, gone), "{gone}");
        }
    }

    #[test]
    fn welcome_without_a_built_in_server_says_so() {
        const MISSING: &str = "Esta cópia do Keep foi gerada sem servidor.";
        let mut app = app_with_recorded_tasks();
        assert!(!shows(&mut app, MISSING));
        app.config.server_url.clear();
        assert!(shows(&mut app, MISSING));
        assert!(!shows(&mut app, "Configurar servidor"));
        click(&mut app, "Entrar com Discord");
        assert!(app.login.is_none() && app.error.is_none());
        assert!(!started().contains(&"login".to_owned()));
    }

    #[test]
    fn a_stream_that_dropped_is_not_shown_as_ended() {
        use crate::ui::Mood;

        let mut app = ready();
        app.error = Some("A transmissão caiu.".to_owned());
        app.stopped();
        app.error = None;
        assert!(!matches!(app.status().0, Mood::Ended));
        app.stopped();
        assert!(matches!(app.status().0, Mood::Ended));
    }

    #[test]
    fn the_monitor_capture_preference_cannot_change_while_on_air() {
        use keep::config::MonitorCapture;

        let mut app = ready();
        app.config.monitor_capture = MonitorCapture::Compatibility;
        on_air(&mut app);
        click(&mut app, "Configurações");
        click(&mut app, "Padrão");
        assert_eq!(app.config.monitor_capture, MonitorCapture::Compatibility);
        assert!(shows(&mut app, "Pare a transmissão para mudar o método de captura."));
    }

    #[test]
    fn the_tray_and_the_shortcut_look_at_the_windows_again_before_starting() {
        let mut app = with_the_game(false, false);
        // Fechada depois da última lista, sem a tela ter sido atualizada.
        open_windows(Vec::new());
        from_the_tray(&mut app);
        assert!(started().is_empty());
        assert_eq!(
            app.error.as_deref(),
            Some("“Jogo” não está disponível. Abra a janela ou inicie a transmissão pelo Keep.")
        );
    }

    #[test]
    fn the_automatic_source_refresh_notices_when_the_selected_window_closes() {
        let mut app = with_the_game(false, false);
        open_windows(Vec::new());
        app.mailbox.post(Event::Apps(Vec::new(), Default::default()));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert_eq!(app.config.source, Some(game()));
        assert!(shows(&mut app, "Monitor 1"));
    }

    #[test]
    fn a_missing_remembered_monitor_never_starts_the_other_monitor() {
        let mut app = ready();
        app.config.source =
            Some(SavedSource::Monitor { index: 1, device: Some("monitor-desconectado".into()) });
        let selected = app.config.source.clone();
        app.refresh_sources();
        assert!(app.source.is_none());
        assert!(shows(
            &mut app,
            "“Monitor 2” não está disponível. Conecte-o ou escolha outra tela."
        ));
        assert!(app.selected_source().is_none());
        from_the_tray(&mut app);
        assert!(started().is_empty());
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.config.source, selected);
    }

    #[test]
    fn explicitly_selecting_the_already_shown_monitor_replaces_the_missing_window() {
        let mut app = app_with_recorded_tasks();
        app.config.source = Some(game());
        sign_in(&mut app);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        click(&mut app, "Monitor 1");
        assert_eq!(app.config.source, Some(game()), "só abrir a lista não escolhe o monitor");
        let item = button_position(&mut app, "Monitor 1");
        click_at(&mut app, item);
        assert!(matches!(app.config.source, Some(SavedSource::Monitor { .. })));
        open_windows(vec![window(2, "Jogo")]);
        from_the_tray(&mut app);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert_eq!(started(), ["start"]);
    }

    #[test]
    fn a_closed_window_handle_does_not_pin_the_next_window_that_gets_it() {
        let mut app = with_the_game(false, false);
        open_windows(Vec::new());
        app.refresh_sources();
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        open_windows(vec![window(2, "Outra janela do jogo")]);
        from_the_tray(&mut app);
        assert_eq!(app.config.source, Some(game()));
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert!(started().is_empty(), "não deve transmitir a outra janela");
    }

    #[test]
    fn a_window_seen_closed_during_a_live_cannot_be_replaced_afterwards_by_its_handle() {
        let mut app = with_the_game(false, false);
        on_air(&mut app);
        open_windows(Vec::new());
        app.refresh_sources();
        assert_eq!(
            app.source,
            Some(SourceId::Window(2)),
            "durante a live o seletor não troca sozinho"
        );
        open_windows(vec![window(2, "Outra janela do jogo")]);
        app.stopped();
        from_the_tray(&mut app);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert!(started().is_empty());
    }

    #[test]
    fn a_window_seen_closed_by_capture_is_not_kept_by_its_reused_handle() {
        let mut app = with_the_game(false, false);
        on_air(&mut app);
        let Stream::Live(session) = &app.stream else { panic!("esperava uma live") };
        session.mark_inert_source_closed(SourceId::Window(2));
        open_windows(vec![window(2, "Outra janela do jogo")]);
        app.stop_stream();
        app.stopped();
        from_the_tray(&mut app);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert_ne!(started().last().map(String::as_str), Some("start"));
    }

    #[test]
    fn a_button_click_cannot_start_the_provisional_monitor_that_has_not_been_drawn_yet() {
        let mut app = app_with_recorded_tasks();
        app.config.source = Some(game());
        sign_in(&mut app);
        let start = position(&mut app, START);
        let mouse = |pressed| eframe::egui::Event::PointerButton {
            pos: start,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(&mut app, vec![eframe::egui::Event::PointerMoved(start)]);
        draw(&mut app, vec![mouse(true)]);
        let replacement = Source { monitor_device: Some("painel-b".to_owned()), ..monitor() };
        plug_monitors(vec![replacement]);
        app.mailbox.post(Event::Apps(Vec::new(), Default::default()));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        draw(&mut app, vec![mouse(false)]);
        assert!(started().is_empty());
    }

    #[test]
    fn the_monitor_in_an_old_config_has_to_be_chosen_again() {
        let mut app = app_with_recorded_tasks();
        app.config.source = Some(SavedSource::Monitor { index: 0, device: None });
        sign_in(&mut app);
        assert_eq!(app.source, None);
        from_the_tray(&mut app);
        assert!(started().is_empty());
        assert!(app.error.as_deref().unwrap().starts_with("Escolha a tela de novo"));
        click(&mut app, "Escolha uma tela");
        click(&mut app, "Monitor 1");
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
    }

    #[test]
    fn the_shortcut_uses_the_same_device_after_the_monitors_change_order() {
        let mut app = app_with_recorded_tasks();
        app.config.source =
            Some(SavedSource::Monitor { index: 0, device: Some("painel-a".to_owned()) });
        sign_in(&mut app);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        let moved = Source { id: SourceId::Monitor(2), title: "Monitor 2".to_owned(), ..monitor() };
        let new_first = Source { monitor_device: Some("painel-b".to_owned()), ..monitor() };
        plug_monitors(vec![new_first, moved]);
        from_the_tray(&mut app);
        assert_eq!(app.source, Some(SourceId::Monitor(2)));
        assert_eq!(started(), ["start"]);
    }

    #[test]
    fn the_start_button_does_not_share_a_replacement_monitor_from_a_stale_list() {
        let mut app = app_with_recorded_tasks();
        app.config.source =
            Some(SavedSource::Monitor { index: 0, device: Some("painel-a".to_owned()) });
        sign_in(&mut app);
        let start = position(&mut app, START);
        let replacement = Source { monitor_device: Some("painel-b".to_owned()), ..monitor() };
        plug_monitors(vec![replacement]);
        click_at(&mut app, start);
        assert!(started().is_empty());
        assert_eq!(app.source, None);
        assert!(app.error.as_deref().unwrap().contains("não está disponível"));
    }

    fn live_on_temporary_monitor() -> KeepApp {
        let mut app = app_with_recorded_tasks();
        app.config.source = Some(game());
        open_windows(vec![window(3, "Outra janela")]);
        sign_in(&mut app);
        click(&mut app, START);
        assert_eq!(started(), ["start"]);
        let account = Box::new(app.account.clone().unwrap());
        let session = Box::new(Session::inert(SourceId::Monitor(1), Phase::Live));
        app.mailbox.post(Event::Started(Ok(session), account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        app
    }

    #[test]
    fn a_live_on_the_temporary_monitor_only_remembers_a_switch_when_the_capture_accepts_it() {
        let mut app = live_on_temporary_monitor();
        let context = app.mailbox.context.clone();
        click(&mut app, "Monitor 1");
        click(&mut app, "Outra janela");
        assert_eq!(app.source, Some(SourceId::Window(3)));
        assert_eq!(app.config.source, Some(game()), "ainda não sabemos se abriu a janela");
        let Stream::Live(session) = &app.stream else { panic!("a transmissão devia estar no ar") };
        session.finish_inert_switch(false);
        app.receive(&context);
        assert_eq!(app.source, Some(SourceId::Monitor(1)));
        assert_eq!(app.config.source, Some(game()), "a troca recusada manteve a escolha original");

        click(&mut app, "Monitor 1");
        click(&mut app, "Outra janela");
        let Stream::Live(session) = &app.stream else { panic!("a transmissão devia estar no ar") };
        session.finish_inert_switch(true);
        app.receive(&context);
        assert_eq!(
            app.config.source,
            Some(SavedSource::Window {
                app: "jogo.exe".to_owned(),
                title: "Outra janela".to_owned()
            })
        );
    }

    #[test]
    fn a_window_chosen_while_preparing_stays_chosen_after_its_title_changes() {
        let mut app = live_on_temporary_monitor();
        click(&mut app, "Monitor 1");
        click(&mut app, "Outra janela");
        assert_eq!(app.source, Some(SourceId::Window(3)));
        // Antes de a captura confirmar, a lista é lida de novo e o título já é outro.
        open_windows(vec![window(3, "Outra janela - 61 FPS")]);
        app.refresh_sources();
        let Stream::Live(session) = &app.stream else { panic!("a transmissão devia estar no ar") };
        session.finish_inert_switch(true);
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert_eq!(app.pinned, Some(SourceId::Window(3)));
        // Ao encerrar, a seleção continua na janela e não cai no monitor.
        app.stream = Stream::Idle;
        app.refresh_sources();
        assert_eq!(app.source, Some(SourceId::Window(3)));
    }

    #[test]
    fn a_live_can_confirm_the_monitor_while_a_different_choice_is_pending() {
        let mut app = live_on_temporary_monitor();
        click(&mut app, "Monitor 1");
        click(&mut app, "Outra janela");
        click(&mut app, "Outra janela");
        click(&mut app, "Monitor 1");
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(matches!(app.config.source, Some(SavedSource::Monitor { .. })));
    }

    #[test]
    fn accepts_the_choice_from_the_click_even_if_the_window_left_the_list_before_polling() {
        let mut app = live_on_temporary_monitor();
        click(&mut app, "Monitor 1");
        click(&mut app, "Outra janela");
        let Stream::Live(session) = &app.stream else { panic!("a transmissão devia estar no ar") };
        session.finish_inert_switch(true);
        open_windows(Vec::new());
        app.refresh_sources();
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert_eq!(
            app.config.source,
            Some(SavedSource::Window {
                app: "jogo.exe".to_owned(),
                title: "Outra janela".to_owned()
            })
        );
    }

    thread_local! {
        /// As configurações que a janela mandou gravar neste teste.
        static WRITES: RefCell<Vec<Config>> = const { RefCell::new(Vec::new()) };
    }

    fn recording_writes() -> KeepApp {
        let mut app = ready();
        app.system.save_config = |config| {
            WRITES.with_borrow_mut(|writes| writes.push(config.clone()));
            Ok(())
        };
        app
    }

    #[test]
    fn settings_that_could_not_be_read_are_never_overwritten() {
        let mut app = app_with_unread_settings();
        app.system.save_config = |config| {
            WRITES.with_borrow_mut(|writes| writes.push(config.clone()));
            Ok(())
        };
        app.config.sounds = !app.config.sounds;
        app.persist(false);
        app.persist(true);
        // A versão nova lê o arquivo de novo: não há o que gravar antes, nem por que parar.
        app.restart_into(keep::update::Prepared::inert());
        assert!(app.restarting);
        assert!(WRITES.with_borrow(Vec::is_empty), "gravou por cima do que não leu");
    }

    #[test]
    fn the_person_is_told_that_the_settings_were_not_read() {
        let mut app = app_with_unread_settings();
        assert!(shows(&mut app, SETTINGS_UNREAD));
        click(&mut app, "Fechar aviso");
        assert!(!shows(&mut app, SETTINGS_UNREAD));
        assert!(!shows(&mut ready(), SETTINGS_UNREAD));
        assert!(!SETTINGS_UNREAD.contains("  "), "espaços a mais aparecem na tela");
    }

    /// Aperta ou solta o botão do mouse num canto sem controles.
    fn mouse(app: &mut KeepApp, pressed: bool) {
        let pos = pos2(2.0, 1590.0);
        draw(
            app,
            vec![
                eframe::egui::Event::PointerMoved(pos),
                eframe::egui::Event::PointerButton {
                    pos,
                    button: eframe::egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }

    #[test]
    fn nothing_is_written_while_the_pointer_is_held() {
        let mut app = recording_writes();
        mouse(&mut app, true);
        for sounds in [false, true, false] {
            app.config.sounds = sounds;
            app.config.fps = 30;
            app.persist(false);
        }
        assert!(WRITES.with_borrow(Vec::is_empty), "gravou com o botão apertado");
        mouse(&mut app, false);
        app.persist(false);
        app.persist(false);
        assert_eq!(WRITES.take(), [app.config.clone()]);
    }

    #[test]
    fn a_dragged_limit_waits_to_settle_after_the_release() {
        let mut app = recording_writes();
        mouse(&mut app, true);
        app.config.max_bitrate_kbps = 3_000;
        app.persist(false);
        mouse(&mut app, false);
        app.persist(false);
        assert!(WRITES.with_borrow(Vec::is_empty), "gravou logo ao soltar");
        std::thread::sleep(VOLUME_SETTLE);
        app.persist(false);
        assert_eq!(WRITES.take(), [app.config.clone()]);
    }

    #[test]
    fn a_change_without_the_pointer_is_written_at_once() {
        let mut app = recording_writes();
        app.config.sounds = !app.config.sounds;
        app.persist(false);
        assert_eq!(WRITES.take(), [app.config.clone()]);
    }

    #[test]
    fn the_sound_follows_and_exit_writes_even_with_the_pointer_held() {
        let mut app = recording_writes();
        mouse(&mut app, true);
        app.config.audio.volume = 140;
        app.config.audio.microphone_volume = 65;
        app.config.fps = 30;
        app.persist(false);
        assert_eq!(*app.selection.lock().unwrap(), app.config.audio);
        assert!(WRITES.with_borrow(Vec::is_empty));
        eframe::App::on_exit(&mut app, None);
        assert_eq!(WRITES.take(), [app.config.clone()]);
    }

    #[test]
    fn a_button_held_when_the_window_went_away_does_not_hold_the_settings() {
        let mut app = recording_writes();
        mouse(&mut app, true);
        // Minimizada ou na bandeja, a janela não recebe mais o "soltou".
        app.away = true;
        app.config.fps = 30;
        app.persist(false);
        assert_eq!(WRITES.take(), [app.config.clone()]);
    }

    /// Um quadro de `logic`, com ou sem o pedido de fechar, e o que a janela mandou fazer.
    fn logic(app: &mut KeepApp, close: bool) -> Vec<ViewportCommand> {
        let context = app.mailbox.context.clone();
        let mut input = RawInput::default();
        if close {
            input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
        }
        let mut output = context.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut eframe::Frame::_new_kittest());
        });
        output.textures_delta.clear();
        output.viewport_output.remove(&ViewportId::ROOT).unwrap().commands
    }

    fn held(commands: &[ViewportCommand]) -> bool {
        commands.contains(&ViewportCommand::CancelClose)
    }

    fn closes(commands: &[ViewportCommand]) -> bool {
        commands.contains(&ViewportCommand::Close)
    }

    fn session_arrives(app: &mut KeepApp, result: anyhow::Result<()>) {
        let account = Box::new(app.account.clone().unwrap());
        let result = result.map(|()| Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
        app.mailbox.post(Event::Started(result, account));
    }

    fn starting() -> KeepApp {
        let mut app = ready();
        from_the_tray(&mut app);
        assert_eq!(started(), ["start"]);
        app
    }

    fn receive(app: &mut KeepApp) {
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    /// Uma transmissão pedida pelo atalho, que acabou de chegar ainda conectando.
    fn still_connecting() -> KeepApp {
        // Esquece as tarefas de uma transmissão anterior no mesmo teste.
        started();
        let mut app = starting();
        let account = Box::new(app.account.clone().unwrap());
        let session = Box::new(Session::inert(SourceId::Monitor(1), Phase::Connecting));
        app.mailbox.post(Event::Started(Ok(session), account));
        receive(&mut app);
        app
    }

    fn turns(app: &mut KeepApp, phase: Phase) {
        let Stream::Live(session) = &app.stream else { panic!("a transmissão devia existir") };
        session.set_inert_phase(phase);
        receive(app);
    }

    fn finishes_stopping(app: &mut KeepApp) {
        app.mailbox.post(Event::Stopped);
        receive(app);
    }

    #[test]
    fn going_on_air_sounds_once() {
        let mut app = still_connecting();
        assert_eq!(played(), []);
        turns(&mut app, Phase::Live);
        assert_eq!(played(), [Sound::Opened]);
        turns(&mut app, Phase::Reconnecting);
        turns(&mut app, Phase::Live);
        assert_eq!(played(), []);
    }

    #[test]
    fn the_vps_live_is_announced_only_when_it_is_on_air() {
        started();
        let mut app = starting();
        app.attentive = false;
        let tray = add_tray(&mut app);
        let account = Box::new(app.account.clone().unwrap());
        let mut session = Session::inert(SourceId::Monitor(1), Phase::Connecting);
        session.vps_room = Some(Arc::new(keep::whip::inert_room()));
        app.mailbox.post(Event::Started(Ok(Box::new(session)), account));
        receive(&mut app);
        assert!(tray.borrow().notices.is_empty(), "ainda não há live para avisar");

        let on_air = ["Transmissão pela VPS iniciada. O link foi copiado."];
        turns(&mut app, Phase::Live);
        assert_eq!(tray.borrow().notices, on_air);
        turns(&mut app, Phase::Reconnecting);
        turns(&mut app, Phase::Live);
        assert_eq!(tray.borrow().notices, on_air, "uma vez por live");
    }

    #[test]
    fn stopping_a_live_sounds_when_it_has_finished() {
        let mut app = still_connecting();
        turns(&mut app, Phase::Live);
        played();
        from_the_tray(&mut app);
        assert_eq!(played(), [], "a captura ainda pode estar ligada");
        finishes_stopping(&mut app);
        assert_eq!(played(), [Sound::Closed]);

        // A próxima toca de novo.
        from_the_tray(&mut app);
        session_arrives(&mut app, Ok(()));
        receive(&mut app);
        assert_eq!(played(), [Sound::Opened]);
    }

    #[test]
    fn stopping_manually_preserves_a_failure_before_the_next_refresh() {
        let mut app = still_connecting();
        turns(&mut app, Phase::Live);
        played();
        let Stream::Live(session) = &app.stream else { panic!("esperava uma live") };
        let reason = "O vídeo parou. Reinicie o Keep.";
        session.set_inert_phase(Phase::Ended(reason.into()));
        app.stop_stream();
        finishes_stopping(&mut app);
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.error.as_deref(), Some(reason));
        assert_eq!(played(), [Sound::Failed]);
        assert!(app.last_stream_ended.is_none());
    }

    #[test]
    fn giving_up_before_going_on_air_is_silent() {
        let mut app = still_connecting();
        from_the_tray(&mut app);
        finishes_stopping(&mut app);
        assert_eq!(played(), []);
    }

    #[test]
    fn dismissing_a_failure_while_stopping_does_not_repeat_it_or_announce_success() {
        let mut app = still_connecting();
        turns(&mut app, Phase::Live);
        played();
        turns(&mut app, Phase::Ended("A captura travou.".into()));
        assert_eq!(played(), [Sound::Failed]);
        app.error = None;
        finishes_stopping(&mut app);
        assert!(app.error.is_none());
        assert!(app.last_stream_ended.is_none());
        assert_eq!(played(), []);
    }

    #[test]
    fn a_live_that_drops_sounds_only_the_failure() {
        for was_on_air in [false, true] {
            let mut app = still_connecting();
            if was_on_air {
                turns(&mut app, Phase::Live);
            }
            played();
            turns(&mut app, Phase::Ended("A sala caiu.".to_owned()));
            finishes_stopping(&mut app);
            assert_eq!(played(), [Sound::Failed], "no ar: {was_on_air}");
        }
    }

    #[test]
    fn a_live_that_does_not_open_sounds_the_failure() {
        let mut app = starting();
        session_arrives(&mut app, Err(anyhow::anyhow!("sem placa de vídeo")));
        receive(&mut app);
        assert_eq!(played(), [Sound::Failed]);

        let mut app = app_with_recorded_tasks();
        from_the_tray(&mut app);
        assert_eq!(played(), [Sound::Failed], "sem conta");

        let mut app = app_without_tasks();
        sign_in(&mut app);
        from_the_tray(&mut app);
        assert_eq!(played(), [Sound::Failed], "a tarefa não começou");

        let mut app = ready();
        set_guilds(&mut app, Vec::new());
        from_the_tray(&mut app);
        assert_eq!(played(), [Sound::Failed], "sem servidor");
    }

    #[test]
    fn closing_the_program_is_silent() {
        let mut app = still_connecting();
        turns(&mut app, Phase::Live);
        played();
        app.closing = Some(Instant::now());
        app.stop_stream();
        finishes_stopping(&mut app);
        assert_eq!(played(), []);

        started();
        let mut app = starting();
        app.closing = Some(Instant::now());
        session_arrives(&mut app, Err(anyhow::anyhow!("sem placa de vídeo")));
        receive(&mut app);
        assert_eq!(played(), []);
    }

    #[test]
    fn the_windows_notices_about_the_live_are_quiet_while_the_sounds_are_on() {
        for sounds in [true, false] {
            let mut app = ready();
            app.config.sounds = sounds;
            app.attentive = false;
            let tray = add_tray(&mut app);
            from_the_tray(&mut app);
            session_arrives(&mut app, Ok(()));
            receive(&mut app);
            app.mailbox.post(Event::Tray(Command::CopyLink));
            receive(&mut app);
            from_the_tray(&mut app);
            finishes_stopping(&mut app);
            from_the_tray(&mut app);
            session_arrives(&mut app, Err(anyhow::anyhow!("falhou")));
            receive(&mut app);

            // Início, link copiado, fim e falha.
            assert_eq!(tray.borrow().quiet, [sounds, false, sounds, sounds]);
            let expected: &[Sound] =
                if sounds { &[Sound::Opened, Sound::Closed, Sound::Failed] } else { &[] };
            assert_eq!(played(), expected);
        }
    }

    #[test]
    fn caramelo_social_switch_is_accessible_in_settings() {
        let mut app = ready();
        app.screen = Screen::Settings;
        let switch = switch_position(&mut app, "Som de entrada de espectadores");
        click_at(&mut app, switch);
        assert!(!app.config.join_sound);
        assert!(app.config.sounds);
    }

    #[test]
    fn caramelo_subordinate_controls_ignore_clicks_while_sounds_are_off() {
        let mut app = ready();
        app.screen = Screen::Settings;
        app.config.sounds = false;
        let switch = switch_position(&mut app, "Som de entrada de espectadores");
        click_at(&mut app, switch);
        assert!(app.config.join_sound, "desabilitado não muda");
        assert!(!app.config.sounds);
    }

    #[test]
    fn the_sounds_can_be_turned_off_in_the_settings() {
        let mut app = ready();
        app.screen = Screen::Settings;
        assert!(app.config.sounds, "vêm ligados");
        let switch = switch_position(&mut app, "Sons da transmissão");
        click_at(&mut app, switch);
        assert!(!app.config.sounds);
    }

    #[test]
    fn closing_while_stopping_waits_for_the_room_to_be_told() {
        let mut app = ready();
        on_air(&mut app);
        app.stop_stream();
        assert!(held(&logic(&mut app, true)));
        assert!(!closes(&logic(&mut app, false)));
        // Insistir não passa por cima da espera.
        assert!(held(&logic(&mut app, true)));
        app.mailbox.post(Event::Stopped);
        assert!(closes(&logic(&mut app, false)));
        assert!(!held(&logic(&mut app, true)));
    }

    #[test]
    fn closing_while_starting_ends_the_session_that_arrives() {
        let mut app = starting();
        assert!(held(&logic(&mut app, true)));
        started();
        session_arrives(&mut app, Ok(()));
        let commands = logic(&mut app, false);
        assert!(!closes(&commands), "fechou antes de a sala ser avisada");
        assert!(started().contains(&"stop".to_owned()));
        assert!(matches!(app.stream, Stream::Stopping(_)));
        assert!(!app.link_copied, "o link de uma sala que vai fechar não serve");
        app.mailbox.post(Event::Stopped);
        assert!(closes(&logic(&mut app, false)));
    }

    #[test]
    fn closing_while_starting_keeps_the_choices_from_an_older_failed_switch() {
        open_windows(vec![window(2, "Jogo")]);
        let mut app = starting();
        // Sobra de uma transmissão anterior, em que uma troca falhou.
        app.rejected_seen = 1;
        click(&mut app, "Monitor 1");
        click(&mut app, "Jogo");
        assert_eq!(app.source, Some(SourceId::Window(2)));
        assert!(held(&logic(&mut app, true)));
        session_arrives(&mut app, Ok(()));
        logic(&mut app, false);
        assert_eq!(app.source, Some(SourceId::Window(2)), "a sessão nova não teve troca recusada");
    }

    /// Um início com `Monitor 1` salvo, em que a pessoa troca para a janela "Jogo" antes de a
    /// preparação terminar.
    fn starting_with_the_monitor_saved_and_the_game_chosen() -> KeepApp {
        open_windows(vec![window(2, "Jogo")]);
        let mut app = starting();
        let monitor = SavedSource::Monitor { index: 0, device: Some("painel-a".to_owned()) };
        app.config.source = Some(monitor.clone());
        click(&mut app, "Monitor 1");
        click(&mut app, "Jogo");
        assert_eq!(app.config.source, Some(monitor), "ainda não sabemos se abriu a janela");
        assert!(!app.source_choices.is_empty());
        app
    }

    #[test]
    fn a_source_chosen_while_starting_survives_a_failed_start() {
        let mut app = starting_with_the_monitor_saved_and_the_game_chosen();
        session_arrives(&mut app, Err(anyhow::anyhow!("sem rede")));
        receive(&mut app);
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.source, Some(SourceId::Window(2)));
        assert_eq!(
            app.config.source,
            Some(SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() })
        );
        assert!(app.source_choices.is_empty());
    }

    #[test]
    fn a_source_chosen_while_starting_survives_an_expired_login() {
        let mut app = starting_with_the_monitor_saved_and_the_game_chosen();
        session_arrives(&mut app, Err(Unauthorized.into()));
        receive(&mut app);
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.source, Some(SourceId::Window(2)));
        assert_eq!(
            app.config.source,
            Some(SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() })
        );
        assert!(app.source_choices.is_empty());
    }

    #[test]
    fn a_window_chosen_while_starting_stays_selected_after_its_title_changes_and_the_start_fails() {
        let mut app = starting_with_the_monitor_saved_and_the_game_chosen();
        // O título muda antes de o início falhar: só o handle ainda prende a escolha.
        open_windows(vec![window(2, "Jogo - 60 FPS")]);
        app.refresh_sources();
        session_arrives(&mut app, Err(anyhow::anyhow!("sem rede")));
        receive(&mut app);
        assert!(matches!(app.stream, Stream::Idle));
        assert_eq!(app.pinned, Some(SourceId::Window(2)));
        assert_eq!(app.source, Some(SourceId::Window(2)));
        assert_eq!(
            app.config.source,
            Some(SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() })
        );
    }

    #[test]
    fn a_window_chosen_while_starting_that_closed_is_reported_not_swapped_for_the_monitor() {
        open_windows(vec![window(2, "Jogo")]);
        let mut app = starting();
        click(&mut app, "Monitor 1");
        click(&mut app, "Jogo");
        open_windows(Vec::new());
        session_arrives(&mut app, Err(anyhow::anyhow!("sem rede")));
        receive(&mut app);
        let saved = SavedSource::Window { app: "jogo.exe".to_owned(), title: "Jogo".to_owned() };
        assert_eq!(app.config.source, Some(saved.clone()));
        assert_eq!(app.missing_source(), Some(&saved), "o aviso de fonte ausente aparece");
        assert!(app.source_choices.is_empty());
    }

    #[test]
    fn closing_while_starting_discards_the_failure() {
        let mut app = starting();
        let tray = add_tray(&mut app);
        assert!(held(&logic(&mut app, true)));
        session_arrives(&mut app, Err(anyhow::anyhow!("sem placa de vídeo")));
        assert!(closes(&logic(&mut app, false)));
        assert!(app.error.is_none());
        assert!(tray.borrow().notices.is_empty());
    }

    #[test]
    fn while_closing_nothing_new_starts_and_the_screen_says_so() {
        let mut app = starting();
        logic(&mut app, true);
        assert!(shows(&mut app, "Encerrando…"));
        session_arrives(&mut app, Err(anyhow::anyhow!("falhou")));
        logic(&mut app, false);
        started();
        from_the_tray(&mut app);
        assert!(!started().contains(&"start".to_owned()));
        assert!(matches!(app.stream, Stream::Idle));
    }

    #[test]
    fn closing_does_not_turn_into_the_restart_of_a_ready_update() {
        let mut app = ready();
        on_air(&mut app);
        app.stop_stream();
        app.update_ready = Some(keep::update::Prepared::inert());
        assert!(held(&logic(&mut app, true)));
        started();
        app.mailbox.post(Event::Stopped);
        assert!(closes(&logic(&mut app, false)));
        assert!(!app.restarting);
        assert!(!started().contains(&"update-apply".to_owned()));
    }

    #[test]
    fn the_wait_to_close_has_a_limit() {
        let mut app = starting();
        assert!(held(&logic(&mut app, true)));
        app.closing = Instant::now().checked_sub(CLOSE_LIMIT);
        assert!(closes(&logic(&mut app, false)));
        assert!(!held(&logic(&mut app, true)));
    }

    #[test]
    fn a_session_that_arrives_late_still_gets_time_to_stop() {
        let mut app = starting();
        logic(&mut app, true);
        // Quase no limite: encerrar a sessão tem o seu próprio prazo.
        app.closing = Instant::now().checked_sub(CLOSE_LIMIT - Duration::from_millis(1));
        session_arrives(&mut app, Ok(()));
        logic(&mut app, false);
        std::thread::sleep(Duration::from_millis(5));
        assert!(held(&logic(&mut app, true)));
    }

    #[test]
    fn closing_is_immediate_when_nothing_is_starting_or_stopping() {
        let mut app = ready();
        assert!(!held(&logic(&mut app, true)));
        // No ar, quem encerra e espera a sala é o `on_exit`.
        on_air(&mut app);
        assert!(!held(&logic(&mut app, true)));
    }

    #[test]
    fn closing_is_still_refused_while_the_new_version_is_opening() {
        let mut app = ready();
        app.restarting = true;
        assert!(held(&logic(&mut app, true)));
        app.mailbox.post(Event::UpdateApplied(Ok(())));
        let commands = logic(&mut app, false);
        assert!(closes(&commands) && !held(&commands));
    }

    #[test]
    fn nothing_starts_or_stops_while_the_new_version_is_opening() {
        let mut app = ready();
        app.restarting = true;
        from_the_tray(&mut app);
        on_air(&mut app);
        from_the_tray(&mut app);
        assert!(started().is_empty());
        assert!(matches!(app.stream, Stream::Live(_)));
    }

    const OPTIONS: &str = "Opções do servidor";
    const TOKEN_PAGE: &str = "Conectar Cloudflare";
    const CONNECT: &str = "Conectar";
    const REMOVE: &str = "Remover o Keep deste servidor";
    const CONFIRM: &str = "Clique de novo para confirmar";

    /// Um servidor liberado, escolhido, de que a conta de teste é admin.
    fn mine(turn: TurnSource) -> Guild {
        Guild { turn, ..guild("1", "Servidor A", KeepState::Approved, true) }
    }

    fn running(app: &KeepApp) -> Option<Op> {
        let admin = app.guild_admin.as_ref().expect("a tela do servidor está aberta");
        admin.running.as_ref().map(|(_, op)| op.clone())
    }

    fn admin_answers(app: &mut KeepApp, result: AdminResult) {
        let admin = app.guild_admin.as_ref().expect("a tela do servidor está aberta");
        let request = admin.running.as_ref().expect("há uma operação").0.clone();
        let account = Box::new(app.account.clone().unwrap());
        app.mailbox.post(Event::GuildAdmin(request, result, account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    /// Como `admin_answers`, para o consumo por live, que chega depois do uso.
    fn report_answers(app: &mut KeepApp, result: AdminResult) {
        let admin = app.guild_admin.as_ref().expect("a tela do servidor está aberta");
        let request = admin.report_wait.clone().expect("há um relatório a caminho");
        let account = Box::new(app.account.clone().unwrap());
        app.mailbox.post(Event::GuildAdmin(request, result, account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    fn channels() -> AdminResult {
        let channel = |id: &str, name: &str| Channel { id: id.to_owned(), name: name.to_owned() };
        AdminResult::Channels(Ok(vec![channel("10", "geral"), channel("20", "lives")]))
    }

    fn usage(shared_with: u32) -> AdminResult {
        let usage = RelayUsage {
            state: RelayState::Ok,
            used_bytes: Some(20_000_000_000),
            limit_bytes: 750_000_000_000,
            window_days: 31,
            owner: false,
        };
        AdminResult::Usage(Ok(GuildUsage { usage, shared_with }))
    }

    fn report() -> AdminResult {
        AdminResult::Report(Ok(RelayReport {
            state: RelayState::Ok,
            days: 31,
            total_bytes: 20_000_000_000,
            unattributed_bytes: 0,
            hosts: Vec::new(),
        }))
    }

    fn refused(code: &str, accounts: &[(&str, &str)]) -> AdminResult {
        let accounts =
            accounts.iter().map(|(id, name)| ((*id).to_owned(), (*name).to_owned())).collect();
        AdminResult::Saved(Err(CloudflareRefused { code: code.to_owned(), accounts }.into()))
    }

    /// A tela do servidor recém-aberta pelo botão, antes de qualquer resposta.
    fn opened_options(guild: Guild) -> KeepApp {
        let mut app = ready();
        app.system.open_url = |url| {
            OPENED.with_borrow_mut(|opened| opened.push(url.to_owned()));
            Ok(())
        };
        OPENED.take();
        let name = guild.name.clone();
        set_guilds(&mut app, vec![guild]);
        open_options(&mut app, &name);
        shows(&mut app, "STATUS");
        app
    }

    /// A engrenagem de um servidor na lista da barra.
    fn gear_of(name: &str) -> String {
        format!("{OPTIONS}: {name}")
    }

    /// Abre a lista pela barra e clica na engrenagem do servidor.
    fn open_options(app: &mut KeepApp, name: &str) {
        click(app, name);
        click(app, &gear_of(name));
    }

    /// A tela do servidor com os canais e, se houver conta própria, o consumo já lidos.
    fn options_of(guild: Guild) -> KeepApp {
        let own = guild.turn == TurnSource::Own;
        let mut app = opened_options(guild);
        admin_answers(&mut app, channels());
        if own {
            shows(&mut app, "CLOUDFLARE");
            admin_answers(&mut app, usage(1));
            report_answers(&mut app, report());
        }
        started();
        app
    }

    /// Se o campo do token ainda guarda o próprio histórico, com cópias do que teve.
    fn field_remembers(app: &KeepApp) -> bool {
        let id = eframe::egui::Id::unique("cloudflare-token");
        TextEditState::load(&app.mailbox.context, id).is_some()
    }

    fn typed_token(app: &KeepApp) -> (&str, &str) {
        let admin = app.guild_admin.as_ref().expect("a tela do servidor está aberta");
        (&admin.token, &admin.held)
    }

    fn connecting(token: &str) -> KeepApp {
        let mut app = options_of(mine(TurnSource::None));
        paste_token(&mut app, token);
        click(&mut app, CONNECT);
        app
    }

    #[test]
    fn each_server_of_an_admin_has_its_own_gear_without_changing_the_choice() {
        let mut app = ready();
        let other = guild("2", "Servidor B", KeepState::Approved, true);
        set_guilds(&mut app, vec![mine(TurnSource::None), other]);
        click(&mut app, "Servidor A");
        assert!(has_button(&mut app, &gear_of("Servidor A")));
        click(&mut app, &gear_of("Servidor B"));
        assert_eq!(app.screen, Screen::Guild);
        assert!(shows(&mut app, "Servidor B"), "são as opções do servidor B");
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
    }

    #[test]
    fn on_air_the_list_still_reaches_the_options_but_does_not_switch() {
        let mut app = ready();
        let other = guild("2", "Servidor B", KeepState::Approved, true);
        set_guilds(&mut app, vec![mine(TurnSource::None), other]);
        on_air(&mut app);
        click(&mut app, "Servidor A");
        click(&mut app, "Servidor B");
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
        assert!(!shows(&mut app, "+ Adicionar Keep a um servidor"));
        // O clique na linha, que no ar não troca nada, fecha a lista.
        assert!(!shows(&mut app, &gear_of("Servidor B")));
        click(&mut app, "Servidor A");
        click(&mut app, &gear_of("Servidor B"));
        assert_eq!(app.screen, Screen::Guild);
    }

    #[test]
    fn a_gear_reached_by_keyboard_is_brought_into_view_and_opens_the_options() {
        let mut app = ready();
        let servers = (1..=14)
            .map(|n| guild(&n.to_string(), &format!("Servidor {n:02}"), KeepState::Approved, true));
        set_guilds(&mut app, servers.collect());
        app.config.guild_id = Some("1".to_owned());
        click(&mut app, "Servidor 01");
        let last = gear_of("Servidor 12");
        focus(&mut app, &last);
        wait(&mut app, 1.0);
        let named = rects_at(&mut app, "Servidor 01", SIZE);
        // A linha da lista tem o mesmo nome; a barra é a que começa na borda.
        let bar = *named.iter().find(|rect| rect.left() < 1.0).expect("a barra");
        let gear = rects_at(&mut app, &last, SIZE)[0];
        assert!(gear.top() > bar.bottom() && gear.bottom() < bar.bottom() + 320.0, "{gear:?}");
        press(&mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Guild);
        assert_eq!(app.config.guild_id.as_deref(), Some("1"));
    }

    #[test]
    fn on_air_the_bar_of_an_admin_says_the_options_are_there() {
        let mut app = ready();
        set_guilds(&mut app, vec![mine(TurnSource::None)]);
        on_air(&mut app);
        let bar = position(&mut app, "Servidor A");
        draw(&mut app, vec![eframe::egui::Event::PointerMoved(bar)]);
        wait(&mut app, 1.0);
        assert!(shows(
            &mut app,
            "Pare a transmissão para trocar de servidor. Clique para as opções do servidor."
        ));
    }

    #[test]
    fn opening_the_options_by_keyboard_closes_the_list_at_once() {
        let mut app = ready();
        set_guilds(&mut app, vec![mine(TurnSource::None)]);
        app.animations = true;
        click(&mut app, "Servidor A");
        focus(&mut app, &gear_of("Servidor A"));
        press(&mut app, Key::Enter, Modifiers::NONE);
        assert!(app.transition.is_some());
        assert!(!shows(&mut app, &gear_of("Servidor A")));
    }

    #[test]
    fn while_adding_keep_the_gears_of_the_list_still_work() {
        let mut app = ready();
        set_guilds(&mut app, vec![mine(TurnSource::None), addable("3", "Servidor C")]);
        app.adding = Some(Adding::Choosing);
        open_options(&mut app, "Servidor A");
        assert_eq!(app.screen, Screen::Guild);
    }

    #[test]
    fn only_admins_see_the_configure_button() {
        let mut app = ready();
        click(&mut app, "Servidor A");
        let named = texts(&mut app).iter().filter(|text| *text == "Servidor A").count();
        assert_eq!(named, 2, "a lista abriu: o nome está na barra e na linha");
        assert!(!shows(&mut app, &gear_of("Servidor A")));
        press(&mut app, Key::Escape, Modifiers::NONE);
        set_guilds(&mut app, vec![mine(TurnSource::None)]);
        assert!(!shows(&mut app, &gear_of("Servidor A")), "só dentro da lista");
        open_options(&mut app, "Servidor A");
        assert_eq!(app.screen, Screen::Guild);
        assert!(shows(&mut app, "Liberado"));
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert_eq!(app.screen, Screen::Stream);
        assert!(app.guild_admin.is_none());
    }

    #[test]
    fn the_relay_panel_is_the_owners_and_the_privacy_notice_is_everyones() {
        let mut app = settings_of(true);
        assert!(has_button(&mut app, "Cloudflare TURN"));
        assert!(shows(&mut app, "Aviso de privacidade"));

        let mut app = settings_of(false);
        assert!(!has_button(&mut app, "Cloudflare TURN"));
        assert!(shows(&mut app, "Aviso de privacidade"));
    }

    #[test]
    fn the_settings_ask_for_the_usage_even_without_the_relay_panel() {
        let mut app = ready();
        app.screen = Screen::Settings;
        // Quem diz se a pessoa é o dono é essa consulta.
        assert!(!has_button(&mut app, "Cloudflare TURN"));
        assert!(app.usage_request.is_some());
    }

    #[test]
    fn a_pending_server_is_named_while_there_is_nowhere_to_stream() {
        let mut app = ready();
        set_guilds(&mut app, vec![guild("3", "Servidor C", KeepState::Pending, true)]);
        assert!(shows(&mut app, NO_SERVER));
        assert!(shows(&mut app, "Aguardando aprovação: Servidor C"));

        set_guilds(
            &mut app,
            vec![approved("1", "Servidor A"), guild("3", "Servidor C", KeepState::Pending, true)],
        );
        assert!(!shows(&mut app, "Aguardando aprovação: Servidor C"));
    }

    #[test]
    fn the_empty_server_panel_can_ask_for_the_list_again() {
        for is_admin in [true, false] {
            let mut app = ready();
            set_guilds(&mut app, vec![guild("3", "Servidor C", KeepState::None, is_admin)]);
            assert!(has_button(&mut app, "Atualizar"));
            assert!(app.guilds_request.is_none(), "a lista é recente");
            click(&mut app, "Atualizar");
            assert!(app.guilds_request.is_some());
        }
    }

    #[test]
    fn opening_the_add_panel_reads_the_list_again() {
        let app = choosing(vec![addable("3", "Servidor C")]);
        assert!(app.guilds_request.is_some());

        let mut app = two_servers();
        app.refresh_guilds(true);
        let older = app.guilds_request.clone().unwrap();
        click(&mut app, "Servidor A");
        click(&mut app, ADD_ITEM);
        let newer = app.guilds_request.clone().unwrap();
        assert!(!Arc::ptr_eq(&older, &newer), "uma consulta anterior traria a lista antiga");
    }

    #[test]
    fn removing_a_migrated_server_says_the_owners_relay_is_lost() {
        const LOST: &str = "Este servidor usa a retransmissão do dono do Keep. Ao remover, ele a \
                            perde para sempre: adicionar o Keep de novo não a devolve.";
        let mut app = options_of(mine(TurnSource::Legacy));
        assert!(!shows(&mut app, LOST));
        let before = button_position(&mut app, REMOVE);
        click(&mut app, REMOVE);
        assert!(shows(&mut app, LOST));
        assert_eq!(button_position(&mut app, CONFIRM).y, before.y, "o botão não sai do lugar");

        let mut app = options_of(mine(TurnSource::None));
        click(&mut app, REMOVE);
        assert!(has_button(&mut app, CONFIRM));
        assert!(!shows(&mut app, LOST));
    }

    #[test]
    fn a_pending_server_waits_and_can_only_be_removed() {
        let pending = guild("3", "Servidor C", KeepState::Pending, true);
        let mut app = choosing(vec![pending]);
        click(&mut app, OPTIONS);
        assert!(shows(&mut app, "Aguardando aprovação"));
        assert!(!shows(&mut app, "CANAL DE AVISO"));
        assert!(!shows(&mut app, "CLOUDFLARE"));
        assert!(has_button(&mut app, REMOVE));
        assert!(started().is_empty());
    }

    #[test]
    fn the_channel_is_saved_from_the_list() {
        let mut app = options_of(mine(TurnSource::None));
        assert!(!is_enabled(&mut app, "Salvar"));
        click(&mut app, "Escolha um canal");
        click(&mut app, "#lives");
        click(&mut app, "Salvar");
        assert_eq!(running(&app), Some(Op::Announce("20".to_owned())));
        assert_eq!(started(), ["guild-save"]);
        assert!(!is_enabled(&mut app, "Salvar"), "uma operação por vez");
        let saved = Guild { announce_channel_id: Some("20".to_owned()), ..mine(TurnSource::None) };
        admin_answers(&mut app, AdminResult::Saved(Ok(saved)));
        assert!(shows(&mut app, "Canal salvo. O bot mandou uma mensagem de teste lá."));
        assert!(shows(&mut app, "#lives"));
        let Some((_, Ok(list))) = &app.guilds else { panic!("sem lista") };
        assert_eq!(list.guilds[0].announce_channel_id.as_deref(), Some("20"));
    }

    #[test]
    fn connect_is_disabled_until_a_token_is_pasted() {
        let mut app = options_of(mine(TurnSource::None));
        assert!(!is_enabled(&mut app, CONNECT));
        paste_token(&mut app, "   ");
        assert!(!is_enabled(&mut app, CONNECT));
        paste_token(&mut app, "abc");
        assert!(is_enabled(&mut app, CONNECT));
        click(&mut app, TOKEN_PAGE);
        assert_eq!(OPENED.take(), ["https://keep.invalid/token"]);
    }

    #[test]
    fn a_question_mark_explains_the_card_and_the_permissions() {
        let mut app = options_of(mine(TurnSource::None));
        let help = "Ajuda: Conta nova: antes, ative o Realtime no painel da Cloudflare. Ela pede um cartão de crédito, mas só cobra acima de 1 TB por mês, e o Keep \
            desliga a retransmissão no limite escolhido (750 GB de início). Depois, o botão abre a \
            página do token com as permissões necessárias já marcadas: não precisa mudar nada. Se \
            ela pedir, escolha a conta, avance até criar o token, copie e cole aqui.";
        click(&mut app, help);
        assert!(shows(&mut app, help.trim_start_matches("Ajuda: ")));
    }

    #[test]
    fn the_pasted_token_is_trimmed_and_cleared_after_sending() {
        let mut app = connecting("  segredo-123 \n");
        assert!(!field_remembers(&app), "o desfazer do campo guardaria o token");
        assert_eq!(running(&app), Some(Op::Connect(None)));
        assert_eq!(typed_token(&app), ("", "segredo-123"));
        assert!(!texts(&mut app).iter().any(|text| text.contains("segredo")));

        admin_answers(&mut app, AdminResult::Saved(Ok(mine(TurnSource::Own))));
        assert_eq!(typed_token(&app), ("", ""));

        let mut app = connecting("segredo");
        admin_answers(&mut app, AdminResult::Saved(Err(anyhow::anyhow!("sem rede"))));
        assert_eq!(typed_token(&app), ("", ""));
        assert!(shows(&mut app, "Sem rede"));
    }

    #[test]
    fn choosing_an_account_resends_with_it() {
        let mut app = connecting("segredo");
        let accounts = [("a".repeat(32), "Primeira"), ("b".repeat(32), "Segunda")];
        let accounts: Vec<(&str, &str)> =
            accounts.iter().map(|(id, name)| (id.as_str(), *name)).collect();
        admin_answers(&mut app, refused("choose-account", &accounts));
        assert!(shows(&mut app, "Escolha a conta Cloudflare do servidor."));
        assert_eq!(typed_token(&app), ("", "segredo"));
        click(&mut app, "Primeira");
        click(&mut app, "Segunda");
        click(&mut app, CONNECT);
        assert_eq!(running(&app), Some(Op::Connect(Some("b".repeat(32)))));
        assert_eq!(typed_token(&app), ("", "segredo"));
        admin_answers(&mut app, AdminResult::Saved(Ok(mine(TurnSource::Own))));
        assert_eq!(typed_token(&app), ("", ""));
        assert!(!shows(&mut app, "Escolha a conta Cloudflare do servidor."));
    }

    #[test]
    fn an_account_that_was_not_listed_is_asked_by_its_id() {
        let mut app = connecting("segredo");
        admin_answers(&mut app, refused("choose-account", &[]));
        assert!(shows(&mut app, "ID da conta Cloudflare"));
        assert!(!is_enabled(&mut app, CONNECT));
        paste_account_id(&mut app, "123");
        assert!(!is_enabled(&mut app, CONNECT));
        let id = "0123456789abcdef0123456789ABCDEF";
        app.guild_admin.as_mut().unwrap().account_id.clear();
        paste_account_id(&mut app, &format!(" {id} "));
        click(&mut app, CONNECT);
        assert_eq!(running(&app), Some(Op::Connect(Some(id.to_owned()))));
        admin_answers(&mut app, refused("missing-realtime", &[]));
        assert_eq!(typed_token(&app), ("", ""));
        assert!(!shows(&mut app, "ID da conta Cloudflare"));
    }

    #[test]
    fn giving_up_on_choosing_an_account_forgets_the_token() {
        let mut app = connecting("segredo");
        admin_answers(&mut app, refused("choose-account", &[]));
        click(&mut app, "Cancelar");
        assert_eq!(typed_token(&app), ("", ""));
        assert!(has_button(&mut app, TOKEN_PAGE));
    }

    #[test]
    fn an_account_connected_by_someone_else_ends_the_choice_and_forgets_the_token() {
        let mut app = connecting("segredo");
        admin_answers(&mut app, refused("choose-account", &[]));
        set_guilds(&mut app, vec![mine(TurnSource::Own)]);
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(typed_token(&app).1, "");
    }

    #[test]
    fn leaving_the_screen_forgets_the_token() {
        for leave in ["Voltar (Esc)", "Configurações", "Sair da conta", "Esc"] {
            let mut app = options_of(mine(TurnSource::None));
            paste_token(&mut app, "segredo");
            assert!(field_remembers(&app));
            match leave {
                "Sair da conta" => {
                    app.log_out();
                }
                // A tela do servidor cobre a barra lateral: aqui a troca vem por fora.
                "Configurações" => app.screen = Screen::Settings,
                "Esc" => {
                    // Com o campo em edição, o primeiro Esc é dele.
                    press(&mut app, Key::Escape, Modifiers::NONE);
                    if app.guild_admin.is_some() {
                        press(&mut app, Key::Escape, Modifiers::NONE);
                    }
                }
                _ => click(&mut app, leave),
            }
            shows(&mut app, "STATUS");
            assert!(app.guild_admin.is_none(), "{leave}");
            assert!(!field_remembers(&app), "{leave}");
        }
    }

    #[test]
    fn a_missing_permission_is_explained() {
        for (code, phrase) in [
            (
                "missing-realtime",
                "A Cloudflare não deixou criar o TURN. Em conta nova, ative antes o Realtime (pede um cartão). Se já está ativo, crie outro token pelo botão.",
            ),
            (
                "missing-analytics",
                "O token não tem a permissão Account Analytics. Crie outro pelo botão.",
            ),
        ] {
            let mut app = connecting("segredo");
            admin_answers(&mut app, refused(code, &[]));
            assert!(shows(&mut app, phrase), "{code}");
        }
    }

    #[test]
    fn a_shared_account_says_how_many_servers_use_it() {
        let phrase = "Esta conta é usada por 3 servidores; o limite vale para todos.";
        let mut app = opened_options(mine(TurnSource::Own));
        admin_answers(&mut app, channels());
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(running(&app), Some(Op::Usage));
        admin_answers(&mut app, usage(3));
        report_answers(&mut app, report());
        assert!(shows(&mut app, phrase));
        assert!(shows(&mut app, "20,0 GB usados de 750 GB nos últimos 31 dias"));
        assert!(shows(&mut app, "TOTAL: 20,0 GB"));

        let mut app = options_of(mine(TurnSource::Own));
        assert!(!texts(&mut app).iter().any(|text| text.starts_with("Esta conta é usada")));
    }

    #[test]
    fn usage_is_only_asked_for_an_own_account_and_only_once() {
        let mut app = opened_options(mine(TurnSource::Own));
        admin_answers(&mut app, channels());
        shows(&mut app, "CLOUDFLARE");
        admin_answers(&mut app, AdminResult::Usage(Err(anyhow::anyhow!("sem rede"))));
        assert!(shows(&mut app, "Sem rede"));
        assert_eq!(running(&app), None);
        assert_eq!(started(), ["guild-channels", "guild-usage"]);
        click(&mut app, "Tentar de novo");
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(started(), ["guild-usage"]);

        for turn in [TurnSource::None, TurnSource::Legacy] {
            let mut app = options_of(mine(turn));
            shows(&mut app, "CLOUDFLARE");
            assert_eq!(running(&app), None);
            assert!(started().is_empty());
        }
        let mut app = options_of(mine(TurnSource::Legacy));
        assert!(shows(&mut app, "Usa a retransmissão do dono do Keep."));
    }

    #[test]
    fn the_limit_is_saved_and_the_account_can_be_disconnected() {
        let mut app = options_of(mine(TurnSource::Own));
        assert!(!is_enabled(&mut app, "Salvar limite"));
        app.guild_admin.as_mut().unwrap().limit_gb = Some(500);
        click(&mut app, "Salvar limite");
        assert_eq!(running(&app), Some(Op::Limit(500)));
        admin_answers(&mut app, AdminResult::Saved(Ok(mine(TurnSource::Own))));
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(running(&app), Some(Op::Usage), "o consumo é lido de novo");
        admin_answers(&mut app, usage(1));
        click(&mut app, "Desconectar");
        wait(&mut app, 1.0);
        click(&mut app, CONFIRM);
        assert_eq!(running(&app), Some(Op::Disconnect));
        admin_answers(&mut app, AdminResult::Saved(Ok(mine(TurnSource::None))));
        assert!(has_button(&mut app, TOKEN_PAGE));
    }

    const TOKEN_LOST: &str =
        "Vai ser preciso colar um token de novo. Sem isso, só há conexão direta.";

    #[test]
    fn disconnecting_asks_for_confirmation() {
        let mut app = options_of(mine(TurnSource::Own));
        click(&mut app, "Desconectar");
        assert_eq!(running(&app), None, "um clique só não desconecta");
        assert!(started().is_empty());
        assert!(shows(&mut app, TOKEN_LOST));
        assert!(has_button(&mut app, CONFIRM));
        // Um segundo clique logo em seguida é um clique duplo, não uma confirmação.
        click(&mut app, CONFIRM);
        assert_eq!(running(&app), None);
        wait(&mut app, 0.7);
        click(&mut app, CONFIRM);
        assert_eq!(running(&app), Some(Op::Disconnect));
        assert_eq!(started(), ["guild-save"]);
    }

    #[test]
    fn the_armed_disconnect_does_not_move_its_button() {
        let mut app = options_of(mine(TurnSource::Own));
        let before = position(&mut app, "Desconectar");
        let left = spans(&mut app, "Desconectar")[0].0;
        click(&mut app, "Desconectar");
        assert_eq!(position(&mut app, CONFIRM).y, before.y);
        assert_eq!(spans(&mut app, CONFIRM)[0].0, left);
    }

    #[test]
    fn arming_one_confirmation_disarms_the_other() {
        let mut app = options_of(mine(TurnSource::Own));
        click(&mut app, REMOVE);
        assert!(has_button(&mut app, CONFIRM));
        click(&mut app, "Desconectar");
        assert!(has_button(&mut app, REMOVE), "a remoção voltou ao começo");
        assert!(shows(&mut app, TOKEN_LOST));
        wait(&mut app, 1.0);
        click(&mut app, REMOVE);
        assert!(!shows(&mut app, TOKEN_LOST), "a desconexão voltou ao começo");
        assert!(has_button(&mut app, "Desconectar"));
        assert_eq!(running(&app), None);
        assert!(started().is_empty());
    }

    fn key_event(key: Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// Segura a tecla: o sistema repete o aperto a cada quadro, sem soltar.
    fn hold(app: &mut KeepApp, key: Key, seconds: f32) {
        for _ in 0..(seconds * 60.0).ceil() as u32 {
            draw(app, vec![key_event(key, true)]);
        }
    }

    fn release(app: &mut KeepApp, key: Key) {
        draw(app, vec![key_event(key, false)]);
    }

    #[test]
    fn a_held_key_does_not_confirm_the_removal() {
        for key in [Key::Enter, Key::Space] {
            let mut app = options_of(mine(TurnSource::None));
            focus(&mut app, REMOVE);
            hold(&mut app, key, 2.0);
            assert_eq!(running(&app), None, "{key:?} segura");
            assert!(started().is_empty());
            // Soltar e apertar de novo confirma.
            release(&mut app, key);
            press(&mut app, key, Modifiers::NONE);
            assert_eq!(running(&app), Some(Op::Remove), "{key:?} solta e apertada");
        }
    }

    #[test]
    fn the_keyboard_gesture_still_confirms() {
        let mut app = options_of(mine(TurnSource::None));
        focus(&mut app, REMOVE);
        press(&mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(running(&app), None);
        wait(&mut app, 1.0);
        press(&mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(running(&app), Some(Op::Remove));
    }

    #[test]
    fn a_held_key_does_not_confirm_a_disconnect() {
        let mut app = options_of(mine(TurnSource::Own));
        focus(&mut app, "Desconectar");
        hold(&mut app, Key::Enter, 2.0);
        assert_eq!(running(&app), None);
        release(&mut app, Key::Enter);
        press(&mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(running(&app), Some(Op::Disconnect));
    }

    #[test]
    fn leaving_the_server_screen_disarms_the_disconnect() {
        let mut app = options_of(mine(TurnSource::Own));
        click(&mut app, "Desconectar");
        click(&mut app, "Voltar (Esc)");
        open_options(&mut app, "Servidor A");
        shows(&mut app, "STATUS");
        admin_answers(&mut app, channels());
        shows(&mut app, "CLOUDFLARE");
        admin_answers(&mut app, usage(1));
        assert!(has_button(&mut app, "Desconectar"));
        assert!(!shows(&mut app, TOKEN_LOST));
    }

    const LIMIT: &str = "Limite: 750 GB em 31 dias";
    const ASKING_USAGE: &str = "Consultando o consumo…";

    /// A tela do servidor com o limite já lido e o relatório ainda a caminho.
    fn waiting_for_the_report() -> KeepApp {
        let mut app = opened_options(mine(TurnSource::Own));
        admin_answers(&mut app, channels());
        shows(&mut app, "CLOUDFLARE");
        admin_answers(&mut app, usage(1));
        started();
        app
    }

    #[test]
    fn the_server_limit_shows_before_its_report() {
        let mut app = waiting_for_the_report();
        assert!(shows(&mut app, LIMIT));
        assert!(shows(&mut app, ASKING_USAGE));
        assert_eq!(running(&app), None);
        report_answers(&mut app, report());
        assert!(!shows(&mut app, ASKING_USAGE));
        assert!(shows(&mut app, "TOTAL: 20,0 GB"));
    }

    #[test]
    fn a_failed_report_keeps_the_limit_on_screen() {
        let mut app = waiting_for_the_report();
        report_answers(&mut app, AdminResult::Report(Err(anyhow::anyhow!("sem rede"))));
        assert!(shows(&mut app, LIMIT));
        assert!(shows(&mut app, "Sem rede"));
        click(&mut app, "Tentar de novo");
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(running(&app), Some(Op::Usage));
        assert!(app.guild_admin.as_ref().unwrap().report.is_none());
    }

    #[test]
    fn saving_the_limit_discards_the_report_on_the_way() {
        let mut app = waiting_for_the_report();
        let old = app.guild_admin.as_ref().unwrap().report_wait.clone().unwrap();
        let account = Box::new(app.account.clone().unwrap());
        app.guild_admin.as_mut().unwrap().limit_gb = Some(500);
        click(&mut app, "Salvar limite");
        admin_answers(&mut app, AdminResult::Saved(Ok(mine(TurnSource::Own))));
        assert!(old.load(std::sync::atomic::Ordering::Acquire));
        app.mailbox.post(Event::GuildAdmin(old, report(), account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.guild_admin.as_ref().unwrap().report.is_none());
    }

    #[test]
    fn leaving_the_screen_cancels_the_report_on_the_way() {
        let mut app = waiting_for_the_report();
        let old = app.guild_admin.as_ref().unwrap().report_wait.clone().unwrap();
        click(&mut app, "Voltar (Esc)");
        assert!(old.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn removing_asks_for_confirmation() {
        let mut app = options_of(mine(TurnSource::None));
        click(&mut app, REMOVE);
        assert!(started().is_empty());
        assert_eq!(running(&app), None);
        wait(&mut app, 1.0);
        click(&mut app, CONFIRM);
        assert_eq!(running(&app), Some(Op::Remove));
        assert_eq!(started(), ["guild-remove"]);
        app.guilds_request = None;
        admin_answers(&mut app, AdminResult::Removed(Ok(())));
        assert_eq!(app.screen, Screen::Stream);
        assert!(app.guild_admin.is_none());
        assert!(app.guilds_request.is_some(), "a lista é consultada de novo");
        assert!(app.streamable_guilds().is_empty());
        assert!(app.config.guild_id.is_none(), "quem removeu não precisa de aviso");
    }

    #[test]
    fn an_owner_only_refusal_is_shown() {
        let phrase = "Só o dono do Keep pode fazer isso.";
        let mut app = options_of(mine(TurnSource::Legacy));
        click(&mut app, REMOVE);
        wait(&mut app, 1.0);
        click(&mut app, CONFIRM);
        admin_answers(&mut app, AdminResult::Removed(Err(anyhow::anyhow!(phrase))));
        assert_eq!(app.screen, Screen::Guild);
        assert!(shows(&mut app, phrase));
        assert!(has_button(&mut app, REMOVE), "a confirmação recomeça");
    }

    #[test]
    fn a_server_without_the_bot_offers_to_add_it_again() {
        let gone = Guild {
            bot_missing: true,
            install_url: Some(INSTALL.to_owned()),
            ..mine(TurnSource::None)
        };
        let mut app = opened_options(gone);
        assert!(shows(&mut app, "O bot saiu"));
        click(&mut app, "Adicionar o bot de novo");
        assert_eq!(OPENED.take(), [INSTALL]);
        admin_answers(&mut app, AdminResult::Channels(Err(anyhow::anyhow!("sem o bot"))));
        started();
        click(&mut app, "Conferir de novo");
        shows(&mut app, "STATUS");
        assert_eq!(started(), ["guild-channels"]);
        app.guilds_request = None;
        admin_answers(&mut app, channels());
        assert!(app.guilds_request.is_some(), "o bot voltou: a lista muda");
    }

    #[test]
    fn late_answers_of_the_server_screen_are_discarded() {
        let mut app = opened_options(mine(TurnSource::None));
        let old = app.guild_admin.as_ref().unwrap().running.as_ref().unwrap().0.clone();
        let account = Box::new(app.account.clone().unwrap());
        click(&mut app, "Voltar (Esc)");
        open_options(&mut app, "Servidor A");
        shows(&mut app, "STATUS");
        app.mailbox.post(Event::GuildAdmin(old, channels(), account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.guild_admin.as_ref().unwrap().channels.is_none());
        assert_eq!(running(&app), Some(Op::Channels));
    }

    #[test]
    fn a_server_that_stops_being_mine_closes_its_screen() {
        let mut app = options_of(mine(TurnSource::None));
        set_guilds(&mut app, vec![approved("1", "Servidor A")]);
        texts(&mut app);
        assert_eq!(app.screen, Screen::Stream);
        assert!(app.guild_admin.is_none());
    }

    #[test]
    fn an_expired_session_on_the_server_screen_keeps_the_stop_button() {
        let mut app = options_of(mine(TurnSource::None));
        on_air(&mut app);
        assert!(has_button(&mut app, LIVE_BADGE));
        paste_token(&mut app, "segredo");
        click(&mut app, CONNECT);
        admin_answers(&mut app, AdminResult::Saved(Err(Unauthorized.into())));
        assert!(app.account.is_some());
        assert!(has_button(&mut app, LIVE_BADGE), "o caminho até o botão de parar");
        assert!(shows(&mut app, "Entre com o Discord novamente."));
        assert_eq!(typed_token(&app), ("", ""));

        let mut app = options_of(mine(TurnSource::None));
        paste_token(&mut app, "segredo");
        click(&mut app, CONNECT);
        admin_answers(&mut app, AdminResult::Saved(Err(Unauthorized.into())));
        assert!(app.account.is_none() && app.guild_admin.is_none());
    }

    /// Sai da tela com um pedido em andamento e entrega a resposta depois.
    fn answer_after_leaving(mut app: KeepApp, result: AdminResult) -> KeepApp {
        let request = app.guild_admin.as_ref().unwrap().running.as_ref().unwrap().0.clone();
        let account = Box::new(app.account.clone().unwrap());
        click(&mut app, "Voltar (Esc)");
        assert!(request.load(std::sync::atomic::Ordering::Acquire));
        app.guilds_request = None;
        app.mailbox.post(Event::GuildAdmin(request, result, account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        app
    }

    #[test]
    fn an_answer_that_arrives_after_leaving_refreshes_the_server_list() {
        for result in [
            AdminResult::Saved(Ok(mine(TurnSource::Own))),
            AdminResult::Saved(Err(anyhow::anyhow!("sem rede"))),
            AdminResult::Removed(Ok(())),
        ] {
            let app = answer_after_leaving(connecting("segredo"), result);
            assert!(app.guilds_request.is_some(), "a lista é consultada de novo");
            assert!(app.guild_admin.is_none() && app.screen == Screen::Stream);
            assert!(app.error.is_none());
            // Quem aplica a mudança é a lista nova, não a resposta largada.
            assert_eq!(app.streamable_guilds()[0].turn, TurnSource::None);
        }
        // Uma consulta que só lia não muda nada no servidor.
        let app = answer_after_leaving(opened_options(mine(TurnSource::None)), channels());
        assert!(app.guilds_request.is_none());
    }

    #[test]
    fn an_answer_of_another_session_refreshes_nothing() {
        let mut app = connecting("segredo");
        let request = app.guild_admin.as_ref().unwrap().running.as_ref().unwrap().0.clone();
        let account = Box::new(app.account.clone().unwrap());
        app.log_out();
        app.mailbox.post(Event::GuildAdmin(request, AdminResult::Removed(Ok(())), account));
        let context = app.mailbox.context.clone();
        app.receive(&context);
        assert!(app.guilds_request.is_none() && app.guilds.is_none());
    }

    #[test]
    fn a_list_asked_before_a_correction_cannot_win() {
        let gone = Guild { bot_missing: true, ..mine(TurnSource::None) };
        let mut app = opened_options(gone);
        let older = app.guilds_request.clone().expect("abrir a tela consulta a lista");
        click(&mut app, "Conferir de novo");
        assert!(older.load(std::sync::atomic::Ordering::Acquire));
        let newer = app.guilds_request.clone().expect("uma consulta nova");
        assert!(!Arc::ptr_eq(&older, &newer));

        admin_answers(&mut app, AdminResult::Channels(Err(anyhow::anyhow!("sem o bot"))));
        assert!(newer.load(std::sync::atomic::Ordering::Acquire));
        assert!(app.guilds_request.as_ref().is_some_and(|last| !Arc::ptr_eq(&newer, last)));
    }

    #[test]
    fn nothing_can_be_changed_while_an_operation_runs() {
        let mut app = connecting("segredo");
        assert!(!password_field_enabled(&mut app));
        paste_token(&mut app, "outro");
        assert_eq!(typed_token(&app).0, "");

        let mut app = options_of(mine(TurnSource::None));
        click(&mut app, "Escolha um canal");
        click(&mut app, "#lives");
        click(&mut app, "Salvar");
        click(&mut app, "#lives");
        assert!(!shows(&mut app, "#geral"), "a lista de canais não abre");

        let mut app = options_of(mine(TurnSource::Own));
        click(&mut app, "Desconectar");
        wait(&mut app, 1.0);
        click(&mut app, CONFIRM);
        let left = slider_start(&mut app);
        click_at(&mut app, left);
        assert_eq!(app.guild_admin.as_ref().unwrap().limit_gb, None);
    }

    #[test]
    fn the_account_cannot_be_changed_while_it_is_being_connected() {
        let mut app = connecting("segredo");
        let (first, second) = ("a".repeat(32), "b".repeat(32));
        let accounts = [(first.as_str(), "Primeira"), (second.as_str(), "Segunda")];
        admin_answers(&mut app, refused("choose-account", &accounts));
        click(&mut app, CONNECT);
        click(&mut app, "Primeira");
        assert!(!shows(&mut app, "Segunda"), "a lista de contas não abre");
    }

    #[test]
    fn connecting_leaves_nothing_in_the_token_field() {
        let mut app = options_of(mine(TurnSource::None));
        paste_token(&mut app, "segredo");
        click(&mut app, CONNECT);
        app.guild_admin.as_mut().unwrap().token = "sobra".to_owned();
        shows(&mut app, "CLOUDFLARE");
        assert!(field_remembers(&app));
        admin_answers(&mut app, AdminResult::Saved(Ok(mine(TurnSource::Own))));
        assert_eq!(typed_token(&app), ("", ""));
        assert!(!field_remembers(&app));
    }

    #[test]
    fn usage_of_an_account_that_left_is_forgotten() {
        let mut app = options_of(mine(TurnSource::Own));
        app.guild_admin.as_mut().unwrap().limit_gb = Some(500);
        set_guilds(&mut app, vec![mine(TurnSource::None)]);
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(app.guild_admin.as_ref().unwrap().limit_gb, None);
        set_guilds(&mut app, vec![mine(TurnSource::Own)]);
        shows(&mut app, "CLOUDFLARE");
        assert_eq!(running(&app), Some(Op::Usage), "a conta nova é consultada");
    }

    #[test]
    fn a_double_click_does_not_remove_the_server() {
        let mut app = options_of(mine(TurnSource::None));
        let button = button_position(&mut app, REMOVE);
        click_at(&mut app, button);
        let confirm = button_position(&mut app, CONFIRM);
        click_at(&mut app, confirm);
        assert_eq!(running(&app), None);
        assert!(started().is_empty());
        wait(&mut app, 1.0);
        click_at(&mut app, confirm);
        assert_eq!(running(&app), Some(Op::Remove));
    }

    #[test]
    fn a_pending_server_without_the_bot_has_nothing_to_check() {
        let pending = Guild {
            bot_missing: true,
            install_url: Some(INSTALL.to_owned()),
            ..guild("3", "Servidor C", KeepState::Pending, true)
        };
        let mut app = choosing(vec![pending]);
        click(&mut app, OPTIONS);
        assert!(has_button(&mut app, "Adicionar o bot de novo"));
        assert!(!has_button(&mut app, "Conferir de novo"));
    }

    #[test]
    fn the_limit_goes_down_to_one_gigabyte() {
        let mut app = options_of(mine(TurnSource::Own));
        let left = slider_start(&mut app);
        click_at(&mut app, left);
        assert_eq!(app.guild_admin.as_ref().unwrap().limit_gb, Some(1));
    }

    #[test]
    fn long_names_fit_the_server_screen() {
        let long = "Servidor com um nome muito comprido ".repeat(3);
        let channel = "canal-muito-comprido".repeat(5);
        let guild = Guild {
            name: long.clone(),
            announce_channel_id: Some("10".to_owned()),
            ..mine(TurnSource::None)
        };
        let mut app = opened_options(guild);
        let found = vec![Channel { id: "10".to_owned(), name: channel.clone() }];
        admin_answers(&mut app, AdminResult::Channels(Ok(found)));
        for name in [long, format!("#{channel}")] {
            let found = spans(&mut app, &name);
            assert!(!found.is_empty(), "{name}");
            assert!(
                found.iter().all(|(left, right)| *left >= 0.0 && *right <= SIZE.x),
                "{found:?}"
            );
        }
        assert!(spans(&mut app, REMOVE).iter().all(|(_, right)| *right <= SIZE.x));
    }

    const OWNER_PANEL: &str = "DONO DO KEEP, SÓ VOCÊ VÊ";
    const APPROVE: &str = "Aprovar";
    const REJECT: &str = "Recusar";
    const BLOCK: &str = "Bloquear";
    const UNBLOCK: &str = "Desbloquear";
    const LEGACY_WARNING: &str = "Este servidor veio com a sua retransmissão. Bloquear tira esse \
                                  direito para sempre: desbloquear não devolve.";

    fn asked_by_someone(id: &str, name: &str) -> Guild {
        Guild {
            requested_by: Some("123456789012345678".to_owned()),
            requested_at: Some(1_781_524_800_000),
            ..guild(id, name, KeepState::Pending, false)
        }
    }

    fn seen_as(id: &str, name: &str, keep: KeepState) -> Guild {
        guild(id, name, keep, false)
    }

    /// Abre uma das linhas do dono, qualquer que seja o resumo dela.
    fn open_fold(app: &mut KeepApp, title: &str) {
        let summary = format!("{title}: ");
        let name = texts(app)
            .into_iter()
            .find(|text| text == title || text.starts_with(&summary))
            .unwrap_or_else(|| panic!("sem a linha {title}"));
        click(app, &name);
    }

    /// As Configurações abertas por quem é, ou não, o dono do Keep.
    fn settings_of(owner: bool) -> KeepApp {
        let mut app = ready();
        let usage = RelayUsage {
            state: RelayState::Off,
            used_bytes: None,
            limit_bytes: 0,
            window_days: 31,
            owner,
        };
        app.usage = Some((Instant::now(), Ok(usage)));
        app.screen = Screen::Settings;
        started();
        app
    }

    fn deliver(app: &mut KeepApp, event: Event) {
        app.mailbox.post(event);
        let context = app.mailbox.context.clone();
        app.receive(&context);
    }

    fn owner_answers(app: &mut KeepApp, result: anyhow::Result<Vec<Guild>>) {
        let request = app.owner.request.clone().expect("a consulta do dono começou");
        let account = Box::new(app.account.clone().unwrap());
        deliver(app, Event::OwnerGuilds(request, result, account));
    }

    fn decided(app: &mut KeepApp, result: anyhow::Result<Guild>) {
        let request = app.owner.deciding.as_ref().expect("há uma decisão").0.clone();
        let account = Box::new(app.account.clone().unwrap());
        deliver(app, Event::Decided(request, result, account));
    }

    fn deciding(app: &KeepApp) -> Option<(&str, Decision)> {
        app.owner.deciding.as_ref().map(|(_, id, decision)| (id.as_str(), *decision))
    }

    /// A área do dono já com a lista.
    fn owner_area(guilds: Vec<Guild>) -> KeepApp {
        let mut app = settings_of(true);
        shows(&mut app, OWNER_PANEL);
        owner_answers(&mut app, Ok(guilds));
        open_fold(&mut app, "Servidores do Keep");
        started();
        app
    }

    #[test]
    fn a_new_list_between_the_clicks_starts_the_confirmation_over() {
        let mut app = owner_area(vec![seen_as("5", "Servidor E", KeepState::Rejected)]);
        click(&mut app, BLOCK);
        app.owner.asked = false;
        shows(&mut app, OWNER_PANEL);
        owner_answers(&mut app, Ok(vec![seen_as("5", "Servidor E", KeepState::Approved)]));
        assert!(has_button(&mut app, BLOCK));
        assert!(!has_button(&mut app, CONFIRM));
    }

    #[test]
    fn the_owner_sees_pending_servers_with_their_buttons() {
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        assert!(shows(&mut app, OWNER_PANEL));
        assert!(shows(&mut app, "Pendentes"));
        assert!(shows(&mut app, "Servidor E"));
        let when = keep::shell::local_time(1_781_524_800_000).unwrap();
        assert!(shows(&mut app, &format!("Pedido por 123456789012345678 em {when}")));
        assert!(has_button(&mut app, APPROVE));
        assert!(has_button(&mut app, REJECT));
        assert!(!has_button(&mut app, BLOCK));
    }

    #[test]
    fn others_do_not_see_the_owner_panel() {
        let mut app = settings_of(false);
        assert!(!shows(&mut app, OWNER_PANEL));
        app.usage = Some((Instant::now(), Err("sem rede".to_owned())));
        assert!(!shows(&mut app, OWNER_PANEL));
        assert!(started().is_empty());
        assert!(app.owner.request.is_none());
    }

    /// A resposta da consulta de uso que está a caminho, entregue como veio do servidor.
    fn usage_arrives(app: &mut KeepApp, result: anyhow::Result<RelayUsage>) {
        let request = app.usage_request.clone().expect("a consulta de uso começou");
        let account = Box::new(app.account.clone().unwrap());
        deliver(app, Event::Usage(request, result, account));
    }

    #[test]
    fn a_failed_usage_query_keeps_the_owner_area_and_shows_the_error() {
        let mut app = settings_of(true);
        app.refresh_usage(true);
        usage_arrives(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, OWNER_PANEL), "a seção não some");
        assert!(shows(&mut app, "Sem rede"));
        assert!(has_button(&mut app, "Cloudflare TURN"));
        assert!(app.usage.as_ref().is_some_and(|(_, usage)| usage.is_ok()));
        assert!(app.usage_request.is_none());
        click(&mut app, "Tentar de novo");
        assert!(app.usage_request.is_some(), "a consulta recomeça");
        usage_arrives(&mut app, Ok(owner_usage()));
        assert!(shows(&mut app, OWNER_PANEL));
        assert!(!shows(&mut app, "Sem rede"), "o erro some quando a consulta dá certo");
    }

    #[test]
    fn signing_out_forgets_that_the_account_was_the_owner() {
        let mut app = settings_of(true);
        app.refresh_usage(true);
        usage_arrives(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, OWNER_PANEL));
        click(&mut app, "Sair da conta");
        assert!(app.usage.is_none());
        assert!(app.usage_error.is_none());
        sign_in(&mut app);
        app.screen = Screen::Settings;
        assert!(!shows(&mut app, OWNER_PANEL), "nem por um instante");
        app.refresh_usage(true);
        usage_arrives(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(!shows(&mut app, OWNER_PANEL));
        assert!(!shows(&mut app, "Sem rede"));
        assert!(app.usage_error.is_none());
    }

    #[test]
    fn the_owner_list_is_asked_once_each_time_the_settings_open() {
        let mut app = settings_of(true);
        open_fold(&mut app, "Servidores do Keep");
        assert!(shows(&mut app, "Consultando os servidores…"));
        shows(&mut app, OWNER_PANEL);
        assert_eq!(started(), ["owner-guilds"]);
        owner_answers(&mut app, Ok(Vec::new()));
        assert!(shows(&mut app, "Nenhum pedido pendente."));
        assert!(started().is_empty());
        click(&mut app, "Voltar (Esc)");
        click(&mut app, "Configurações");
        shows(&mut app, OWNER_PANEL);
        assert_eq!(started(), ["owner-guilds"]);
    }

    #[test]
    fn approved_rejected_and_blocked_servers_have_their_own_button() {
        for (keep, title, label) in [
            (KeepState::Approved, "Liberados", BLOCK),
            (KeepState::Rejected, "Recusados", BLOCK),
            (KeepState::Blocked, "Bloqueados", UNBLOCK),
        ] {
            let mut app = owner_area(vec![seen_as("5", "Servidor E", keep)]);
            assert!(shows(&mut app, title), "{title}");
            assert!(has_button(&mut app, label), "{title}");
            assert!(!has_button(&mut app, APPROVE) && !has_button(&mut app, REJECT));
        }
        // Servidor configurado antes do cadastro pode não ter nome.
        let mut app = owner_area(vec![seen_as("5", "", KeepState::Approved)]);
        assert!(shows(&mut app, "Servidor 5"));
    }

    #[test]
    fn approving_refreshes_the_list() {
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        app.owner.asked = false;
        shows(&mut app, OWNER_PANEL);
        let older_list = app.owner.request.clone().expect("uma consulta em andamento");
        app.refresh_guilds(true);
        let older_guilds = app.guilds_request.clone().expect("outra, da tela principal");
        started();

        click(&mut app, APPROVE);
        assert_eq!(deciding(&app), Some(("5", Decision::Approve)));
        assert_eq!(started(), ["owner-decide"]);
        decided(&mut app, Ok(seen_as("5", "Servidor E", KeepState::Approved)));

        assert!(older_list.load(std::sync::atomic::Ordering::Acquire));
        assert!(older_guilds.load(std::sync::atomic::Ordering::Acquire));
        assert!(app.owner.request.as_ref().is_some_and(|new| !Arc::ptr_eq(new, &older_list)));
        assert!(app.guilds_request.as_ref().is_some_and(|new| !Arc::ptr_eq(new, &older_guilds)));
        assert_eq!(started(), ["owner-guilds"]);
        // Enquanto a lista nova não chega, vale a resposta da decisão.
        assert!(shows(&mut app, "Liberados"));
        assert!(!has_button(&mut app, APPROVE));

        let account = Box::new(app.account.clone().unwrap());
        let stale = vec![asked_by_someone("5", "Servidor E")];
        deliver(&mut app, Event::OwnerGuilds(older_list, Ok(stale), account));
        assert!(!has_button(&mut app, APPROVE), "a consulta antiga não vence");
    }

    #[test]
    fn refusing_and_blocking_ask_for_a_second_click() {
        for (keep, label, decision, warning) in [
            (
                KeepState::Pending,
                REJECT,
                Decision::Reject,
                "O bot sai do servidor. Dá para pedir de novo depois de 7 dias.",
            ),
            (
                KeepState::Approved,
                BLOCK,
                Decision::Block,
                "O bot sai do servidor, que não pode pedir o Keep enquanto estiver bloqueado.",
            ),
            (
                KeepState::Rejected,
                BLOCK,
                Decision::Block,
                "O bot sai do servidor, que não pode pedir o Keep enquanto estiver bloqueado.",
            ),
        ] {
            let mut app = owner_area(vec![seen_as("5", "Servidor E", keep)]);
            let button = button_position(&mut app, label);
            click_at(&mut app, button);
            assert!(shows(&mut app, warning), "{label}");
            // Um clique duplo no mesmo lugar não confirma.
            assert_eq!(button_position(&mut app, CONFIRM).y, button.y);
            let confirm = button_position(&mut app, CONFIRM);
            click_at(&mut app, confirm);
            assert_eq!(deciding(&app), None);
            assert!(started().is_empty());
            wait(&mut app, 1.0);
            click_at(&mut app, confirm);
            assert_eq!(deciding(&app), Some(("5", decision)));
            assert_eq!(started(), ["owner-decide"]);
        }
    }

    #[test]
    fn a_held_key_does_not_confirm_a_block_or_a_rejection() {
        for (label, guild) in [
            (BLOCK, seen_as("5", "Servidor E", KeepState::Approved)),
            (REJECT, asked_by_someone("5", "Servidor E")),
        ] {
            let mut app = owner_area(vec![guild]);
            focus(&mut app, label);
            hold(&mut app, Key::Enter, 2.0);
            assert_eq!(deciding(&app), None, "{label}");
            assert!(started().is_empty());
            release(&mut app, Key::Enter);
            press(&mut app, Key::Enter, Modifiers::NONE);
            assert!(deciding(&app).is_some(), "{label} solta e apertada");
        }
    }

    #[test]
    fn blocking_a_server_on_my_relay_says_it_is_for_good() {
        let legacy = Guild {
            turn: TurnSource::Legacy,
            legacy: true,
            ..seen_as("5", "Meu", KeepState::Approved)
        };
        let mut app = owner_area(vec![legacy]);
        assert!(!shows(&mut app, LEGACY_WARNING));
        click(&mut app, BLOCK);
        assert!(shows(&mut app, LEGACY_WARNING));
        assert_eq!(deciding(&app), None);

        let own = Guild { turn: TurnSource::Own, ..seen_as("5", "Outro", KeepState::Approved) };
        let mut app = owner_area(vec![own]);
        click(&mut app, BLOCK);
        assert!(!shows(&mut app, LEGACY_WARNING));
        assert!(shows(&mut app, "A conta Cloudflare dele é desconectada."));
    }

    #[test]
    fn a_migrated_server_with_its_own_account_still_warns_about_my_relay() {
        let moved = Guild {
            turn: TurnSource::Own,
            legacy: true,
            ..seen_as("5", "Meu", KeepState::Approved)
        };
        let mut app = owner_area(vec![moved]);
        click(&mut app, BLOCK);
        assert!(shows(&mut app, LEGACY_WARNING));
        assert!(shows(&mut app, "A conta Cloudflare dele é desconectada."));
    }

    /// Os botões de bloquear, armados ou não, de cima para baixo.
    fn block_buttons(app: &mut KeepApp) -> Vec<eframe::egui::Pos2> {
        let mut found = button_positions(app, BLOCK);
        found.extend(button_positions(app, CONFIRM));
        found.sort_by(|a, b| a.y.total_cmp(&b.y));
        found
    }

    #[test]
    fn arming_another_server_does_not_move_its_button() {
        let mut app = owner_area(vec![
            seen_as("4", "Servidor D", KeepState::Approved),
            seen_as("5", "Servidor E", KeepState::Approved),
            seen_as("6", "Servidor F", KeepState::Approved),
        ]);
        // Para baixo e de volta: o aviso que sai de um não pode puxar os de baixo.
        for target in [0, 1, 2, 0, 2, 1] {
            let before = block_buttons(&mut app);
            click_at(&mut app, before[target]);
            let after = block_buttons(&mut app);
            for index in 0..=target {
                assert_eq!(after[index].y, before[index].y, "servidor {target}, botão {index}");
            }
            assert_eq!(button_position(&mut app, CONFIRM).y, before[target].y);
        }
    }

    #[test]
    fn leaving_the_settings_forgets_why_a_decision_failed() {
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        click(&mut app, APPROVE);
        decided(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, "Sem rede"));
        click(&mut app, "Voltar (Esc)");
        click(&mut app, "Configurações");
        assert!(!shows(&mut app, "Sem rede"));
    }

    #[test]
    fn leaving_the_settings_forgets_the_confirmation() {
        let mut app = owner_area(vec![seen_as("5", "Servidor E", KeepState::Approved)]);
        click(&mut app, BLOCK);
        click(&mut app, "Voltar (Esc)");
        click(&mut app, "Configurações");
        assert!(has_button(&mut app, BLOCK));
        assert!(!has_button(&mut app, CONFIRM));
    }

    #[test]
    fn unblocking_is_one_click_and_one_decision_at_a_time() {
        let mut app = owner_area(vec![
            asked_by_someone("4", "Servidor D"),
            seen_as("5", "Servidor E", KeepState::Blocked),
        ]);
        click(&mut app, UNBLOCK);
        assert_eq!(deciding(&app), Some(("5", Decision::Unblock)));
        for label in [APPROVE, REJECT, UNBLOCK] {
            assert!(!is_enabled(&mut app, label), "{label}");
        }
        click(&mut app, APPROVE);
        assert_eq!(deciding(&app), Some(("5", Decision::Unblock)));
        assert_eq!(started(), ["owner-decide"]);
        decided(&mut app, Ok(seen_as("5", "Servidor E", KeepState::Rejected)));
        assert!(shows(&mut app, "Recusados"));
        assert!(is_enabled(&mut app, APPROVE));
    }

    #[test]
    fn a_failed_decision_is_shown_and_the_lists_are_asked_again() {
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        app.guilds_request = None;
        click(&mut app, APPROVE);
        decided(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, "Sem rede"));
        assert!(app.owner.request.is_some() && app.guilds_request.is_some());
        assert!(is_enabled(&mut app, APPROVE));
        // A lista nova não apaga o motivo.
        owner_answers(&mut app, Ok(vec![asked_by_someone("5", "Servidor E")]));
        assert!(shows(&mut app, "Sem rede"));
    }

    #[test]
    fn a_decision_that_came_too_late_says_nothing_changed() {
        let changed = "Este servidor já tinha mudado de situação.";
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        click(&mut app, APPROVE);
        decided(&mut app, Ok(seen_as("5", "Servidor E", KeepState::Rejected)));
        assert!(shows(&mut app, changed));
    }

    #[test]
    fn a_failed_owner_list_can_be_asked_again() {
        let mut app = settings_of(true);
        open_fold(&mut app, "Servidores do Keep");
        owner_answers(&mut app, Err(anyhow::anyhow!("sem rede")));
        assert!(shows(&mut app, "Sem rede"));
        started();
        click(&mut app, "Tentar de novo");
        shows(&mut app, OWNER_PANEL);
        assert_eq!(started(), ["owner-guilds"]);

        // Com uma lista boa, uma falha só acrescenta o motivo.
        owner_answers(&mut app, Ok(vec![asked_by_someone("5", "Servidor E")]));
        click(&mut app, "Consultar os servidores de novo");
        owner_answers(&mut app, Err(anyhow::anyhow!("caiu")));
        assert!(shows(&mut app, "Caiu"));
        assert!(has_button(&mut app, APPROVE));
    }

    #[test]
    fn owner_answers_of_another_session_are_discarded() {
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        click(&mut app, APPROVE);
        let request = app.owner.deciding.as_ref().unwrap().0.clone();
        let account = Box::new(app.account.clone().unwrap());
        app.log_out();
        assert!(request.load(std::sync::atomic::Ordering::Acquire));
        assert!(app.owner_guilds.is_none() && app.owner.deciding.is_none());
        let guild = seen_as("5", "Servidor E", KeepState::Approved);
        deliver(&mut app, Event::Decided(request, Ok(guild), account));
        assert!(app.owner_guilds.is_none() && app.guilds_request.is_none());
        assert!(app.owner.request.is_none());
    }

    #[test]
    fn an_expired_session_in_the_owner_area_keeps_the_stop_button() {
        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        on_air(&mut app);
        click(&mut app, APPROVE);
        decided(&mut app, Err(Unauthorized.into()));
        assert!(app.account.is_some());
        assert!(has_button(&mut app, LIVE_BADGE), "o caminho até o botão de parar");
        assert!(shows(&mut app, "Entre com o Discord novamente."));

        let mut app = owner_area(vec![asked_by_someone("5", "Servidor E")]);
        click(&mut app, APPROVE);
        decided(&mut app, Err(Unauthorized.into()));
        assert!(app.account.is_none() && app.owner_guilds.is_none());
    }

    #[test]
    fn long_names_fit_the_owner_panel() {
        let long = "Servidor com um nome muito comprido ".repeat(3);
        let mut app = owner_area(vec![asked_by_someone("5", &long)]);
        let found = spans(&mut app, &long);
        assert!(!found.is_empty());
        assert!(found.iter().all(|(left, right)| *left >= 0.0 && *right <= SIZE.x), "{found:?}");
        assert!(spans(&mut app, REJECT).iter().all(|(_, right)| *right <= SIZE.x));
    }
}

/// Um redesenho de `persist`: o que seria gravado agora, sem tocar no disco.
fn persist_step(
    config: &Config,
    saved: &mut Config,
    seen: &mut (u32, Instant),
    failed_at: &mut Option<Instant>,
    pointer_down: bool,
    now: Instant,
    writes: &mut Vec<u32>,
) {
    // Estes testes só arrastam o volume dos programas.
    let mut microphone = (config.audio.microphone_volume, now);
    let mut limit = (config.max_bitrate_kbps, now);
    let Some(to_save) =
        config_to_write(config, saved, seen, &mut microphone, &mut limit, pointer_down, now)
    else {
        return;
    };
    save_changes(&to_save, saved, failed_at, now, |c| {
        writes.push(c.audio.volume);
        Ok(())
    });
}

#[test]
fn dragging_volume_does_not_write_and_releasing_writes_once() {
    let mut config = Config::default();
    let mut saved = config.clone();
    let start = Instant::now();
    let mut seen = (config.audio.volume, start);
    let (mut failed, mut writes) = (None, Vec::new());
    for step in 1..=100u32 {
        config.audio.volume = 100 + step;
        let now = start + Duration::from_millis(u64::from(step) * 50);
        // Segurando o ponteiro, mesmo parado por muito tempo.
        persist_step(&config, &mut saved, &mut seen, &mut failed, true, now, &mut writes);
    }
    assert!(writes.is_empty());
    let released = start + Duration::from_millis(5_100);
    persist_step(&config, &mut saved, &mut seen, &mut failed, false, released, &mut writes);
    // Soltou, mas a última mudança foi há 100 ms: ainda espera.
    assert!(writes.is_empty());
    let later = start + Duration::from_millis(5_000) + VOLUME_SETTLE;
    persist_step(&config, &mut saved, &mut seen, &mut failed, false, later, &mut writes);
    persist_step(&config, &mut saved, &mut seen, &mut failed, false, later, &mut writes);
    assert_eq!(writes, vec![200]);
}

#[test]
fn keyboard_volume_waits_300ms() {
    let mut config = Config::default();
    let saved = config.clone();
    let start = Instant::now();
    let mut programs = (config.audio.volume, start);
    let mut microphone = (config.audio.microphone_volume, start);
    let mut limit = (config.max_bitrate_kbps, start);
    config.audio.volume = 105;
    let mut write = |now| {
        config_to_write(&config, &saved, &mut programs, &mut microphone, &mut limit, false, now)
    };
    assert!(write(start).is_none());
    let almost = start + VOLUME_SETTLE - Duration::from_millis(1);
    assert!(write(almost).is_none());
    assert_eq!(write(start + VOLUME_SETTLE).unwrap(), config);
}

#[test]
fn microphone_volume_is_deferred_without_delaying_finished_program_volume() {
    let mut config = Config::default();
    let saved = config.clone();
    let start = Instant::now();
    let mut programs = (config.audio.volume, start);
    let mut microphone = (config.audio.microphone_volume, start);
    let mut limit = (config.max_bitrate_kbps, start);
    let mut write = |config: &Config, saved: &Config, down, now| {
        config_to_write(config, saved, &mut programs, &mut microphone, &mut limit, down, now)
    };
    config.audio.volume = 175;
    assert!(write(&config, &saved, true, start).is_none());

    config.audio.microphone_volume = 65;
    config.audio.programs_muted = true;
    let released = start + VOLUME_SETTLE;
    let partial = write(&config, &saved, false, released).unwrap();
    assert_eq!(partial.audio.volume, 175);
    assert_eq!(partial.audio.microphone_volume, 100);
    assert!(partial.audio.programs_muted);

    let settled = released + VOLUME_SETTLE;
    let complete = write(&config, &partial, false, settled).unwrap();
    assert_eq!(complete.audio.microphone_volume, 65);
}

#[test]
fn other_settings_save_while_volume_is_deferred() {
    let mut config = Config::default();
    let mut saved = config.clone();
    let start = Instant::now();
    let mut seen = (config.audio.volume, start);
    let (mut failed, mut writes) = (None, Vec::new());
    config.audio.volume = 150;
    config.fps = 30;
    persist_step(&config, &mut saved, &mut seen, &mut failed, true, start, &mut writes);
    assert!(writes.is_empty(), "nada é gravado com o ponteiro apertado");
    persist_step(&config, &mut saved, &mut seen, &mut failed, false, start, &mut writes);
    // Gravou a outra preferência com o volume antigo, e o volume segue pendente.
    assert_eq!(writes, vec![100]);
    assert_eq!(saved.fps, 30);
    assert_eq!(saved.audio.volume, 100);
    // Voltar ao volume salvo não deixa nada pendente.
    config.audio.volume = 100;
    persist_step(&config, &mut saved, &mut seen, &mut failed, false, start, &mut writes);
    assert_eq!(writes, vec![100]);
}

#[test]
fn a_failed_volume_write_is_retried_and_exit_flushes_it() {
    let mut config = Config::default();
    let mut saved = config.clone();
    let start = Instant::now();
    config.audio.volume = 130;
    let mut failed = None;
    // Na saída, `persist(true)` não adia: grava o último valor, e uma falha não avança `saved`.
    let result = save_changes(&config, &mut saved, &mut failed, start, |_| {
        Err(anyhow::anyhow!("disco cheio"))
    });
    assert!(matches!(result, Some(Err(_))));
    assert_eq!(saved.audio.volume, 100);
    assert!(failed.is_some());
}
fn live_with_photo(index: usize) -> keep::lives::Live {
    keep::lives::Live {
        room_id: format!("sala{index}"),
        host_id: index.to_string(),
        name: format!("Pessoa {index}"),
        avatar_url: Some(format!("https://cdn.discordapp.com/{}.png", index % 150)),
        url: String::new(),
        viewers: 0,
        guild_id: None,
    }
}

#[test]
fn only_the_first_distinct_photos_of_the_list_are_wanted() {
    let lives: Vec<_> = (0..400).map(live_with_photo).collect();
    let wanted = super::sidebar::wanted_photos(&lives);
    assert_eq!(wanted.len(), super::PHOTO_LIMIT);
    assert_eq!(wanted.iter().collect::<std::collections::HashSet<_>>().len(), wanted.len());
    assert_eq!(wanted[0], "https://cdn.discordapp.com/0.png");
}

#[test]
fn photos_download_four_at_a_time_and_a_finished_one_frees_a_place() {
    let mut app = app_with_recorded_tasks();
    started();
    let now = Instant::now();
    let urls: Vec<String> =
        (0..10).map(|i| format!("https://cdn.discordapp.com/{i}.png")).collect();
    for _ in 0..3 {
        for url in &urls {
            app.fetch_photo(url, now);
        }
    }
    assert_eq!(started().len(), 4);
    // Uma termina com erro: a vaga é liberada, e ela mesma só volta depois de 30 s.
    app.mailbox.post(super::Event::Photo(urls[0].clone(), None));
    let context = app.mailbox.context.clone();
    app.receive(&context);
    for url in &urls {
        app.fetch_photo(url, now);
    }
    assert_eq!(started().len(), 1);
    assert_ne!(started_url(&app, &urls[0]), "carregando");
}

fn started_url(app: &KeepApp, url: &str) -> &'static str {
    match app.photos.get(url) {
        Some(super::Photo::Loading) => "carregando",
        Some(super::Photo::RetryAt(_)) => "depois",
        Some(super::Photo::Ready(_)) => "pronta",
        None => "ausente",
    }
}

#[test]
fn a_dropped_photo_stays_dropped_when_its_late_answer_arrives() {
    let mut app = app_with_recorded_tasks();
    started();
    let now = Instant::now();
    let (kept, left, loading) = (
        "https://cdn.discordapp.com/1.png".to_owned(),
        "https://cdn.discordapp.com/2.png".to_owned(),
        "https://cdn.discordapp.com/3.png".to_owned(),
    );
    app.fetch_photo(&left, now);
    app.mailbox.post(super::Event::Photo(left.clone(), None));
    let context = app.mailbox.context.clone();
    app.receive(&context);
    app.fetch_photo(&loading, now);
    app.photos.insert(kept.clone(), super::Photo::RetryAt(now));
    // A lista já não pede a 2 nem a 1; a 3 ainda baixa e fica até terminar.
    // Lista vazia (conexão caída por um instante) não larga nada.
    app.keep_photos(&[]);
    assert_eq!(started_url(&app, &kept), "depois");
    app.keep_photos(&["https://cdn.discordapp.com/9.png".to_owned()]);
    assert_eq!(started_url(&app, &left), "ausente");
    assert_eq!(started_url(&app, &kept), "ausente");
    assert_eq!(started_url(&app, &loading), "carregando");
    // Uma resposta atrasada de quem foi largado não recria a entrada; a da que baixa vale.
    app.mailbox.post(super::Event::Photo(left.clone(), None));
    app.mailbox.post(super::Event::Photo(loading.clone(), None));
    app.receive(&context);
    assert_eq!(started_url(&app, &left), "ausente");
    assert_eq!(started_url(&app, &loading), "depois");
}

#[test]
fn the_window_never_ends_smaller_than_the_minimum_or_bigger_than_the_screen() {
    use eframe::egui::vec2;

    use crate::ui::fit_to_screen;

    let margin = vec2(16.0, 90.0);

    // Janela normal numa tela grande: não muda.
    let (min, size) = fit_to_screen(vec2(500.0, 760.0), vec2(1920.0, 1080.0), margin);
    assert_eq!((min, size), (vec2(440.0, 560.0), vec2(500.0, 760.0)));
    // Interface a 150%: a mesma janela passa a ter 333×507 pontos e cresce até o mínimo.
    let (_, size) = fit_to_screen(
        vec2(500.0 / 1.5, 760.0 / 1.5),
        vec2(1920.0 / 1.5, 1080.0 / 1.5),
        margin / 1.5,
    );
    assert_eq!(size, vec2(440.0, 560.0));
    // Tela baixa: a janela cabe nela, mesmo que o padrão seja mais alto.
    let (_, size) = fit_to_screen(vec2(500.0, 760.0), vec2(1280.0, 720.0), margin);
    assert_eq!(size, vec2(500.0, 630.0));
    // Tela menor que o mínimo: o mínimo cede.
    let (min, size) = fit_to_screen(vec2(500.0, 760.0), vec2(400.0, 500.0), margin);
    assert_eq!((min, size), (vec2(384.0, 410.0), vec2(384.0, 410.0)));
}

/// Largura da logo da tela de entrada, em pixels da textura.
const LOGO_WIDTH: f32 = 148.0;

#[test]
fn logo_scale_is_a_whole_number_of_physical_pixels() {
    let cases = [
        (500.0, 1.0, 2, "500 pt a 100%"),
        (200.0, 1.0, 1, "200 pt a 100%"),
        (500.0, 1.25, 2, "500 pt a 125%"),
        (500.0, 1.5, 3, "500 pt a 150%"),
        (200.0, 1.5, 2, "200 pt a 150%"),
        (500.0, 1.75, 3, "500 pt a 175%"),
        (10.0, 1.0, 1, "10 pt a 100% (mínimo de 1)"),
    ];
    for (available, ppp, expected, name) in cases {
        assert_eq!(logo_scale(LOGO_WIDTH, available, ppp), expected, "caso: {name}");
    }
}
mod window_icons {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, WPARAM},
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyIcon, DestroyWindow, GetSystemMetrics, HICON, ICON_BIG,
                ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CYICON,
                SendMessageW, WINDOW_EX_STYLE, WM_GETICON, WS_POPUP,
            },
        },
        core::{PCWSTR, w},
    };

    use crate::ui::frame;

    /// Destrói a janela de teste mesmo quando uma verificação falha.
    struct TestWindow(HWND);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: a janela foi criada por este teste e só é destruída aqui.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// Uma janela oculta de classe `STATIC`, que existe só durante o teste.
    fn hidden_window() -> TestWindow {
        // SAFETY: `STATIC` é uma classe do sistema; sem pai, menu ou dados extras.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("keep-teste-icones"),
                WS_POPUP,
                0,
                0,
                16,
                16,
                None,
                None,
                None,
                None,
            )
        }
        .expect("a janela de teste não foi criada");
        TestWindow(window)
    }

    /// O ícone atual da janela (`0` quando não tem) para o tamanho `kind`.
    fn current_icon(window: &TestWindow, kind: u32) -> isize {
        // SAFETY: a janela é válida e `WM_GETICON` não leva ponteiros.
        unsafe {
            SendMessageW(window.0, WM_GETICON, Some(WPARAM(kind as usize)), Some(LPARAM(0))).0
        }
    }

    /// O executável de teste tem o recurso de ícone 1? Só o binário final o recebe do `build.rs`.
    fn executable_has_the_icon() -> bool {
        // SAFETY: consulta o módulo do próprio processo e o recurso 1, e libera o ícone achado.
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return false;
            };
            LoadImageW(
                Some(module.into()),
                PCWSTR(std::ptr::without_provenance(1)),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                LR_DEFAULTCOLOR,
            )
            .map(|icon| {
                let _ = DestroyIcon(HICON(icon.0));
            })
            .is_ok()
        }
    }

    #[test]
    fn apply_icons_refuses_a_null_window_handle() {
        assert!(!frame::apply_icons(0));
    }

    #[test]
    fn apply_icons_sets_big_and_small_icons_on_a_real_window() {
        let window = hidden_window();
        let handle = window.0.0 as isize;
        let before = (current_icon(&window, ICON_BIG), current_icon(&window, ICON_SMALL));
        let applied = frame::apply_icons(handle);
        let after = (current_icon(&window, ICON_BIG), current_icon(&window, ICON_SMALL));
        if executable_has_the_icon() {
            assert!(applied, "o executável tem o ícone, então ele deveria ser aplicado");
            assert_ne!(after.0, 0, "falta o ícone grande");
            assert_ne!(after.1, 0, "falta o ícone pequeno");
        } else {
            // Sem o recurso no executável de teste, a janela não pode ser tocada.
            assert!(!applied);
            assert_eq!(before, after, "os ícones da janela não podem mudar");
        }
    }
}

#[test]
fn the_window_size_is_kept_only_after_it_settles() {
    let t0 = Instant::now();
    let mut seen = None;
    let ms = |ms| t0 + Duration::from_millis(ms);
    assert_eq!(window_size_to_keep(&mut seen, Some([600, 800]), t0), None);
    assert_eq!(window_size_to_keep(&mut seen, Some([620, 800]), ms(500)), None);
    assert_eq!(window_size_to_keep(&mut seen, Some([620, 800]), ms(1600)), Some([620, 800]));
    // Maximizada, minimizada ou escondida chega como None e nunca grava.
    assert_eq!(window_size_to_keep(&mut seen, None, ms(5000)), None);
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
