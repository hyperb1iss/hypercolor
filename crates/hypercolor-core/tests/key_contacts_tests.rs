//! Host key presses restated as touches on lit keyboards.
//!
//! Every test drives the real host fold and reads the keyboard's device
//! input publication, the same one a driver-fed touch surface publishes
//! through, so what is asserted here is what the router and effects see.

use std::sync::Arc;
use std::time::Instant;

use hypercolor_core::input::routing::{
    ConsumerIncarnation, InteractionRouteCatalog, InteractionRouteRequest, InteractionRouter,
    RoutedInteraction,
};
use hypercolor_core::input::{
    BrowserInputHandle, DeviceInputChildSlot, DeviceInputHandle, HostInputFold,
    HostInputPublishOutcome, HostInputSink, InputData, InputManager, KeyContacts, KeySurface,
    TouchContact,
};
use hypercolor_core::spatial::{DeviceSurfaceMap, LayerFrame, LayerPlacement, SpatialEngine};
use hypercolor_types::config::InteractionRoutePolicy;
use hypercolor_types::device::{DeviceId, KeyMatrix};
use hypercolor_types::event::{InputButtonState, InputEvent, TimedInputEvent, TouchPhase};
use hypercolor_types::host_input::{
    HostInputBatch, HostInputCapabilities, HostInputDevice, HostInputEvent, HostInputGapReason,
    HostKeyIdentity, HostKeySignal, HostRepeatEvidence, HostUsbId,
};
use hypercolor_types::key_layout::{KEY_CELLS, KeyGrid, key_cell};
use hypercolor_types::layer::{LayerScope, LayerTransform};
use hypercolor_types::scene::{Zone, ZoneId, ZoneRole};
use hypercolor_types::spatial::{
    Corner, EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
};

const HUNTSMAN: HostUsbId = HostUsbId {
    vendor_id: 0x1532,
    product_id: 0x026c,
};
const K70: HostUsbId = HostUsbId {
    vendor_id: 0x1b1c,
    product_id: 0x1bff,
};
const ONE: f32 = 65_536.0;

/// A full-size board whose matrix keeps one column before its first key.
fn full_size(usb_id: HostUsbId) -> KeySurface {
    surface(Some(usb_id), 6, 22, 1)
}

fn surface(usb_id: Option<HostUsbId>, rows: u32, columns: u32, leading_columns: u8) -> KeySurface {
    KeySurface {
        device_id: DeviceId::new(),
        label: Arc::from("keyboard"),
        usb_id,
        segment: None,
        grid: KeyGrid::for_matrix(KeyMatrix { leading_columns }, rows, columns)
            .expect("matrix is a key grid"),
    }
}

/// Host capture feeding key contacts, with interaction demanded.
struct Rig {
    device_input: DeviceInputHandle,
    contacts: KeyContacts,
    fold: HostInputFold,
    sink: HostInputSink,
}

impl Rig {
    fn new(surfaces: Vec<KeySurface>) -> Self {
        let device_input = DeviceInputHandle::new();
        device_input.set_demanded(true);
        let contacts = KeyContacts::new(device_input.clone());
        contacts.set_surfaces(surfaces);
        let mut fold = HostInputFold::new(64);
        fold.set_key_observer(Some(contacts.observer()));
        let sink = fold.begin_session(
            "linux:evdev",
            HostInputCapabilities {
                keyboard: true,
                pointer: false,
            },
        );
        Self {
            device_input,
            contacts,
            fold,
            sink,
        }
    }

    fn publish(&self, events: &[HostInputEvent], at_ms: u64) {
        assert_eq!(
            self.sink.publish(HostInputBatch {
                events,
                pointer: None,
                at_ms,
                device_catalog_generation: 1,
            }),
            HostInputPublishOutcome::Published
        );
    }

    fn slot(&self, surface: &KeySurface) -> DeviceInputChildSlot {
        self.device_input
            .registry()
            .snapshot()
            .child(surface.device_id)
            .expect("keyboard has an input publication")
            .clone()
    }

    fn touches(&self, surface: &KeySurface) -> Vec<TouchContact> {
        let sample = self
            .slot(surface)
            .latest()
            .expect("publication holds a snapshot");
        let InputData::Interaction(interaction) = sample.as_ref() else {
            panic!("keyboard publication carries interaction data");
        };
        interaction.device.touches.clone()
    }

