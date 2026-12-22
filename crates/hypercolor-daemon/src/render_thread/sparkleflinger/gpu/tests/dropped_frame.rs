//! A composition nothing reads is encoded and then dropped before it is
//! submitted. What its encoder would have written must not be counted on by
//! a later frame.

use super::*;

const FULL: PreviewSurfaceRequest = PreviewSurfaceRequest {
    width: 4,
    height: 4,
};
const SCALED: PreviewSurfaceRequest = PreviewSurfaceRequest {
    width: 2,
    height: 2,
};

/// `color` at `opacity` over black on a `side` square. Surfaces keep their
/// storage identity, so the layer's upload is reused while it is unchanged.
struct Fade {
    black: PublishedSurface,
    color: PublishedSurface,
    side: u32,
}

impl Fade {
    fn new(side: u32, color: Rgba) -> Self {
        let surface = |color| {
            PublishedSurface::from_owned_canvas(solid_canvas_with_size(side, side, color), 0, 0)
        };
        Self {
            black: surface(Rgba::new(0, 0, 0, 255)),
            color: surface(color),
            side,
        }
    }

    fn plan(&self, opacity: f32) -> CompositionPlan {
        CompositionPlan::with_layers(
            self.side,
            self.side,
            vec![
                CompositionLayer::replace(ProducerFrame::Surface(self.black.clone())),
                CompositionLayer::alpha(ProducerFrame::Surface(self.color.clone()), opacity),
            ],
        )
    }
}

fn compose_unread(compositor: &mut GpuSparkleFlinger, plan: &CompositionPlan) {
    compositor
        .compose(plan, false, None)
        .expect("composition should succeed");
}

/// The first pixel of `plan`'s preview, served from cache or read back.
fn preview_pixel(
    compositor: &mut GpuSparkleFlinger,
    plan: &CompositionPlan,
    request: PreviewSurfaceRequest,
) -> [u8; 3] {
    let composed = compositor
        .compose(plan, false, Some(request))
        .expect("composition should succeed");
    let surface = composed
        .preview_surface
        .unwrap_or_else(|| resolve_preview_surface_blocking(compositor));
    first_pixel(surface.rgba_bytes())
}

fn first_pixel(rgba: &[u8]) -> [u8; 3] {
    [rgba[0], rgba[1], rgba[2]]
}

fn output_pixel(compositor: &mut GpuSparkleFlinger) -> [u8; 3] {
    first_pixel(&super::upload_failure::read_current_output(compositor))
}

#[test]
fn a_layer_uploaded_by_a_dropped_frame_is_uploaded_again() {
    let Some(mut compositor) = super::gpu_test_compositor() else {
        return;
    };
    let red = Fade::new(4, Rgba::new(255, 0, 0, 255));
    compose_unread(&mut compositor, &red.plan(0.5));
    assert_eq!(
        preview_pixel(&mut compositor, &red.plan(1.0), FULL),
        [255, 0, 0]
    );
}

/// The surfaces of one size wait while another is composed, and come back
/// with what they were recorded to hold.
#[test]
fn a_layer_dropped_by_a_size_switch_is_uploaded_again() {
    let Some(mut compositor) = super::gpu_test_compositor() else {
        return;
    };
    let red = Fade::new(4, Rgba::new(255, 0, 0, 255));
    let other = Fade::new(8, Rgba::new(0, 255, 0, 255));
    compose_unread(&mut compositor, &red.plan(0.5));
    compose_unread(&mut compositor, &other.plan(1.0));
    assert_eq!(
        preview_pixel(&mut compositor, &red.plan(1.0), FULL),
        [255, 0, 0]
    );
}

/// A composition whose preview is served from cache is still the output.
#[test]
fn a_fresh_composition_with_a_cached_preview_reaches_the_output() {
    let Some(mut compositor) = super::gpu_test_compositor() else {
        return;
    };
    let red = Fade::new(4, Rgba::new(255, 0, 0, 255)).plan(1.0);
    let blue = Fade::new(4, Rgba::new(0, 0, 255, 255)).plan(1.0);
    assert_eq!(preview_pixel(&mut compositor, &red, SCALED), [255, 0, 0]);
    assert_eq!(preview_pixel(&mut compositor, &blue, SCALED), [0, 0, 255]);
    assert_eq!(preview_pixel(&mut compositor, &red, SCALED), [255, 0, 0]);
    assert_eq!(output_pixel(&mut compositor), [255, 0, 0]);
}

/// An output composed for nobody, then asked for a preview the cache has,
/// is still composed.
#[test]
fn a_reused_composition_with_a_cached_preview_reaches_the_output() {
    let Some(mut compositor) = super::gpu_test_compositor() else {
        return;
    };
    let red = Fade::new(4, Rgba::new(255, 0, 0, 255)).plan(1.0);
    let blue = Fade::new(4, Rgba::new(0, 0, 255, 255)).plan(1.0);
    assert_eq!(preview_pixel(&mut compositor, &red, SCALED), [255, 0, 0]);
    assert_eq!(preview_pixel(&mut compositor, &blue, SCALED), [0, 0, 255]);
    compose_unread(&mut compositor, &red);
    assert_eq!(preview_pixel(&mut compositor, &red, SCALED), [255, 0, 0]);
    assert_eq!(output_pixel(&mut compositor), [255, 0, 0]);
}

/// The output drawn by a frame that has not run is previewed as a layer.
#[test]
fn a_preview_of_the_output_texture_includes_the_frame_that_draws_it() {
    let Some(mut compositor) = super::gpu_test_compositor() else {
        return;
    };
    let red = Fade::new(4, Rgba::new(255, 0, 0, 255)).plan(1.0);
    let blue = Fade::new(4, Rgba::new(0, 0, 255, 255)).plan(1.0);
    assert_eq!(preview_pixel(&mut compositor, &blue, FULL), [0, 0, 255]);
    compose_unread(&mut compositor, &red);
    let output = compositor
        .output_for_snapshot()
        .expect("a composed output should exist");
    let output = CompositionPlan::single(
        4,
        4,
        CompositionLayer::replace(ProducerFrame::GpuTexture(output)),
    );
    assert_eq!(preview_pixel(&mut compositor, &output, SCALED), [255, 0, 0]);
}
