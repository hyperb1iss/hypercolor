//! Contract tests for the Studio canvas: which box a press means, and
//! how the boxes are named.

use std::collections::HashSet;

use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, OutputComponent, SamplingMode,
    SpatialLayout, Winding,
};
use hypercolor_ui::components::layout_canvas::labels::{
    LabelBox, canvas_summary, caption_center, clear_labels, detail_line, group_caption,
    label_extent, names_at_rest, output_caption, pile_label, union_bounds,
};
use hypercolor_ui::components::layout_canvas::picking::{
    HitBox, held_hit, hit_stack, pick_hit, selection_depth, wears_handles,
};
use hypercolor_ui::compound_selection::CompoundDepth;

fn hit(id: &str, center: (f32, f32), half: (f32, f32), order: usize) -> HitBox {
    HitBox {
        id: id.to_owned(),
        center,
        half,
        rotation: 0.0,
        circular: false,
        polygon: None,
        order,
    }
}

fn ring_output(id: &str) -> Output {
    Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: "fan".to_owned(),
        zone_name: None,
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(0.3, 0.4),
        rotation: 0.0,
        scale: 1.0,
        display_order: 0,
        orientation: None,
        topology: LedTopology::Ring {
            count: 12,
            start_angle: 0.0,
            direction: Winding::Clockwise,
        },
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        attachment: None,
        brightness: None,
    }
}

// ── Hit testing ─────────────────────────────────────────────────────────

#[test]
fn the_smallest_box_under_the_pointer_wins_even_beneath_a_lifted_one() {
    let boxes = [
        // A selected strip lifted above everything else.
        hit("strip", (0.5, 0.5), (0.4, 0.05), 10_000),
        hit("fan", (0.5, 0.5), (0.03, 0.03), 12),
        hit("case", (0.5, 0.5), (0.45, 0.45), 10),
    ];
    assert_eq!(hit_stack(&boxes, (0.5, 0.5)), ["fan", "strip", "case"]);
    assert_eq!(hit_stack(&boxes, (0.8, 0.5)), ["strip", "case"]);
    assert!(hit_stack(&boxes, (0.99, 0.99)).is_empty());
}

#[test]
fn equal_boxes_resolve_to_the_one_painted_on_top() {
    let boxes = [
        hit("under", (0.5, 0.5), (0.1, 0.1), 10),
        hit("over", (0.5, 0.5), (0.1, 0.1), 11),
    ];
    assert_eq!(hit_stack(&boxes, (0.5, 0.5)), ["over", "under"]);
}

#[test]
fn a_rotated_box_answers_in_its_own_frame() {
    let mut upright = hit("strip", (0.5, 0.5), (0.3, 0.02), 10);
    upright.rotation = std::f32::consts::FRAC_PI_2;
    assert!(upright.contains((0.5, 0.75)), "along the turned strip");
    assert!(
        !upright.contains((0.75, 0.5)),
        "where it lay before turning"
    );
}

#[test]
fn a_ring_answers_inside_its_circle_only() {
    let aspect = 640.0 / 480.0;
    let ring = HitBox::from_output(&ring_output("fan"), aspect, 10);
    assert!(ring.circular);
    // A ring draws square in pixels, sized by its width.
    assert!((ring.half.0 - ring.half.1).abs() < 1e-6);
    let center = ring.center;
    assert!(ring.contains(center));
    let corner = (center.0 + ring.half.0 * 0.9, center.1 + ring.half.1 * 0.9);
    assert!(!ring.contains(corner));
}

#[test]
fn a_plain_press_takes_the_smallest_box() {
    let stack = ["fan".to_owned(), "strip".to_owned(), "case".to_owned()];
    let picked = pick_hit(&stack, Some("strip"), false, str::to_owned);
    assert_eq!(picked.as_deref(), Some("fan"));
    assert_eq!(pick_hit(&[], None, false, str::to_owned), None);
}

#[test]
fn alt_press_cycles_down_the_stack_and_wraps() {
    let stack = ["fan".to_owned(), "strip".to_owned(), "case".to_owned()];
    let next = |current| pick_hit(&stack, current, true, str::to_owned);
    assert_eq!(next(None).as_deref(), Some("fan"));
    assert_eq!(next(Some("fan")).as_deref(), Some("strip"));
    assert_eq!(next(Some("strip")).as_deref(), Some("case"));
    assert_eq!(next(Some("case")).as_deref(), Some("fan"));
    assert_eq!(
        next(Some("elsewhere")).as_deref(),
        Some("fan"),
        "a box outside the stack restarts at the smallest"
    );
}

