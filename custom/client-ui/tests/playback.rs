use egui::{pos2, vec2, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
use pf_custom_client_core::{ClientConfigData, EasyTierStatus};
use pf_custom_client_ui::{apply_mobile_metrics, render_ui, AppUiState, PlatformKind, SidebarTab};
use pf_custom_playback::OUTPUT;
use punktfunk_core::audio::{
    pcm,
    plane::{PlaneDecoder, PlaneFormat},
};
use punktfunk_core::quic::AUDIO_CODEC_PCM;

// This integration test owns a separate process, like a client with a single output.
#[test]
fn playback_scales_decoded_and_concealed_frames_once() {
    let mut app = AppUiState::new(PlatformKind::Ios);
    app.in_stream = true;
    app.overlay.live_prefs.view_only = true;
    let ctx = Context::default();
    apply_mobile_metrics(&ctx);
    let frame = |app: &mut AppUiState, events: Vec<Event>| {
        let raw = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(520.0, 790.0))),
            ..Default::default()
        };
        let output = ctx.run(raw, |ctx| {
            let actions = render_ui(
                ctx,
                app,
                &ClientConfigData::default(),
                &|_| EasyTierStatus::Idle,
                &|_| None,
            );
            assert!(actions.is_empty());
        });
        let mut label = Rect::NOTHING;
        let mut value = Rect::NOTHING;
        for shape in output.shapes {
            if let egui::Shape::Text(t) = shape.shape {
                if t.galley.text() == "Stream audio" {
                    label = t.visual_bounding_rect();
                } else if t.galley.text().ends_with('%') && t.pos.y > label.bottom() {
                    value = t.visual_bounding_rect();
                }
            }
        }
        (label, value)
    };
    let click = |app: &mut AppUiState, pos| {
        let tap = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(app, vec![Event::PointerMoved(pos), tap(true)]);
        frame(app, vec![tap(false)]);
    };
    frame(&mut app, vec![]);
    app.overlay.sidebar_open = true;
    let (label, value) = frame(&mut app, vec![]);
    assert!(label.is_positive() && value.is_positive());
    let slider = pos2((label.left() + value.left()) * 0.5, value.center().y);
    let toggle = pos2(value.center().x, label.center().y);
    let fast_tap = |pressed| Event::PointerButton {
        pos: slider,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &mut app,
        vec![Event::PointerMoved(slider), fast_tap(true), fast_tap(false)],
    );
    let quick = app.overlay.playback_command() & 0x7f;
    assert!((45..=55).contains(&quick), "{quick}");
    click(&mut app, pos2(label.left() + 3.0, slider.y));
    assert_eq!(app.overlay.playback_command() & 0x7f, 0);
    click(&mut app, slider);
    let settings = app.overlay.playback_command();
    let percent = settings & 0x7f;
    assert!((45..=55).contains(&percent), "{percent}");
    assert_eq!(settings, pf_custom_playback::command(percent, true));
    let fmt = PlaneFormat::from_welcome(AUDIO_CODEC_PCM, 48_000, 16, 2, 5000, 0);
    let mut decoder = PlaneDecoder::new(&fmt).unwrap();
    let mut wire = vec![];
    pcm::from_f32(&[0.5; 480], 16, &mut wire);
    let mut out = [7.0; 500];
    let expected = 0.5 * percent as f32 / 100.0;
    assert_eq!(decoder.decode(&wire, &mut out).unwrap(), 240);
    assert!((OUTPUT.sync(settings) - expected).abs() < 0.001);
    assert_eq!(decoder.conceal(240, &mut out).unwrap(), 240);
    assert!((out[0] - expected).abs() < 0.001);
    assert_eq!(out[480], 7.0);
    click(&mut app, toggle);
    assert_eq!(app.overlay.playback_command(), 0);
    decoder.decode(&wire, &mut out).unwrap();
    assert_eq!(out[..480], [0.0; 480]);
    assert_eq!(out[480], 7.0);
    decoder.conceal(240, &mut out).unwrap();
    assert_eq!(out[..480], [0.0; 480]);
    click(&mut app, toggle);
    assert_eq!(app.overlay.playback_command(), settings);
    app.overlay.sidebar_tab = SidebarTab::Input;
    frame(&mut app, vec![]);
    assert_eq!(app.overlay.playback_command(), percent);
    decoder.decode(&wire, &mut out).unwrap();
    assert!((out[479] - expected).abs() < 0.001);
    assert_eq!(OUTPUT.sync(percent), 0.0);
}
