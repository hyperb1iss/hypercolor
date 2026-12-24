use super::*;
use crate::render_thread::sparkleflinger::layer_draws_for_test;
use hypercolor_types::layer::SceneLayerId;

fn static_surface(frame: &ProducerFrame) -> &PublishedSurface {
    match frame {
        ProducerFrame::Surface(surface) => surface,
        ProducerFrame::Canvas(_) => panic!("static layer frame should be surface-backed"),
        ProducerFrame::ScreenPublication(_) => {
            panic!("static layer frame should be surface-backed")
        }
        #[cfg(feature = "servo-gpu-import")]
        ProducerFrame::Gpu(_) => panic!("static layer frame should not use imported GPU storage"),
        #[cfg(feature = "wgpu")]
        ProducerFrame::GpuTexture(_) => {
            panic!("static layer frame should not use compositor GPU storage")
        }
    }
}

#[test]
fn static_layer_surfaces_reuse_final_srgba_storage() {
    let mut cache = StaticLayerSurfaceCache::default();
    let rgba = [0.25, 0.5, 0.75, 0.4];

    let first =
        color_fill_frame(&mut cache, 3, 2, rgba).expect("static layer surface should allocate");
    let second =
        color_fill_frame(&mut cache, 3, 2, rgba).expect("static layer surface should allocate");
    let expected = LinearRgba::new(rgba[0], rgba[1], rgba[2], rgba[3]).to_encoded();

    assert_eq!(
        static_surface(&first).storage_identity(),
        static_surface(&second).storage_identity()
    );
    assert_eq!(static_surface(&first).generation(), 1);
    assert_eq!(static_surface(&first).width(), 3);
    assert_eq!(static_surface(&first).height(), 2);
    assert!(
        static_surface(&first)
            .rgba_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [expected.r, expected.g, expected.b, expected.a])
    );
    assert_eq!(cache.entry_count(), 1);
}

#[test]
fn transparent_static_layer_surface_preserves_zero_alpha() {
    let mut cache = StaticLayerSurfaceCache::default();

    let frame = transparent_black_frame(&mut cache, 2, 2)
        .expect("transparent layer surface should allocate");

    assert!(
        static_surface(&frame)
            .rgba_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 0, 0])
    );
}

#[test]
fn static_layer_allocation_failure_does_not_poison_cache() {
    let mut cache = StaticLayerSurfaceCache::default();

    let error = color_fill_frame(&mut cache, u32::MAX, u32::MAX, [1.0, 0.0, 0.0, 1.0])
        .expect_err("overflowed static layer surface should be rejected");

    assert!(error.to_string().contains("overflow"));
    assert_eq!(cache.entry_count(), 0);
}

#[test]
fn static_layer_surface_cache_stays_bounded() {
    let mut cache = StaticLayerSurfaceCache::default();
    let first = color_fill_frame(&mut cache, 1, 1, [1.0, 0.0, 0.0, 1.0])
        .expect("static layer surface should allocate");
    let first_identity = static_surface(&first).storage_identity();

    for width in 2..=33 {
        color_fill_frame(&mut cache, width, 1, [1.0, 0.0, 0.0, 1.0])
            .expect("static layer surface should allocate");
    }

    assert_eq!(cache.entry_count(), 32);
    let recreated = color_fill_frame(&mut cache, 1, 1, [1.0, 0.0, 0.0, 1.0])
        .expect("static layer surface should allocate");
    assert_ne!(
        static_surface(&recreated).storage_identity(),
        first_identity
    );
    assert_eq!(cache.entry_count(), 32);
}

#[test]
fn empty_layer_stack_does_not_forge_a_layer_identity() {
    let mut zone = sample_zone(4, 4);
    zone.layers.clear();

    assert!(passthrough_effect_layer(&zone).is_none());
}

#[test]
fn single_effect_layer_can_passthrough_layer_compositor() {
    let mut zone = sample_zone(4, 4);
    let effect_id = zone
        .effect_ids()
        .next()
        .expect("sample zone should have an effect");
    let layer_id = SceneLayerId::new();
    zone.layers = vec![SceneLayer::from_effect(
        layer_id,
        effect_id,
        HashMap::new(),
        HashMap::new(),
        None,
    )];

    let layer = passthrough_effect_layer(&zone)
        .expect("neutral materialized effect layer should bypass layer composition");

    assert_eq!(layer.id, layer_id);
}