#[test]
fn alt_press_skips_boxes_that_select_the_same_device() {
    let stack = [
        "pads".to_owned(),
        "buttons".to_owned(),
        "strip".to_owned(),
        "white".to_owned(),
    ];
    let device = |id: &str| match id {
        "strip" => "case",
        _ => "push",
    };
    let next = |current| pick_hit(&stack, current, true, device);
    assert_eq!(next(Some("pads")).as_deref(), Some("strip"));
    assert_eq!(next(Some("buttons")).as_deref(), Some("strip"));
    assert_eq!(next(Some("strip")).as_deref(), Some("pads"));
}

fn ids(names: &[&str]) -> HashSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_press_takes_hold_of_what_is_already_selected() {
    let stack = ["fan".to_owned(), "strip".to_owned(), "case".to_owned()];
    let held = |selected: &[&str], primary| held_hit(&stack, &ids(selected), primary);
    assert_eq!(
        held(&["case"], None).as_deref(),
        Some("case"),
        "a big box under two small ones is still the one picked"
    );
    assert_eq!(held(&["case", "strip"], None).as_deref(), Some("strip"));
    assert_eq!(
        held(&["case", "strip"], Some("case")).as_deref(),
        Some("case"),
        "the box pressed last keeps the grip"
    );
    assert_eq!(held(&["case"], Some("elsewhere")).as_deref(), Some("case"));
    assert_eq!(held(&["elsewhere"], None), None);
    assert_eq!(held(&[], None), None);
}

#[test]
fn only_the_pressed_box_of_a_whole_device_wears_handles() {
    assert!(wears_handles(false, 0), "alone from its device");
    assert!(wears_handles(true, 15), "the box pressed last");
    assert!(!wears_handles(false, 15), "one of a device selected whole");
}

fn member(id: &str, device: &str, slot: Option<&str>) -> Output {
    let mut output = ring_output(id);
    output.device_id = device.to_owned();
    output.attachment = slot.map(|slot| OutputComponent {
        template_id: String::new(),
        slot_id: slot.to_owned(),
        instance: 0,
        led_start: None,
        led_count: None,
        led_mapping: None,
    });
    output
}

