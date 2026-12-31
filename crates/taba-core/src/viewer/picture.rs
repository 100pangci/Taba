use super::Viewer;
use crate::{Code, Control, Error, Result};
use std::io::Read;

#[cfg(feature = "viewer-images")]
use std::io::{BufReader, Cursor, Seek, SeekFrom};

const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;
#[cfg(feature = "viewer-images")]
const MAX_COMPRESSED_BYTES: u64 = 24 * 1024 * 1024;
const MAX_SOURCE_EDGE: u32 = 16_384;
const MAX_SOURCE_PIXELS: u64 = 12_000_000;
#[cfg(feature = "viewer-images")]
const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;
#[cfg(feature = "viewer-images")]
const MAX_RENDER_EDGE: u32 = 4_096;
#[cfg(feature = "viewer-images")]
const MAX_RENDER_PIXELS: u64 = 4_194_304;

#[derive(Clone, Debug, serde::Serialize)]
pub struct PictureInfo {
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Row-major BGRA bytes with straight, unpremultiplied alpha.
    pub bgra: Vec<u8>,
}

impl Viewer {
    pub fn picture_info(&self, c: &Control) -> Result<Option<PictureInfo>> {
        let size = self.size();
        self.read_checked(c, |file| {
            let bytes = read_picture_header(file, size, c)?;
            parse_picture_info(&bytes, size, c)
        })
    }

    #[cfg(feature = "viewer-images")]
    pub fn render_picture(
        &self,
        rotation: u8,
        max_width: u32,
        max_height: u32,
        c: &Control,
    ) -> Result<Picture> {
        if rotation > 3 {
            return Err(Error::option("viewer.picture_rotation"));
        }
        if max_width == 0 || max_height == 0 {
            return Err(Error::option("viewer.bounds"));
        }

        let size = self.size();
        if size > MAX_COMPRESSED_BYTES {
            return Err(limit_error());
        }

        self.read_checked(c, |file| {
            let mut bytes = read_picture_header(file, size, c)?;
            let info = parse_picture_info(&bytes, size, c)?.ok_or_else(format_error)?;
            fill_input(file, &mut bytes, size, c)?;

            let format = match info.format.as_str() {
                "PNG" => image::ImageFormat::Png,
                "JPEG" => image::ImageFormat::Jpeg,
                "WebP" => image::ImageFormat::WebP,
                _ => return Err(format_error()),
            };

            let interrupted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let source = CancellableReader {
                inner: Cursor::new(bytes.as_slice()),
                control: c,
                interrupted: std::sync::Arc::clone(&interrupted),
            };
            let mut reader = image::ImageReader::with_format(BufReader::new(source), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_SOURCE_EDGE);
            limits.max_image_height = Some(MAX_SOURCE_EDGE);
            limits.max_alloc = Some(MAX_DECODE_ALLOC);
            reader.limits(limits);
            let decoded = reader.decode();
            if interrupted.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Error::cancelled());
            }
            let decoded = decoded.map_err(map_image_error)?;
            c.check()?;

            let source = decoded.into_rgba8();
            let (source_width, source_height) = source.dimensions();
            validate_dimensions(source_width, source_height)?;
            let (rotated_width, rotated_height) = if rotation % 2 == 0 {
                (source_width, source_height)
            } else {
                (source_height, source_width)
            };
            let (width, height) =
                scaled_dimensions(rotated_width, rotated_height, max_width, max_height)?;
            let (resize_width, resize_height) = if rotation % 2 == 0 {
                (width, height)
            } else {
                (height, width)
            };
            let scaled = if (resize_width, resize_height) == source.dimensions() {
                source
            } else {
                image::imageops::resize(
                    &source,
                    resize_width,
                    resize_height,
                    image::imageops::FilterType::Triangle,
                )
            };
            c.check()?;

            let output_len = pixel_bytes(width, height)?;
            let mut bgra = Vec::new();
            bgra.try_reserve_exact(output_len)
                .map_err(|_| limit_error())?;
            bgra.resize(output_len, 0);
            let scaled_width = scaled.width();
            let scaled_height = scaled.height();
            for y in 0..scaled_height {
                c.check()?;
                for x in 0..scaled_width {
                    let (target_x, target_y) = match rotation {
                        0 => (x, y),
                        1 => (scaled_height - 1 - y, x),
                        2 => (scaled_width - 1 - x, scaled_height - 1 - y),
                        3 => (y, scaled_width - 1 - x),
                        _ => unreachable!(),
                    };
                    let target = ((target_y as usize * width as usize) + target_x as usize) * 4;
                    let pixel = scaled.get_pixel(x, y).0;
                    bgra[target] = pixel[2];
                    bgra[target + 1] = pixel[1];
                    bgra[target + 2] = pixel[0];
                    bgra[target + 3] = pixel[3];
                }
            }

            Ok(Picture {
                width,
                height,
                bgra,
            })
        })
    }
}