    fn events(&self, surface: &KeySurface) -> Vec<TimedInputEvent> {
        let mut events = Vec::new();
        self.slot(surface).read_events_since(0, &mut events);
        events
    }

    fn touch_edges(&self, surface: &KeySurface) -> Vec<(u32, TouchPhase)> {
        self.events(surface)
            .iter()
            .filter_map(|timed| match &timed.event {
                InputEvent::Touch { contact, phase, .. } => Some((*contact, *phase)),
                _ => None,
            })
            .collect()
    }
}

fn host_keyboard(source_id: &str, usb_id: Option<HostUsbId>) -> Arc<HostInputDevice> {
    Arc::new(HostInputDevice {
        source_id: Arc::from(source_id),
        label: Arc::from(source_id),
        capabilities: HostInputCapabilities {
            keyboard: true,
            pointer: false,
        },
        session_generation: 1,
        device_generation: 1,
        usb_id,
    })
}

fn key(
    device: Option<&Arc<HostInputDevice>>,
    name: &str,
    pressed: bool,
    repeat: HostRepeatEvidence,
) -> HostInputEvent {
    HostInputEvent::Key {
        device: device.cloned(),
        identity: HostKeyIdentity {
            key: Arc::from(name),
            physical_code: Arc::from(format!("evdev:{name}")),
        },
        signal: HostKeySignal::Edge { pressed, repeat },
    }
}

fn down(device: Option<&Arc<HostInputDevice>>, name: &str) -> HostInputEvent {
    key(device, name, true, HostRepeatEvidence::NotRepeat)
}

fn up(device: Option<&Arc<HostInputDevice>>, name: &str) -> HostInputEvent {
    key(device, name, false, HostRepeatEvidence::NotRepeat)
}

fn repeat(device: Option<&Arc<HostInputDevice>>, name: &str) -> HostInputEvent {
    key(device, name, true, HostRepeatEvidence::Repeat)
}

fn contact(name: &str) -> u32 {
    let (index, _) = key_cell(name).expect("key is in the layout table");
    u32::try_from(index).expect("layout table is small")
}

fn q16(value: f32) -> i64 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "unit values scaled to Q16.16 fit in i64"
    )]
    {
        (f64::from(value) * f64::from(ONE)).round() as i64
    }
}

#[test]
fn a_key_press_is_a_touch_at_the_keys_place_on_its_own_keyboard() {
    let board = full_size(HUNTSMAN);
    let mut rig = Rig::new(vec![board.clone()]);
    let host = host_keyboard("linux:evdev:s1:d1:/dev/input/event5", Some(HUNTSMAN));

    rig.publish(&[down(Some(&host), "a")], 1_000);

    // Column 1 of the key grid, one column in, on the fourth of six rows.
    let x = 2.0 / 21.0;
    let y = 3.0 / 5.0;
    assert_eq!(
        rig.touches(&board),
        vec![TouchContact {
            device_id: board.device_id,
            contact: contact("a"),
            x,
            y,
            pressure: 1.0,
            segment: None,
        }]
    );
    let events = rig.events(&board);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].event,
        InputEvent::Touch {
            source_id: format!("device:{}", board.device_id),
            device_id: board.device_id,
            contact: contact("a"),
            phase: TouchPhase::Began,
            x_q16_16: q16(x),
            y_q16_16: q16(y),
            pressure_q16_16: q16(1.0),
            segment: None,
        }
    );
    assert_eq!(events[0].at_ms, 1_000);
    assert_eq!(events[0].physical_code.as_deref(), Some("evdev:a"));

    // The key event itself is delivered exactly as before.
    let keyboard = rig.fold.sample_and_drain();
    assert_eq!(keyboard.interaction.keyboard.pressed_keys, vec!["a"]);
    assert_eq!(keyboard.events.len(), 1);
    assert_eq!(
        keyboard.events[0].event,
        InputEvent::Key {
            source_id: host.source_id.to_string(),
            key: "a".into(),
            state: InputButtonState::Pressed,
        }
    );
    assert_eq!(keyboard.events[0].physical_code.as_deref(), Some("evdev:a"));
}

