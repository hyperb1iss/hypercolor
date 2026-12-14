use std::sync::Arc;

use hypercolor_macos_capture::{
    MACOS_STREAM_QUEUE_DEPTH, MacosAttachment, MacosCaptureCadence,
    MacosCaptureCallbackDiagnostics, MacosCaptureCapabilities, MacosCaptureColorimetry,
    MacosCaptureDynamicRange, MacosCaptureError, MacosCapturePixelFormat, MacosCaptureSelector,
    MacosCaptureSurface, MacosChromaLocation, MacosColorPrimaries, MacosColorRange,
    MacosConfiguredStream, MacosDeliveredFrameMetadata, MacosDisplayClock, MacosDisplayClockError,
    MacosFrameDecoder, MacosFrameDropReason, MacosFrameEvent, MacosFrameMailbox, MacosFrameStatus,
    MacosGeometryError, MacosHostArchitecture, MacosPixelExtent, MacosPixelRect, MacosPointRect,
    MacosRawCapturePlane, MacosRawCaptureSample, MacosRawCompleteFrame, MacosRawFrameAttachments,
    MacosRuntimeCapability, MacosScale, MacosStreamDeliveryRejection, MacosStreamDeliveryState,
    MacosStreamDeliveryValidator, MacosStreamPreset, MacosStreamRequest, MacosTahoeRuntimeProbes,
    MacosTransferFunction, MacosYuvMatrix,
};
use std::time::{Duration, Instant};

const BGRA8: u32 = 0x4247_5241;
const ARGB2101010: u32 = u32::from_be_bytes(*b"l10r");
const RGBA16_FLOAT: u32 = 0x5247_6841;
const YUV420_VIDEO_RANGE: u32 = 0x3432_3076;
const YUV420_FULL_RANGE: u32 = 0x3432_3066;
const YUV44410_VIDEO_RANGE: u32 = 0x7834_3434;
const YUV44410_FULL_RANGE: u32 = 0x7866_3434;

#[test]
fn display_clock_maps_mach_ticks_around_its_monotonic_anchor() {
    let anchor = Instant::now();
    let clock = MacosDisplayClock::new(100, anchor, 125, 3).expect("valid timebase");

    assert_eq!(clock.timestamp(100), Ok(anchor));
    assert_eq!(clock.timestamp(124), Ok(anchor + Duration::from_micros(1)));
    assert_eq!(clock.timestamp(76), Ok(anchor - Duration::from_micros(1)));
}