fn read_prefix(file: &mut std::fs::File, file_size: u64, cap: u64, c: &Control) -> Result<Vec<u8>> {
    let target = file_size.min(cap) as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(target).map_err(|_| limit_error())?;
    read_to_target(file, &mut bytes, target, c)?;
    Ok(bytes)
}

fn read_picture_header(file: &mut std::fs::File, file_size: u64, c: &Control) -> Result<Vec<u8>> {
    let mut bytes = read_prefix(file, file_size, 12, c)?;
    let possible_image = !bytes.is_empty()
        && (PNG_SIGNATURE.starts_with(&bytes)
            || JPEG_SIGNATURE.starts_with(&bytes)
            || bytes.starts_with(PNG_SIGNATURE)
            || bytes.starts_with(JPEG_SIGNATURE)
            || (bytes.starts_with(b"RIFF")
                && (bytes.len() < 12 || bytes.get(8..12) == Some(b"WEBP"))));
    if possible_image {
        let target = file_size.min(MAX_METADATA_BYTES) as usize;
        bytes
            .try_reserve_exact(target.saturating_sub(bytes.len()))
            .map_err(|_| limit_error())?;
        read_to_target(file, &mut bytes, target, c)?;
    }
    Ok(bytes)
}

#[cfg(feature = "viewer-images")]
fn fill_input(
    file: &mut std::fs::File,
    bytes: &mut Vec<u8>,
    file_size: u64,
    c: &Control,
) -> Result<()> {
    if file_size > MAX_COMPRESSED_BYTES {
        return Err(limit_error());
    }
    let target = usize::try_from(file_size).map_err(|_| limit_error())?;
    bytes
        .try_reserve_exact(target.saturating_sub(bytes.len()))
        .map_err(|_| limit_error())?;
    read_to_target(file, bytes, target, c)
}