#[test]
fn releasing_the_key_ends_its_touch() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    let host = host_keyboard("host", Some(HUNTSMAN));

    rig.publish(&[down(Some(&host), "Enter")], 10);
    rig.publish(&[up(Some(&host), "Enter")], 25);

    assert!(rig.touches(&board).is_empty());
    assert_eq!(
        rig.touch_edges(&board),
        vec![
            (contact("Enter"), TouchPhase::Began),
            (contact("Enter"), TouchPhase::Ended),
        ]
    );
    let ended = &rig.events(&board)[1];
    assert_eq!(ended.at_ms, 25);
    assert_eq!(ended.physical_code.as_deref(), Some("evdev:Enter"));
}

#[test]
fn automatic_repeat_keeps_the_one_touch() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    let host = host_keyboard("host", Some(HUNTSMAN));

    rig.publish(&[down(Some(&host), "j")], 10);
    rig.publish(&[repeat(Some(&host), "j"), repeat(Some(&host), "j")], 300);
    rig.publish(&[repeat(Some(&host), "j")], 330);

    assert_eq!(
        rig.touch_edges(&board),
        vec![(contact("j"), TouchPhase::Began)]
    );
    assert_eq!(rig.touches(&board).len(), 1);

    rig.publish(&[up(Some(&host), "j")], 400);
    assert_eq!(
        rig.touch_edges(&board),
        vec![
            (contact("j"), TouchPhase::Began),
            (contact("j"), TouchPhase::Ended),
        ]
    );
}

#[test]
fn a_key_already_down_when_capture_begins_never_becomes_a_touch() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    let host = host_keyboard("host", Some(HUNTSMAN));

    rig.publish(&[repeat(Some(&host), "w")], 10);
    rig.publish(&[up(Some(&host), "w")], 20);

    assert!(rig.touch_edges(&board).is_empty());
}

#[test]
fn an_attributed_key_touches_only_the_keyboard_it_is_on() {
    let huntsman = full_size(HUNTSMAN);
    let k70 = surface(Some(K70), 6, 21, 0);
    let rig = Rig::new(vec![huntsman.clone(), k70.clone()]);
    let host = host_keyboard("host:k70", Some(K70));

    rig.publish(&[down(Some(&host), "q")], 10);

    assert!(rig.touches(&huntsman).is_empty());
    assert!(rig.touch_edges(&huntsman).is_empty());
    let touches = rig.touches(&k70);
    assert_eq!(touches.len(), 1);
    assert_eq!(touches[0].contact, contact("q"));
    // No leading column on this board: the same key sits one column left.
    assert!((touches[0].x - 1.0 / 20.0).abs() < 1e-6);
}

#[test]
fn a_key_from_an_unknown_source_touches_every_keyboard() {
    let huntsman = full_size(HUNTSMAN);
    let k70 = surface(Some(K70), 6, 21, 0);
    let rig = Rig::new(vec![huntsman.clone(), k70.clone()]);
    let laptop = host_keyboard("host:laptop", None);
    let other_usb = host_keyboard(
        "host:other",
        Some(HostUsbId {
            vendor_id: 0x046d,
            product_id: 0xc33f,
        }),
    );

    // A keyboard on no USB bus, one Hypercolor does not light, and a
    // backend that names no device at all.
    rig.publish(&[down(Some(&laptop), "a")], 10);
    rig.publish(&[down(Some(&other_usb), "s")], 20);
    rig.publish(&[down(None, "d")], 30);

    let expected = vec![
        (contact("a"), TouchPhase::Began),
        (contact("s"), TouchPhase::Began),
        (contact("d"), TouchPhase::Began),
    ];
    assert_eq!(rig.touch_edges(&huntsman), expected);
    assert_eq!(rig.touch_edges(&k70), expected);

    rig.publish(&[up(Some(&laptop), "a")], 40);
    assert_eq!(rig.touches(&huntsman).len(), 2);
    assert_eq!(rig.touches(&k70).len(), 2);
}

