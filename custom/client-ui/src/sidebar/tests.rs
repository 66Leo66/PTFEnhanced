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
            overlay::render_stream_overlay(ctx, &mut self.state, &mut actions);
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
