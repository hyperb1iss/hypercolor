use pipewire::spa::{
    self,
    pod::{
        ChoiceValue, Object, Pod, PropertyFlags, Value, builder::Builder,
        deserialize::PodDeserializer,
    },
    utils::{Choice, ChoiceEnum},
};

use super::{StreamFormats, serialize_buffer_contract, serialize_object};
use crate::{
    CaptureFormatRequest, DmaBufFormat, FormatEvent, FormatFault, FormatOffer, PackedVideoFormat,
};

const TILED: u64 = 0x0300_0000_0000_0010;

fn formats() -> StreamFormats {
    StreamFormats::new(&[
        DmaBufFormat {
            format: PackedVideoFormat::Bgrx,
            modifiers: vec![TILED, 0],
        },
        DmaBufFormat {
            format: PackedVideoFormat::Bgra,
            modifiers: vec![0],
        },
        DmaBufFormat {
            format: PackedVideoFormat::Rgbx,
            modifiers: vec![],
        },
    ])
}

fn request() -> FormatOffer {
    FormatOffer::new(CaptureFormatRequest {
        width: 1920,
        height: 1080,
        target_fps: 60,
    })
    .expect("valid capture request")
}

fn object(bytes: &[u8]) -> Object {
    let (_, Value::Object(object)) =
        PodDeserializer::deserialize_any_from(bytes).expect("serialized SPA object")
    else {
        panic!("expected a SPA object")
    };
    object
}

fn producer(offer: &[u8], modifier: Value) -> Vec<u8> {
    let mut pod = object(offer);
    let property = pod
        .properties
        .iter_mut()
        .find(|property| property.key == spa::sys::SPA_FORMAT_VIDEO_modifier)
        .expect("DMA-BUF modifier property");
    property.value = modifier;
    property.flags = PropertyFlags::MANDATORY;
    serialize_object(pod, "producer format").expect("producer pod")
}

/// Exercise SPA's actual intersection and fixation rules without opening a stream.
fn fixate(offer: &[u8], producer: &[u8]) -> Option<Vec<u8>> {
    let offer = Pod::from_bytes(offer).expect("consumer pod");
    let producer = Pod::from_bytes(producer).expect("producer pod");
    let mut bytes = vec![0; 4096];
    let builder = Builder::new(&mut bytes);
    let mut result = std::ptr::null_mut();
    // SAFETY: the input pods live through the call, and the builder exclusively
    // owns the output backing storage until fixation is complete.
    let code = unsafe {
        spa::sys::spa_pod_filter(
            builder.as_raw_ptr(),
            &raw mut result,
            producer.as_raw_ptr(),
            offer.as_raw_ptr(),
        )
    };
    if code < 0 {
        return None;
    }
    assert!(!result.is_null());
    // SAFETY: a successful filter returned a writable pod inside the live builder.
    assert_eq!(unsafe { spa::sys::spa_pod_fixate(result) }, 0);
    Some(bytes)
}

#[test]
fn shared_memory_intersects_a_producer_offering_only_three_byte_pixels() {
    let state = StreamFormats::new(&[]);
    let offers = state.offers(&request()).expect("shared memory offer");
    let [shm] = offers.as_slice() else {
        panic!("expected a single shared memory offer")
    };
    for (id, expected) in [
        (spa::sys::SPA_VIDEO_FORMAT_RGB, PackedVideoFormat::Rgb),
        (spa::sys::SPA_VIDEO_FORMAT_BGR, PackedVideoFormat::Bgr),
    ] {
        let mut source = object(shm);
        source
            .properties
            .iter_mut()
            .find(|property| property.key == spa::sys::SPA_FORMAT_VIDEO_format)
            .expect("video format property")
            .value = Value::Id(spa::utils::Id(id));
        let source = serialize_object(source, "producer format").expect("producer pod");
        let fixed = fixate(shm, &source).expect("packed shared memory intersection");
        let Some(FormatEvent::Negotiated(format)) = state.receive(Pod::from_bytes(&fixed)) else {
            panic!("shared memory format rejected")
        };
        assert_eq!(format.format, expected);
        assert_eq!(state.dma_buf(), None);
    }
}