#[test]
fn display_clock_rejects_invalid_or_unrepresentable_timebases() {
    let anchor = Instant::now();
    assert_eq!(
        MacosDisplayClock::new(0, anchor, 0, 1).expect_err("zero numerator must fail"),
        MacosDisplayClockError::InvalidTimebase {
            numerator: 0,
            denominator: 1,
        }
    );
    assert_eq!(
        MacosDisplayClock::new(0, anchor, 1, 0).expect_err("zero denominator must fail"),
        MacosDisplayClockError::InvalidTimebase {
            numerator: 1,
            denominator: 0,
        }
    );
    let clock = MacosDisplayClock::new(0, anchor, u32::MAX, 1).expect("valid timebase");
    assert_eq!(
        clock.timestamp(u64::MAX),
        Err(MacosDisplayClockError::DurationOutOfRange)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn system_display_clock_reads_the_native_timebase() {
    MacosDisplayClock::system().expect("macOS exposes its monotonic timebase");
}

#[cfg(target_os = "macos")]
#[test]
fn native_capability_probe_resolves_without_an_os_version_check() {
    let capabilities = hypercolor_macos_capture::MacosScreenCaptureSession::capabilities()
        .expect("native capability probes should resolve");
    assert_eq!(
        capabilities.hdr_stream.is_present(),
        capabilities.host_architecture == MacosHostArchitecture::AppleSilicon
    );
}

#[test]
fn queue_depth_is_the_full_framework_limit() {
    assert_eq!(MACOS_STREAM_QUEUE_DEPTH, 8);
}

#[test]
fn stream_requests_preserve_native_refresh_and_reject_invalid_rates() {
    assert_eq!(
        MacosStreamRequest::new(MacosCaptureCadence::NativeRefresh, false)
            .expect("native refresh should be supported")
            .cadence,
        MacosCaptureCadence::NativeRefresh
    );
    assert_eq!(
        MacosStreamRequest::new(MacosCaptureCadence::FramesPerSecond(0), true),
        Err(MacosCaptureError::InvalidCadence(0))
    );
    assert_eq!(
        MacosStreamRequest::default().cadence,
        MacosCaptureCadence::FramesPerSecond(60)
    );
    assert_eq!(
        MacosStreamRequest::default().preset(),
        MacosStreamPreset::SdrDefault
    );
    assert_eq!(
        MacosStreamRequest::new_hdr(MacosCaptureCadence::NativeRefresh, true)
            .expect("valid HDR stream request")
            .preset(),
        MacosStreamPreset::CaptureHdrStreamCanonicalDisplay
    );
}

#[test]
fn production_requests_use_canonical_hdr_on_apple_silicon_and_sdr_on_intel() {
    let probes = MacosTahoeRuntimeProbes {
        content_tone_mapping_info_symbol: MacosRuntimeCapability::Present,
        screenshot_configuration_class: MacosRuntimeCapability::Present,
        screenshot_dynamic_range_selector: MacosRuntimeCapability::Present,
        screenshot_capture_selector: MacosRuntimeCapability::Present,
    };
    let apple_silicon =
        MacosCaptureCapabilities::from_runtime(MacosHostArchitecture::AppleSilicon, false, probes);
    let apple_request = MacosStreamRequest::for_capabilities(
        MacosCaptureCadence::NativeRefresh,
        false,
        apple_silicon,
    )
    .expect("Apple Silicon production request is representable");
    assert_eq!(apple_request.dynamic_range, MacosCaptureDynamicRange::Hdr);
    assert_eq!(
        apple_request.preset(),
        MacosStreamPreset::CaptureHdrStreamCanonicalDisplay
    );

    let intel = MacosCaptureCapabilities::from_runtime(MacosHostArchitecture::Intel, false, probes);
    let intel_request =
        MacosStreamRequest::for_capabilities(MacosCaptureCadence::FramesPerSecond(60), true, intel)
            .expect("Intel production request is representable");
    assert_eq!(intel_request.dynamic_range, MacosCaptureDynamicRange::Sdr);
    assert_eq!(intel_request.preset(), MacosStreamPreset::SdrDefault);
}

#[test]
fn hdr_preset_is_only_requested_evidence_until_rgba16f_arrives() {
    let configured = configured_hdr(MacosCapturePixelFormat::Rgba16Float);
    let mut validator = MacosStreamDeliveryValidator::new(configured);
    validator
        .validate_configuration()
        .expect("canonical HDR configuration should validate");
    assert_eq!(
        validator.state(),
        &MacosStreamDeliveryState::AwaitingFirstCompleteFrame(configured)
    );

    let delivered = MacosDeliveredFrameMetadata::new(
        MacosCapturePixelFormat::Rgba16Float,
        MacosCaptureColorimetry {
            primaries: MacosColorPrimaries::DisplayP3,
            transfer: MacosTransferFunction::Linear,
            matrix: None,
            range: MacosColorRange::Full,
            chroma_location: None,
        },
        Some(203.0),
        Some(4.0),
    )
    .expect("RGBA16F HDR metadata should validate");
    let confirmed = validator
        .observe_first_complete(Some(delivered))
        .expect("matching first complete frame should confirm HDR");
    assert_eq!(confirmed.configured, configured);
    assert_eq!(confirmed.delivered, delivered);
    assert!(matches!(
        validator.state(),
        MacosStreamDeliveryState::Confirmed(_)
    ));

    let surface = MacosCaptureSurface::new_fixture(1, 64, 1)
        .expect("fixture surface")
        .with_delivery_metadata(delivered)
        .expect("fixture metadata");
    assert_eq!(surface.delivery_metadata(), Some(delivered));
}

#[test]
fn argb2101010_uses_the_screen_capture_kit_l10r_fourcc() {
    assert_eq!(ARGB2101010.to_be_bytes(), *b"l10r");
    assert_eq!(
        MacosCapturePixelFormat::from_fourcc(ARGB2101010),
        Ok(MacosCapturePixelFormat::Argb2101010)
    );
    assert_eq!(
        MacosCapturePixelFormat::Argb2101010.fourcc(MacosColorRange::Full),
        Ok(ARGB2101010)
    );

    let delivered = hdr_rgb_metadata(MacosCapturePixelFormat::Argb2101010);
    let mut validator =
        MacosStreamDeliveryValidator::new(configured_hdr(MacosCapturePixelFormat::Argb2101010));
    assert_eq!(
        validator
            .observe_first_complete(Some(delivered))
            .expect("l10r delivery should confirm canonical HDR")
            .delivered,
        delivered
    );
}

#[test]
fn fixture_delivery_metadata_rejects_an_inconsistent_dynamic_range() {
    let mut inconsistent = hdr_rgb_metadata(MacosCapturePixelFormat::Argb2101010);
    inconsistent.dynamic_range = MacosCaptureDynamicRange::Sdr;

    assert!(matches!(
        MacosCaptureSurface::new_fixture(1, 64, 1)
            .expect("fixture surface")
            .with_delivery_metadata(inconsistent),
        Err(MacosStreamDeliveryRejection::MissingOrInvalidDeliveryMetadata("dynamic_range"))
    ));
}

#[test]
fn hdr_yuv_delivery_preserves_exact_color_and_luminance_metadata() {
    let color = MacosCaptureColorimetry {
        primaries: MacosColorPrimaries::Rec2020,
        transfer: MacosTransferFunction::Pq,
        matrix: Some(MacosYuvMatrix::Bt2020),
        range: MacosColorRange::Video,
        chroma_location: Some(MacosChromaLocation::TopLeft),
    };
    let delivered = MacosDeliveredFrameMetadata::new(
        MacosCapturePixelFormat::Yuv420VideoRange,
        color,
        Some(203.0),
        Some(1000.0 / 203.0),
    )
    .expect("complete YUV HDR metadata should validate");
    let mut validator = MacosStreamDeliveryValidator::new(configured_hdr(
        MacosCapturePixelFormat::Yuv420VideoRange,
    ));
    let confirmed = validator
        .observe_first_complete(Some(delivered))
        .expect("matching YUV delivery should confirm");
    assert_eq!(confirmed.delivered.color, color);
    assert_eq!(
        confirmed.delivered.pixel_format,
        MacosCapturePixelFormat::Yuv420VideoRange
    );
    assert_eq!(confirmed.delivered.source_reference_white_nits, Some(203.0));
    assert_eq!(confirmed.delivered.content_headroom, Some(1000.0 / 203.0));
}

#[test]
fn first_complete_frame_rejects_range_format_and_missing_delivery() {
    let mut configured_range = MacosStreamDeliveryValidator::new(MacosConfiguredStream {
        requested_dynamic_range: MacosCaptureDynamicRange::Hdr,
        requested_preset: MacosStreamPreset::CaptureHdrStreamCanonicalDisplay,
        configured_dynamic_range: MacosCaptureDynamicRange::Sdr,
        configured_pixel_format: MacosCapturePixelFormat::Bgra8,
        configured_color_range: MacosColorRange::Full,
    });
    assert_eq!(
        configured_range.validate_configuration(),
        Err(
            MacosStreamDeliveryRejection::ConfiguredDynamicRangeMismatch {
                requested: MacosCaptureDynamicRange::Hdr,
                configured: MacosCaptureDynamicRange::Sdr,
            }
        )
    );

    let rgba = hdr_rgb_metadata(MacosCapturePixelFormat::Rgba16Float);
    let mut format =
        MacosStreamDeliveryValidator::new(configured_hdr(MacosCapturePixelFormat::Argb2101010));
    assert_eq!(
        format.observe_first_complete(Some(rgba)),
        Err(MacosStreamDeliveryRejection::DeliveredPixelFormatMismatch {
            configured: MacosCapturePixelFormat::Argb2101010,
            delivered: MacosCapturePixelFormat::Rgba16Float,
        })
    );

    let mut range =
        MacosStreamDeliveryValidator::new(configured_hdr(MacosCapturePixelFormat::Rgba16Float));
    let sdr =
        MacosDeliveredFrameMetadata::new(MacosCapturePixelFormat::Bgra8, rgb_color(), None, None)
            .expect("SDR metadata");
    assert_eq!(
        range.observe_first_complete(Some(sdr)),
        Err(
            MacosStreamDeliveryRejection::DeliveredDynamicRangeMismatch {
                configured: MacosCaptureDynamicRange::Hdr,
                delivered: MacosCaptureDynamicRange::Sdr,
            }
        )
    );

    let yuv444_video = MacosDeliveredFrameMetadata::new(
        MacosCapturePixelFormat::Yuv44410BiPlanar,
        yuv_color(MacosColorRange::Video),
        Some(203.0),
        Some(4.0),
    )
    .expect("valid video-range YUV444 metadata");
    let mut yuv444 = MacosStreamDeliveryValidator::new(configured_hdr(
        MacosCapturePixelFormat::Yuv44410BiPlanar,
    ));
    assert_eq!(
        yuv444.observe_first_complete(Some(yuv444_video)),
        Err(MacosStreamDeliveryRejection::DeliveredColorRangeMismatch {
            configured: MacosColorRange::Full,
            delivered: MacosColorRange::Video,
        })
    );

    let mut missing =
        MacosStreamDeliveryValidator::new(configured_hdr(MacosCapturePixelFormat::Rgba16Float));
    assert_eq!(
        missing.finish_without_complete_frame(),
        Err(MacosStreamDeliveryRejection::MissingFirstCompleteFrame)
    );
    assert_eq!(
        missing.state(),
        &MacosStreamDeliveryState::Rejected(
            MacosStreamDeliveryRejection::MissingFirstCompleteFrame
        )
    );
}

#[test]
fn missing_or_invalid_hdr_attachments_are_typed_rejections() {
    assert_eq!(
        MacosDeliveredFrameMetadata::new(
            MacosCapturePixelFormat::Yuv420VideoRange,
            MacosCaptureColorimetry {
                primaries: MacosColorPrimaries::Rec2020,
                transfer: MacosTransferFunction::Pq,
                matrix: Some(MacosYuvMatrix::Bt2020),
                range: MacosColorRange::Video,
                chroma_location: None,
            },
            Some(203.0),
            Some(4.0),
        ),
        Err(MacosStreamDeliveryRejection::MissingOrInvalidDeliveryMetadata("colorimetry"))
    );
    assert_eq!(
        MacosDeliveredFrameMetadata::new(
            MacosCapturePixelFormat::Rgba16Float,
            hdr_rgb_color(),
            Some(203.0),
            Some(0.5),
        ),
        Err(MacosStreamDeliveryRejection::MissingOrInvalidDeliveryMetadata("content_headroom"))
    );
}

#[test]
fn sdr_delivery_preserves_existing_bgra_contract() {
    let configured = MacosConfiguredStream {
        requested_dynamic_range: MacosCaptureDynamicRange::Sdr,
        requested_preset: MacosStreamPreset::SdrDefault,
        configured_dynamic_range: MacosCaptureDynamicRange::Sdr,
        configured_pixel_format: MacosCapturePixelFormat::Bgra8,
        configured_color_range: MacosColorRange::Full,
    };
    let delivered =
        MacosDeliveredFrameMetadata::new(MacosCapturePixelFormat::Bgra8, rgb_color(), None, None)
            .expect("existing BGRA SDR metadata should remain valid");
    let mut validator = MacosStreamDeliveryValidator::new(configured);
    assert_eq!(
        validator
            .observe_first_complete(Some(delivered))
            .expect("SDR delivery should confirm")
            .delivered,
        delivered
    );
}

#[test]
fn intel_hdr_is_rejected_while_sdr_remains_supported() {
    let capabilities = MacosCaptureCapabilities::from_runtime(
        MacosHostArchitecture::Intel,
        false,
        absent_tahoe_probes(),
    );
    assert_eq!(capabilities.hdr_stream, MacosRuntimeCapability::Absent);
    assert_eq!(
        capabilities.validate_dynamic_range(MacosCaptureDynamicRange::Hdr),
        Err(MacosStreamDeliveryRejection::UnsupportedIntelHdr)
    );
    assert_eq!(
        capabilities.validate_dynamic_range(MacosCaptureDynamicRange::Sdr),
        Ok(())
    );
}

#[test]
fn tahoe_capabilities_require_callable_runtime_surface() {
    let present = MacosCaptureCapabilities::from_runtime(
        MacosHostArchitecture::AppleSilicon,
        false,
        MacosTahoeRuntimeProbes {
            content_tone_mapping_info_symbol: MacosRuntimeCapability::Present,
            screenshot_configuration_class: MacosRuntimeCapability::Present,
            screenshot_dynamic_range_selector: MacosRuntimeCapability::Present,
            screenshot_capture_selector: MacosRuntimeCapability::Present,
        },
    );
    assert_eq!(
        present.tahoe.content_tone_mapping_info,
        MacosRuntimeCapability::Present
    );
    assert_eq!(
        present.tahoe.screenshot_api,
        MacosRuntimeCapability::Present
    );

    let missing_selector = MacosCaptureCapabilities::from_runtime(
        MacosHostArchitecture::AppleSilicon,
        false,
        MacosTahoeRuntimeProbes {
            screenshot_capture_selector: MacosRuntimeCapability::Absent,
            ..absent_tahoe_probes_with_screenshot_types()
        },
    );
    assert_eq!(
        missing_selector.tahoe.content_tone_mapping_info,
        MacosRuntimeCapability::Absent
    );
    assert_eq!(
        missing_selector.tahoe.screenshot_api,
        MacosRuntimeCapability::Absent
    );
}

#[test]
fn capture_selectors_parse_and_normalize_display_identity() {
    assert_eq!(
        MacosCaptureSelector::parse("auto"),
        Ok(MacosCaptureSelector::Auto)
    );
    assert_eq!(
        MacosCaptureSelector::parse("primary_display"),
        Ok(MacosCaptureSelector::PrimaryDisplay)
    );
    assert_eq!(
        MacosCaptureSelector::parse("session_scoped"),
        Ok(MacosCaptureSelector::SessionScoped)
    );
    assert_eq!(
        MacosCaptureSelector::parse("display:550E8400-E29B-41D4-A716-446655440000"),
        Ok(MacosCaptureSelector::Display {
            source_id: Arc::from("display:550e8400-e29b-41d4-a716-446655440000"),
        })
    );
    assert_eq!(
        MacosCaptureSelector::parse("display:not-a-uuid"),
        Err(MacosCaptureError::InvalidSourceSelector(
            "display:not-a-uuid".to_owned()
        ))
    );

    let explicit = MacosCaptureSelector::parse("display:550e8400-e29b-41d4-a716-446655440000")
        .expect("canonical display selector should parse");
    assert_eq!(
        explicit.configured_source(),
        "display:550e8400-e29b-41d4-a716-446655440000"
    );
    assert!(explicit.matches_display(explicit.configured_source(), false));
    assert!(!explicit.matches_display("display:00000000-0000-0000-0000-000000000000", true));
    assert!(MacosCaptureSelector::Auto.matches_display("display:any", true));
    assert!(!MacosCaptureSelector::SessionScoped.matches_display("display:any", true));
}

#[test]
fn all_native_frame_statuses_decode_exactly() {
    let expected = [
        MacosFrameStatus::Complete,
        MacosFrameStatus::Idle,
        MacosFrameStatus::Blank,
        MacosFrameStatus::Suspended,
        MacosFrameStatus::Started,
        MacosFrameStatus::Stopped,
    ];
    for (raw, expected) in (0_i64..=5).zip(expected) {
        assert_eq!(MacosFrameStatus::try_from(raw), Ok(expected));
    }
    assert_eq!(
        MacosFrameStatus::try_from(6),
        Err(MacosCaptureError::UnknownFrameStatus(6))
    );
}

#[test]
fn lifecycle_frames_do_not_consume_complete_sequence_numbers() {
    let mut decoder = MacosFrameDecoder::new(41);
    for status in 1..=5 {
        let mut sample = sample_with_status(status);
        sample.frame = None;
        let event = decoder
            .decode(sample)
            .expect("lifecycle status should decode");
        assert!(matches!(event, MacosFrameEvent::Lifecycle(_)));
        assert_eq!(decoder.next_sequence(), 0);
    }
    let frame = decode_frame(&mut decoder, sample_with_status(0));
    assert_eq!(frame.epoch, 41);
    assert_eq!(frame.sequence, 0);
    assert_eq!(decoder.next_sequence(), 1);
}

#[test]
fn complete_frames_require_well_formed_mandatory_attachments() {
    let mut missing_frame = complete_sample();
    missing_frame.frame = None;
    assert_eq!(
        decode_error(missing_frame),
        MacosCaptureError::MissingFramePayload
    );

    let mut missing = complete_sample();
    missing.attachments.display_time = MacosAttachment::Missing;
    assert_eq!(
        decode_error(missing),
        MacosCaptureError::MissingAttachment("display_time")
    );

    let mut malformed = complete_sample();
    malformed.attachments.content_rect = MacosAttachment::Malformed;
    assert_eq!(
        decode_error(malformed),
        MacosCaptureError::MalformedAttachment("content_rect")
    );
}

#[test]
fn optional_attachments_have_explicit_absence_semantics() {
    let frame = decode_frame(&mut MacosFrameDecoder::new(1), complete_sample());
    assert_eq!(frame.geometry.screen_rect_points, None);
    assert_eq!(frame.geometry.bounding_rect_points, None);
    assert_eq!(frame.damage.as_ref(), &[pixel_rect(0, 0, 8, 6)]);

    let mut malformed = complete_sample();
    malformed.attachments.screen_rect = MacosAttachment::Malformed;
    assert_eq!(
        decode_error(malformed),
        MacosCaptureError::MalformedAttachment("screen_rect")
    );
}

#[test]
fn fractional_retina_rects_round_outward_without_content_double_scale() {
    let mut sample = complete_sample();
    sample.attachments.display_scale_factor = MacosAttachment::Value(2.0);
    sample.attachments.content_scale = MacosAttachment::Value(0.75);
    sample.attachments.content_rect = MacosAttachment::Value(point_rect(0.25, 0.25, 3.25, 2.25));
    sample.attachments.bounding_rect = MacosAttachment::Value(point_rect(0.75, 0.25, 2.5, 2.25));
    sample.attachments.screen_rect =
        MacosAttachment::Value(point_rect(-1200.25, -40.5, 3.25, 2.25));

    let frame = decode_frame(&mut MacosFrameDecoder::new(1), sample);
    assert_eq!(frame.geometry.content_rect_pixels, pixel_rect(0, 0, 7, 5));
    assert_eq!(
        frame.geometry.bounding_rect_pixels,
        Some(pixel_rect(1, 0, 6, 5))
    );
    assert_eq!(frame.geometry.content_scale.get(), 0.75);
    assert_eq!(
        frame.geometry.screen_rect_points,
        Some(point_rect(-1200.25, -40.5, 3.25, 2.25))
    );
}

#[test]
fn point_geometry_outside_storage_is_rejected_after_conversion() {
    let mut sample = complete_sample();
    sample.attachments.content_rect = MacosAttachment::Value(point_rect(0.0, 0.0, 8.1, 6.0));
    assert_eq!(
        decode_error(sample),
        MacosCaptureError::GeometryOutsideStorage("content_rect")
    );
}

#[test]
fn malformed_dirty_rects_degrade_to_full_content_damage() {
    let mut sample = complete_sample();
    sample.attachments.dirty_rects = MacosAttachment::Malformed;
    let frame = decode_frame(&mut MacosFrameDecoder::new(1), sample.clone());
    let expected = decode_frame(&mut MacosFrameDecoder::new(1), {
        let mut missing = sample;
        missing.attachments.dirty_rects = MacosAttachment::Missing;
        missing
    });
    assert_eq!(frame.damage, expected.damage);
}

#[test]
fn dirty_rects_remain_pixel_native_and_clip_to_storage() {
    let mut sample = complete_sample();
    sample.attachments.display_scale_factor = MacosAttachment::Value(2.0);
    sample.attachments.content_rect = MacosAttachment::Value(point_rect(0.0, 0.0, 4.0, 3.0));
    sample.attachments.dirty_rects = MacosAttachment::Value(vec![pixel_rect(-1, 1, 4, 3)]);
    let frame = decode_frame(&mut MacosFrameDecoder::new(1), sample);
    assert_eq!(frame.damage.as_ref(), &[pixel_rect(0, 1, 3, 3)]);
}

#[test]
fn invalid_extent_scale_and_rect_arithmetic_fail_closed() {
    assert_eq!(
        MacosPixelExtent::new(0, 1),
        Err(MacosGeometryError::EmptyExtent)
    );
    assert!(matches!(
        MacosScale::new(f64::NAN),
        Err(MacosGeometryError::InvalidScale(value)) if value.is_nan()
    ));
    assert_eq!(
        MacosScale::display(4.1),
        Err(MacosGeometryError::InvalidDisplayScale(4.1))
    );
    assert_eq!(
        MacosPixelRect::new(i64::MAX, 0, 1, 1),
        Err(MacosGeometryError::RectOverflow)
    );
}

#[test]
fn every_required_pixel_format_validates_its_exact_plane_layout() {
    let cases = [
        (BGRA8, rgb_color(), packed_planes(4)),
        (ARGB2101010, rgb_color(), packed_planes(4)),
        (RGBA16_FLOAT, rgb_color(), packed_planes(8)),
        (
            YUV420_VIDEO_RANGE,
            yuv_color(MacosColorRange::Video),
            yuv420_planes(),
        ),
        (
            YUV420_FULL_RANGE,
            yuv_color(MacosColorRange::Full),
            yuv420_planes(),
        ),
        (
            YUV44410_VIDEO_RANGE,
            yuv_color(MacosColorRange::Video),
            yuv44410_planes(),
        ),
        (
            YUV44410_FULL_RANGE,
            yuv_color(MacosColorRange::Full),
            yuv44410_planes(),
        ),
    ];
    for (fourcc, color, planes) in cases {
        let mut sample = complete_sample();
        let frame = complete_frame_mut(&mut sample);
        frame.pixel_format_fourcc = fourcc;
        frame.color = color;
        frame.planes = planes;
        frame.surface = surface_for(&frame.planes);
        let frame = decode_frame(&mut MacosFrameDecoder::new(1), sample);
        assert_eq!(
            frame.pixel_format,
            MacosCapturePixelFormat::from_fourcc(fourcc).expect("format should decode")
        );
    }
}

#[test]
fn unknown_pixel_formats_never_fall_back_to_bgra() {
    let mut sample = complete_sample();
    complete_frame_mut(&mut sample).pixel_format_fourcc = u32::from_be_bytes(*b"NOPE");
    assert_eq!(
        decode_error(sample),
        MacosCaptureError::UnsupportedPixelFormat(u32::from_be_bytes(*b"NOPE"))
    );
}

#[test]
fn yuv_color_metadata_is_mandatory_and_range_checked() {
    let mut missing = complete_sample();
    let frame = complete_frame_mut(&mut missing);
    frame.pixel_format_fourcc = YUV420_VIDEO_RANGE;
    frame.planes = yuv420_planes();
    frame.surface = surface_for(&frame.planes);
    assert_eq!(
        decode_error(missing),
        MacosCaptureError::MissingYuvColorMetadata
    );

    let mut wrong_range = complete_sample();
    let frame = complete_frame_mut(&mut wrong_range);
    frame.pixel_format_fourcc = YUV420_VIDEO_RANGE;
    frame.color = yuv_color(MacosColorRange::Full);
    frame.planes = yuv420_planes();
    frame.surface = surface_for(&frame.planes);
    assert_eq!(
        decode_error(wrong_range),
        MacosCaptureError::ColorMetadataMismatch
    );

    let mut wrong_444_range = complete_sample();
    let frame = complete_frame_mut(&mut wrong_444_range);
    frame.pixel_format_fourcc = YUV44410_VIDEO_RANGE;
    frame.color = yuv_color(MacosColorRange::Full);
    frame.planes = yuv44410_planes();
    frame.surface = surface_for(&frame.planes);
    assert_eq!(
        decode_error(wrong_444_range),
        MacosCaptureError::ColorMetadataMismatch
    );
}

#[test]
fn plane_index_extent_stride_length_and_count_are_checked() {
    let mut index = complete_sample();
    complete_frame_mut(&mut index).planes[0].index = 1;
    assert!(matches!(
        MacosFrameDecoder::new(1).decode(index),
        Err(MacosCaptureError::InvalidPlaneIndex { .. })
    ));

    let mut extent = complete_sample();
    complete_frame_mut(&mut extent).planes[0].extent = pixel_extent(7, 6);
    assert!(matches!(
        MacosFrameDecoder::new(1).decode(extent),
        Err(MacosCaptureError::InvalidPlaneExtent { .. })
    ));

    let mut stride = complete_sample();
    complete_frame_mut(&mut stride).planes[0].bytes_per_row = 31;
    assert!(matches!(
        MacosFrameDecoder::new(1).decode(stride),
        Err(MacosCaptureError::StrideTooSmall { .. })
    ));

    let mut length = complete_sample();
    complete_frame_mut(&mut length).planes[0].length_bytes = 191;
    assert!(matches!(
        MacosFrameDecoder::new(1).decode(length),
        Err(MacosCaptureError::PlaneLengthTooSmall { .. })
    ));

    let mut count = complete_sample();
    complete_frame_mut(&mut count).planes.clear();
    assert_eq!(
        decode_error(count),
        MacosCaptureError::PlaneCount {
            expected: 1,
            actual: 0
        }
    );
}

#[test]
fn summed_plane_lengths_must_fit_the_iosurface_allocation() {
    let mut sample = complete_sample();
    complete_frame_mut(&mut sample).surface =
        MacosCaptureSurface::new_fixture(7, 191, 99).expect("fixture surface should be valid");
    assert_eq!(
        decode_error(sample),
        MacosCaptureError::AllocationTooSmall {
            required: 192,
            actual: 191
        }
    );
}

#[test]
fn decoded_frames_keep_the_pixel_buffer_owner_alive() {
    let frame = decode_frame(&mut MacosFrameDecoder::new(1), complete_sample());
    let surface = frame.surface.clone();
    assert!(frame.surface.admission_lifetime().is_none());
    assert_eq!(frame.surface.retained_owner_count(), 2);
    assert_eq!(surface.fixture_id(), Some(99));
    drop(frame);
    assert_eq!(surface.retained_owner_count(), 1);
}

#[test]
fn bgra_cpu_copy_preserves_rows_and_ignores_padding() {
    let mut sample = complete_sample();
    let source = (0_u8..192).collect::<Vec<_>>();
    complete_frame_mut(&mut sample).surface =
        MacosCaptureSurface::new_cpu_fixture(7, 192, 99, vec![Arc::<[u8]>::from(source.clone())])
            .expect("CPU fixture surface should be valid");
    let frame = decode_frame(&mut MacosFrameDecoder::new(1), sample);
    let mut destination = vec![0xcc; 36 * 6];

    frame
        .copy_bgra8_to(&mut destination, 36)
        .expect("BGRA rows should copy");

    for row in 0..6 {
        assert_eq!(
            &destination[row * 36..row * 36 + 32],
            &source[row * 32..row * 32 + 32]
        );
        assert_eq!(&destination[row * 36 + 32..(row + 1) * 36], &[0xcc; 4]);
    }
    assert_eq!(
        frame.copy_bgra8_to(&mut destination, 31),
        Err(MacosCaptureError::InvalidCpuDestinationStride {
            minimum: 32,
            actual: 31,
        })
    );
}

#[test]
fn cpu_copy_rejects_non_bgra_input_without_mapping_it() {
    let mut sample = complete_sample();
    complete_frame_mut(&mut sample).pixel_format_fourcc = ARGB2101010;
    let frame = decode_frame(&mut MacosFrameDecoder::new(1), sample);
    assert_eq!(
        frame.copy_bgra8_to(&mut [0; 192], 32),
        Err(MacosCaptureError::UnsupportedCpuPixelFormat(
            MacosCapturePixelFormat::Argb2101010
        ))
    );
}

#[test]
fn scalar_oracle_decodes_bgra_l10r_and_rgha_without_early_quantization() {
    let bgra = cpu_frame_from_planes(
        pixel_extent(1, 1),
        BGRA8,
        rgb_color(),
        vec![(
            pixel_extent(1, 1),
            7,
            vec![30, 20, 10, 127, 0xcc, 0xcc, 0xcc],
        )],
    );
    assert_rgba_close(
        decoded_pixel(&bgra, 0, 0),
        [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 127.0 / 255.0],
    );

    let packed = (2_u32 << 30) | (1_023 << 20) | (512 << 10);
    let l10r = cpu_frame_from_planes(
        pixel_extent(1, 1),
        ARGB2101010,
        hdr_rgb_color(),
        vec![(pixel_extent(1, 1), 9, {
            let mut row = packed.to_le_bytes().to_vec();
            row.extend_from_slice(&[0xcc; 5]);
            row
        })],
    );
    assert_rgba_close(
        decoded_pixel(&l10r, 0, 0),
        [1.0, 512.0 / 1_023.0, 0.0, 2.0 / 3.0],
    );

    let rgha = cpu_frame_from_planes(
        pixel_extent(1, 1),
        RGBA16_FLOAT,
        hdr_rgb_color(),
        vec![(pixel_extent(1, 1), 13, {
            let mut row = Vec::new();
            for bits in [0x0001_u16, 0x3c00, 0x4000, 0x3800] {
                row.extend_from_slice(&bits.to_le_bytes());
            }
            row.extend_from_slice(&[0xcc; 5]);
            row
        })],
    );
    assert_rgba_close(
        decoded_pixel(&rgha, 0, 0),
        [2.0_f32.powi(-24), 1.0, 2.0, 0.5],
    );
}

#[cfg(target_os = "macos")]
#[test]
fn native_fixture_constructor_materializes_every_retained_format() {
    let extent = pixel_extent(4, 4);
    let rgb = rgb_color();
    let linear = MacosCaptureColorimetry {
        transfer: MacosTransferFunction::Linear,
        ..rgb
    };
    let video = yuv_color_for(
        MacosColorRange::Video,
        MacosYuvMatrix::Bt709,
        MacosChromaLocation::Left,
    );
    let full = yuv_color_for(
        MacosColorRange::Full,
        MacosYuvMatrix::Bt2020,
        MacosChromaLocation::TopLeft,
    );
    let fixtures = [
        (
            MacosCapturePixelFormat::Bgra8,
            rgb,
            vec![vec![0_u8; 4 * 4 * 4]],
        ),
        (
            MacosCapturePixelFormat::Argb2101010,
            linear,
            vec![vec![0_u8; 4 * 4 * 4]],
        ),
        (
            MacosCapturePixelFormat::Rgba16Float,
            linear,
            vec![vec![0_u8; 4 * 4 * 8]],
        ),
        (
            MacosCapturePixelFormat::Yuv420VideoRange,
            video,
            vec![vec![16_u8; 4 * 4], vec![128_u8; 2 * 2 * 2]],
        ),
        (
            MacosCapturePixelFormat::Yuv420FullRange,
            full,
            vec![vec![0_u8; 4 * 4], vec![128_u8; 2 * 2 * 2]],
        ),
        (
            MacosCapturePixelFormat::Yuv44410BiPlanar,
            full,
            vec![vec![0_u8; 4 * 4 * 2], vec![0_u8; 4 * 4 * 4]],
        ),
    ];

    for (format, color, planes) in fixtures {
        let borrowed = planes.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let (surface, descriptors) =
            MacosCaptureSurface::new_native_fixture(extent, format, color, &borrowed)
                .unwrap_or_else(|error| panic!("{format:?} native fixture failed: {error}"));
        assert_eq!(descriptors.len(), planes.len());
        assert!(surface.allocation_bytes > 0);
        surface
            .with_native_surface(|_| ())
            .expect("native fixture exposes retained IOSurface handles");
    }
}

#[test]
fn scalar_oracle_distinguishes_yuv_video_and_full_range_extrema() {
    let extent = pixel_extent(2, 2);
    let chroma = pixel_extent(1, 1);
    let video = cpu_frame_from_planes(
        extent,
        YUV420_VIDEO_RANGE,
        yuv_color_for(
            MacosColorRange::Video,
            MacosYuvMatrix::Bt709,
            MacosChromaLocation::Left,
        ),
        vec![
            (extent, 4, vec![16, 235, 0xcc, 0xcc, 16, 235, 0xcc, 0xcc]),
            (chroma, 4, vec![128, 128, 0xcc, 0xcc]),
        ],
    );
    assert_rgba_close(decoded_pixel(&video, 0, 0), [0.0, 0.0, 0.0, 1.0]);
    assert_rgba_close(decoded_pixel(&video, 1, 0), [1.0, 1.0, 1.0, 1.0]);

    let full = cpu_frame_from_planes(
        extent,
        YUV420_FULL_RANGE,
        yuv_color_for(
            MacosColorRange::Full,
            MacosYuvMatrix::Bt709,
            MacosChromaLocation::Left,
        ),
        vec![
            (
                extent,
                5,
                vec![0, 255, 0xcc, 0xcc, 0xcc, 0, 255, 0xcc, 0xcc, 0xcc],
            ),
            (chroma, 5, vec![128, 128, 0xcc, 0xcc, 0xcc]),
        ],
    );
    let full_black = decoded_pixel(&full, 0, 0);
    assert_rgba_close(full_black, [0.0, 0.0, 0.0, 1.0]);
    let full_white = decoded_pixel(&full, 1, 0);
    assert_rgba_close(full_white, [1.0, 1.0, 1.0, 1.0]);
}

#[test]
fn yuv420_oracle_honors_chroma_siting_for_odd_extents_and_hostile_strides() {
    let extent = pixel_extent(3, 3);
    let chroma = pixel_extent(2, 2);
    let planes = || {
        vec![
            (
                extent,
                5,
                vec![
                    128, 128, 128, 0xcc, 0xcc, 128, 128, 128, 0xcc, 0xcc, 128, 128, 128, 0xcc, 0xcc,
                ],
            ),
            (
                chroma,
                7,
                vec![
                    16, 128, 240, 128, 0xcc, 0xcc, 0xcc, 240, 128, 240, 128, 0xcc, 0xcc, 0xcc,
                ],
            ),
        ]
    };
    let left = cpu_frame_from_planes(
        extent,
        YUV420_FULL_RANGE,
        yuv_color_for(
            MacosColorRange::Full,
            MacosYuvMatrix::Bt709,
            MacosChromaLocation::Left,
        ),
        planes(),
    );
    let center = cpu_frame_from_planes(
        extent,
        YUV420_FULL_RANGE,
        yuv_color_for(
            MacosColorRange::Full,
            MacosYuvMatrix::Bt709,
            MacosChromaLocation::Center,
        ),
        planes(),
    );
    let top_left = cpu_frame_from_planes(
        extent,
        YUV420_FULL_RANGE,
        yuv_color_for(
            MacosColorRange::Full,
            MacosYuvMatrix::Bt709,
            MacosChromaLocation::TopLeft,
        ),
        planes(),
    );
    let left_middle = decoded_pixel(&left, 1, 0);
    let center_middle = decoded_pixel(&center, 1, 0);
    assert!(left_middle[2] > center_middle[2]);
    assert!((left_middle[2] - 128.0 / 255.0).abs() < 0.02);
    assert!((center_middle[2] - 0.0945).abs() < 0.002);
    assert!((decoded_pixel(&left, 0, 1)[2] - 0.0945).abs() < 0.002);
    assert!((decoded_pixel(&top_left, 0, 1)[2] - 128.0 / 255.0).abs() < 0.02);
    assert!(decoded_pixel(&left, 2, 2)[2] > 1.2);
}

#[test]
fn xf44_oracle_reads_msb_aligned_10_bit_full_range() {
    let extent = pixel_extent(2, 1);
    let pack = |value: u16| (value << 6).to_le_bytes();
    let mut luma = Vec::new();
    luma.extend_from_slice(&pack(0));
    luma.extend_from_slice(&pack(1_023));
    luma.extend_from_slice(&[0xcc; 4]);
    let mut chroma = Vec::new();
    for _ in 0..2 {
        chroma.extend_from_slice(&pack(512));
        chroma.extend_from_slice(&pack(512));
    }
    chroma.extend_from_slice(&[0xcc; 4]);
    let frame = cpu_frame_from_planes(
        extent,
        YUV44410_FULL_RANGE,
        yuv_color_for(
            MacosColorRange::Full,
            MacosYuvMatrix::Bt2020,
            MacosChromaLocation::TopLeft,
        ),
        vec![(extent, 8, luma), (extent, 12, chroma)],
    );
    let black = decoded_pixel(&frame, 0, 0);
    let white = decoded_pixel(&frame, 1, 0);
    assert!(black[0].abs() < 0.002 && black[2].abs() < 0.002);
    assert!((white[1] - 1.0).abs() < 0.002);
}

#[test]
fn rgba32f_copy_preserves_padding_and_malformed_planes_fail_before_writes() {
    let frame = bgra_cpu_frame([30, 20, 10, 127], rgb_color());
    let mut destination = vec![0xcc; 136 * 6];
    frame
        .copy_source_rgba32f_to(&mut destination, 136)
        .expect("validated BGRA should decode to RGBA32Float");
    assert_rgba_close(
        read_rgba32f(&destination[..16]),
        [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 127.0 / 255.0],
    );
    assert_eq!(&destination[128..136], &[0xcc; 8]);

    let mut malformed = frame;
    Arc::make_mut(&mut malformed.planes)[0].bytes_per_row = 1;
    let mut untouched = [0x5a; 768];
    assert_eq!(
        malformed.copy_source_rgba32f_to(&mut untouched, 128),
        Err(MacosCaptureError::CpuPlaneLayoutMismatch)
    );
    assert_eq!(untouched, [0x5a; 768]);
}

#[test]
fn mailbox_replaces_stale_deliveries_without_growing() {
    let mailbox = MacosFrameMailbox::new();
    assert!(!mailbox.has_pending());
    assert_eq!(mailbox.superseded_count(), 0);

    mailbox.publish(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)));
    mailbox.publish(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Idle)));

    assert!(mailbox.has_pending());
    assert_eq!(mailbox.superseded_count(), 1);
    assert!(matches!(
        mailbox.take_latest(),
        Some(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Idle)))
    ));
    assert!(!mailbox.has_pending());
}