#[test]
fn stacked_layers_use_layer_compositor() {
    let mut zone = sample_zone(4, 4);
    let effect_id = zone
        .effect_ids()
        .next()
        .expect("sample zone should have an effect");
    let effect_layer = SceneLayer::from_effect(
        SceneLayerId::new(),
        effect_id,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    let overlay = SceneLayer {
        id: hypercolor_types::layer::SceneLayerId::new(),
        name: None,
        source: LayerSource::ColorFill {
            rgba: [1.0, 0.0, 0.0, 1.0],
        },
        blend: BlendMode::Alpha,
        opacity: 1.0,
        transform: LayerTransform::default(),
        adjust: LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: None,
    };
    zone.layers = vec![effect_layer, overlay];

    assert!(passthrough_effect_layer(&zone).is_none());
}

#[test]
fn adjusted_effect_layer_uses_layer_compositor() {
    let mut zone = sample_zone(4, 4);
    let effect_id = zone
        .effect_ids()
        .next()
        .expect("sample zone should have an effect");
    let mut layer = SceneLayer::from_effect(
        SceneLayerId::new(),
        effect_id,
        HashMap::new(),
        HashMap::new(),
        None,
    );
    layer.opacity = 0.5;
    zone.layers = vec![layer];

    assert!(passthrough_effect_layer(&zone).is_none());
}

#[test]
fn unavailable_effect_does_not_hide_available_layers_or_change_authored_state() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let registry = builtin_registry();
    let mut zone = sample_zone(4, 4);
    let missing_layer = zone.layers[0].clone();
    let solid = effect_layer(
        builtin_effect_id(&registry, "solid_color"),
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
        )]),
    );
    zone.layers = vec![solid, missing_layer.clone()];
    zone.layers[1].blend = BlendMode::Replace;
    let authored = zone.clone();
    let result = render_scene_for_test(
        &mut runtime,
        std::slice::from_ref(&zone),
        1,
        0,
        &HashMap::new(),
        &registry,
        &mut Vec::new(),
    )
    .expect("available layers render");
    assert_eq!(
        canvas_from_scene_frame(&result.scene_frame).get_pixel(0, 0),
        Rgba::new(255, 0, 0, 255)
    );
    assert_eq!(zone, authored);
    let events = runtime.drain_layer_runtime_events();
    assert!(events.iter().any(|event| matches!(event,
        HypercolorEvent::LayerHealthChanged { layer_id, health: LayerHealth::Failed { reason }, .. }
        if *layer_id == missing_layer.id && reason == "Effect is not installed")));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, HypercolorEvent::EffectError { .. }))
    );
}

#[test]
fn unavailable_effect_clears_stale_frames_and_recovers_without_scene_edits() {
    for opacity in [1.0, 0.5] {
        let mut runtime = ZoneRuntime::new(4, 4);
        let mut registry = builtin_registry();
        let effect_id = builtin_effect_id(&registry, "solid_color");
        let mut zone = sample_zone(4, 4);
        set_effect_zone(
            &mut zone,
            effect_id,
            HashMap::from([(
                "color".into(),
                ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
            )]),
        );
        zone.layers[0].opacity = opacity;
        let authored = zone.clone();
        let initial = render_scene_for_test(
            &mut runtime,
            std::slice::from_ref(&zone),
            1,
            0,
            &HashMap::new(),
            &registry,
            &mut Vec::new(),
        )
        .expect("initial effect renders");
        assert!(
            canvas_from_scene_frame(&initial.scene_frame)
                .get_pixel(0, 0)
                .a
                > 0
        );
        runtime.drain_layer_runtime_events();
        let entry = registry.remove(&effect_id).expect("registered effect");
        let missing = render_scene_for_test(
            &mut runtime,
            std::slice::from_ref(&zone),
            1,
            16,
            &HashMap::new(),
            &registry,
            &mut Vec::new(),
        )
        .expect("missing effect stays inactive");
        assert_eq!(
            canvas_from_scene_frame(&missing.scene_frame).get_pixel(0, 0),
            Rgba::TRANSPARENT
        );
        assert!(
            runtime
                .drain_layer_runtime_events()
                .iter()
                .any(|event| matches!(
                    event,
                    HypercolorEvent::LayerHealthChanged {
                        health: LayerHealth::Failed { .. },
                        ..
                    }
                ))
        );
        registry.register(entry);
        let recovered = render_scene_for_test(
            &mut runtime,
            std::slice::from_ref(&zone),
            1,
            32,
            &HashMap::new(),
            &registry,
            &mut Vec::new(),
        )
        .expect("registry installation recovers effect");
        assert!(
            canvas_from_scene_frame(&recovered.scene_frame)
                .get_pixel(0, 0)
                .a
                > 0
        );
        assert!(
            runtime
                .drain_layer_runtime_events()
                .iter()
                .any(|event| matches!(
                    event,
                    HypercolorEvent::LayerHealthChanged {
                        health: LayerHealth::Active,
                        ..
                    }
                ))
        );
        assert_eq!(zone, authored);
    }
}

/// An HTML effect whose page is not on disk, so its load fails before it
/// reaches Servo.
#[cfg(feature = "servo")]
pub(super) fn register_missing_page(registry: &mut EffectRegistry) -> EffectId {
    let path = std::path::PathBuf::from("/hypercolor-test/no-such-page.html");
    let mut entry = builtin_entry(registry, "solid_color");
    entry.metadata.id = EffectId::from(Uuid::now_v7());
    entry.metadata.name = "Missing Page".into();
    entry.metadata.source = hypercolor_types::effect::EffectSource::Html { path: path.clone() };
    entry.source_path = path;
    let effect_id = entry.metadata.id;
    registry.register(entry);
    effect_id
}