#[test]
fn a_key_a_narrow_board_lacks_is_no_touch_on_it() {
    let full = full_size(HUNTSMAN);
    let tenkeyless = surface(None, 6, 17, 0);
    let sixty = surface(None, 5, 15, 1);
    let rig = Rig::new(vec![full.clone(), tenkeyless.clone(), sixty.clone()]);

    rig.publish(
        &[down(None, "Numpad7"), down(None, "F5"), down(None, "g")],
        10,
    );

    assert_eq!(
        rig.touch_edges(&full),
        vec![
            (contact("Numpad7"), TouchPhase::Began),
            (contact("F5"), TouchPhase::Began),
            (contact("g"), TouchPhase::Began),
        ]
    );
    assert_eq!(
        rig.touch_edges(&tenkeyless),
        vec![
            (contact("F5"), TouchPhase::Began),
            (contact("g"), TouchPhase::Began),
        ]
    );
    assert_eq!(
        rig.touch_edges(&sixty),
        vec![(contact("g"), TouchPhase::Began)]
    );

    // Releasing a key the board never held ends nothing on it.
    rig.publish(&[up(None, "Numpad7")], 20);
    assert_eq!(rig.touch_edges(&tenkeyless).len(), 2);
    assert_eq!(rig.touch_edges(&sixty).len(), 1);
}

#[test]
fn keys_off_the_layout_table_are_no_touch() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);

    rig.publish(
        &[down(None, "AudioVolumeUp"), down(None, "KEY_VENDOR_MACRO")],
        10,
    );

    assert!(rig.touch_edges(&board).is_empty());
}

#[test]
fn a_capture_gap_and_the_end_of_capture_end_every_touch() {
    let board = full_size(HUNTSMAN);
    let mut rig = Rig::new(vec![board.clone()]);
    let host = host_keyboard("host", Some(HUNTSMAN));

    rig.publish(&[down(Some(&host), "a"), down(Some(&host), "s")], 10);
    rig.publish(
        &[HostInputEvent::StateGap {
            device: Some(Arc::clone(&host)),
            reason: HostInputGapReason::SynchronizationLost,
        }],
        20,
    );
    assert!(rig.touches(&board).is_empty());

    rig.publish(&[down(Some(&host), "d")], 30);
    assert_eq!(rig.touches(&board).len(), 1);
    rig.fold.end_session();
    assert!(rig.touches(&board).is_empty());
    let ended = rig
        .touch_edges(&board)
        .iter()
        .filter(|(_, phase)| *phase == TouchPhase::Ended)
        .count();
    assert_eq!(ended, 3);
}

#[test]
fn key_touches_stay_silent_until_something_demands_interaction() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    rig.device_input.set_demanded(false);

    rig.publish(&[down(None, "a")], 10);

    assert!(rig.touches(&board).is_empty());
    assert!(rig.touch_edges(&board).is_empty());
}

#[test]
fn a_keyboard_that_leaves_loses_its_publication_and_the_rest_keep_theirs() {
    let huntsman = full_size(HUNTSMAN);
    let k70 = surface(Some(K70), 6, 21, 0);
    let rig = Rig::new(vec![huntsman.clone(), k70.clone()]);
    let kept = rig.slot(&huntsman).publication_id();
    rig.publish(&[down(None, "a")], 10);

    rig.contacts.set_surfaces(vec![huntsman.clone()]);

    let registry = rig.device_input.registry().snapshot();
    assert!(registry.child(k70.device_id).is_none());
    assert_eq!(rig.slot(&huntsman).publication_id(), kept);
    assert_eq!(rig.touches(&huntsman).len(), 1);

    // The release still ends the touch on the keyboard that stayed.
    rig.publish(&[up(None, "a")], 20);
    assert!(rig.touches(&huntsman).is_empty());
}

#[test]
fn a_key_two_keyboards_hold_is_one_touch_until_both_let_go() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    // Neither is lit, so both land on the one board that is.
    let first = host_keyboard("host:first", None);
    let second = host_keyboard("host:second", None);

    rig.publish(&[down(Some(&first), "a")], 10);
    rig.publish(&[down(Some(&second), "a")], 20);
    rig.publish(&[up(Some(&first), "a")], 30);

    assert_eq!(
        rig.touch_edges(&board),
        vec![(contact("a"), TouchPhase::Began)]
    );
    assert_eq!(rig.touches(&board).len(), 1);

    rig.publish(&[up(Some(&second), "a")], 40);
    assert!(rig.touches(&board).is_empty());
    assert_eq!(
        rig.touch_edges(&board),
        vec![
            (contact("a"), TouchPhase::Began),
            (contact("a"), TouchPhase::Ended),
        ]
    );
    assert_eq!(rig.events(&board)[1].at_ms, 40);
}