#[test]
fn modifier_offers_stay_paired_with_their_format_and_wait_for_the_allocator() {
    let state = formats();
    let offers = state.offers(&request()).expect("offers serialize");
    assert_eq!(offers.len(), 3);
    let [bgrx, bgra, shm] = offers.as_slice() else {
        unreachable!()
    };
    let provisional = fixate(bgrx, bgrx).expect("DMA-BUF intersection");
    assert_eq!(state.receive(Pod::from_bytes(&provisional)), None);
    assert_eq!(state.dma_buf(), None);
    assert!(fixate(bgrx, shm).is_none());
    assert!(fixate(bgrx, bgra).is_none());
    assert!(fixate(bgra, &producer(bgra, Value::Long(TILED.cast_signed()))).is_none());

    for modifier in [TILED, 0] {
        let fixed = fixate(bgrx, &producer(bgrx, Value::Long(modifier.cast_signed())))
            .expect("producer selected a supported modifier");
        let Some(FormatEvent::Negotiated(format)) = state.receive(Pod::from_bytes(&fixed)) else {
            panic!("supported DMA-BUF format rejected")
        };
        assert_eq!(format.format, PackedVideoFormat::Bgrx);
        assert_eq!((format.width, format.height), (1920, 1080));
        let layout = state.dma_buf().expect("fixed DMA-BUF layout");
        assert_eq!(layout.modifier, modifier);
        assert_eq!(layout.format, format);
    }
}

#[test]
fn rejected_or_removed_formats_do_not_leak_a_stale_modifier() {
    let state = formats();
    let offers = state.offers(&request()).expect("offers serialize");
    let valid = fixate(&offers[0], &producer(&offers[0], Value::Long(0))).expect("linear");
    for malformed in [Value::Long(-1), Value::Int(0)] {
        state.receive(Pod::from_bytes(&valid));
        assert!(state.dma_buf().is_some());
        let bad = producer(&valid, malformed);
        assert_eq!(
            state.receive(Pod::from_bytes(&bad)),
            Some(FormatEvent::Invalid(FormatFault::InvalidRawVideo))
        );
        assert_eq!(state.dma_buf(), None);
    }
    state.receive(Pod::from_bytes(&valid));
    assert_eq!(state.receive(None), Some(FormatEvent::Removed));
    assert_eq!(state.dma_buf(), None);
}

#[test]
fn import_failure_switches_once_and_future_updates_only_offer_shared_memory() {
    let state = formats();
    let offers = state.offers(&request()).expect("offers serialize");
    let dma = fixate(&offers[0], &producer(&offers[0], Value::Long(0))).expect("linear");
    let shared = fixate(&offers[2], &offers[2]).expect("shared memory");
    state.receive(Pod::from_bytes(&dma));
    assert!(state.request_shared_memory());
    assert_eq!(state.dma_buf(), None);
    assert_eq!(state.receive(None), None);
    assert_eq!(state.receive(Pod::from_bytes(&dma)), None);
    assert_eq!(state.dma_buf(), None);
    assert!(!state.request_shared_memory());
    assert!(matches!(
        state.receive(Pod::from_bytes(&shared)),
        Some(FormatEvent::Negotiated(_))
    ));
    assert_eq!(state.receive(None), Some(FormatEvent::Removed));
    assert_eq!(state.offers(&request()).expect("retry offer"), offers[2..]);
    assert!(matches!(
        state.receive(Pod::from_bytes(&dma)),
        Some(FormatEvent::Invalid(_))
    ));
}

