#![cfg(all(target_os = "windows", feature = "servo-context"))]

use dpi::PhysicalSize;
use gleam::gl;
use hypercolor_windows_gpu_interop::servo_render_platform;
use servo::{DeviceIntPoint, DeviceIntRect, DeviceIntSize};

#[test]
fn readback_keeps_webgl_and_top_left_pixels_across_resize() -> anyhow::Result<()> {
    let mut platform = servo_render_platform().expect("Windows Servo platform");
    let context = platform
        .create_cpu_rendering_context(4, 3)?
        .expect("native CPU readback");
    assert!(context.connection().is_some());
    assert!(context.adapter().is_some());

    for (width, height) in [(4, 3), (7, 5)] {
        let size = PhysicalSize::new(width, height);
        context.resize(size);
        assert_eq!(context.size(), size);
        context.make_current().expect("current ANGLE context");
        context.prepare_for_rendering();
        let gl = context.gleam_gl_api();
        let (w, h) = (width as i32, height as i32);
        gl.viewport(0, 0, w, h);
        gl.clear_color(1.0, 0.0, 0.0, 1.0);
        gl.clear(gl::COLOR_BUFFER_BIT);
        gl.enable(gl::SCISSOR_TEST);
        gl.scissor(0, 0, w, 1);
        gl.clear_color(0.0, 0.0, 1.0, 1.0);
        gl.clear(gl::COLOR_BUFFER_BIT);
        gl.disable(gl::SCISSOR_TEST);
        context.present();

        let image = context
            .read_to_image(DeviceIntRect::from_origin_and_size(
                DeviceIntPoint::new(0, 0),
                DeviceIntSize::new(w, h),
            ))
            .expect("read ANGLE pixels");
        assert_eq!(image.dimensions(), (width, height));
        for (_, y, pixel) in image.enumerate_pixels() {
            let expected = if y == height - 1 {
                [0, 0, 255, 255]
            } else {
                [255, 0, 0, 255]
            };
            assert_eq!(pixel.0, expected);
        }
    }
    Ok(())
}