/// A page that cannot load fails its layer with the reason and reports the
/// effect error once, however long it stays on. The layers beneath it keep
/// rendering, and a hot swap to a page that works makes the layer active.
#[cfg(feature = "servo")]
#[test]
fn a_page_that_cannot_load_fails_its_layer_once_and_recovers_on_a_hot_swap() {
    // An effect alone at full opacity skips the layer compositor.
    for (opacity, over_solid) in [(1.0, false), (0.5, false), (1.0, true)] {
        let case = format!("opacity {opacity}, over another layer: {over_solid}");
        let mut runtime = ZoneRuntime::new(4, 4);
        let mut registry = builtin_registry();
        let page_id = register_missing_page(&mut registry);
        let red = HashMap::from([(
            "color".into(),
            ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
        )]);
        let mut page = effect_layer(page_id, HashMap::new());
        page.opacity = opacity;
        let page_layer = page.id;
        let mut zone = sample_zone(4, 4);
        zone.layers = vec![page];
        if over_solid {
            let solid = effect_layer(builtin_effect_id(&registry, "solid_color"), red);
            zone.layers.insert(0, solid);
        }
        let mut elapsed_ms = 0;
        let mut render = |runtime: &mut ZoneRuntime, registry: &EffectRegistry| {
            elapsed_ms += 16;
            let result = render_scene_for_test(
                runtime,
                std::slice::from_ref(&zone),
                1,
                elapsed_ms,
                &HashMap::new(),
                registry,
                &mut Vec::new(),
            )
            .unwrap_or_else(|error| panic!("{case}: a failed page failed the scene: {error:#}"));
            // The layer's health, and the effect errors published with it.
            let mut health = Vec::new();
            let mut errors = Vec::new();
            for event in runtime.drain_layer_runtime_events() {
                match event {
                    HypercolorEvent::LayerHealthChanged {
                        layer_id,
                        health: reported,
                        ..
                    } if layer_id == page_layer => health.push(reported),
                    HypercolorEvent::EffectError {
                        effect_id, error, ..
                    } => errors.push((effect_id, error)),
                    _ => {}
                }
            }
            (result, health, errors)
        };

        // The load runs on a thread of its own, so the first frames can find
        // it still going. That is loading, not a failure.
        let mut settled = None;
        for _ in 0..500 {
            let (result, health, errors) = render(&mut runtime, &registry);
            if matches!(health.as_slice(), [] | [LayerHealth::Loading]) {
                assert_eq!(errors, [], "{case}: a loading page reported an error");
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            settled = Some((result, health, errors));
            break;
        }
        let (result, health, errors) = settled.expect("the load should settle");
        assert!(
            matches!(
                health.as_slice(),
                [LayerHealth::Failed { reason }] if reason.contains("no-such-page.html")
            ),
            "{case}: the layer should fail and name the page, found {health:?}"
        );
        assert!(
            matches!(
                errors.as_slice(),
                [(effect_id, error)]
                    if *effect_id == page_id.to_string() && error.contains("no-such-page.html")
            ),
            "{case}: the effect error should publish once, found {errors:?}"
        );
        if over_solid {
            assert_eq!(
                canvas_from_scene_frame(&result.scene_frame).get_pixel(0, 0),
                Rgba::new(255, 0, 0, 255),
                "{case}: the failed page should not cover the layer beneath it"
            );
        }

        for _ in 0..5 {
            let (_, health, errors) = render(&mut runtime, &registry);
            assert_eq!(health, [], "{case}: the failure reported again");
            assert_eq!(errors, [], "{case}: the effect error published again");
        }

        let mut working = builtin_entry(&registry, "solid_color");
        working.metadata.id = page_id;
        registry.register(working);
        let (_, health, errors) = render(&mut runtime, &registry);
        assert_eq!(health, [LayerHealth::Active], "{case}: after the hot swap");
        assert_eq!(errors, [], "{case}: after the hot swap");
    }
}

#[test]
fn unavailable_effect_on_direct_display_stays_transparent_between_cadence_ticks() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let registry = EffectRegistry::new(Vec::new());
    let zone = sample_display_zone(4, 4);
    let cadence = HashMap::from([(zone.id, 30)]);
    for elapsed in [0, 1, 16, 34] {
        let result = render_scene_for_test(
            &mut runtime,
            std::slice::from_ref(&zone),
            1,
            elapsed,
            &cadence,
            &registry,
            &mut Vec::new(),
        )
        .expect("direct missing effect stays inactive");
        let (_, frame) = result.display_zone_frames.first().expect("direct frame");
        assert!(
            frame
                .surface_for_test()
                .rgba_bytes()
                .iter()
                .all(|byte| *byte == 0)
        );
    }
    assert!(matches!(
        runtime.drain_layer_runtime_events().as_slice(),
        [HypercolorEvent::LayerHealthChanged {
            health: LayerHealth::Failed { reason },
            ..
        }] if reason == "Effect is not installed"
    ));
}

