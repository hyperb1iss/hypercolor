//! How the Effects page divides the room it has.

use hypercolor_ui::pages::effects::layout::{
    CONTROLS_MIN, DETAIL_AUTO_MAX, DETAIL_AUTO_MIN, DETAIL_MIN, GRID_MIN, HANDLE, Space, aspect,
};

const FOUR_THREE: f64 = 4.0 / 3.0;

fn space(width: f64, height: f64) -> Space {
    Space { width, height }
}

#[test]
fn two_columns_need_room_for_both() {
    // An 820px window leaves the page about 520px beside the sidebar.
    assert!(!space(520.0, 1000.0).fits_two_columns());
    // An 1100px window leaves 800px.
    assert!(space(800.0, 700.0).fits_two_columns());
    assert!(space(GRID_MIN + HANDLE + DETAIL_MIN, 700.0).fits_two_columns());
}

#[test]
fn the_grid_never_drops_below_its_minimum() {
    for width in [744.0, 800.0, 1140.0, 1620.0] {
        let body = space(width, 760.0);
        for chosen in [None, Some(200.0), Some(620.0), Some(1200.0)] {
            let detail = body.detail_width(FOUR_THREE, chosen, None);
            assert!(detail >= DETAIL_MIN, "{width} {chosen:?}: {detail}");
            assert!(
                width - HANDLE - detail >= GRID_MIN,
                "{width} {chosen:?}: grid gets {}",
                width - HANDLE - detail
            );
        }
    }
}

#[test]
fn three_columns_keep_every_minimum() {
    for width in [1036.0, 1140.0, 1620.0] {
        let body = space(width, 760.0);
        assert!(body.fits_three_columns(), "{width}");
        for chosen in [None, Some(100.0), Some(900.0)] {
            let controls = body.controls_width(chosen);
            let detail = body.detail_width(FOUR_THREE, Some(1200.0), Some(controls));
            assert!(controls >= CONTROLS_MIN);
            assert!(width - 2.0 * HANDLE - controls - detail >= GRID_MIN);
        }
    }
    assert!(!space(1000.0, 760.0).fits_three_columns());
}

#[test]
fn a_taller_page_shows_a_larger_picture() {
    let short = space(1620.0, 700.0).detail_width(FOUR_THREE, None, None);
    let tall = space(1620.0, 900.0).detail_width(FOUR_THREE, None, None);
    assert!(short < tall, "{short} {tall}");
    assert!(tall <= DETAIL_AUTO_MAX);
}

#[test]
fn a_short_page_keeps_the_controls_in_two_columns() {
    let detail = space(1140.0, 560.0).detail_width(FOUR_THREE, None, None);
    assert!((detail - DETAIL_AUTO_MIN).abs() < f64::EPSILON);
}

#[test]
fn a_wide_canvas_leaves_the_grid_half_the_page() {
    let detail = space(1134.0, 750.0).detail_width(16.0 / 9.0, None, None);
    assert!((detail - 567.0).abs() < f64::EPSILON);
}

#[test]
fn a_dragged_width_wins_where_it_fits() {
    let body = space(1620.0, 760.0);
    let width = body.detail_width(FOUR_THREE, Some(620.0), None);
    assert!((width - 620.0).abs() < f64::EPSILON);
}

#[test]
fn the_preview_stays_put_only_with_room_to_tune_below_it() {
    // A tablet held upright.
    assert!(space(520.0, 960.0).pins_preview(FOUR_THREE));
    // The same width in a short window.
    assert!(!space(520.0, 560.0).pins_preview(FOUR_THREE));
}

#[test]
fn an_empty_canvas_still_has_an_aspect() {
    assert!((aspect((640, 480)) - FOUR_THREE).abs() < 1e-9);
    assert!(aspect((0, 0)).is_finite());
}
