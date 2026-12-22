//! Streaming format detection and thumbnail decoding for file-backed assets.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use image::GenericImageView;

use struson::reader::{JsonReader, JsonStreamReader, ReaderSettings};
use tempfile::NamedTempFile;

use crate::effect::media::animation_info;

use super::{
    AssetLibraryError, AssetScanStatus, AssetTypeHint, ScannedMetadata, StreamUrlPolicy, is_png,
    is_thumbnail_source, sniff_binary_mime, stream_url_from_bytes_with_policy,
};
const MAX_STREAM_DESCRIPTOR_BYTES: u64 = 1024 * 1024;

fn is_lottie_file(spool: &NamedTempFile, hinted: bool) -> anyhow::Result<bool> {
    let mut file = spool.reopen()?;
    let mut reader = JsonStreamReader::new_custom(
        BufReader::new(spool.reopen()?),
        ReaderSettings {
            track_path: false,
            max_nesting_depth: Some(127),
            restrict_number_values: false,
            ..ReaderSettings::default()
        },
    );
    if hinted {
        reader.skip_value()?;
    } else {
        reader.begin_object()?;
        let (mut version, mut layers) = (false, false);
        while reader.has_next()? {
            if !(version && layers) {
                // Only the keys "v" and "layers" matter. Even when fully escaped,
                // either fits in 38 bytes including quotes. Let the streaming
                // parser skip arbitrary other keys without allocating them.
                let offset = reader
                    .current_position(false)
                    .data_pos
                    .expect("file reader byte position");
                file.seek(SeekFrom::Start(offset))?;
                let mut key = [0_u8; 38];
                let count = file.read(&mut key)?;
                if let Some(Ok(key)) = serde_json::Deserializer::from_slice(&key[..count])
                    .into_iter::<String>()
                    .next()
                {
                    version |= key == "v";
                    layers |= key == "layers";
                }
            }
            reader.skip_name()?;
            reader.skip_value()?;
        }
        reader.end_object()?;
        if !(version && layers) {
            return Ok(false);
        }
    }
    reader.consume_trailing_whitespace()?;
    Ok(true)
}

pub(super) fn detect_upload_mime(
    spool: &NamedTempFile,
    hint: Option<AssetTypeHint>,
    policy: &StreamUrlPolicy,
) -> anyhow::Result<String> {
    let is_lottie = |hinted| match is_lottie_file(spool, hinted) {
        Err(error)
            if error
                .downcast_ref::<struson::reader::ReaderError>()
                .is_some_and(|e| !e.is_io()) =>
        {
            Ok(false)
        }
        result => result,
    };
    if hint == Some(AssetTypeHint::Lottie) && is_lottie(true)? {
        return Ok("application/json".into());
    }
    let mut file = spool.reopen()?;
    let size = file.metadata()?.len();
    if hint == Some(AssetTypeHint::Stream) && size <= MAX_STREAM_DESCRIPTOR_BYTES {
        let mut text = Vec::new();
        (&mut file)
            .take(MAX_STREAM_DESCRIPTOR_BYTES + 1)
            .read_to_end(&mut text)?;
        if stream_url_from_bytes_with_policy(&text, policy).is_some() {
            return Ok("application/vnd.hypercolor.stream-url".into());
        }
    }
    file.rewind()?;
    let mut prefix = [0; 12];
    let count = file.read(&mut prefix)?;
    if let Some(mut mime) = sniff_binary_mime(&prefix[..count]) {
        if is_png(&prefix[..count]) && png_is_animated(&mut file)? {
            mime = "image/apng".into();
        }
        return Ok(mime);
    }
    if hint != Some(AssetTypeHint::Lottie) && is_lottie(false)? {
        return Ok("application/json".into());
    }
    if hint == Some(AssetTypeHint::Stream) && size > MAX_STREAM_DESCRIPTOR_BYTES {
        return Err(AssetLibraryError::HardCapExceeded {
            byte_len: size,
            hard_cap_bytes: MAX_STREAM_DESCRIPTOR_BYTES,
        }
        .into());
    }
    anyhow::bail!("unsupported or unverifiable file signature")
}

pub(super) fn scan_file_as(
    file: &mut File,
    mime_type: String,
    thumbnail_size: u32,
    preview_budget: u64,
) -> anyhow::Result<(ScannedMetadata, Option<image::DynamicImage>)> {
    let mut scan = ScannedMetadata {
        status: AssetScanStatus::Ready,
        mime_type,
        intrinsic_width: None,
        intrinsic_height: None,
        duration_us: None,
        frame_count: None,
    };
    file.rewind()?;
    if let Some(animation) = animation_info(BufReader::new(&mut *file), &scan.mime_type) {
        scan.frame_count = Some(animation.frame_count);
        scan.duration_us = animation.duration_us;
    }
    let thumbnail = if is_thumbnail_source(&scan.mime_type) {
        file.rewind()?;
        if file.metadata()?.len() > preview_budget {
            let (width, height) = image_dimensions(file, &scan.mime_type).map_err(|e| {
                image::ImageError::Decoding(image::error::DecodingError::new(
                    image::error::ImageFormatHint::Unknown,
                    e,
                ))
            })?;
            scan.intrinsic_width = Some(width);
            scan.intrinsic_height = Some(height);
            scan.status = AssetScanStatus::Unscanned;
            return Ok((scan, None));
        }
        let image = image::ImageReader::new(BufReader::new(file))
            .with_guessed_format()?
            .decode()?;
        let (width, height) = image.dimensions();
        scan.intrinsic_width = Some(width);
        scan.intrinsic_height = Some(height);
        Some(image.thumbnail(thumbnail_size, thumbnail_size))
    } else {
        None
    };
    Ok((scan, thumbnail))
}