#[test]
fn missing_media_does_not_replace_available_layers() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let registry = builtin_registry();
    let mut zone = sample_zone(4, 4);
    let solid = effect_layer(
        builtin_effect_id(&registry, "solid_color"),
        HashMap::from([(
            "color".into(),
            ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
        )]),
    );
    let mut missing = solid.clone();
    missing.id = SceneLayerId::new();
    missing.source = LayerSource::Media {
        asset_id: AssetId::new(),
        playback: MediaPlayback::default(),
    };
    missing.blend = BlendMode::Replace;
    let missing_id = missing.id;
    zone.layers = vec![solid, missing];
    let authored = zone.clone();
    let result = render_scene_for_test(
        &mut runtime,
        std::slice::from_ref(&zone),
        1,
        0,
        &HashMap::new(),
        &registry,
        &mut Vec::new(),
    )
    .expect("available layer renders beside missing media");
    assert_eq!(
        canvas_from_scene_frame(&result.scene_frame).get_pixel(0, 0),
        Rgba::new(255, 0, 0, 255)
    );
    assert_eq!(zone, authored);
    assert!(
        runtime
            .drain_layer_runtime_events()
            .iter()
            .any(|event| matches!(
                event,
                HypercolorEvent::LayerHealthChanged {
                    layer_id,
                    health: LayerHealth::AssetMissing,
                    ..
                } if *layer_id == missing_id
            ))
    );
    zone.layers.remove(0);
    let result = render_scene_for_test(
        &mut runtime,
        std::slice::from_ref(&zone),
        2,
        16,
        &HashMap::new(),
        &registry,
        &mut Vec::new(),
    )
    .expect("missing media clears the previous available frame");
    assert_eq!(
        canvas_from_scene_frame(&result.scene_frame).get_pixel(0, 0),
        Rgba::TRANSPARENT
    );
}

#[test]
fn missing_media_layer_renders_transparent_black_and_reports_health() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let registry = EffectRegistry::new(Vec::new());
    let mut zone = sample_zone(4, 4);
    zone.layers = vec![SceneLayer {
        id: hypercolor_types::layer::SceneLayerId::new(),
        name: Some("Missing Media".into()),
        source: LayerSource::Media {
            asset_id: AssetId::new(),
            playback: MediaPlayback::default(),
        },
        blend: BlendMode::Replace,
        opacity: 1.0,
        transform: LayerTransform::default(),
        adjust: LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: None,
    }];
    let layer_id = zone.layers[0].id;
    let mut zones = Vec::new();

    let result = render_scene_for_test(
        &mut runtime,
        &[zone.clone()],
        1,
        0,
        &HashMap::new(),
        &registry,
        &mut zones,
    )
    .expect("missing media should not fail scene rendering");
    let canvas = canvas_from_scene_frame(&result.scene_frame);

    assert_eq!(canvas.get_pixel(0, 0), Rgba::TRANSPARENT);
    assert!(matches!(
        runtime.drain_layer_runtime_events().as_slice(),
        [HypercolorEvent::LayerHealthChanged {
            zone_id,
            layer_id: event_layer_id,
            health: LayerHealth::AssetMissing,
            ..
        }] if *zone_id == zone.id && *event_layer_id == layer_id
    ));
}

#[test]
fn screen_region_layer_uses_latest_capture_canvas() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let registry = EffectRegistry::new(Vec::new());
    let mut zone = sample_display_zone(2, 1);
    zone.layers = vec![SceneLayer {
        id: hypercolor_types::layer::SceneLayerId::new(),
        name: Some("Screen".into()),
        source: LayerSource::ScreenRegion {
            viewport: hypercolor_types::viewport::ViewportRect::full(),
        },
        blend: BlendMode::Replace,
        opacity: 1.0,
        transform: LayerTransform::default(),
        adjust: LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: None,
    }];
    let screen = hypercolor_core::input::SyntheticScreenPublisher::surface(
        hypercolor_core::input::screen::PixelExtent::new(2, 1).expect("fixture extent"),
    )
    .publish_rgba(&[255, 0, 0, 255, 0, 255, 0, 255]);
    let mut zones = Vec::new();

    let result = render_scene_for_test_with_screen(
        &mut runtime,
        &[zone.clone()],
        1,
        0,
        &HashMap::from([(zone.id, 60)]),
        &registry,
        &mut zones,
        Some(&screen),
    )
    .expect("screen region display zone should render");
    let (_, frame) = result
        .display_zone_frames
        .first()
        .expect("display zone should publish a direct frame");
    let surface = frame.surface_for_test();

    assert_eq!(surface.get_pixel(0, 0), Rgba::new(255, 0, 0, 255));
    assert_eq!(surface.get_pixel(1, 0), Rgba::new(0, 255, 0, 255));
    assert!(matches!(
        runtime.drain_layer_runtime_events().as_slice(),
        [HypercolorEvent::LayerHealthChanged {
            health: LayerHealth::Active,
            ..
        }]
    ));
}

