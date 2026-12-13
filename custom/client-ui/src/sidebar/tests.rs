use super::*;
use crate::{apply_mobile_metrics, apply_ptfenhanced_theme, overlay, SafeInsets};
use egui::{Context, Event, Modifiers, PointerButton, RawInput, Vec2};
use pf_custom_client_core::{MouseMode, StreamPrefs, TouchMode};

struct Menu {
    ctx: Context,
    state: AppUiState,
    size: Vec2,
    labels: Vec<(String, Rect)>,
}

impl Menu {
    fn new(platform: PlatformKind, size: Vec2) -> Self {
        let ctx = Context::default();
        apply_ptfenhanced_theme(&ctx);
        if platform.is_mobile() {
            apply_mobile_metrics(&ctx);
        }
        let mut state = AppUiState::new(platform);
        state.in_stream = true;
        state.overlay.sidebar_open = true;
        Self {
            ctx,
            state,
            size,
            labels: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<UiAction> {
        let mut actions = Vec::new();
        let raw = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            ..Default::default()
        };
        let output = self.ctx.run(raw, |ctx| {
            if self.state.in_stream {
                overlay::render_stream_overlay(ctx, &mut self.state, &mut actions);
            } else {
                crate::launcher::render_launcher(
                    ctx,
                    &mut self.state,
                    &Default::default(),
                    &|_| unreachable!(),
                    &|_| None,
                    &mut actions,
                );
            }
        });
        self.labels.clear();
        for shape in output.shapes {
            if let egui::Shape::Text(text) = shape.shape {
                let rect = text.visual_bounding_rect();
                if shape.clip_rect.contains(rect.center()) {
                    self.labels.push((text.galley.text().to_string(), rect));
                }
            }
        }
        actions
    }

    fn label(&self, suffix: &str) -> Rect {
        self.labels
            .iter()
            .find(|(text, _)| text.ends_with(suffix))
            .unwrap_or_else(|| panic!("missing {suffix} in {:?}", self.labels))
            .1
    }

    fn cancel(&mut self, label: &str) {
        self.frame(vec![]);
        let pos = self.label(label).center();
        let touch = |phase| Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        };
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![
            touch(egui::TouchPhase::Start),
            Event::PointerMoved(pos),
            button(true),
        ]);
        let actions = self.frame(vec![
            touch(egui::TouchPhase::Cancel),
            button(false),
            Event::PointerGone,
        ]);
        assert!(actions.is_empty());
    }

    fn click(&mut self, label: &str) -> Vec<UiAction> {
        self.frame(vec![]);
        let pos = self.label(label).center();
        let click = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos), click(true)]);
        self.frame(vec![click(false)])
    }
}

#[test]
fn the_fixed_actions_and_tabs_fit_both_edges_and_languages() {
    for (platform, size, cutout) in [
        (PlatformKind::Android, vec2(320.0, 590.0), 0.0),
        (PlatformKind::Ios, vec2(780.0, 360.0), 48.0),
        (PlatformKind::Android, vec2(620.0, 220.0), 26.0),
        (PlatformKind::Desktop, vec2(1024.0, 720.0), 0.0),
    ] {
        let mut menu = Menu::new(platform, size);
        for lang in [Lang::En, Lang::ZhCn] {
            menu.state.active_lang = lang;
            for edge in [DockEdge::Left, DockEdge::Right] {
                menu.state.overlay.dock_edge = edge;
                menu.state.safe_insets = SafeInsets {
                    left: cutout,
                    right: cutout,
                    bottom: 22.0,
                    ..Default::default()
                };
                for tab in SidebarTab::ALL {
                    menu.state.overlay.sidebar_tab = tab;
                    assert!(menu.frame(vec![]).is_empty());
                    let panel = menu.state.overlay.last_sidebar_rect.unwrap();
                    assert!(panel.left() >= -1.0 && panel.right() <= size.x + 1.0);
                    let disconnect = menu.label(lang.message(common::common_disconnect));
                    let hide = menu.label(lang.message(m::enhanced_sidebar_hide));
                    assert!(hide.right() < disconnect.left());
                    let mut prev = cutout - 1.0;
                    for item in SidebarTab::ALL {
                        let rect = menu.label(item.label(lang));
                        assert!(rect.left() > prev && rect.right() <= size.x - cutout);
                        assert!(rect.top() > disconnect.bottom() && rect.bottom() < size.y - 22.0);
                        prev = rect.right();
                    }
                }
            }
        }
    }
}