#[test]
fn buffer_contract_selects_one_memory_class_and_keeps_crop_and_transform() {
    let state = formats();
    let offers = state.offers(&request()).expect("offers serialize");
    let fixed = fixate(&offers[0], &producer(&offers[0], Value::Long(0))).expect("linear");
    let Some(FormatEvent::Negotiated(format)) = state.receive(Pod::from_bytes(&fixed)) else {
        panic!("missing fixed format")
    };
    for (dma, expected_mask) in [
        (true, 1 << spa::sys::SPA_DATA_DmaBuf),
        (
            false,
            (1 << spa::sys::SPA_DATA_MemPtr) | (1 << spa::sys::SPA_DATA_MemFd),
        ),
    ] {
        let params = serialize_buffer_contract(format, dma).expect("buffer contract");
        assert_eq!(params.len(), 3);
        let buffers = object(&params[0]);
        let value = |key| {
            buffers
                .properties
                .iter()
                .find(|prop| prop.key == key)
                .map(|prop| &prop.value)
        };
        let Some(Value::Choice(ChoiceValue::Int(Choice(_, ChoiceEnum::Flags { default, flags })))) =
            value(spa::sys::SPA_PARAM_BUFFERS_dataType)
        else {
            panic!("missing memory flags")
        };
        assert!(flags.is_empty());
        assert_eq!(*default, expected_mask);
        let Some(Value::Choice(ChoiceValue::Int(Choice(_, ChoiceEnum::Range { max, .. })))) =
            value(spa::sys::SPA_PARAM_BUFFERS_buffers)
        else {
            panic!("missing video pool size range")
        };
        assert_eq!(usize::try_from(*max), Ok(crate::MAX_VIDEO_BUFFERS));
        assert_eq!(value(spa::sys::SPA_PARAM_BUFFERS_stride).is_none(), dma);
        assert_eq!(value(spa::sys::SPA_PARAM_BUFFERS_size).is_none(), dma);
        assert_eq!(
            value(spa::sys::SPA_PARAM_BUFFERS_blocks),
            Some(&Value::Int(1))
        );
    }
}

#[test]
fn shared_memory_intersects_padded_rgb_rows_and_rejects_short_buffers() {
    use spa::pod::Property;

    let format = crate::NegotiatedVideoFormat {
        width: 1366,
        height: 768,
        format: PackedVideoFormat::Rgb,
        framerate: crate::VideoFraction {
            numerator: 60,
            denominator: 1,
        },
    };
    let params = serialize_buffer_contract(format, false).expect("shared memory contract");
    let intersects = |stride, size| {
        let source = Object {
            type_: spa::utils::SpaTypes::ObjectParamBuffers.as_raw(),
            id: spa::param::ParamType::Buffers.as_raw(),
            properties: vec![
                Property::new(spa::sys::SPA_PARAM_BUFFERS_buffers, Value::Int(4)),
                Property::new(spa::sys::SPA_PARAM_BUFFERS_blocks, Value::Int(1)),
                Property::new(spa::sys::SPA_PARAM_BUFFERS_size, Value::Int(size)),
                Property::new(spa::sys::SPA_PARAM_BUFFERS_stride, Value::Int(stride)),
                Property::new(
                    spa::sys::SPA_PARAM_BUFFERS_dataType,
                    Value::Choice(ChoiceValue::Int(Choice(
                        spa::utils::ChoiceFlags::empty(),
                        ChoiceEnum::Flags {
                            default: 1 << spa::sys::SPA_DATA_MemFd,
                            flags: vec![],
                        },
                    ))),
                ),
            ],
        };
        let source = serialize_object(source, "producer buffers").expect("producer pod");
        fixate(&params[0], &source).is_some()
    };

    // A 1366-pixel RGB row occupies 4098 bytes, or 4100 with four-byte alignment.
    assert!(intersects(4098, 3_147_264));
    assert!(intersects(4100, 3_148_800));
    assert!(!intersects(4097, 3_148_800));
    assert!(!intersects(4098, 3_147_263));
}