#[test]
fn a_selection_made_off_the_canvas_sets_how_deep_the_next_click_reaches() {
    let rig = SpatialLayout {
        id: "zone".to_owned(),
        name: "Zone".to_owned(),
        description: None,
        canvas_width: 640,
        canvas_height: 480,
        zones: vec![
            member("key", "keyboard", None),
            member("fan-1", "hub", Some("front")),
            member("fan-2", "hub", Some("front")),
            member("fan-3", "hub", Some("rear")),
            member("fan-4", "hub", Some("rear")),
        ],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let depth = |names: &[&str]| selection_depth(&rig, &ids(names));
    let hub = || "hub".to_owned();
    assert_eq!(depth(&[]), CompoundDepth::Root);
    assert_eq!(depth(&["key"]), CompoundDepth::Root, "all a device has");
    assert_eq!(
        depth(&["fan-1", "fan-2", "fan-3", "fan-4"]),
        CompoundDepth::Root
    );
    assert_eq!(depth(&["key", "fan-1"]), CompoundDepth::Root, "two devices");
    assert_eq!(
        depth(&["fan-1"]),
        CompoundDepth::Slot {
            device_id: hub(),
            slot_id: "front".to_owned(),
        }
    );
    assert_eq!(
        depth(&["fan-1", "fan-2"]),
        CompoundDepth::Device { device_id: hub() },
        "a whole slot is picked from the device's level"
    );
    assert_eq!(
        depth(&["fan-1", "fan-3"]),
        CompoundDepth::Device { device_id: hub() }
    );
}

// ── Labels ──────────────────────────────────────────────────────────────

fn label(id: &str, center: (f32, f32), size: (f32, f32), chars: usize, z: usize) -> LabelBox {
    LabelBox {
        id: id.to_owned(),
        center,
        size,
        rotation: 0.0,
        name_chars: chars,
        z,
    }
}

#[test]
fn a_box_holds_its_name_when_the_name_and_led_count_fit() {
    assert!(label_extent(12, 160.0, 60.0).is_some(), "one line");
    assert!(
        label_extent(24, 100.0, 60.0).is_some(),
        "wraps to two lines"
    );
    assert!(
        label_extent(40, 100.0, 80.0).is_none(),
        "three lines is too many"
    );
    assert!(
        label_extent(12, 300.0, 18.0).is_none(),
        "a strip is too short"
    );
    assert!(
        label_extent(12, 4.0, 80.0).is_none(),
        "a sliver has no room"
    );
}

#[test]
fn a_box_painted_above_covers_the_name_beneath_it() {
    let clear = clear_labels(&[
        label("case", (200.0, 150.0), (300.0, 200.0), 10, 10),
        label("fan", (200.0, 150.0), (30.0, 30.0), 10, 12),
        label("desk", (500.0, 150.0), (160.0, 80.0), 10, 11),
    ]);
    assert_eq!(clear, ids(&["desk"]), "case is covered, fan too small");
}

#[test]
fn a_box_painted_below_never_covers_the_name_above_it() {
    let clear = clear_labels(&[
        label("upper", (200.0, 150.0), (200.0, 100.0), 8, 12),
        label("under", (200.0, 150.0), (400.0, 300.0), 8, 10),
    ]);
    assert_eq!(clear, ids(&["upper"]));
}

#[test]
fn a_layout_names_itself_only_when_most_of_it_can() {
    assert!(names_at_rest(1, 1));
    assert!(names_at_rest(2, 4));
    assert!(
        !names_at_rest(5, 48),
        "five names among 48 lights are noise"
    );
    assert!(!names_at_rest(0, 0));
}

#[test]
fn a_display_box_names_its_resolution_and_a_light_its_led_count() {
    assert_eq!(detail_line(160_000, Some((400, 400))), "400 \u{d7} 400");
    assert_eq!(detail_line(153_600, Some((960, 160))), "960 \u{d7} 160");
    assert_eq!(detail_line(26, None), "26 LEDs");
    assert_eq!(detail_line(1, None), "1 LED");
}

/// A 640 by 480 canvas, in pixels.
const CANVAS: (f32, f32) = (640.0, 480.0);

fn close(actual: (f32, f32), expected: (f32, f32)) -> bool {
    (actual.0 - expected.0).abs() < 0.01 && (actual.1 - expected.1).abs() < 0.01
}

#[test]
fn a_caption_sits_centered_over_the_bounds_it_names() {
    // Half the bounds, a 5 px gap, and half the caption's own 21 px.
    let center = caption_center((320.0, 240.0), (20.0, 12.0), 18, CANVAS);
    assert!(close(center, (320.0, 212.5)), "{center:?}");
}

#[test]
fn a_caption_the_canvas_clips_above_sits_below() {
    let center = caption_center((320.0, 14.0), (20.0, 12.0), 18, CANVAS);
    assert!(close(center, (320.0, 41.5)), "{center:?}");
}

#[test]
fn a_caption_with_no_room_either_way_stays_inside_the_top_edge() {
    // Bounds as tall as the canvas: the caption keeps its margin from the
    // top edge instead of leaving the canvas.
    let center = caption_center((320.0, 240.0), (40.0, 240.0), 18, CANVAS);
    assert!(close(center, (320.0, 14.5)), "{center:?}");
}

#[test]
fn a_caption_slides_sideways_to_keep_its_width_on_the_canvas() {
    // 20 characters draw 132 px wide, so the center stays 70 px in.
    let left = caption_center((10.0, 240.0), (8.0, 8.0), 20, CANVAS);
    assert!(close(left, (70.0, 216.5)), "{left:?}");
    let right = caption_center((630.0, 240.0), (8.0, 8.0), 20, CANVAS);
    assert!(close(right, (570.0, 216.5)), "{right:?}");
    let inside = caption_center((300.0, 240.0), (8.0, 8.0), 20, CANVAS);
    assert!(close(inside, (300.0, 216.5)), "{inside:?}");
}

#[test]
fn a_caption_wider_than_the_canvas_centers_on_it() {
    let center = caption_center((100.0, 240.0), (8.0, 8.0), 200, CANVAS);
    assert!(close(center, (320.0, 216.5)), "{center:?}");
}

#[test]
fn a_group_is_bounded_by_the_boxes_at_its_edges() {
    let bounds = union_bounds([
        ((100.0, 100.0), (10.0, 20.0)),
        ((200.0, 160.0), (30.0, 10.0)),
        ((150.0, 120.0), (5.0, 5.0)),
    ]);
    let (center, reach) = bounds.expect("three boxes have bounds");
    assert!(close(center, (160.0, 125.0)), "{center:?}");
    assert!(close(reach, (70.0, 45.0)), "{reach:?}");
    assert_eq!(union_bounds([]), None);
}

#[test]
fn a_group_caption_names_its_device_and_counts_its_outputs() {
    assert_eq!(
        group_caption(Some("Canvas 449E"), 21),
        "Canvas 449E \u{b7} 21 outputs"
    );
    assert_eq!(group_caption(None, 7), "7 outputs");
}

#[test]
fn an_output_caption_leads_with_its_device_once() {
    assert_eq!(
        output_caption(Some("Prism S"), "Strimer", "120 LEDs"),
        "Prism S \u{b7} Strimer \u{b7} 120 LEDs"
    );
    assert_eq!(
        output_caption(Some("K70"), "K70", "104 LEDs"),
        "K70 \u{b7} 104 LEDs"
    );
    assert_eq!(output_caption(None, "Desk", "1 LED"), "Desk \u{b7} 1 LED");
}

#[test]
fn polygon_panels_do_not_capture_the_empty_corners_of_their_boxes() {
    use hypercolor_types::spatial::ZoneShape;
    let mut panel = ring_output("triangle");
    panel.topology = LedTopology::Point;
    panel.shape = Some(ZoneShape::Custom {
        vertices: vec![
            NormalizedPosition::new(0.5, 0.0),
            NormalizedPosition::new(1.0, 1.0),
            NormalizedPosition::new(0.0, 1.0),
        ],
    });
    let hit = HitBox::from_output(&panel, 4.0 / 3.0, 1);
    assert!(
        !hit.circular,
        "a panel with one addressable color is not a circle"
    );
    assert!(hit.contains(hit.center));
    assert!(!hit.contains((
        hit.center.0 - hit.half.0 * 0.9,
        hit.center.1 - hit.half.1 * 0.9
    )));
    assert!(
        hit.contains((hit.center.0, hit.center.1 - hit.half.1)),
        "the tip belongs to the panel"
    );
    panel.rotation = std::f32::consts::FRAC_PI_2;
    let turned = HitBox::from_output(&panel, 4.0 / 3.0, 1);
    assert!(turned.contains((turned.center.0 + turned.half.1, turned.center.1)));
    assert!(!turned.contains((
        turned.center.0 + turned.half.1 * 0.9,
        turned.center.1 - turned.half.0 * 0.9
    )));
}

#[test]
fn polygon_boundaries_support_concave_shapes_and_reject_invalid_vertices() {
    use hypercolor_types::spatial::ZoneShape;
    use hypercolor_ui::components::layout_canvas::polygons;
    let corners = vec![
        NormalizedPosition::new(0.0, 0.0),
        NormalizedPosition::new(1.0, 0.0),
        NormalizedPosition::new(1.0, 0.3),
        NormalizedPosition::new(0.3, 0.3),
        NormalizedPosition::new(0.3, 1.0),
        NormalizedPosition::new(0.0, 1.0),
    ];
    assert!(polygons::contains(
        &corners,
        NormalizedPosition::new(0.1, 0.8)
    ));
    assert!(!polygons::contains(
        &corners,
        NormalizedPosition::new(0.8, 0.8)
    ));
    assert!(polygons::svg_points(Some(&ZoneShape::Custom { vertices: corners })).is_some());
    let invalid = ZoneShape::Custom {
        vertices: vec![NormalizedPosition::new(f32::NAN, 0.0); 3],
    };
    assert!(polygons::svg_points(Some(&invalid)).is_none());
}

#[test]
fn the_resting_bar_counts_devices_and_their_outputs() {
    assert_eq!(canvas_summary(1, 1), "1 device");
    assert_eq!(canvas_summary(4, 4), "4 devices", "one output each");
    assert_eq!(canvas_summary(1, 6), "1 device, 6 outputs");
    assert_eq!(canvas_summary(25, 48), "25 devices, 48 outputs");
}

#[test]
fn a_pile_lists_each_output_under_its_device() {
    assert_eq!(pile_label(Some("Case hub"), "Fan 2"), "Case hub · Fan 2");
    assert_eq!(pile_label(Some("Desk strip"), "Desk strip"), "Desk strip");
    assert_eq!(pile_label(None, "Fan 2"), "Fan 2");
}