fn image_dimensions(file: &mut File, mime: &str) -> anyhow::Result<(u32, u32)> {
    let mut reader = BufReader::new(file);
    if mime != "image/jpeg" {
        let size = imagesize::reader_size(reader)?;
        return Ok((size.width.try_into()?, size.height.try_into()?));
    }

    // JPEG permits arbitrary FF fill before each marker. Only a start-of-frame
    // segment carries dimensions, so skip over metadata by its encoded length.
    let mut word = [0; 2];
    reader.read_exact(&mut word)?;
    anyhow::ensure!(word == [0xff, 0xd8], "invalid JPEG signature");
    loop {
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        anyhow::ensure!(byte == [0xff], "invalid JPEG marker");
        loop {
            let buffer = reader.fill_buf()?;
            anyhow::ensure!(!buffer.is_empty(), "missing JPEG frame header");
            let fill = buffer.iter().take_while(|&&value| value == 0xff).count();
            let found = fill < buffer.len();
            reader.consume(fill);
            if found {
                break;
            }
        }
        reader.read_exact(&mut byte)?;
        match byte[0] {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let mut header = [0; 7];
                reader.read_exact(&mut header)?;
                let height = u16::from_be_bytes([header[3], header[4]]);
                let width = u16::from_be_bytes([header[5], header[6]]);
                return Ok((width.into(), height.into()));
            }
            0x01 | 0xd0..=0xd7 => continue, // standalone markers
            0x00 | 0xd8..=0xda => anyhow::bail!("missing JPEG frame header"),
            _ => {
                reader.read_exact(&mut word)?;
                let size = u16::from_be_bytes(word);
                anyhow::ensure!(size >= 2, "invalid JPEG segment length");
                reader.seek_relative(i64::from(size - 2))?;
            }
        }
    }
}

pub(super) fn png_is_animated(file: &mut File) -> std::io::Result<bool> {
    file.seek(SeekFrom::Start(8))?;
    let length = file.metadata()?.len();
    loop {
        let mut header = [0_u8; 8];
        if let Err(error) = file.read_exact(&mut header) {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                return Ok(false);
            }
            return Err(error);
        }
        let chunk_len = u32::from_be_bytes(header[..4].try_into().expect("four-byte chunk length"));
        let end = file
            .stream_position()?
            .saturating_add(u64::from(chunk_len))
            .saturating_add(4);
        if end > length {
            return Ok(false);
        }
        if &header[4..] == b"acTL" {
            return Ok(true);
        }
        if &header[4..] == b"IDAT" {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(end))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageFormat;

    #[test]
    fn ordinary_camera_jpeg_fits_its_encoded_preview_budget() {
        let mut random = 1_u32;
        let pixels = image::RgbImage::from_fn(1400, 1200, |_, _| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            let [r, g, b, _] = random.to_ne_bytes();
            image::Rgb([r, g, b])
        });
        let mut file = tempfile::tempfile().expect("tempfile");
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 90)
            .encode_image(&pixels)
            .expect("JPEG");
        let length = file.metadata().expect("metadata").len();
        assert!(length > 1024 * 1024);
        let (scan, thumbnail) =
            scan_file_as(&mut file, "image/jpeg".into(), 32, 2 * length).expect("scan camera JPEG");
        assert_eq!(scan.status, AssetScanStatus::Ready);
        assert!(thumbnail.is_some());
    }

    #[test]
    fn preview_budget_keeps_the_image_with_dimensions() {
        let mut file = tempfile::tempfile().expect("tempfile");
        image::DynamicImage::new_rgb8(5, 7)
            .write_to(&mut file, ImageFormat::Jpeg)
            .expect("encode JPEG");
        // FF fill between SOI and the next marker is legal.
        file.rewind().expect("rewind");
        let mut jpeg = Vec::new();
        file.read_to_end(&mut jpeg).expect("read encoded photo");
        jpeg.insert(2, 0xff);
        file.rewind().expect("rewind");
        std::io::Write::write_all(&mut file, &jpeg).expect("write filled JPEG");
        let (scan, thumbnail) =
            scan_file_as(&mut file, "image/jpeg".into(), 32, 32).expect("retain image metadata");
        assert_eq!(scan.intrinsic_width, Some(5));
        assert_eq!(scan.intrinsic_height, Some(7));
        assert_eq!(scan.status, AssetScanStatus::Unscanned);
        assert!(thumbnail.is_none());
    }
}
