//! The active theme supplies every color the TUI draws, so picking another
//! theme recolors the whole screen.
//!
//! The Opaline theme is process-wide. Every test here uses the same one.

use std::collections::HashSet;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hypercolor_tui::action::Action;
use hypercolor_tui::component::Component;
use hypercolor_tui::scene_picker::ScenePicker;
use hypercolor_tui::state::{
    AppState, ControlDefinition, ControlValue, DaemonState, DeviceSummary, EffectSummary,
};
use hypercolor_tui::theme;
use hypercolor_tui::views::{DashboardView, DeviceManagerView, EffectBrowserView};
use hypercolor_tui::widgets::{ColorPickerPopup, EffectCard, ParamSlider, SpectrumBar};
use hypercolor_types::api::effects::EffectSourceKind;
use hypercolor_types::effect::EffectCategory;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::Widget;

/// Shares no color with `SilkCircuit` Neon, the default.
const THEME: &str = "nord";
const AREA: Rect = Rect::new(0, 0, 140, 40);

fn use_theme() {
    theme::initialize(Some(THEME));
    assert_eq!(opaline::current().meta.name, "Nord");
}

/// Every color that isn't one of the theme's tokens, with where it first shows.
fn foreign_colors(buffer: &Buffer) -> Vec<String> {
    let active = opaline::current();
    let allowed: HashSet<Color> = opaline::names::tokens::ALL
        .iter()
        .map(|token| {
            let color = active.color(token);
            Color::Rgb(color.r, color.g, color.b)
        })
        .chain([Color::Reset])
        .collect();

    let mut seen = HashSet::new();
    let mut foreign = Vec::new();
    for y in buffer.area.top()..buffer.area.bottom() {
        for x in buffer.area.left()..buffer.area.right() {
            let cell = &buffer[(x, y)];
            // A blank cell shows only its background.
            let ink = (cell.symbol() != " ").then_some(cell.fg);
            for color in ink.into_iter().chain([cell.bg]) {
                if !allowed.contains(&color) && seen.insert(color) {
                    foreign.push(format!("{color:?} on {:?} at {x},{y}", cell.symbol()));
                }
            }
        }
    }
    foreign
}

fn draw(view: &impl Component) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(AREA.width, AREA.height)).expect("terminal");
    terminal
        .draw(|frame| view.render(frame, AREA))
        .expect("view should render");
    terminal.backend().buffer().clone()
}

fn draw_widget(widget: impl Widget, area: Rect) -> Buffer {
    let mut buffer = Buffer::empty(area);
    widget.render(area, &mut buffer);
    buffer
}

/// Slider fills blend from one theme color to another, so only the first cell
/// of each is a color to check.
fn keep_gradient_starts(buffer: &mut Buffer) {
    const FILL: &str = "\u{2593}";
    let fills: Vec<bool> = buffer
        .content
        .iter()
        .map(|cell| cell.symbol() == FILL)
        .collect();
    for index in 1..fills.len() {
        if fills[index] && fills[index - 1] {
            buffer.content[index].reset();
        }
    }
}

