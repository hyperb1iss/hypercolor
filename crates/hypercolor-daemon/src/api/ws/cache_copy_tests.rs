use hypercolor_core::bus::CanvasFrame;
use hypercolor_leptos_ext::ws::{PreviewFrame, PreviewFrameChannel, PreviewPixelFormat};
use hypercolor_types::canvas::{Canvas, PublishedSurface, Rgba};

use super::{CanvasFormat, try_encode_cached_canvas_preview_binary};

#[test]
fn an_empty_canvas_watch_is_quiet_until_the_first_picture() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let warned = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&warned);
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || {
            flag.store(true, Ordering::Relaxed);
            std::io::sink()
        })
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let encode = |frame: &CanvasFrame| {
            try_encode_cached_canvas_preview_binary(frame, CanvasFormat::Rgba, 1.0, 4, 2)
        };
        assert!(encode(&CanvasFrame::empty()).is_none());
        assert!(!warned.load(Ordering::Relaxed));

        let mut frame = CanvasFrame::from_canvas(&Canvas::new(4, 2), 1, 17);
        let bytes = encode(&frame).expect("first picture");
        let decoded = PreviewFrame::decode(&bytes).expect("valid preview");
        assert_eq!(decoded.frame_number, 1);
        assert_eq!(&decoded.payload[..], frame.rgba_bytes());

        frame.width = 0;
        assert!(encode(&frame).is_none());
        assert!(warned.load(Ordering::Relaxed));
    });
}

#[test]
fn raw_preview_keeps_pixels_and_wire_metadata_after_source_release() {
    let mut canvas = Canvas::new(3, 2);
    canvas.fill(Rgba::new(17, 32, 64, 127));
    let frame = CanvasFrame::from_surface(PublishedSurface::from_owned_canvas(canvas, 9, 11));
    let payload = try_encode_cached_canvas_preview_binary(&frame, CanvasFormat::Rgba, 1.0, 0, 0)
        .expect("full-size raw preview encodes");
    let storage = frame.surface().storage_identity();
    for shard in super::WS_CANVAS_BINARY_CACHE.iter() {
        let cache = shard.lock().expect("wire cache");
        assert!(cache.iter().all(|(key, _)| key.storage != storage));
    }
    drop(frame);
    let decoded = PreviewFrame::decode(&payload).expect("wire decoder accepts raw preview");
    assert_eq!(decoded.channel, PreviewFrameChannel::Canvas);
    assert_eq!(decoded.frame_number, 9);
    assert_eq!(decoded.timestamp_ms, 11);
    assert_eq!((decoded.width, decoded.height), (3, 2));
    assert_eq!(decoded.format, PreviewPixelFormat::Rgba);
    assert_eq!(&decoded.payload[..], &[17, 32, 64, 127].repeat(6));
}

#[test]
fn raw_and_jpeg_body_caches_share_the_wire_buffer() {
    let _guard = super::super::tests::WS_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let frame = CanvasFrame::from_canvas(&Canvas::new(640, 480), 80, 12);
    for format in [CanvasFormat::Rgb, CanvasFormat::Rgba, CanvasFormat::Jpeg] {
        let wire = try_encode_cached_canvas_preview_binary(&frame, format, 1.0, 320, 240)
            .expect("scaled preview");
        let decoded = PreviewFrame::decode_bytes(&wire).expect("wire preview");
        let storage = frame.surface().storage_identity();
        let body = if format == CanvasFormat::Jpeg {
            super::WS_CANVAS_JPEG_BODY_CACHE.iter().find_map(|shard| {
                let cache = shard.lock().expect("JPEG body cache");
                cache
                    .iter()
                    .find(|(key, _)| key.storage == storage)
                    .map(|(_, body)| body.clone())
            })
        } else {
            super::WS_CANVAS_RAW_BODY_CACHE.iter().find_map(|shard| {
                let cache = shard.lock().expect("raw body cache");
                cache
                    .iter()
                    .find(|(key, _)| {
                        key.storage == storage && key.format_tag == super::canvas_format_tag(format)
                    })
                    .map(|(_, body)| body.clone())
            })
        }
        .expect("encoded body cached");
        assert_eq!(body.as_ptr(), decoded.payload.as_ptr());
        assert_eq!(body.len(), decoded.payload.len());
    }
}

#[test]
fn equal_frame_stamps_do_not_alias_distinct_pixels() {
    let mut canvas = Canvas::new(1, 1);
    let first = CanvasFrame::from_canvas(&canvas, 19, 20);
    canvas.fill(Rgba::new(11, 12, 13, 14));
    let second = CanvasFrame::from_canvas(&canvas, 19, 20);

    for frame in [first, second] {
        let wire = try_encode_cached_canvas_preview_binary(&frame, CanvasFormat::Rgb, 1.0, 0, 0)
            .expect("full-size RGB preview");
        let decoded = PreviewFrame::decode_bytes(&wire).expect("wire preview");
        assert_eq!(&decoded.payload[..], &frame.rgba_bytes()[..3]);
    }
}
