use super::*;
use sdl3::event::Event;
use sdl3::keyboard::{Keycode, Mod};

fn overlay(dir: &std::path::Path) -> PtfEnhancedOverlay {
    PtfEnhancedOverlay::new(
        ClientStore::open(dir.into()).unwrap(),
        Arc::new(EasyTierManager::embedded(Duration::ZERO)),
        Arc::new(Mutex::new(None)),
    )
}

#[test]
fn telemetry_does_not_reveal_video_before_the_first_present() {
    let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("ptf-wait"));
    let mut app = overlay(&dir);
    app.session_phase(SessionPhase::Connecting);
    app.session_phase(SessionPhase::Streaming);
    app.update_live_telemetry(&StatsSnapshot {
        window_ms: 1000,
        received: 60,
        ..Default::default()
    });
    assert_eq!(
        app.ui_state.overlay.connecting_stage,
        Some(StreamConnectStage::WaitingFirstFrame)
    );
    app.first_frame_presented();
    assert!(app.ui_state.overlay.connecting_stage.is_none());
    app.ui_state.overlay.sidebar_open = true;
    app.session_phase(SessionPhase::Reconnecting("retry"));
    assert!(!app.ui_state.overlay.sidebar_open);
    assert!(app.ui_state.wants_pointer_release());
    assert_eq!(
        app.ui_state.overlay.connecting_notice.as_deref(),
        Some("retry")
    );
    let start = app.ui_state.overlay.stage_started_at;
    assert!(start.is_some());
    app.session_phase(SessionPhase::Reconnecting("again"));
    assert_eq!(app.ui_state.overlay.stage_started_at, start);
    app.session_phase(SessionPhase::Streaming);
    assert!(app.ui_state.overlay.connecting_notice.is_none());
    assert_eq!(
        app.ui_state.overlay.connecting_stage,
        Some(StreamConnectStage::WaitingFirstFrame)
    );
    app.session_phase(SessionPhase::Ended(
        pf_client_core::connect::ConnectOutcome::Cancelled,
    ));
    assert!(app.ui_state.overlay.connecting_stage.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_late_streaming_notice_keeps_the_presented_picture_visible() {
    let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("ptf-redial"));
    let mut app = overlay(&dir);
    for phase in [
        SessionPhase::Connecting,
        SessionPhase::Reconnecting("retry"),
    ] {
        app.session_phase(phase);
        assert!(app.ui_state.overlay.connecting_stage.is_some());
        app.first_frame_presented();
        app.session_phase(SessionPhase::Streaming);
        assert!(app.ui_state.overlay.connecting_stage.is_none());
        assert!(!app.ui_state.wants_pointer_release());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn retries_share_one_interruption_until_the_next_picture() {
    use pf_custom_client_core::recap::{Archive, Event as RecapEvent};

    let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("ptf-recap"));
    let mut app = overlay(&dir);
    let window = StatsSnapshot {
        window_ms: 1_000,
        received: 60,
        bytes: 625_000,
        target_kbps: 5_000,
        ..Default::default()
    };
    app.session_phase(SessionPhase::Connecting);
    app.ui_state.record_sessions(&mut app.store, true);
    app.session_phase(SessionPhase::Streaming);
    app.first_frame_presented();
    app.update_live_telemetry(&window);
    for reason in ["retry", "again"] {
        app.session_phase(SessionPhase::Reconnecting(reason));
        app.update_live_telemetry(&window);
    }
    app.first_frame_presented();
    app.session_phase(SessionPhase::Streaming);
    app.update_live_telemetry(&window);
    app.session_phase(SessionPhase::Ended(
        pf_client_core::connect::ConnectOutcome::Cancelled,
    ));

    let archive = Archive::new(&dir);
    let ids = archive.list().unwrap();
    assert_eq!(ids.len(), 1);
    let report = archive.load(ids[0]).unwrap();
    assert_eq!(report.samples().len(), 2);
    assert_eq!(report.event_rows(), &[0]);
    assert!(report.samples()[0].events().eq([RecapEvent::Interrupted]));
    assert_eq!(report.samples()[1].target_kbps, 5_000);
    std::fs::remove_dir_all(dir).unwrap();
}

fn press(code: Keycode, keymod: Mod, repeat: bool) -> Event {
    Event::KeyDown {
        timestamp: 0,
        window_id: 1,
        keycode: Some(code),
        scancode: None,
        keymod,
        repeat,
        which: 0,
        raw: 0,
    }
}

#[test]
fn saved_sidebar_shortcut_replaces_default_across_restarts() {
    let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("ptf-hotkeys"));
    let mut app = overlay(&dir);
    let mods = Mod::RCTRLMOD | Mod::LALTMOD | Mod::RSHIFTMOD;
    let mut settings = app.store.data().settings.clone();
    settings.sidebar_hotkey = "shift + Ctrl + alt + P".into();
    app.execute_actions(vec![UiAction::SaveSettings(settings)]);
    for mut app in [app, overlay(&dir)] {
        app.ui_state.in_stream = true;
        assert!(!app.handle_event(&press(Keycode::O, mods, false)));
        assert!(!app.handle_event(&press(Keycode::P, mods | Mod::LGUIMOD, false)));
        assert!(app.handle_event(&press(Keycode::P, mods | Mod::CAPSMOD, false)));
        assert!(app.handle_event(&press(Keycode::P, mods, true)));
        assert!(app.ui_state.overlay.sidebar_open);
        assert!(app.handle_event(&press(Keycode::P, mods, false)));
        assert!(!app.ui_state.overlay.sidebar_open);
    }
    assert_eq!(
        KeyChord::load("Win+F7"),
        KeyChord::from_event(Keycode::F7, Mod::RGUIMOD)
    );
    assert_eq!(
        KeyChord::load("Ctrl++"),
        KeyChord::from_event(Keycode::O, mods)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn edit(app: &mut PtfEnhancedOverlay, multiline: bool, text: &mut String, keys: &[Keycode]) {
    for &key in keys {
        assert!(app.handle_event(&press(key, Mod::LCTRLMOD, false)));
    }
    let input = egui::RawInput {
        modifiers: app.modifiers,
        events: std::mem::take(&mut app.pending_events),
        ..Default::default()
    };
    let out = app.egui_ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            if multiline {
                ui.text_edit_multiline(text)
            } else {
                ui.text_edit_singleline(text)
            }
            .request_focus();
        });
    });
    write_clipboard(app.clipboard.as_ref().unwrap(), &out.platform_output);
}

