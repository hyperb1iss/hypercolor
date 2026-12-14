use super::{checked_cell_count, try_zone_color_buffer};

#[test]
fn screen_zone_cell_count_rejects_overflow() {
    assert_eq!(checked_cell_count(usize::MAX, 2), None);
}

#[test]
fn screen_zone_color_buffer_rejects_impossible_capacity() {
    assert!(try_zone_color_buffer(usize::MAX).is_none());
}

#[test]
fn native_zones_use_the_reduced_pixels_and_report_original_source_geometry() {
    use hypercolor_core::input::screen::consumer::{
        PixelExtent, PixelRect, SyntheticScreenPublisher,
    };
    use std::num::NonZeroU32;
    let mut publisher =
        SyntheticScreenPublisher::surface(PixelExtent::new(4, 3).expect("nonempty"));
    let mut pixels = [0, 0, 0, 255].repeat(12);
    pixels[16..32].copy_from_slice(&[
        255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255,
    ]);
    let frame = publisher.publish_rgba(&pixels);
    let zones = super::reduced_screen_zones(
        &frame,
        PixelExtent::new(4112, 2658).expect("nonempty"),
        PixelRect::new(0, 1, 4, 1).expect("content between two black bars"),
        (NonZeroU32::new(2).expect("two columns"), NonZeroU32::MIN),
        91,
        240,
    )
    .expect("two native zones");
    assert_eq!((zones.source_width, zones.source_height), (4112, 2658));
    assert_eq!((zones.grid_cols, zones.grid_rows), (2, 1));
    assert_eq!(zones.colors.as_slice(), [[255, 0, 0], [0, 0, 255]]);
}