#[test]
fn tab_switches_and_input_do_not_change_the_host_policy() {
    let mut menu = Menu::new(PlatformKind::Android, vec2(920.0, 800.0));
    assert!(menu.click("Input").is_empty());
    assert_eq!(menu.state.overlay.sidebar_tab, SidebarTab::Input);
    assert!(matches!(
        menu.click("Trackpad").as_slice(),
        [UiAction::SetTouchMode(TouchMode::Trackpad)]
    ));
    assert!(matches!(
        menu.click("Game Capture").as_slice(),
        [UiAction::SetMouseMode(MouseMode::GameCapture)]
    ));
    assert!(menu.click("Video").is_empty());
    assert!(matches!(
        menu.click("Fixed").as_slice(),
        [UiAction::UpdateLiveStreamPrefs(_)]
    ));
    assert!(menu.click("Stats").is_empty());
    assert!(matches!(
        menu.click("Detailed").as_slice(),
        [UiAction::SetStatsHud(StatsHudMode::Detailed)]
    ));
    assert!(matches!(
        menu.click("Hide").as_slice(),
        [UiAction::SidebarToggled(false)]
    ));
    assert!(!menu.state.overlay.sidebar_open);
    menu.state.overlay.begin_stream(StreamPrefs::default());
    assert_eq!(menu.state.overlay.sidebar_tab, SidebarTab::Quick);
}

#[test]
fn view_only_keeps_input_disabled_on_both_pages() {
    let mut menu = Menu::new(PlatformKind::Ios, vec2(900.0, 640.0));
    menu.state.overlay.live_prefs.view_only = true;
    assert!(menu.click("System keyboard").is_empty());
    assert!(menu.click("Input").is_empty());
    assert!(menu.click("Alt+Tab").is_empty());
    assert!(menu.click("System keyboard").is_empty());
    assert!(matches!(
        menu.click("Disconnect").as_slice(),
        [UiAction::DisconnectStream]
    ));
}

#[test]
fn scrolling_video_keeps_quick_controls_and_header_in_place() {
    let mut menu = Menu::new(PlatformKind::Android, vec2(800.0, 300.0));
    menu.state.overlay.live_prefs.bandwidth_mode =
        pf_custom_client_core::BandwidthMode::Fixed(20_000);
    assert!(menu.click("Video").is_empty());
    menu.frame(vec![]);
    let tab = menu.label("Quick");
    let disconnect = menu.label("Disconnect");
    let pos = menu.label("Bitrate").center();
    menu.frame(vec![
        Event::PointerMoved(pos),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -500.0),
            modifiers: Modifiers::NONE,
        },
    ]);
    for _ in 0..30 {
        menu.frame(vec![]);
    }
    assert_eq!(menu.label("Quick"), tab);
    assert_eq!(menu.label("Disconnect"), disconnect);
    assert!(!menu.labels.iter().any(|(text, _)| text == "Bitrate"));
    assert!(menu.click("Quick").is_empty());
    menu.frame(vec![]);
    assert!(menu.label("View only").top() > tab.bottom());
}

