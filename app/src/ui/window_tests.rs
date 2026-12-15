use super::{test_support::*, *};
use egui::{ViewportCommand, ViewportEvent, ViewportId};

fn logic(app: &mut KeepApp, minimized: bool, close: bool) -> Vec<ViewportCommand> {
    let context = app.mailbox.context.clone();
    let mut input = egui::RawInput::default();
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.minimized = Some(minimized);
    if close {
        viewport.events.push(ViewportEvent::Close);
    }
    let mut output = context.run_ui(input, |ui| {
        eframe::App::logic(app, ui.ctx(), &mut eframe::Frame::_new_kittest());
    });
    output.textures_delta.clear();
    output.viewport_output.remove(&ViewportId::ROOT).unwrap().commands
}

#[test]
fn minimizing_keeps_the_taskbar_button_regardless_of_close_preference() {
    let mut app = app_without_tasks();
    add_tray(&mut app);
    for close_to_tray in [false, true] {
        app.config.minimize_to_tray = close_to_tray;
        let commands = logic(&mut app, true, false);
        assert!(!commands.contains(&ViewportCommand::Visible(false)));
        assert!(!app.hidden);
        logic(&mut app, false, false);
    }
}

#[test]
fn native_minimization_keeps_audience_on_the_taskbar() {
    let mut app = app_without_tasks();
    app.viewer_count = Some(3);
    app.away = true;
    assert_eq!(app.taskbar_audience(), Some(3));
    app.hidden = true;
    assert_eq!(app.taskbar_audience(), None);
}

#[test]
fn the_microphone_never_claims_the_saved_streaming_shortcut_before_login() {
    let mut app = app_without_tasks();
    let tray = add_tray(&mut app);
    app.config.hotkey_keys = Hotkey::microphone_default();
    app.sync_tray();
    assert!(tray.borrow().microphone_hotkeys.iter().all(Option::is_none));
    sign_in(&mut app);
    app.sync_tray();
    assert_eq!(tray.borrow().hotkeys.last(), Some(&Some(Hotkey::microphone_default())));
}

#[test]
fn microphone_hotkey_mutates_only_the_microphone_and_works_while_minimized() {
    let mut app = app_without_tasks();
    let tray = add_tray(&mut app);
    app.sync_tray();
    assert_eq!(tray.borrow().microphone_hotkeys, [Some(Hotkey::microphone_default())]);
    app.mailbox.post(Event::Tray(tray::Command::ToggleMicrophone));
    logic(&mut app, true, false);
    assert!(app.config.audio.microphone);
    assert!(app.selection.lock().unwrap().microphone);
    assert!(!app.config.audio.programs_muted);
    assert_eq!(played(), [Sound::MicrophoneUnmuted]);

    app.config.sounds = false;
    app.mailbox.post(Event::Tray(tray::Command::ToggleMicrophone));
    logic(&mut app, true, false);
    assert!(!app.config.audio.microphone);
    assert!(!app.selection.lock().unwrap().microphone);
    assert!(played().is_empty());
}