fn read_to_target(
    file: &mut std::fs::File,
    bytes: &mut Vec<u8>,
    target: usize,
    c: &Control,
) -> Result<()> {
    let mut buffer = [0; 32 * 1024];
    while bytes.len() < target {
        c.check()?;
        let count = (target - bytes.len()).min(buffer.len());
        let read = file.read(&mut buffer[..count])?;
        if read == 0 {
            return Err(truncated_error());
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    Ok(())
}

fn parse_picture_info(bytes: &[u8], file_size: u64, c: &Control) -> Result<Option<PictureInfo>> {
    c.check()?;
    if bytes.is_empty() {
        return Ok(None);
    }
    if PNG_SIGNATURE.starts_with(bytes) && bytes.len() < PNG_SIGNATURE.len() {
        return Err(truncated_error());
    }
    if JPEG_SIGNATURE.starts_with(bytes) && bytes.len() < JPEG_SIGNATURE.len() {
        return Err(truncated_error());
    }
    if bytes.starts_with(b"RIFF") && bytes.len() < 12 {
        return Err(truncated_error());
    }

    if bytes.starts_with(PNG_SIGNATURE) {
        return parse_png(bytes, file_size).map(Some);
    }
    if bytes.starts_with(JPEG_SIGNATURE) {
        return parse_jpeg(bytes, file_size, c).map(Some);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return parse_webp(bytes, file_size).map(Some);
    }
    Ok(None)
}

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: &[u8; 2] = b"\xff\xd8";
fn parse_png(bytes: &[u8], file_size: u64) -> Result<PictureInfo> {
    ensure_available(bytes, 33, file_size)?;
    if read_be_u32(bytes, 8)? != 13 || &bytes[12..16] != b"IHDR" {
        return Err(format_error());
    }

    let width = read_be_u32(bytes, 16)?;
    let height = read_be_u32(bytes, 20)?;
    let depth = bytes[24];
    let color_type = bytes[25];
    let color = match color_type {
        0 if matches!(depth, 1 | 2 | 4 | 8 | 16) => "grayscale",
        2 if matches!(depth, 8 | 16) => "RGB",
        3 if matches!(depth, 1 | 2 | 4 | 8) => "indexed color",
        4 if matches!(depth, 8 | 16) => "grayscale + alpha",
        6 if matches!(depth, 8 | 16) => "RGBA",
        _ => return Err(format_error()),
    };
    validate_dimensions(width, height)?;

    Ok(PictureInfo {
        format: "PNG".into(),
        width,
        height,
        detail: format!("{depth}-bit, {color}"),
    })
}

fn parse_jpeg(bytes: &[u8], file_size: u64, c: &Control) -> Result<PictureInfo> {
    let mut offset = 2usize;
    while offset < bytes.len() {
        c.check()?;
        if bytes[offset] != 0xff {
            return Err(format_error());
        }
        while offset < bytes.len() && bytes[offset] == 0xff {
            offset += 1;
        }
        ensure_available(bytes, offset.saturating_add(1), file_size)?;
        let marker = bytes[offset];
        offset += 1;
        if marker == 0x00 {
            return Err(format_error());
        }
        if marker == 0xd9 || marker == 0xda {
            return Err(truncated_error());
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }

        ensure_available(bytes, offset.saturating_add(2), file_size)?;
        let segment_len = read_be_u16(bytes, offset)? as usize;
        if segment_len < 2 {
            return Err(format_error());
        }
        let segment_end = offset.checked_add(segment_len).ok_or_else(limit_error)?;
        ensure_available(bytes, segment_end, file_size)?;
        if is_start_of_frame(marker) {
            if segment_len < 8 {
                return Err(truncated_error());
            }
            let precision = bytes[offset + 2];
            let height = read_be_u16(bytes, offset + 3)? as u32;
            let width = read_be_u16(bytes, offset + 5)? as u32;
            let components = bytes[offset + 7];
            let required_len = 8usize
                .checked_add(usize::from(components).saturating_mul(3))
                .ok_or_else(limit_error)?;
            if components == 0 || segment_len < required_len {
                return Err(truncated_error());
            }
            validate_dimensions(width, height)?;
            let color = match components {
                1 => "grayscale",
                3 => "YCbCr/RGB",
                4 => "CMYK/YCCK",
                _ => "multi-component",
            };
            return Ok(PictureInfo {
                format: "JPEG".into(),
                width,
                height,
                detail: format!("{precision}-bit, {color}"),
            });
        }
        offset = segment_end;
    }
    if file_size > bytes.len() as u64 {
        Err(limit_error())
    } else {
        Err(truncated_error())
    }
}

fn is_start_of_frame(marker: u8) -> bool {
    matches!(
        marker,
        0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
    )
}

fn parse_webp(bytes: &[u8], file_size: u64) -> Result<PictureInfo> {
    ensure_available(bytes, 12, file_size)?;
    if &bytes[8..12] != b"WEBP" {
        return Err(format_error());
    }
    let riff_end = u64::from(read_le_u32(bytes, 4)?)
        .checked_add(8)
        .ok_or_else(limit_error)?;
    if riff_end < 20 {
        return Err(format_error());
    }
    if riff_end > file_size {
        return Err(truncated_error());
    }
    ensure_available(bytes, 20, file_size)?;

    let mut offset = 12usize;
    while (offset as u64).saturating_add(8) <= riff_end {
        ensure_available(bytes, offset.saturating_add(8), file_size)?;
        let kind = &bytes[offset..offset + 4];
        let chunk_size = read_le_u32(bytes, offset + 4)? as usize;
        let data_start = offset + 8;
        let data_end = data_start.checked_add(chunk_size).ok_or_else(limit_error)?;
        let padded_end = data_end
            .checked_add(chunk_size & 1)
            .ok_or_else(limit_error)?;
        if padded_end as u64 > riff_end {
            return Err(format_error());
        }
        ensure_available(bytes, padded_end, file_size)?;

        let info = match kind {
            b"VP8X" => {
                if chunk_size < 10 {
                    return Err(truncated_error());
                }
                let width = read_le_u24(bytes, data_start + 4)? + 1;
                let height = read_le_u24(bytes, data_start + 7)? + 1;
                let color = if bytes[data_start] & 0x10 != 0 {
                    "RGBA"
                } else {
                    "RGB"
                };
                Some((width, height, color))
            }
            b"VP8L" => {
                if chunk_size < 5 || bytes[data_start] != 0x2f {
                    return Err(format_error());
                }
                let width = 1
                    + u32::from(bytes[data_start + 1])
                    + (u32::from(bytes[data_start + 2] & 0x3f) << 8);
                let height = 1
                    + (u32::from(bytes[data_start + 2] >> 6) & 0x03)
                    + (u32::from(bytes[data_start + 3]) << 2)
                    + (u32::from(bytes[data_start + 4] & 0x0f) << 10);
                let color = if bytes[data_start + 4] & 0x10 != 0 {
                    "RGBA"
                } else {
                    "RGB"
                };
                Some((width, height, color))
            }
            b"VP8 " => {
                if chunk_size < 10 || bytes[data_start + 3..data_start + 6] != [0x9d, 0x01, 0x2a] {
                    return Err(format_error());
                }
                let width = u32::from(read_le_u16(bytes, data_start + 6)? & 0x3fff);
                let height = u32::from(read_le_u16(bytes, data_start + 8)? & 0x3fff);
                Some((width, height, "RGB"))
            }
            _ => None,
        };

        if let Some((width, height, color)) = info {
            validate_dimensions(width, height)?;
            return Ok(PictureInfo {
                format: "WebP".into(),
                width,
                height,
                detail: format!("8-bit, {color}"),
            });
        }
        offset = padded_end;
    }
    if riff_end > bytes.len() as u64 {
        Err(limit_error())
    } else {
        Err(format_error())
    }
}

fn ensure_available(bytes: &[u8], end: usize, file_size: u64) -> Result<()> {
    if end <= bytes.len() {
        Ok(())
    } else if file_size > bytes.len() as u64 {
        Err(limit_error())
    } else {
        Err(truncated_error())
    }
}

fn read_be_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let pair = bytes
        .get(offset..offset.saturating_add(2))
        .ok_or_else(truncated_error)?;
    Ok(u16::from_be_bytes([pair[0], pair[1]]))
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let word = bytes
        .get(offset..offset.saturating_add(4))
        .ok_or_else(truncated_error)?;
    Ok(u32::from_be_bytes([word[0], word[1], word[2], word[3]]))
}

fn read_le_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let pair = bytes
        .get(offset..offset.saturating_add(2))
        .ok_or_else(truncated_error)?;
    Ok(u16::from_le_bytes([pair[0], pair[1]]))
}

