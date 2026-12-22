//! The dashboard's panels, saved layouts, and hero row sizing.

use hypercolor_ui::pages::dashboard::hero;
use hypercolor_ui::pages::dashboard::layout::{DashboardLayout, PanelId, PanelWidth};
use hypercolor_ui::storage;

const LAYOUT_KEY: &str = "hc-dashboard-layout";

fn visible(layout: &DashboardLayout) -> Vec<PanelId> {
    layout
        .panels
        .iter()
        .filter(|panel| panel.visible)
        .map(|panel| panel.id)
        .collect()
}

#[test]
fn a_fresh_dashboard_shows_the_rig_and_no_telemetry() {
    storage::remove(LAYOUT_KEY);
    let layout = DashboardLayout::load();
    assert_eq!(visible(&layout), [PanelId::Rig]);
    assert_eq!(layout.panels.len(), PanelId::ALL.len());
}

#[test]
fn a_saved_layout_keeps_its_choices_and_gains_the_rig_panel() {
    let mut saved = DashboardLayout::default_layout();
    saved.panels.retain(|panel| panel.id != PanelId::Rig);
    saved.set_visible(PanelId::Throughput, true);
    saved.cycle_width(PanelId::Throughput);
    let last = saved.panels.len() - 1;
    saved.move_panel(last, 0);
    let order: Vec<_> = saved.panels.iter().map(|panel| panel.id).collect();
    let width = saved
        .panels
        .iter()
        .find(|panel| panel.id == PanelId::Throughput)
        .map(|panel| panel.width);
    saved.save();

    let loaded = DashboardLayout::load();
    assert_eq!(loaded.panels[0].id, PanelId::Rig);
    assert!(loaded.panels[0].visible);
    assert_eq!(
        loaded.panels[1..]
            .iter()
            .map(|panel| panel.id)
            .collect::<Vec<_>>(),
        order
    );
    let throughput = loaded
        .panels
        .iter()
        .find(|panel| panel.id == PanelId::Throughput)
        .expect("the saved panel stays");
    assert!(throughput.visible);
    assert_eq!(Some(throughput.width), width);
}

#[test]
fn a_rig_panel_someone_hid_stays_hidden() {
    let mut layout = DashboardLayout::default_layout();
    layout.set_visible(PanelId::Rig, false);
    layout.save();
    assert!(visible(&DashboardLayout::load()).is_empty());
}

#[test]
fn a_layout_that_cannot_be_read_falls_back_to_the_default() {
    storage::set(LAYOUT_KEY, "{\"panels\": 3}");
    assert_eq!(visible(&DashboardLayout::load()), [PanelId::Rig]);
}

#[test]
fn panel_widths_answer_to_the_grid_and_not_the_window() {
    for width in [PanelWidth::Full, PanelWidth::Half, PanelWidth::Third] {
        assert!(width.col_span_class().starts_with("@3xl:col-span-"));
    }
}

#[test]
fn the_panes_stack_before_either_gets_too_narrow() {
    assert!(hero::stacked(700.0));
    assert!(!hero::stacked(980.0));
    // Side by side, Favorites always keeps room for two tiles.
    for available in [760.0, 980.0, 1140.0, 1620.0] {
        let left = available - hero::max_preview_width(available);
        assert!(left >= 340.0, "{available}: {left}");
    }
}

#[test]
fn the_preview_takes_its_share_until_someone_sizes_it() {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    assert!(near(hero::preview_width(None, 1140.0), 684.0));
    assert!(near(hero::preview_width(None, 1620.0), 972.0));
    assert!(near(hero::preview_width(Some(500.0), 1620.0), 500.0));
    // A width saved on a wide screen fits a narrow one, and comes back.
    assert!(near(hero::preview_width(Some(1200.0), 1140.0), 800.0));
    assert!(near(hero::preview_width(Some(1200.0), 1620.0), 1200.0));
}

#[test]
fn the_row_leaves_the_next_panel_in_view() {
    for page_height in [796.0, 976.0, 1300.0] {
        let left = page_height - hero::max_height(page_height);
        assert!(left > 200.0, "{page_height}: {left}");
    }
    // A short window scrolls rather than shrinking the picture away.
    assert!(hero::max_height(300.0) >= 420.0);
}