fn media_layer(name: &str, asset_id: hypercolor_types::asset::AssetId) -> SceneLayer {
    SceneLayer {
        id: hypercolor_types::layer::SceneLayerId::new(),
        name: Some(name.into()),
        source: LayerSource::Media {
            asset_id,
            playback: MediaPlayback::default(),
        },
        blend: BlendMode::Replace,
        opacity: 1.0,
        transform: LayerTransform::default(),
        adjust: LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: None,
    }
}

/// A looping GIF of `width` by `height` that shows `first` for 100 ms, then
/// `second` for 100 ms.
fn two_frame_gif_bytes(width: u16, height: u16, first: [u8; 4], second: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, width, height, &[])
            .expect("test GIF encoder should initialize");
        encoder
            .set_repeat(Repeat::Infinite)
            .expect("test GIF repeat should set");
        for color in [first, second] {
            let mut pixels = color.repeat(usize::from(width) * usize::from(height));
            let mut frame = Frame::from_rgba_speed(width, height, &mut pixels, 10);
            frame.delay = 10;
            encoder
                .write_frame(&frame)
                .expect("test GIF frame should encode");
        }
    }
    bytes
}

/// The pixel at `(x, y)` of a CPU-composed frame.
fn cpu_frame_pixel(frame: &ProducerFrame, x: u32, y: u32) -> Rgba {
    let (canvas, _) = frame
        .clone()
        .into_cpu_render_frame()
        .expect("a CPU composition should hand back CPU pixels");
    canvas.get_pixel(x, y)
}

fn blinking_media_zone(root: &std::path::Path, width: u16, height: u16) -> (ZoneRuntime, Zone) {
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let mut library = AssetLibrary::open(root.join("assets")).expect("asset library should open");
    let upload = library
        .add_bytes(
            &two_frame_gif_bytes(width, height, RED, BLUE),
            AssetUploadOptions::new("blink.gif"),
        )
        .expect("GIF upload should be accepted");
    let asset_library = Arc::new(RwLock::new(library));
    let mut zone = sample_zone(4, 4);
    zone.layers = vec![media_layer("Blink", upload.record.id)];
    (ZoneRuntime::with_asset_library(4, 4, asset_library), zone)
}

#[test]
fn native_size_media_keeps_its_pixels_without_occupying_scene_slots() {
    let tempdir = tempfile::tempdir().expect("test asset directory");
    let (mut runtime, zone) = blinking_media_zone(tempdir.path(), 4, 4);
    let registry = EffectRegistry::new(Vec::new());
    let mut zones = Vec::new();
    let mut render = |runtime: &mut ZoneRuntime, elapsed_ms| {
        render_scene_for_test(
            runtime,
            std::slice::from_ref(&zone),
            1,
            elapsed_ms,
            &HashMap::new(),
            &registry,
            &mut zones,
        )
        .expect("media zone should render")
    };
    render(&mut runtime, 0);
    runtime.settle_media_for_test();
    let mut held = Vec::new();
    for tick in 0..40 {
        let result = render(&mut runtime, 1_000 + tick * 50);
        assert_eq!(result.producer_full_frame_copy.count, 0);
        let ProducerFrame::Surface(surface) = result.scene_frame else {
            panic!("media should publish an immutable surface");
        };
        held.push(surface);
    }
    assert_ne!(held[0].storage_identity(), held[2].storage_identity());
    for (index, surface) in held.iter().enumerate() {
        let picture = index / 2 % 2;
        assert_eq!(
            surface.storage_identity(),
            held[picture * 2].storage_identity()
        );
        assert_eq!(
            surface.get_pixel(1, 1),
            [Rgba::new(255, 0, 0, 255), Rgba::new(0, 0, 255, 255)][picture]
        );
    }
    assert_eq!(runtime.scene_surface_pool_shared_published_slots(), 0);
    assert_eq!(runtime.scene_surface_pool_grown_slots(), 0);
    assert_eq!(runtime.scene_surface_pool_saturation_reallocs(), 0);
}

/// A media layer whose frame has not changed is blended from the drawing
/// the compositor already made of it, and the render that first reaches a
/// new frame draws and shows that frame.
#[test]
fn cpu_compositor_draws_a_media_frame_once_until_it_changes() {
    let tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    // Larger than the zone, so every new picture has to be drawn down to size.
    let (mut runtime, zone) = blinking_media_zone(tempdir.path(), 8, 6);
    let registry = EffectRegistry::new(Vec::new());
    let mut sparkleflinger = SparkleFlinger::cpu();
    let mut zone_colors = Vec::new();
    let mut render = |runtime: &mut ZoneRuntime, scheduled_us: u64| {
        let result = render_scene_for_test_with_screen_start(
            runtime,
            std::slice::from_ref(&zone),
            1,
            scheduled_us.div_ceil(1_000),
            Duration::from_micros(scheduled_us),
            &HashMap::new(),
            &registry,
            &mut zone_colors,
            None,
            false,
            &mut sparkleflinger,
        )
        .expect("media zone should render");
        cpu_frame_pixel(&result.scene_frame, 1, 1)
    };
    // Counted from before the first render, which draws the first frame
    // itself when decoding finishes in time for it.
    let start = layer_draws_for_test();
    let draws = || layer_draws_for_test() - start;
    render(&mut runtime, 0);
    runtime.settle_media_for_test();

    assert_eq!(render(&mut runtime, 1_000_000), Rgba::new(255, 0, 0, 255));
    assert_eq!(draws(), 1, "the first frame is drawn once");
    // Both sides of the GIF's rounding boundary wake at 1,095 ms.
    for scheduled_us in [1_016_666, 1_033_333, 1_050_000, 1_083_333, 1_094_999] {
        assert_eq!(
            render(&mut runtime, scheduled_us),
            Rgba::new(255, 0, 0, 255)
        );
    }
    assert_eq!(draws(), 1, "an unchanged frame is not drawn again");

    assert_eq!(
        render(&mut runtime, 1_095_000),
        Rgba::new(0, 0, 255, 255),
        "the render that reaches the second frame shows it"
    );
    assert_eq!(
        draws(),
        2,
        "a new frame is drawn on the render that shows it"
    );
    assert_eq!(render(&mut runtime, 1_100_000), Rgba::new(0, 0, 255, 255));
    render(&mut runtime, 1_116_666);
    assert_eq!(draws(), 2);
}