#[test]
fn mailbox_wait_returns_a_ready_delivery_without_polling() {
    let mailbox = MacosFrameMailbox::new();
    mailbox.publish(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)));
    assert!(matches!(
        mailbox.wait_latest(std::time::Duration::from_secs(1)),
        Some(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)))
    ));
    assert!(
        mailbox
            .wait_latest(std::time::Duration::from_millis(0))
            .is_none()
    );
}

#[test]
fn mailbox_terminal_control_survives_latest_frame_pressure() {
    let mailbox = MacosFrameMailbox::new();
    for sequence in 0..64 {
        let mut frame = bgra_cpu_frame([sequence, 0, 0, 255], rgb_color());
        frame.sequence = u64::from(sequence);
        mailbox.publish(Ok(MacosFrameEvent::Frame(Box::new(frame))));
    }
    mailbox.publish(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Suspended)));
    for sequence in 64..128 {
        let mut frame = bgra_cpu_frame([sequence, 0, 0, 255], rgb_color());
        frame.sequence = u64::from(sequence);
        mailbox.publish(Ok(MacosFrameEvent::Frame(Box::new(frame))));
    }

    let (_, invalidation_generation, terminal) = mailbox
        .take_latest_with_generation()
        .expect("terminal control remains pending");
    assert_eq!(invalidation_generation, 1);
    assert!(matches!(
        terminal,
        Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Suspended))
    ));
    let (_, frame_generation, latest_frame) = mailbox
        .take_latest_with_generation()
        .expect("latest frame remains independently pending");
    assert_eq!(frame_generation, invalidation_generation);
    assert!(matches!(
        latest_frame,
        Ok(MacosFrameEvent::Frame(frame)) if frame.sequence == 127
    ));
    assert!(!mailbox.has_pending());
}