#[test]
fn pc_keyboard_routes_navigation_shortcuts_and_preserves_the_ime() {
    for platform in [
        PlatformKind::Android,
        PlatformKind::Ios,
        PlatformKind::Desktop,
    ] {
        let mut menu = Menu::new(platform, vec2(840.0, 390.0));
        menu.state.safe_insets = SafeInsets {
            left: 46.0,
            right: 46.0,
            bottom: 20.0,
            top: 0.0,
        };
        if platform.is_mobile() {
            assert!(matches!(
                menu.click("System keyboard").as_slice(),
                [UiAction::ToggleSoftKeyboard]
            ));
        }
        let open = menu.click("PC keyboard");
        if platform.is_mobile() {
            assert!(matches!(open.as_slice(), [UiAction::HideSoftKeyboard]));
        } else {
            assert!(open.is_empty());
        }
        assert!(menu.click("Ctrl").is_empty());
        assert!(menu.click("Alt").is_empty());
        assert!(
            matches!(menu.click("Del").as_slice(), [UiAction::SendChord(v)] if v == &[0xA2,0xA4,0x2E])
        );
        assert!(matches!(menu.click("Home").as_slice(), [UiAction::SendChord(v)] if v == &[0x24]));
        assert!(menu.click("Shift").is_empty());
        assert!(
            matches!(menu.click("!").as_slice(), [UiAction::SendChord(v)] if v == &[0xA0,b'1'])
        );
        assert!(menu.click("Win").is_empty());
        assert!(matches!(menu.click("Send").as_slice(), [UiAction::SendChord(v)] if v == &[0x5B]));
        assert!(menu.click("Ctrl").is_empty());
        assert!(menu.click("Clear").is_empty());
        assert!(matches!(menu.click("↓").as_slice(), [UiAction::SendChord(v)] if v == &[0x28]));
        assert!(menu.click("Alt").is_empty());
        menu.state.handle_back();
        assert!(!menu.state.overlay.keyboard.visible());
        menu.state.handle_back();
        menu.frame(vec![]);
        menu.click("PC keyboard");
        assert!(matches!(menu.click("Tab").as_slice(), [UiAction::SendChord(v)] if v == &[0x09]));
        menu.state.overlay.live_prefs.view_only = true;
        assert!(menu.frame(vec![]).is_empty());
        assert!(!menu.state.overlay.keyboard.visible());
        assert!(menu.click("PC keyboard").is_empty());
    }
}

#[test]
fn scrolling_a_narrow_keyboard_cannot_send_the_key_under_the_drag() {
    let mut menu = Menu::new(PlatformKind::Android, vec2(320.0, 620.0));
    menu.click("PC keyboard");
    menu.frame(vec![]);
    menu.frame(vec![]);
    let start = menu.label("F6").center();
    let end = start - vec2(193.0, 0.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    assert!(menu
        .frame(vec![Event::PointerMoved(start), button(start, true)])
        .is_empty());
    for i in 1..=6 {
        assert!(menu
            .frame(vec![Event::PointerMoved(start.lerp(end, i as f32 / 6.0))])
            .is_empty());
    }
    assert!(menu.frame(vec![button(end, false)]).is_empty());
    for _ in 0..30 {
        menu.frame(vec![]);
    }
    assert!(
        menu.labels.iter().any(|(text, _)| text == "F12"),
        "{:?}",
        menu.labels
    );
    let above = pos2(100.0, 50.0);
    menu.frame(vec![Event::PointerMoved(above), button(above, true)]);
    assert!(matches!(
        menu.frame(vec![button(above, false)]).as_slice(),
        [UiAction::SidebarToggled(false)]
    ));
    assert!(!menu.state.overlay.keyboard.visible());
}

#[test]
fn cancelled_launcher_touches_leave_recording_and_saved_reports_alone() {
    use pf_custom_client_core::recap::{Archive, Recorder};
    use pf_custom_client_core::{model::new_id, ClientStore};

    for platform in [PlatformKind::Android, PlatformKind::Ios] {
        let mut menu = Menu::new(platform, vec2(390.0, 820.0));
        let dir = std::env::temp_dir().join(new_id("recap-touches"));
        let store = ClientStore::open(dir.clone()).unwrap();
        let archive = Archive::new(&dir);
        let mut recorder = Recorder::start();
        recorder.observe(Default::default());
        archive.save(&recorder.finish().unwrap()).unwrap();
        menu.state.load_recaps(&store);
        menu.state.in_stream = false;
        menu.click("Network recap");
        menu.cancel("Off");
        assert!(matches!(
            menu.click("Off").as_slice(),
            [UiAction::RecordSessions(true)]
        ));
        menu.click("Delete");
        menu.cancel("Delete");
        assert_eq!(archive.list().unwrap().len(), 1);
        menu.click("Delete");
        assert!(archive.list().unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cancelling_a_touch_over_send_keeps_the_chord_local() {
    for platform in [PlatformKind::Android, PlatformKind::Ios] {
        let mut menu = Menu::new(platform, vec2(840.0, 390.0));
        menu.cancel("Disconnect");
        menu.click("PC keyboard");
        menu.click("Ctrl");
        menu.cancel("Send");
        menu.cancel("A");
        assert!(
            matches!(menu.click("A").as_slice(), [UiAction::SendChord(keys)] if keys == &[0xA2, b'A'])
        );
    }
}