#[test]
fn local_clipboard_roundtrips_both_editors_without_remote_sync() {
    // Use SDL's in-memory clipboard so the test never replaces the user's clipboard.
    assert!(sdl3::hint::set("SDL_VIDEO_DRIVER", "dummy"));
    let video = sdl3::init().unwrap().video().unwrap();
    assert_eq!(video.current_video_driver(), "dummy");
    let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("ptf-edit"));
    let clipboard = video.clipboard();
    for (multiline, contents) in [
        (false, "desk.example:9777"),
        (true, "[network]\r\nname = '测试'"),
    ] {
        let mut app = overlay(&dir);
        app.ui_state.overlay.live_prefs.clipboard_sync = false;
        app.clipboard = Some(video.clipboard());
        let mut text = String::new();
        edit(&mut app, multiline, &mut text, &[]);
        clipboard.set_clipboard_text(contents).unwrap();
        edit(&mut app, multiline, &mut text, &[Keycode::V]);
        let expected = contents.replace("\r\n", "\n");
        assert_eq!(text, expected);
        for command in [Keycode::C, Keycode::X] {
            clipboard.set_clipboard_text("other").unwrap();
            edit(&mut app, multiline, &mut text, &[Keycode::A, command]);
            assert_eq!(clipboard.clipboard_text().unwrap(), expected);
        }
        assert!(text.is_empty());
        app.ui_state.in_stream = true;
        for key in [Keycode::V, Keycode::C, Keycode::X] {
            assert!(!app.handle_event(&press(key, Mod::LCTRLMOD, false)));
        }
        assert!(app.pending_events.is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}