#[test]
fn mailbox_recoverable_diagnostic_retains_control_and_last_good_frame() {
    let mailbox = MacosFrameMailbox::new();
    mailbox.publish(Ok(MacosFrameEvent::Frame(Box::new(bgra_cpu_frame(
        [3, 2, 1, 255],
        rgb_color(),
    )))));
    mailbox.publish(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)));
    mailbox.publish(Ok(MacosFrameEvent::RecoverableError(Box::new(
        MacosCaptureError::CaptureWorkerStartFailed("recoverable fixture".to_owned()),
    ))));

    assert!(matches!(
        mailbox.take_latest(),
        Some(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)))
    ));
    assert!(matches!(
        mailbox.take_latest(),
        Some(Ok(MacosFrameEvent::Frame(_)))
    ));
    assert!(matches!(
        mailbox.take_latest(),
        Some(Ok(MacosFrameEvent::RecoverableError(_)))
    ));
}

#[test]
fn mailbox_frame_and_diagnostic_revision_order_preserves_newest_health() {
    fn drain_health(mailbox: &MacosFrameMailbox) -> &'static str {
        let mut health = "unknown";
        while let Some(delivery) = mailbox.take_latest() {
            match delivery {
                Ok(MacosFrameEvent::Frame(_)) => health = "healthy",
                Ok(MacosFrameEvent::RecoverableError(_)) => health = "recovering",
                Ok(MacosFrameEvent::Lifecycle(_)) | Err(_) => {}
            }
        }
        health
    }

    let newer_frame = MacosFrameMailbox::new();
    newer_frame.publish(Ok(MacosFrameEvent::RecoverableError(Box::new(
        MacosCaptureError::CaptureWorkerStartFailed("older diagnostic".to_owned()),
    ))));
    newer_frame.publish(Ok(MacosFrameEvent::Frame(Box::new(bgra_cpu_frame(
        [4, 3, 2, 255],
        rgb_color(),
    )))));
    assert_eq!(drain_health(&newer_frame), "healthy");

    let newer_diagnostic = MacosFrameMailbox::new();
    newer_diagnostic.publish(Ok(MacosFrameEvent::Frame(Box::new(bgra_cpu_frame(
        [2, 3, 4, 255],
        rgb_color(),
    )))));
    newer_diagnostic.publish(Ok(MacosFrameEvent::RecoverableError(Box::new(
        MacosCaptureError::CaptureWorkerStartFailed("newer diagnostic".to_owned()),
    ))));
    assert_eq!(drain_health(&newer_diagnostic), "recovering");
}