fn text(buffer: &Buffer) -> String {
    buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

fn control(id: &str, control_type: &str, default_value: ControlValue) -> ControlDefinition {
    ControlDefinition {
        id: id.to_owned(),
        name: id.to_owned(),
        control_type: control_type.to_owned(),
        default_value,
        min: Some(0.0),
        max: Some(1.0),
        step: Some(0.1),
        labels: Vec::new(),
        group: None,
        tooltip: None,
    }
}

fn effect() -> EffectSummary {
    EffectSummary {
        id: "rainbow".to_owned(),
        name: "Rainbow Wave".to_owned(),
        description: "A slow wave".to_owned(),
        author: "Bliss".to_owned(),
        category: EffectCategory::Ambient,
        source: EffectSourceKind::Native,
        audio_reactive: true,
        tags: vec!["wave".to_owned()],
        controls: vec![
            control("sparkle", "toggle", ControlValue::Bool(true)),
            control("speed", "slider", ControlValue::Float(0.5)),
        ],
        presets: Vec::new(),
    }
}

fn library() -> [Action; 2] {
    [
        Action::EffectsUpdated(Arc::new(vec![effect()])),
        Action::FavoritesUpdated(Arc::new(vec!["rainbow".to_owned()])),
    ]
}

fn devices() -> Action {
    Action::DevicesUpdated(Arc::new(vec![DeviceSummary {
        id: "00000000-0000-0000-0000-000000000001".to_owned(),
        name: "Desk Grid".to_owned(),
        family: "WLED".to_owned(),
        led_count: 225,
        state: "connected".to_owned(),
        fps: Some(60.0),
    }]))
}

fn feed(view: &mut impl Component, actions: impl IntoIterator<Item = Action>) {
    for action in actions {
        view.update(&action).expect("view should take the update");
    }
}

#[test]
fn dashboard_uses_only_theme_colors() {
    use_theme();
    let mut view = DashboardView::new();
    assert_eq!(foreign_colors(&draw(&view)), Vec::<String>::new(), "empty");

    feed(&mut view, library());
    feed(
        &mut view,
        [
            devices(),
            Action::DaemonStateUpdated(Box::new(DaemonState {
                running: true,
                brightness: 35,
                fps_target: 60.0,
                fps_actual: 60.0,
                device_count: 1,
                total_leds: 225,
            })),
        ],
    );
    let buffer = draw(&view);
    assert!(text(&buffer).contains("Desk Grid"));
    assert_eq!(foreign_colors(&buffer), Vec::<String>::new());
}

#[test]
fn effect_browser_uses_only_theme_colors() {
    use_theme();
    let mut view = EffectBrowserView::new();
    feed(&mut view, library());
    for pane in ["list", "preview", "controls"] {
        let mut buffer = draw(&view);
        assert!(text(&buffer).contains("Rainbow Wave"));
        keep_gradient_starts(&mut buffer);
        assert_eq!(foreign_colors(&buffer), Vec::<String>::new(), "{pane}");
        view.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
            .expect("tab should move focus");
    }
}

#[test]
fn device_manager_uses_only_theme_colors() {
    use_theme();
    let mut view = DeviceManagerView::new();
    feed(&mut view, [devices()]);
    let buffer = draw(&view);
    assert!(text(&buffer).contains("Desk Grid"));
    assert_eq!(foreign_colors(&buffer), Vec::<String>::new());
}

#[test]
fn scene_picker_uses_only_theme_colors() {
    use_theme();
    let mut picker = ScenePicker::open(&AppState::default());
    let mut terminal = Terminal::new(TestBackend::new(AREA.width, AREA.height)).expect("terminal");
    terminal
        .draw(|frame| picker.render(frame, AREA))
        .expect("picker should render");
    let buffer = terminal.backend().buffer();
    assert!(text(buffer).contains("Scenes"));
    assert_eq!(foreign_colors(buffer), Vec::<String>::new());
}

#[test]
fn widgets_use_only_theme_colors() {
    use_theme();
    let line = Rect::new(0, 0, 60, 1);
    for source in [
        EffectSourceKind::Native,
        EffectSourceKind::Html,
        EffectSourceKind::Shader,
    ] {
        for on in [true, false] {
            let card = EffectCard::new("Wave", EffectCategory::Ambient, source, true, on, on, on);
            assert_eq!(
                foreign_colors(&draw_widget(card, line)),
                Vec::<String>::new()
            );
        }
    }

    let slider = ParamSlider::new("Speed", 0.5).min_label("0").max_label("1");
    assert_eq!(
        foreign_colors(&draw_widget(slider, line)),
        Vec::<String>::new()
    );

    // Three bins land on the stops themselves; bins between them blend.
    let spectrum = SpectrumBar::new(&[1.0, 1.0, 1.0]);
    assert_eq!(
        foreign_colors(&draw_widget(spectrum, Rect::new(0, 0, 3, 1))),
        Vec::<String>::new()
    );
}

#[test]
fn color_picker_frame_uses_only_theme_colors() {
    use_theme();
    let area = Rect::new(0, 0, 44, 10);
    let mut buffer = draw_widget(ColorPickerPopup::new("Tint", [200.0, 0.5, 0.5], 0), area);
    // The swatch and the channel bars show the color being picked.
    for cell in &mut buffer.content {
        if matches!(cell.symbol(), "\u{2588}" | "\u{2593}") {
            cell.reset();
        }
    }
    assert!(text(&buffer).contains("Tint"));
    assert_eq!(foreign_colors(&buffer), Vec::<String>::new());
}

#[test]
fn gradients_run_between_theme_colors() {
    use_theme();
    let rgb = |stop: (u8, u8, u8)| Color::Rgb(stop.0, stop.1, stop.2);
    assert_eq!(
        theme::brand_gradient().map(rgb),
        [
            theme::accent_primary(),
            theme::accent_tertiary(),
            theme::accent_secondary()
        ]
    );
    assert_eq!(
        theme::spectrum_gradient().map(rgb),
        [
            theme::spectrum_bass(),
            theme::spectrum_mid(),
            theme::spectrum_treble()
        ]
    );
    let effect = theme::effect_gradient();
    assert_eq!(theme::gradient_color(0.0, &effect), rgb(effect[0]));
    assert_eq!(theme::gradient_color(1.0, &effect), rgb(effect[1]));
}