fn read_le_u24(bytes: &[u8], offset: usize) -> Result<u32> {
    let triplet = bytes
        .get(offset..offset.saturating_add(3))
        .ok_or_else(truncated_error)?;
    Ok(u32::from(triplet[0]) | (u32::from(triplet[1]) << 8) | (u32::from(triplet[2]) << 16))
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let word = bytes
        .get(offset..offset.saturating_add(4))
        .ok_or_else(truncated_error)?;
    Ok(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
}

fn validate_dimensions(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(format_error());
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > MAX_SOURCE_EDGE || height > MAX_SOURCE_EDGE || pixels > MAX_SOURCE_PIXELS {
        return Err(limit_error());
    }
    Ok(())
}

#[cfg(feature = "viewer-images")]
fn scaled_dimensions(
    source_width: u32,
    source_height: u32,
    max_width: u32,
    max_height: u32,
) -> Result<(u32, u32)> {
    let available_width = max_width.min(MAX_RENDER_EDGE);
    let available_height = max_height.min(MAX_RENDER_EDGE);
    let mut scale = f64::min(
        f64::from(available_width) / f64::from(source_width),
        f64::from(available_height) / f64::from(source_height),
    );
    let area = f64::from(source_width) * f64::from(source_height) * scale * scale;
    if area > MAX_RENDER_PIXELS as f64 {
        scale *= (MAX_RENDER_PIXELS as f64 / area).sqrt();
    }
    let width = (f64::from(source_width) * scale).floor().max(1.0) as u32;
    let height = (f64::from(source_height) * scale).floor().max(1.0) as u32;
    if width > available_width
        || height > available_height
        || u64::from(width) * u64::from(height) > MAX_RENDER_PIXELS
    {
        return Err(limit_error());
    }
    Ok((width, height))
}

#[cfg(feature = "viewer-images")]
fn pixel_bytes(width: u32, height: u32) -> Result<usize> {
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(limit_error)?;
    usize::try_from(bytes).map_err(|_| limit_error())
}

#[cfg(feature = "viewer-images")]
struct CancellableReader<'a> {
    inner: Cursor<&'a [u8]>,
    control: &'a Control,
    interrupted: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(feature = "viewer-images")]