#[test]
fn mailbox_terminal_deliveries_advance_ordered_invalidation_generations() {
    let mailbox = MacosFrameMailbox::new();
    for message in ["first fatal callback", "duplicate fatal callback"] {
        mailbox.publish(Err(MacosCaptureError::CaptureWorkerStartFailed(
            message.to_owned(),
        )));
    }

    let (_, invalidation_generation, fatal) = mailbox
        .take_latest_with_generation()
        .expect("fatal control remains pending");
    assert_eq!(invalidation_generation, 2);
    assert!(fatal.is_err());
    assert!(!mailbox.has_pending());
}

#[test]
fn mailbox_wake_releases_a_stopped_waiter_without_a_delivery() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    let mailbox = MacosFrameMailbox::new();
    let waiting = Arc::new(AtomicBool::new(true));
    let worker_waiting = Arc::clone(&waiting);
    let worker_mailbox = mailbox.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        ready_tx.send(()).expect("waiter should announce readiness");
        let delivery = worker_mailbox.wait_latest_while(Duration::from_secs(5), || {
            worker_waiting.load(Ordering::Acquire)
        });
        done_tx
            .send(delivery.is_none())
            .expect("waiter should exit");
    });

    ready_rx.recv().expect("waiter should start");
    waiting.store(false, Ordering::Release);
    mailbox.wake();
    assert!(
        done_rx
            .recv_timeout(Duration::from_millis(250))
            .expect("wake should release the waiter")
    );
    worker.join().expect("waiter should join");
}