#[test]
fn a_key_held_across_a_rename_has_no_claim_on_the_renamed_keyboard() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    let first = host_keyboard("host:first", None);
    let second = host_keyboard("host:second", None);
    rig.publish(&[down(Some(&first), "a")], 10);

    let renamed = KeySurface {
        label: Arc::from("desk keyboard"),
        ..board.clone()
    };
    rig.contacts.set_surfaces(vec![renamed.clone()]);
    assert!(rig.touches(&renamed).is_empty());

    // The first keyboard still holds the key, but its touch went with the
    // publication it landed on.
    rig.publish(&[down(Some(&second), "a")], 20);
    assert_eq!(rig.touches(&renamed).len(), 1);
    rig.publish(&[up(Some(&second), "a")], 30);
    assert!(rig.touches(&renamed).is_empty());

    rig.publish(&[up(Some(&first), "a")], 40);
    assert_eq!(
        rig.touch_edges(&renamed),
        vec![
            (contact("a"), TouchPhase::Began),
            (contact("a"), TouchPhase::Ended),
        ]
    );
}

/// A live configuration change starts the new capture before the old one
/// has stopped, and both number their devices alike.
#[test]
fn a_capture_that_ends_lets_go_of_its_own_keys_only() {
    let board = full_size(HUNTSMAN);
    let mut rig = Rig::new(vec![board.clone()]);
    let host = host_keyboard("linux:evdev:s1:d1:/dev/input/event5", Some(HUNTSMAN));
    let mut replacement = HostInputFold::new(64);
    replacement.set_key_observer(Some(rig.contacts.observer()));
    let replacement_sink = replacement.begin_session(
        "linux:evdev",
        HostInputCapabilities {
            keyboard: true,
            pointer: false,
        },
    );
    let publish_replacement = |events: &[HostInputEvent], at_ms| {
        assert_eq!(
            replacement_sink.publish(HostInputBatch {
                events,
                pointer: None,
                at_ms,
                device_catalog_generation: 1,
            }),
            HostInputPublishOutcome::Published
        );
    };

    // Only the old capture saw `s` go down; both saw `a`, and only the
    // replacement saw `d`.
    rig.publish(&[down(Some(&host), "s"), down(Some(&host), "a")], 10);
    publish_replacement(&[down(Some(&host), "a"), down(Some(&host), "d")], 20);
    rig.fold.end_session();

    let held: Vec<_> = rig
        .touches(&board)
        .iter()
        .map(|touch| touch.contact)
        .collect();
    let mut expected = vec![contact("a"), contact("d")];
    expected.sort_unstable();
    assert_eq!(held, expected);

    publish_replacement(&[up(Some(&host), "a"), up(Some(&host), "d")], 30);
    assert!(rig.touches(&board).is_empty());
    assert_eq!(
        rig.touch_edges(&board)
            .iter()
            .filter(|(_, phase)| *phase == TouchPhase::Began)
            .count(),
        3,
        "the key both captures saw is one touch"
    );
}

