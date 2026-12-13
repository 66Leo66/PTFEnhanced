use super::*;
use crate::{PlatformKind, StreamConnectStage};
use pf_custom_client_core::model::new_id;
use pf_custom_client_core::recap::{Event, RateCut};

#[test]
fn recording_requires_consent_a_picture_and_a_new_window() {
    let dir = std::env::temp_dir().join(new_id("recap-ui"));
    let mut store = ClientStore::open(dir.clone()).unwrap();
    let mut state = AppUiState::new(PlatformKind::Desktop);
    state.load_recaps(&store);
    state.in_stream = true;
    state.recaps.begin();
    let mut snap = StatsSnapshot {
        width: 2560,
        window_ms: 1_000,
        target_kbps: 35_000,
        received: 60,
        bytes: 4_000_000,
        rtt_us: Some(23_100),
        fec: 123,
        ..Default::default()
    };
    state.observe_hud(&snap, Some(1920));
    assert!(state.recaps.active.is_none());
    assert!(!dir.join("network-recaps").exists());
    state.record_sessions(&mut store, true);
    state
        .overlay
        .set_connecting_stage(Some(StreamConnectStage::WaitingFirstFrame));
    state.observe_hud(&snap, Some(1920));
    state.overlay.set_connecting_stage(None);
    state.observe_hud(&snap, Some(1920));
    assert_eq!(state.overlay.telemetry.drs_scale_pct, 75);
    assert_eq!(state.overlay.telemetry.rtt_ms, 23);
    assert_eq!(state.overlay.telemetry.fec_repaired, 123);
    snap.target_kbps = 12_000;
    snap.rate_cut = Some(RateCut::Delay);
    snap.rtt_us = Some(89_000);
    state.observe_hud(&snap, Some(1280));
    state.recaps.finish();
    state.recaps.finish();
    state.in_stream = false;
    state.observe_hud(&snap, Some(1280));
    let store = ClientStore::open(dir.clone()).unwrap();
    assert!(store.data().settings.record_sessions);
    let mut next = AppUiState::new(PlatformKind::Desktop);
    next.load_recaps(&store);
    next.recaps.open();
    assert_eq!(next.recaps.ids.len(), 1);
    let report = next.recaps.saved.as_ref().unwrap();
    assert_eq!(report.samples().len(), 2);
    assert_eq!(report.samples()[0].kbps, 32_000);
    assert_eq!(report.samples()[0].fec_repaired, 123);
    assert_eq!(report.samples()[0].rtt_us, 23_100);
    assert_eq!(
        report.samples()[1].events().collect::<Vec<_>>(),
        [Event::Latency, Event::Scale, Event::DelayCut]
    );
    assert!(next.handle_back());
    assert!(!next.recaps.show);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn toggling_midstream_saves_separate_windows_and_ignores_manual_rate_changes() {
    let dir = std::env::temp_dir().join(new_id("recap-toggle"));
    let mut store = ClientStore::open(dir.clone()).unwrap();
    let mut state = AppUiState::new(PlatformKind::Android);
    state.load_recaps(&store);
    state.in_stream = true;
    state.overlay.live_prefs.bandwidth_mode = pf_custom_client_core::BandwidthMode::Fixed(8_000);
    let mut reading = Reading {
        target_kbps: 25_000,
        scale_pct: 100,
        rtt_ms: 23.25,
        ..Default::default()
    };
    state.record_sessions(&mut store, true);
    state.observe_window(reading, "HEVC");
    reading.target_kbps = 8_000;
    reading.cut = Some(RateCut::Loss);
    state.observe_window(reading, "");
    state.record_sessions(&mut store, false);
    assert!(!store.data().settings.record_sessions);
    assert_eq!(state.overlay.telemetry.codec, "HEVC");
    reading.loss_pct = 80.0;
    state.observe_window(reading, "HEVC");
    state.record_sessions(&mut store, true);
    reading.loss_pct = 0.0;
    state.observe_window(reading, "HEVC");
    state.record_sessions(&mut store, false);
    state.in_stream = false;

    state.recaps.open();
    assert_eq!(state.recaps.ids.len(), 2);
    let latest = state.recaps.ids[0];
    let previous = state.recaps.ids[1];
    assert_eq!(state.recaps.saved.as_ref().unwrap().samples().len(), 1);
    state.recaps.select(previous);
    let first = state.recaps.saved.as_ref().unwrap();
    assert_eq!(first.samples().len(), 2);
    assert!(first.event_rows().is_empty());
    state.recaps.delete(previous);
    assert_eq!(state.recaps.ids, [latest]);
    assert_eq!(state.recaps.selected, Some(latest));
    state.recaps.delete(latest);
    assert!(state.recaps.ids.is_empty());
    assert!(state.recaps.saved.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_bad_session_can_be_deleted_without_losing_an_unsaved_report() {
    let dir = std::env::temp_dir().join(new_id("recap-read"));
    let mut store = ClientStore::open(dir.clone()).unwrap();
    let mut state = AppUiState::new(PlatformKind::Ios);
    state.load_recaps(&store);
    let root = dir.join("network-recaps");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("1.pfnr"), b"broken").unwrap();
    std::fs::write(root.join(".tmp"), b"blocked").unwrap();
    state.in_stream = true;
    state.record_sessions(&mut store, true);
    state.observe_window(Reading::default(), "AV1");
    state.recaps.finish();
    state.in_stream = false;
    state.recaps.open();
    let id = state.recaps.ids[0];
    assert_eq!(state.recaps.ids, [id, 1]);
    assert_eq!(state.recaps.saved.as_ref().unwrap().started_ms(), id);
    state.recaps.select(1);
    assert!(state.recaps.saved.is_none() && state.recaps.notice.is_some());
    state.recaps.delete(1);
    assert_eq!(state.recaps.selected, Some(id));
    assert_eq!(state.recaps.saved.as_ref().unwrap().samples().len(), 1);
    state.recaps.delete(id);
    assert!(state.recaps.ids.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn export_source_lives_through_the_picker_on_success_failure_or_cancel() {
    let dir = std::env::temp_dir().join(new_id("recap-export"));
    let mut store = ClientStore::open(dir.clone()).unwrap();
    let mut state = AppUiState::new(PlatformKind::Desktop);
    state.load_recaps(&store);
    state.in_stream = true;
    state.record_sessions(&mut store, true);
    state.overlay.telemetry.host_name = "PRIVATE_HOST".into();
    state.overlay.telemetry.route_label = "192.0.2.15".into();
    state.observe_window(
        Reading {
            rtt_ms: 15.125,
            ..Default::default()
        },
        "AV1",
    );
    state.record_sessions(&mut store, false);
    state.in_stream = false;
    state.recaps.open();
    let ctx = Context::default();
    for outcome in [None, Some(false), Some(true)] {
        state.recaps.prepare();
        let mut actions = Vec::new();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while state.recaps.preparing.is_some() {
            assert!(std::time::Instant::now() < until);
            state.recaps.poll_export(&ctx, &mut actions);
            std::thread::sleep(Duration::from_millis(1));
        }
        let [UiAction::ExportRecap(path)] = actions.as_slice() else {
            panic!("missing picker action")
        };
        let csv = std::fs::read_to_string(path).unwrap();
        assert!(csv.contains(",15.125,"));
        assert!(!csv.contains("PRIVATE_HOST") && !csv.contains("192.0.2.15"));
        state.recaps.poll_export(&ctx, &mut Vec::new());
        state.finish_recap_export(outcome);
        assert!(!path.exists());
        assert_eq!(state.recaps.exported, outcome == Some(true));
        assert_eq!(state.recaps.notice.is_some(), outcome == Some(false));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