#[test]
fn mailbox_cancelled_waiter_leaves_pending_delivery_for_successor() {
    let mailbox = MacosFrameMailbox::new();
    mailbox.publish(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)));

    assert!(
        mailbox
            .wait_latest_while(Duration::from_secs(1), || false)
            .is_none()
    );
    assert!(matches!(
        mailbox.take_latest(),
        Some(Ok(MacosFrameEvent::Lifecycle(MacosFrameStatus::Started)))
    ));
}

#[test]
fn callback_diagnostics_start_with_every_drop_reason_at_zero() {
    let diagnostics = MacosCaptureCallbackDiagnostics::default();
    assert_eq!(diagnostics.frames_received, 0);
    assert_eq!(diagnostics.frames_published, 0);
    assert_eq!(diagnostics.lifecycle_events, 0);
    assert_eq!(diagnostics.superseded_deliveries, 0);
    assert_eq!(diagnostics.total_dropped(), 0);
    for reason in MacosFrameDropReason::ALL {
        assert_eq!(diagnostics.dropped(reason), 0);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn screen_capture_session_handle_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<hypercolor_macos_capture::MacosScreenCaptureSession>();
}

fn sample_with_status(status: i64) -> MacosRawCaptureSample {
    let mut sample = complete_sample();
    sample.attachments.status = MacosAttachment::Value(status);
    sample
}

fn complete_sample() -> MacosRawCaptureSample {
    let planes = packed_planes(4);
    MacosRawCaptureSample {
        frame: Some(MacosRawCompleteFrame {
            storage_extent: pixel_extent(8, 6),
            surface: surface_for(&planes),
            planes,
            pixel_format_fourcc: BGRA8,
            color: rgb_color(),
            cursor_composed: true,
        }),
        attachments: MacosRawFrameAttachments {
            status: MacosAttachment::Value(0),
            display_time: MacosAttachment::Value(12_345),
            display_scale_factor: MacosAttachment::Value(1.0),
            content_scale: MacosAttachment::Value(1.0),
            content_rect: MacosAttachment::Value(point_rect(0.0, 0.0, 8.0, 6.0)),
            dirty_rects: MacosAttachment::Missing,
            screen_rect: MacosAttachment::Missing,
            bounding_rect: MacosAttachment::Missing,
        },
    }
}

fn bgra_cpu_frame(
    pixel: [u8; 4],
    color: MacosCaptureColorimetry,
) -> hypercolor_macos_capture::MacosCaptureFrame {
    let mut sample = complete_sample();
    let source = pixel.repeat(48);
    let frame = complete_frame_mut(&mut sample);
    frame.color = color;
    frame.surface =
        MacosCaptureSurface::new_cpu_fixture(7, 192, 99, vec![Arc::<[u8]>::from(source)])
            .expect("CPU fixture surface should be valid");
    decode_frame(&mut MacosFrameDecoder::new(1), sample)
}

fn cpu_frame_from_planes(
    extent: MacosPixelExtent,
    fourcc: u32,
    color: MacosCaptureColorimetry,
    planes: Vec<(MacosPixelExtent, usize, Vec<u8>)>,
) -> hypercolor_macos_capture::MacosCaptureFrame {
    let descriptors = planes
        .iter()
        .enumerate()
        .map(|(index, (extent, stride, bytes))| MacosRawCapturePlane {
            index: u32::try_from(index).expect("fixture plane index fits"),
            extent: *extent,
            bytes_per_row: *stride,
            length_bytes: u64::try_from(bytes.len()).expect("fixture plane length fits"),
        })
        .collect::<Vec<_>>();
    let allocation_bytes = descriptors.iter().map(|plane| plane.length_bytes).sum();
    let surface = MacosCaptureSurface::new_cpu_fixture(
        7,
        allocation_bytes,
        99,
        planes
            .into_iter()
            .map(|(_, _, bytes)| Arc::<[u8]>::from(bytes))
            .collect(),
    )
    .expect("CPU fixture surface should be valid");
    let sample = MacosRawCaptureSample {
        frame: Some(MacosRawCompleteFrame {
            storage_extent: extent,
            planes: descriptors,
            pixel_format_fourcc: fourcc,
            color,
            cursor_composed: false,
            surface,
        }),
        attachments: MacosRawFrameAttachments {
            status: MacosAttachment::Value(0),
            display_time: MacosAttachment::Value(1),
            display_scale_factor: MacosAttachment::Value(1.0),
            content_scale: MacosAttachment::Value(1.0),
            content_rect: MacosAttachment::Value(point_rect(
                0.0,
                0.0,
                f64::from(extent.width),
                f64::from(extent.height),
            )),
            dirty_rects: MacosAttachment::Missing,
            screen_rect: MacosAttachment::Missing,
            bounding_rect: MacosAttachment::Missing,
        },
    };
    decode_frame(&mut MacosFrameDecoder::new(1), sample)
}

fn decoded_pixel(frame: &hypercolor_macos_capture::MacosCaptureFrame, x: u32, y: u32) -> [f32; 4] {
    frame
        .with_cpu_source(|source| source.sample_rgba32f(x, y))
        .expect("CPU source should map")
        .expect("fixture pixel should decode")
}

fn read_rgba32f(bytes: &[u8]) -> [f32; 4] {
    std::array::from_fn(|channel| {
        let start = channel * 4;
        f32::from_le_bytes(
            bytes[start..start + 4]
                .try_into()
                .expect("RGBA32Float channel has four bytes"),
        )
    })
}

fn assert_rgba_close(actual: [f32; 4], expected: [f32; 4]) {
    for (channel, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() <= 1.0e-6,
            "channel {channel}: expected {expected}, got {actual}"
        );
    }
}