#[test]
fn a_host_routed_consumer_receives_the_key_touch_like_any_device_touch() {
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    let manager = InputManager::new();
    let browser = BrowserInputHandle::new();
    let mut catalog = InteractionRouteCatalog::default();
    let mut router = InteractionRouter::default();
    let mut routed = RoutedInteraction::new(ConsumerIncarnation::new(1));
    let mut now_ms = 0;
    let mut route = |routed: &mut RoutedInteraction| {
        catalog.refresh(
            &manager.input_graph_handle().snapshot(),
            &browser.registry().snapshot(),
            &rig.device_input.registry().snapshot(),
            Instant::now(),
        );
        now_ms += 16;
        catalog.resolve_into(
            &mut router,
            ConsumerIncarnation::new(1),
            InteractionRouteRequest {
                policy: InteractionRoutePolicy::Host,
                browser_source: None,
            },
            0,
            now_ms,
            routed,
        );
    };
    route(&mut routed);

    rig.publish(&[down(None, "Space")], 100);
    route(&mut routed);

    let touches = &routed.interaction.device.touches;
    assert_eq!(touches.len(), 1);
    assert_eq!(touches[0].device_id, board.device_id);
    assert_eq!(touches[0].contact, contact("Space"));
    let began: Vec<_> = routed
        .interaction
        .batch
        .events
        .iter()
        .filter(|timed| {
            matches!(
                timed.event,
                InputEvent::Touch {
                    phase: TouchPhase::Began,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(began.len(), 1);
    assert_eq!(began[0].physical_code.as_deref(), Some("evdev:Space"));

    rig.publish(&[up(None, "Space")], 140);
    route(&mut routed);
    assert!(routed.interaction.device.touches.is_empty());
}

fn keyboard_output(id: &str, columns: u32) -> Output {
    Output {
        id: id.into(),
        name: id.into(),
        device_id: format!("usb:{id}"),
        zone_name: None,
        position: NormalizedPosition::new(0.42, 0.61),
        size: NormalizedPosition::new(0.5, 0.18),
        rotation: 0.3,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Matrix {
            width: columns,
            height: 6,
            serpentine: false,
            start_corner: Corner::TopLeft,
        },
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        display_order: 0,
        attachment: None,
        brightness: None,
    }
}

fn zone(layout: SpatialLayout) -> Zone {
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: "Zone".into(),
        description: None,
        layers: Vec::new(),
        layout,
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Custom,
        controls_version: 0,
        layers_version: 0,
    }
}

#[test]
fn every_key_touch_lands_on_its_led_and_inside_a_layer_scoped_to_the_keyboard() {
    const ZONE: (u32, u32) = (640, 480);
    let board = full_size(HUNTSMAN);
    let rig = Rig::new(vec![board.clone()]);
    let layout = SpatialLayout {
        id: "desk".into(),
        name: "Desk".into(),
        description: None,
        canvas_width: ZONE.0,
        canvas_height: ZONE.1,
        zones: vec![keyboard_output("keyboard", 22)],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    };
    let engine = SpatialEngine::new(layout.clone());
    let sampled = engine.sampling_plan()[0].sample_positions.clone();
    let surfaces = DeviceSurfaceMap::from_layout(&layout, |_| Some(board.device_id));
    let scope = LayerScope {
        outputs: vec!["keyboard".to_owned()],
    };
    let frame = LayerFrame::of_scope(&zone(layout), &scope).expect("keyboard frames the layer");
    let source = frame.render_extent(ZONE).expect("frame has an extent");
    let placement = LayerPlacement::new(&frame, LayerTransform::default(), source, ZONE)
        .expect("layer has a placement");
    let layer = surfaces.for_layer(placement, ZONE, Some(Arc::new(scope)));

    for cell in KEY_CELLS {
        rig.publish(&[down(None, cell.name)], 10);
    }
    let touches = rig.touches(&board);
    assert_eq!(touches.len(), KEY_CELLS.len());

    for touch in touches {
        let cell = &KEY_CELLS[usize::try_from(touch.contact).expect("small index")];
        // Row-major LED order, one dark column before the first key.
        let led = usize::from(cell.row) * 22 + usize::from(cell.column) + 1;
        let canvas = surfaces
            .segment_canvas_position(board.device_id, touch.segment.as_deref(), touch.x, touch.y)
            .expect("keyboard is placed");
        assert!(
            (canvas.x - sampled[led].x).abs() < 1e-5 && (canvas.y - sampled[led].y).abs() < 1e-5,
            "{}: touch at {canvas:?}, its LED samples {:?}",
            cell.name,
            sampled[led]
        );

        let point = layer
            .segment_source_position(board.device_id, touch.segment.as_deref(), touch.x, touch.y)
            .unwrap_or_else(|| panic!("{} lands outside the layer's frame", cell.name));
        assert!(
            (0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y),
            "{}: {point:?}",
            cell.name
        );
    }
}