#[test]
fn a_close_configured_to_hide_keeps_the_session_but_quit_still_exits() {
    let mut app = app_without_tasks();
    add_tray(&mut app);
    app.config.minimize_to_tray = true;
    app.stream = Stream::Live(Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
    let commands = logic(&mut app, false, true);
    assert!(commands.contains(&ViewportCommand::CancelClose));
    assert!(commands.contains(&ViewportCommand::Visible(false)));
    assert!(matches!(app.stream, Stream::Live(_)));
    app.mailbox.post(Event::Tray(tray::Command::Quit));
    let commands = logic(&mut app, false, false);
    assert!(commands.contains(&ViewportCommand::Close));
    let commands = logic(&mut app, false, true);
    assert!(!commands.contains(&ViewportCommand::CancelClose));
}

#[test]
fn the_updater_can_exit_when_close_would_normally_hide() {
    let mut app = app_without_tasks();
    add_tray(&mut app);
    app.config.minimize_to_tray = true;
    app.restarting = true;
    app.mailbox.post(Event::UpdateApplied(Ok(())));
    let commands = logic(&mut app, false, false);
    assert!(commands.contains(&ViewportCommand::Close));
    let commands = logic(&mut app, false, true);
    assert!(!commands.contains(&ViewportCommand::CancelClose));
}

#[test]
fn the_window_can_return_if_its_tray_icon_does_not() {
    let mut app = app_without_tasks();
    let tray = add_tray(&mut app);
    app.config.minimize_to_tray = true;
    let commands = logic(&mut app, false, true);
    assert!(commands.contains(&ViewportCommand::Visible(false)));
    tray.borrow_mut().icon_missing = true;
    let commands = logic(&mut app, true, false);
    assert!(commands.contains(&ViewportCommand::Visible(true)));
    assert!(!app.hidden);
}

#[test]
fn caramelo_social_mute_keeps_the_counter_and_microphone() {
    let mut app = app_without_tasks();
    app.config = toml::from_str("join_sound = false").unwrap();
    let now = Instant::now();
    let session = Session::inert(SourceId::Monitor(1), Phase::Live);
    session.set_inert_viewers(vec!["A".into()]);
    app.stream = Stream::Live(Box::new(session));
    app.sync_audience(false, now);
    assert_eq!(app.viewer_count, Some(1));
    assert!(played().is_empty());
    app.set_microphone(true);
    assert_eq!(played(), [Sound::MicrophoneUnmuted]);
}

#[test]
fn caramelo_quiet_mic_preserves_its_action_and_stream_signals() {
    let mut app = app_without_tasks();
    app.config = toml::from_str("microphone_sound = \"off\"").unwrap();
    app.set_microphone(true);
    assert!(app.config.audio.microphone);
    app.set_microphone(false);
    assert!(!app.config.audio.microphone);
    app.play(Sound::Failed);
    assert_eq!(played(), [Sound::Failed]);
}

#[test]
fn caramelo_keeps_voice_as_an_option_and_respects_master_mute() {
    let mut app = app_without_tasks();
    app.config = toml::from_str("microphone_sound = \"voice\"").unwrap();
    let saved = toml::to_string(&app.config).unwrap();
    app.config = toml::from_str(&saved).unwrap();
    app.set_microphone(true);
    app.set_microphone(true);
    app.set_microphone(false);
    let events = played();
    assert_eq!(events, [Sound::VoiceUnmuted, Sound::VoiceMuted]);
    app.config.sounds = false;
    app.set_microphone(true);
    assert!(played().is_empty());
}

#[test]
fn audience_changes_reach_the_tray_and_only_joins_sound_with_a_cooldown() {
    let mut app = app_without_tasks();
    let tray = add_tray(&mut app);
    let now = Instant::now();
    let notice = |app: &mut KeepApp, phase, count, elapsed| {
        let Stream::Live(session) = &app.stream else { panic!("não há transmissão") };
        session.set_inert_phase(phase);
        session.set_inert_viewers(vec!["visitante".into(); count]);
        app.sync_audience(false, now + Duration::from_millis(elapsed));
    };
    app.stream = Stream::Live(Box::new(Session::inert(SourceId::Monitor(1), Phase::Live)));
    app.sync_audience(true, now);
    notice(&mut app, Phase::Live, 1, 100);
    assert!(played().is_empty(), "deixa o som de abertura terminar");
    notice(&mut app, Phase::Live, 1, 400);
    assert_eq!(played(), [Sound::Joined]);
    notice(&mut app, Phase::Live, 2, 500);
    notice(&mut app, Phase::Live, 1, 1_200);
    notice(&mut app, Phase::Reconnecting, 4, 1_300);
    notice(&mut app, Phase::Live, 4, 1_400);
    assert!(played().is_empty());
    notice(&mut app, Phase::Live, 5, 1_500);
    assert_eq!(played(), [Sound::Joined]);
    app.config.sounds = false;
    notice(&mut app, Phase::Live, 6, 3_000);
    assert!(played().is_empty());
    app.stream = Stream::Idle;
    app.sync_audience(false, now + Duration::from_millis(4_000));
    assert_eq!(
        tray.borrow().viewers,
        [Some(0), Some(1), Some(2), Some(1), None, Some(4), Some(5), Some(6), None]
    );
}