fn complete_frame_mut(sample: &mut MacosRawCaptureSample) -> &mut MacosRawCompleteFrame {
    sample.frame.as_mut().expect("fixture frame should exist")
}

fn decode_frame(
    decoder: &mut MacosFrameDecoder,
    sample: MacosRawCaptureSample,
) -> hypercolor_macos_capture::MacosCaptureFrame {
    match decoder.decode(sample).expect("sample should decode") {
        MacosFrameEvent::Frame(frame) => *frame,
        MacosFrameEvent::Lifecycle(status) => panic!("expected frame, got {status:?}"),
        MacosFrameEvent::RecoverableError(error) => {
            panic!("expected frame, got recoverable error: {error}")
        }
    }
}

fn decode_error(sample: MacosRawCaptureSample) -> MacosCaptureError {
    MacosFrameDecoder::new(1)
        .decode(sample)
        .expect_err("fixture should fail validation")
}

fn packed_planes(bytes_per_pixel: usize) -> Vec<MacosRawCapturePlane> {
    let stride = 8 * bytes_per_pixel;
    vec![MacosRawCapturePlane {
        index: 0,
        extent: pixel_extent(8, 6),
        bytes_per_row: stride,
        length_bytes: (stride * 6) as u64,
    }]
}

fn yuv420_planes() -> Vec<MacosRawCapturePlane> {
    vec![
        MacosRawCapturePlane {
            index: 0,
            extent: pixel_extent(8, 6),
            bytes_per_row: 8,
            length_bytes: 48,
        },
        MacosRawCapturePlane {
            index: 1,
            extent: pixel_extent(4, 3),
            bytes_per_row: 8,
            length_bytes: 24,
        },
    ]
}