/// The health each render of `zone` reported for its layers, in order.
fn layer_health_events(runtime: &mut ZoneRuntime) -> Vec<LayerHealth> {
    runtime
        .drain_layer_runtime_events()
        .into_iter()
        .filter_map(|event| match event {
            HypercolorEvent::LayerHealthChanged { health, .. } => Some(health),
            _ => None,
        })
        .collect()
}

/// A media layer decodes off the render thread and shows its asset once the
/// decode is in.
#[test]
fn gif_asset_layer_can_drive_direct_display_zone() {
    let tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    let mut library =
        AssetLibrary::open(tempdir.path().join("assets")).expect("asset library should open");
    let upload = library
        .add_bytes(&red_gif_bytes(), AssetUploadOptions::new("red.gif"))
        .expect("GIF upload should be accepted");
    let asset_library = Arc::new(RwLock::new(library));
    let mut runtime = ZoneRuntime::with_asset_library(4, 4, asset_library);
    let registry = EffectRegistry::new(Vec::new());
    let mut zone = sample_display_zone(2, 2);
    zone.layers = vec![media_layer("GIF", upload.record.id)];
    let mut zones = Vec::new();
    let mut render = |runtime: &mut ZoneRuntime, elapsed_ms| {
        render_scene_for_test(
            runtime,
            std::slice::from_ref(&zone),
            1,
            elapsed_ms,
            &HashMap::from([(zone.id, 60)]),
            &registry,
            &mut zones,
        )
        .expect("GIF media display zone should render")
    };

    render(&mut runtime, 0);
    runtime.settle_media_for_test();
    let result = render(&mut runtime, 1_000);
    let (_, frame) = result
        .display_zone_frames
        .first()
        .expect("display zone should publish a direct frame");
    let surface = frame.surface_for_test();
    let canvas = Canvas::from_rgba(surface.rgba_bytes(), surface.width(), surface.height());

    assert_eq!(canvas.get_pixel(0, 0), Rgba::new(255, 0, 0, 255));
    // The first pass reports the layer loading unless the decode is already
    // in by the time it asks.
    let mut health = layer_health_events(&mut runtime);
    health.retain(|health| *health != LayerHealth::Loading);
    assert_eq!(health, [LayerHealth::Active]);
}

/// An asset that cannot be decoded fails its layer with the reason, and is
/// not opened again on the frames that follow.
#[test]
fn a_media_layer_that_cannot_decode_fails_once() {
    let tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    let mut library =
        AssetLibrary::open(tempdir.path().join("assets")).expect("asset library should open");
    let upload = library
        .add_bytes(
            b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom",
            AssetUploadOptions::new("clip.mp4"),
        )
        .expect("MP4 upload should be accepted");
    assert_eq!(upload.record.mime_type, "video/mp4");
    let asset_library = Arc::new(RwLock::new(library));
    let mut runtime = ZoneRuntime::with_asset_library(4, 4, asset_library);
    let registry = EffectRegistry::new(Vec::new());
    let mut zone = sample_zone(4, 4);
    zone.layers = vec![media_layer("Video", upload.record.id)];
    let render = |runtime: &mut ZoneRuntime, elapsed_ms| {
        render_scene_for_test(
            runtime,
            std::slice::from_ref(&zone),
            1,
            elapsed_ms,
            &HashMap::new(),
            &registry,
            &mut Vec::new(),
        )
        .expect("a failed media layer should not fail scene rendering");
    };

    render(&mut runtime, 0);
    runtime.settle_media_for_test();
    render(&mut runtime, 100);
    // The first pass reports the layer loading unless the asset has already
    // failed by the time it asks.
    let mut health = layer_health_events(&mut runtime);
    health.retain(|health| *health != LayerHealth::Loading);
    // The reason is the platform decoder's own, and differs between them.
    assert!(
        matches!(
            health.as_slice(),
            [LayerHealth::Failed { reason }] if !reason.is_empty()
        ),
        "a file that is not video fails its layer once, found {health:?}"
    );

    render(&mut runtime, 200);
    assert_eq!(layer_health_events(&mut runtime), []);
    assert_eq!(runtime.media_opens, 1);
}

