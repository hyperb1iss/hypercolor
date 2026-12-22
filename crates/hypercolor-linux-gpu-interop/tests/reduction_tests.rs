//! Screen reductions use synthetic pixels and never request a portal session.

use hypercolor_linux_gpu_interop::reduction::{
    ReductionBatch, ReductionError, ReductionPipeline, SamplingGrid, SamplingSpan, capture_textures,
};

fn span(start: u32, end: u32) -> SamplingSpan {
    let weight = 1.0 / (end - start) as f32;
    SamplingSpan {
        start,
        end,
        first: weight,
        last: weight,
        inner: weight,
    }
}

#[test]
fn quote_includes_both_planes_each_axis_and_the_route() {
    let single = ReductionBatch::quote([8, 8], [[1, 1]]).expect("nonzero target");
    let wider = ReductionBatch::quote([8, 8], [[7, 1]]).expect("nonzero target");
    assert_eq!(wider - single, 6 * (4 + 4 + 20));
    let both = ReductionBatch::quote([8, 8], [[1, 1], [7, 1]]).expect("nonzero targets");
    assert!(both > wider);
    assert!(both < wider + single, "transfer tables are shared");
    let tiled = ReductionBatch::quote([33, 32], [[1, 1]]).expect("cooperative target");
    assert_eq!(tiled - single, 9 * 16, "linear partial sums");
    for invalid in [[0, 1], [1, 0], [u32::MAX, u32::MAX]] {
        assert!(matches!(
            ReductionBatch::quote([8, 8], [invalid]),
            Err(ReductionError::Geometry)
        ));
        assert!(matches!(
            ReductionBatch::quote(invalid, [[1, 1]]),
            Err(ReductionError::Geometry)
        ));
    }
}

#[test]
fn selected_planes_reuse_staging_and_preserve_bgra_orientation_and_alpha() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(
            std::env::var_os("HYPERCOLOR_REQUIRE_GPU_TESTS").is_none(),
            "Vulkan adapter required"
        );
        return;
    };
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("open Vulkan device");
    let pipeline = ReductionPipeline::new(&device, &queue).expect("compile reduction pipeline");

    for (width, height, format) in [
        (0, 3, wgpu::TextureFormat::Rgba8Unorm),
        (3, u32::MAX, wgpu::TextureFormat::Rgba8Unorm),
        (3, 3, wgpu::TextureFormat::Rgba16Float),
    ] {
        assert!(capture_textures(&device, width, height, format).is_err());
    }

    let [frame, _] = capture_textures(&device, 2, 2, wgpu::TextureFormat::Bgra8Unorm)
        .expect("valid capture textures");
    queue.write_texture(
        frame.as_image_copy(),
        &[0, 0, 0, 30, 0, 0, 255, 50, 0, 255, 0, 70, 255, 255, 255, 90],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: None,
        },
        frame.size(),
    );
    let grid = |x, y| SamplingGrid {
        columns: std::iter::once(x),
        rows: std::iter::once(y),
        transposed: false,
        bgra: false,
        calibration: None,
    };
    for invalid in [
        span(0, 3),
        SamplingSpan {
            first: 0.2,
            ..span(0, 2)
        },
        SamplingSpan {
            last: f32::NAN,
            ..span(0, 2)
        },
    ] {
        assert!(matches!(
            ReductionBatch::new(
                &pipeline,
                [2, 2],
                std::iter::once(grid(invalid, span(0, 1)))
            ),
            Err(ReductionError::Span)
        ));
    }

    let grids = [
        grid(span(0, 2), span(0, 2)),
        grid(span(1, 2), span(0, 1)),
        grid(span(0, 1), span(1, 2)),
    ];
    let mut batch =
        ReductionBatch::new(&pipeline, [2, 2], grids.into_iter()).expect("three routes");
    let [wrong, _] =
        capture_textures(&device, 1, 2, wgpu::TextureFormat::Rgba8Unorm).expect("smaller");
    assert!(matches!(
        batch.execute(&wrong, false, |_| true),
        Err(ReductionError::Texture)
    ));
    for mask in [0, 1, 2, 4, 0b111, 0b101, 0b011] {
        for opaque in [false, true] {
            let due = |i| mask & (1 << i) != 0;
            let mapped = batch.execute(&frame, opaque, due).expect("reduce");
            let expected = [[188, 188, 137, 60], [255, 0, 0, 50], [0, 255, 0, 70]];
            assert_eq!(mapped.iter().count(), (0..3).filter(|&i| due(i)).count());
            for (i, pixels) in mapped.iter() {
                assert!(due(i));
                let mut value = expected[i];
                if opaque {
                    value[3] = 255;
                }
                assert_eq!(pixels, value, "mask {mask}, route {i}");
            }
        }
    }
}