fn yuv44410_planes() -> Vec<MacosRawCapturePlane> {
    vec![
        MacosRawCapturePlane {
            index: 0,
            extent: pixel_extent(8, 6),
            bytes_per_row: 16,
            length_bytes: 96,
        },
        MacosRawCapturePlane {
            index: 1,
            extent: pixel_extent(8, 6),
            bytes_per_row: 32,
            length_bytes: 192,
        },
    ]
}

fn surface_for(planes: &[MacosRawCapturePlane]) -> MacosCaptureSurface {
    let allocation = planes.iter().map(|plane| plane.length_bytes).sum();
    MacosCaptureSurface::new_fixture(7, allocation, 99).expect("fixture surface should be valid")
}

fn rgb_color() -> MacosCaptureColorimetry {
    MacosCaptureColorimetry {
        primaries: MacosColorPrimaries::Srgb,
        transfer: MacosTransferFunction::Srgb,
        matrix: None,
        range: MacosColorRange::Full,
        chroma_location: None,
    }
}

fn yuv_color(range: MacosColorRange) -> MacosCaptureColorimetry {
    MacosCaptureColorimetry {
        primaries: MacosColorPrimaries::Rec2020,
        transfer: MacosTransferFunction::Pq,
        matrix: Some(MacosYuvMatrix::Bt2020),
        range,
        chroma_location: Some(MacosChromaLocation::Left),
    }
}

fn yuv_color_for(
    range: MacosColorRange,
    matrix: MacosYuvMatrix,
    chroma_location: MacosChromaLocation,
) -> MacosCaptureColorimetry {
    MacosCaptureColorimetry {
        primaries: MacosColorPrimaries::Rec2020,
        transfer: MacosTransferFunction::Pq,
        matrix: Some(matrix),
        range,
        chroma_location: Some(chroma_location),
    }
}

fn hdr_rgb_color() -> MacosCaptureColorimetry {
    MacosCaptureColorimetry {
        primaries: MacosColorPrimaries::DisplayP3,
        transfer: MacosTransferFunction::Linear,
        matrix: None,
        range: MacosColorRange::Full,
        chroma_location: None,
    }
}

fn hdr_rgb_metadata(format: MacosCapturePixelFormat) -> MacosDeliveredFrameMetadata {
    MacosDeliveredFrameMetadata::new(format, hdr_rgb_color(), Some(203.0), Some(4.0))
        .expect("HDR RGB metadata should validate")
}

fn configured_hdr(format: MacosCapturePixelFormat) -> MacosConfiguredStream {
    MacosConfiguredStream {
        requested_dynamic_range: MacosCaptureDynamicRange::Hdr,
        requested_preset: MacosStreamPreset::CaptureHdrStreamCanonicalDisplay,
        configured_dynamic_range: MacosCaptureDynamicRange::Hdr,
        configured_pixel_format: format,
        configured_color_range: match format {
            MacosCapturePixelFormat::Yuv420VideoRange => MacosColorRange::Video,
            _ => MacosColorRange::Full,
        },
    }
}

const fn absent_tahoe_probes() -> MacosTahoeRuntimeProbes {
    MacosTahoeRuntimeProbes {
        content_tone_mapping_info_symbol: MacosRuntimeCapability::Absent,
        screenshot_configuration_class: MacosRuntimeCapability::Absent,
        screenshot_dynamic_range_selector: MacosRuntimeCapability::Absent,
        screenshot_capture_selector: MacosRuntimeCapability::Absent,
    }
}

const fn absent_tahoe_probes_with_screenshot_types() -> MacosTahoeRuntimeProbes {
    MacosTahoeRuntimeProbes {
        content_tone_mapping_info_symbol: MacosRuntimeCapability::Absent,
        screenshot_configuration_class: MacosRuntimeCapability::Present,
        screenshot_dynamic_range_selector: MacosRuntimeCapability::Present,
        screenshot_capture_selector: MacosRuntimeCapability::Absent,
    }
}

fn pixel_extent(width: u32, height: u32) -> MacosPixelExtent {
    MacosPixelExtent::new(width, height).expect("fixture extent should be valid")
}

fn pixel_rect(x: i64, y: i64, width: u32, height: u32) -> MacosPixelRect {
    MacosPixelRect::new(x, y, width, height).expect("fixture pixel rect should be valid")
}

fn point_rect(x: f64, y: f64, width: f64, height: f64) -> MacosPointRect {
    MacosPointRect::new(x, y, width, height).expect("fixture point rect should be valid")
}