/// A stream that cannot be played fails its layer with the reason, and
/// the zone renders without it.
#[test]
fn a_stream_layer_that_cannot_play_fails_with_the_reason() {
    let closed = hypercolor_driver_support::testing::ClosedPort::new()
        .expect("a closed port should reserve");
    let tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    let mut library = AssetLibrary::open_with_stream_url_policy(
        tempdir.path().join("assets"),
        StreamUrlPolicy::from_private_network_allowlist(["127.0.0.1/32"]),
    )
    .expect("asset library should open");
    let mut options = AssetUploadOptions::new("camera.stream");
    options.type_hint = Some(AssetTypeHint::Stream);
    let upload = library
        .add_bytes(
            format!("http://{}/missing-live.m3u8\n", closed.addr()).as_bytes(),
            options,
        )
        .expect("stream URL upload should be accepted");
    let asset_library = Arc::new(RwLock::new(library));
    let mut runtime = ZoneRuntime::with_asset_library(4, 4, asset_library);
    let registry = EffectRegistry::new(Vec::new());
    let mut zone = sample_zone(4, 4);
    zone.layers = vec![media_layer("Stream", upload.record.id)];
    let mut zones = Vec::new();
    let mut render = |runtime: &mut ZoneRuntime, elapsed_ms| {
        render_scene_for_test(
            runtime,
            std::slice::from_ref(&zone),
            1,
            elapsed_ms,
            &HashMap::new(),
            &registry,
            &mut zones,
        )
        .expect("a stream that cannot play should not fail scene rendering")
    };

    render(&mut runtime, 0);
    runtime.settle_media_for_test();
    let result = render(&mut runtime, 100);

    let canvas = canvas_from_scene_frame(&result.scene_frame);
    assert_eq!(canvas.get_pixel(0, 0), Rgba::TRANSPARENT);
    let mut health = layer_health_events(&mut runtime);
    health.retain(|health| *health != LayerHealth::Loading);
    assert!(
        matches!(
            health.as_slice(),
            [LayerHealth::Failed { reason }] if !reason.is_empty()
        ),
        "the layer fails with the stream's reason, found {health:?}"
    );
}

/// A layer whose content is still starting leaves its zone loading. One that
/// has its content, cannot have any, or draws nothing does not.
#[cfg(feature = "wgpu")]
#[test]
fn a_zone_loads_until_every_layer_that_draws_has_its_content() {
    let registry = builtin_registry();
    let effect = |stem: &str| {
        SceneLayer::from_effect(
            hypercolor_types::layer::SceneLayerId::new(),
            builtin_effect_id(&registry, stem),
            HashMap::new(),
            HashMap::new(),
            None,
        )
        .source
    };
    let region = || LayerSource::ScreenRegion {
        viewport: hypercolor_types::viewport::ViewportRect::full(),
    };
    let tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
    let mut library =
        AssetLibrary::open(tempdir.path().join("assets")).expect("asset library should open");
    let asset_id = library
        .add_bytes(&red_gif_bytes(), AssetUploadOptions::new("red.gif"))
        .expect("GIF upload should be accepted")
        .record
        .id;
    let library = Arc::new(RwLock::new(library));
    let media = |asset_id| LayerSource::Media {
        asset_id,
        playback: MediaPlayback::default(),
    };
    /// What the layer waits for while the case renders.
    #[derive(Clone, Copy, PartialEq)]
    enum Starting {
        Nothing,
        Screen,
        Page,
        Library,
    }
    use Starting::{Library, Nothing, Page, Screen};
    for (what, source, starting, opacity, loads) in [
        ("an effect", effect("solid_color"), Nothing, 1.0, false),
        ("a loading page", effect("solid_color"), Page, 1.0, true),
        (
            "a loading page at no opacity",
            effect("solid_color"),
            Page,
            0.0,
            false,
        ),
        ("a region as capture starts", region(), Screen, 1.0, true),
        ("a region without capture", region(), Nothing, 1.0, false),
        (
            "a cast as capture starts",
            effect("screen_cast"),
            Screen,
            1.0,
            true,
        ),
        (
            "a cast without capture",
            effect("screen_cast"),
            Nothing,
            1.0,
            false,
        ),
        ("media", media(asset_id), Nothing, 1.0, false),
        ("media not loaded yet", media(asset_id), Library, 1.0, true),
        (
            "missing media",
            media(hypercolor_types::asset::AssetId::new()),
            Nothing,
            1.0,
            false,
        ),
    ] {
        let mut runtime = ZoneRuntime::with_asset_library(4, 4, Arc::clone(&library));
        let mut zone = sample_zone(4, 4);
        make_color_fill_zone(&mut zone);
        let mut layer = zone.layers[0].clone();
        layer.id = hypercolor_types::layer::SceneLayerId::new();
        layer.source = source;
        layer.opacity = opacity;
        runtime.show_stand_in_for_test(layer.id, starting == Page);
        zone.layers.push(layer);
        let busy = (starting == Library)
            .then(|| library.try_write().expect("nothing else holds the library"));
        // Media decodes off the render thread, so a layer with an asset to
        // show has it on the pass after the decode.
        for _ in 0..2 {
            render_scene_for_test_with_screen_start(
                &mut runtime,
                std::slice::from_ref(&zone),
                1,
                0,
                Duration::ZERO,
                &HashMap::new(),
                &registry,
                &mut Vec::new(),
                None,
                starting == Screen,
                &mut SparkleFlinger::cpu(),
            )
            .unwrap_or_else(|error| panic!("{what} should render: {error:#}"));
            runtime.settle_media_for_test();
        }
        drop(busy);
        assert_eq!(
            runtime.scene_loading(std::slice::from_ref(&zone), &TransitionScope::WholeRig),
            loads,
            "{what}: {:?}",
            runtime.drain_layer_runtime_events()
        );
    }
}