impl CancellableReader<'_> {
    fn check(&self) -> std::io::Result<()> {
        if self.control.check().is_err() {
            self.interrupted
                .store(true, std::sync::atomic::Ordering::Relaxed);
            Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "image decode cancelled",
            ))
        } else {
            Ok(())
        }
    }
}

#[cfg(feature = "viewer-images")]
impl Read for CancellableReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.check()?;
        self.inner.read(buffer)
    }
}

#[cfg(feature = "viewer-images")]
impl Seek for CancellableReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.check()?;
        self.inner.seek(position)
    }
}

#[cfg(feature = "viewer-images")]
fn map_image_error(error: image::ImageError) -> Error {
    match error {
        image::ImageError::Limits(_) => limit_error(),
        image::ImageError::IoError(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
            truncated_error()
        }
        _ => Error::msg(Code::Corrupt, "viewer.decode"),
    }
}

fn format_error() -> Error {
    Error::msg(Code::Unsupported, "viewer.format")
}

fn truncated_error() -> Error {
    Error::msg(Code::Corrupt, "viewer.truncated")
}

fn limit_error() -> Error {
    Error::msg(Code::Limit, "viewer.picture_limit")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "viewer-images")]
    use image::ImageEncoder;
    use std::{fs, path::Path};

    fn write_file(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
    }

    fn viewer_for(bytes: &[u8], directory: &Path) -> Viewer {
        let path = directory.join("sample.image");
        write_file(&path, bytes);
        Viewer::disk(&path, &Control::default()).unwrap()
    }

    #[cfg(feature = "viewer-images")]
    fn png_sample() -> Vec<u8> {
        let mut encoded = Vec::new();
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(
                &[255, 0, 0, 255, 0, 255, 0, 128],
                2,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        encoded
    }

    #[cfg(feature = "viewer-images")]
    fn jpeg_sample() -> Vec<u8> {
        let mut encoded = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut encoded)
            .encode(
                &[240, 20, 40, 20, 220, 60, 40, 50, 230, 220, 210, 20],
                2,
                2,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        encoded
    }

    #[cfg(feature = "viewer-images")]
    fn webp_sample() -> Vec<u8> {
        let mut encoded = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(
                &[255, 0, 0, 255, 0, 255, 0, 128],
                2,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        encoded
    }

    #[cfg(feature = "viewer-images")]
    #[test]
    fn reports_metadata_for_supported_formats() {
        let directory = tempfile::tempdir().unwrap();
        let samples = [
            (png_sample(), "PNG", 2, 1, "RGBA"),
            (jpeg_sample(), "JPEG", 2, 2, "YCbCr/RGB"),
            (webp_sample(), "WebP", 2, 1, "RGBA"),
        ];
        for (bytes, format, width, height, color) in samples {
            let viewer = viewer_for(&bytes, directory.path());
            let info = viewer.picture_info(&Control::default()).unwrap().unwrap();
            assert_eq!(info.format, format);
            assert_eq!((info.width, info.height), (width, height));
            assert!(info.detail.contains(color), "{}", info.detail);
            assert!(serde_json::to_string(&info).is_ok());
        }
    }

    #[test]
    fn ignores_non_image_files() {
        let directory = tempfile::tempdir().unwrap();
        let viewer = viewer_for(b"plain text", directory.path());
        assert!(viewer.picture_info(&Control::default()).unwrap().is_none());
    }

    #[test]
    fn probes_only_a_short_prefix_for_non_images() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large-text.txt");
        fs::write(&path, b"ordinary text").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_METADATA_BYTES + 1)
            .unwrap();
        let mut file = fs::File::open(path).unwrap();
        let header =
            read_picture_header(&mut file, MAX_METADATA_BYTES + 1, &Control::default()).unwrap();
        assert_eq!(header.len(), 12);
    }

    #[test]
    fn rejects_truncated_headers_and_hostile_dimensions() {
        let directory = tempfile::tempdir().unwrap();
        let truncated = viewer_for(b"\x89PNG\r\n\x1a\n\x00\x00", directory.path());
        assert_eq!(
            truncated
                .picture_info(&Control::default())
                .unwrap_err()
                .code,
            Code::Corrupt
        );

        let mut hostile_png = vec![0; 33];
        hostile_png[..8].copy_from_slice(PNG_SIGNATURE);
        hostile_png[8..12].copy_from_slice(&13u32.to_be_bytes());
        hostile_png[12..16].copy_from_slice(b"IHDR");
        hostile_png[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        hostile_png[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        hostile_png[24] = 8;
        hostile_png[25] = 6;
        let hostile = viewer_for(&hostile_png, directory.path());
        assert_eq!(
            hostile.picture_info(&Control::default()).unwrap_err().code,
            Code::Limit
        );

        let truncated_webp = viewer_for(b"RIFF\x20\0\0\0WEBP", directory.path());
        assert_eq!(
            truncated_webp
                .picture_info(&Control::default())
                .unwrap_err()
                .code,
            Code::Corrupt
        );
    }

    #[cfg(feature = "viewer-images")]
    #[test]
    fn renders_rotation_upscale_and_straight_bgra() {
        let directory = tempfile::tempdir().unwrap();
        let viewer = viewer_for(&png_sample(), directory.path());
        let rotated = viewer.render_picture(1, 1, 2, &Control::default()).unwrap();
        assert_eq!((rotated.width, rotated.height), (1, 2));
        assert_eq!(rotated.bgra, [0, 0, 255, 255, 0, 255, 0, 128],);

        let enlarged = viewer.render_picture(0, 4, 4, &Control::default()).unwrap();
        assert_eq!((enlarged.width, enlarged.height), (4, 2));
        assert_eq!(enlarged.bgra.len(), 4 * 2 * 4);
    }

    #[cfg(feature = "viewer-images")]
    #[test]
    fn renders_jpeg_and_webp_with_bounded_outputs() {
        let directory = tempfile::tempdir().unwrap();
        for bytes in [jpeg_sample(), webp_sample()] {
            let viewer = viewer_for(&bytes, directory.path());
            let picture = viewer
                .render_picture(3, u32::MAX, u32::MAX, &Control::default())
                .unwrap();
            assert!(picture.width <= MAX_RENDER_EDGE);
            assert!(picture.height <= MAX_RENDER_EDGE);
            assert!(u64::from(picture.width) * u64::from(picture.height) <= MAX_RENDER_PIXELS);
            assert_eq!(
                picture.bgra.len(),
                pixel_bytes(picture.width, picture.height).unwrap()
            );
        }
    }

    #[cfg(feature = "viewer-images")]
    #[test]
    fn rejects_invalid_rotation_and_compressed_input_limit() {
        let directory = tempfile::tempdir().unwrap();
        let viewer = viewer_for(&png_sample(), directory.path());
        assert_eq!(
            viewer
                .render_picture(4, 20, 20, &Control::default())
                .unwrap_err()
                .code,
            Code::InvalidOption
        );

        let oversized_path = directory.path().join("oversized.image");
        let oversized_file = fs::File::create(&oversized_path).unwrap();
        oversized_file.set_len(MAX_COMPRESSED_BYTES + 1).unwrap();
        let oversized = Viewer::disk(&oversized_path, &Control::default()).unwrap();
        assert_eq!(
            oversized
                .render_picture(0, 20, 20, &Control::default())
                .unwrap_err()
                .code,
            Code::Limit
        );
    }

    #[cfg(feature = "viewer-images")]
    #[test]
    fn observes_cancellation_before_decode() {
        let directory = tempfile::tempdir().unwrap();
        let viewer = viewer_for(&png_sample(), directory.path());
        let control = Control::default();
        control.cancel();
        assert_eq!(
            viewer.render_picture(0, 20, 20, &control).unwrap_err().code,
            Code::Cancelled
        );
    }
}