#[test]
fn note_effect_error_dedupes_until_cleared() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let error = ZoneEffectError {
        effect_id: "effect-1".into(),
        effect_name: "Test Effect".into(),
        zone_id: ZoneId::new(),
        zone_name: "Test Zone".into(),
        error: "boom".into(),
    };

    assert_eq!(runtime.note_effect_error(&error), Some(error.clone()));
    assert_eq!(runtime.note_effect_error(&error), None);

    runtime.clear_effect_error();

    assert_eq!(runtime.note_effect_error(&error), Some(error));
}

/// A scene render failure logs once when it starts, again only when its
/// error or outcome changes, and counts every frame it held for in between,
/// even across the zone resources a failed frame releases.
#[test]
fn scene_render_failure_logs_once_per_transition() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let unadmitted = anyhow::anyhow!("CPU scene composition was not admitted");
    let other = anyhow::anyhow!("render-zone resources were not admitted");

    assert!(runtime.note_scene_render_failure(&unadmitted, false));
    for _ in 1..457 {
        assert!(!runtime.note_scene_render_failure(&unadmitted, false));
    }
    assert_eq!(runtime.clear_scene_render_failure(), Some(457));
    assert_eq!(runtime.clear_scene_render_failure(), None);

    assert!(runtime.note_scene_render_failure(&unadmitted, false));
    assert!(
        runtime.note_scene_render_failure(&unadmitted, true),
        "falling back to the retained frame is a new outcome"
    );
    assert!(
        runtime.note_scene_render_failure(&other, true),
        "a different error is a new failure"
    );

    let mut zone = sample_zone(4, 4);
    make_color_fill_zone(&mut zone);
    runtime
        .reconcile(
            std::slice::from_ref(&zone),
            Some(SceneId::DEFAULT),
            SceneDependencyKey::new(1, 1),
            &EffectRegistry::default(),
            &HashMap::new(),
            None,
        )
        .expect("color fill zone should reconcile");
    runtime.clear_inactive_zones();
    assert!(runtime.reconciled_dependency_key.is_none());
    assert!(
        !runtime.note_scene_render_failure(&other, true),
        "releasing zone resources must not forget the logged failure"
    );
}

/// A failed frame releases every zone resource but keeps the effect error,
/// so the same error is not new on the next failed frame. A scene that stops
/// rendering zones forgets it, so the next failure is new again.
#[test]
fn effect_error_survives_released_zone_resources_until_forgotten() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let mut zone = sample_zone(4, 4);
    make_color_fill_zone(&mut zone);
    let error = ZoneEffectError {
        effect_id: "effect-1".into(),
        effect_name: "Test Effect".into(),
        zone_id: zone.id,
        zone_name: "Test Zone".into(),
        error: "boom".into(),
    };
    runtime
        .reconcile(
            std::slice::from_ref(&zone),
            Some(SceneId::DEFAULT),
            SceneDependencyKey::new(1, 1),
            &EffectRegistry::default(),
            &HashMap::new(),
            None,
        )
        .expect("color fill zone should reconcile");

    assert_eq!(runtime.note_effect_error(&error), Some(error.clone()));
    runtime.clear_inactive_zones();
    assert!(runtime.reconciled_dependency_key.is_none());
    assert_eq!(runtime.note_effect_error(&error), None);

    runtime.forget_effect_error();
    assert_eq!(runtime.note_effect_error(&error), Some(error));
}

#[test]
fn recovered_effect_error_is_reported_once_after_clear() {
    let mut runtime = ZoneRuntime::new(4, 4);
    let error = ZoneEffectError {
        effect_id: "effect-1".into(),
        effect_name: "Test Effect".into(),
        zone_id: ZoneId::new(),
        zone_name: "Test Zone".into(),
        error: "boom".into(),
    };

    assert_eq!(runtime.note_effect_error(&error), Some(error.clone()));
    runtime.clear_effect_error();

    assert_eq!(runtime.take_recovered_effect_error(), Some(error));
    assert_eq!(runtime.take_recovered_effect_error(), None);
}
