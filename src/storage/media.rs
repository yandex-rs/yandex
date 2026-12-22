//! Decode and verify originals, and apply the local file rules.

use std::io::Cursor;

use anyhow::{Context, Result, ensure};
use image::{
    AnimationDecoder, Frames, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use serde::{Deserialize, Serialize};

use super::Format;

const MAX_FILE_BYTES: usize = 128 * 1024 * 1024;
// Large enough for 108-megapixel phone photos and wide panoramas. Only one
// image is decoded at a time, so the allocation bound is the peak per check.
const MAX_SIDE: u32 = 32_768;
const MAX_PIXELS: u64 = 128 * 1024 * 1024;
const MAX_ALLOC: u64 = 1024 * 1024 * 1024;
const MAX_FRAMES: u64 = 256;
const MAX_ANIMATION_PIXELS: u64 = 64 * 1024 * 1024;

/// Local file rules, applied to the decoded raster rather than URL or response headers.
///
/// Empty allowlists accept all supported values. `allowed_types` refers to
/// still/animated raster structure, not semantic categories such as “photo”.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct FileRules {
    pub min_width: Option<u32>,
    pub max_width: Option<u32>,
    pub min_height: Option<u32>,
    pub max_height: Option<u32>,
    /// Case-insensitive format names (`png`, `jpeg`/`jpg`, `gif`, `webp`, `bmp`)
    /// or the corresponding image MIME types.
    #[serde(alias = "formats")]
    pub allowed_formats: Vec<String>,
    /// Case-insensitive `still` or `animated`.
    #[serde(alias = "types")]
    pub allowed_types: Vec<String>,
}

impl FileRules {
    /// Why a decoded image does not conform; empty when it does.
    fn mismatches(&self, image: &Inspection) -> Vec<String> {
        let mut reasons = Vec::new();
        for (name, actual, min, max) in [
            ("width", image.width, self.min_width, self.max_width),
            ("height", image.height, self.min_height, self.max_height),
        ] {
            if let Some(min) = min.filter(|min| actual < *min) {
                reasons.push(format!("{name} {actual} is below minimum {min}"));
            }
            if let Some(max) = max.filter(|max| actual > *max) {
                reasons.push(format!("{name} {actual} exceeds maximum {max}"));
            }
        }
        let format = image.format;
        if !self.allowed_formats.is_empty()
            && !self
                .allowed_formats
                .iter()
                .any(|name| format.is_named(name))
        {
            reasons.push(format!("format {} is not allowed", format.mime()));
        }
        let kind = image.image_type.as_str();
        if !self.allowed_types.is_empty()
            && !self
                .allowed_types
                .iter()
                .any(|allowed| allowed.trim().eq_ignore_ascii_case(kind))
        {
            reasons.push(format!("image type {kind} is not allowed"));
        }
        reasons
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageType {
    Still,
    Animated,
}

impl ImageType {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Animated => "animated",
        }
    }
}

#[derive(Debug)]
pub struct Inspection {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub image_type: ImageType,
    pub reasons: Vec<String>,
}

pub(super) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

pub(super) fn checked_dimensions(decoder: &impl ImageDecoder) -> Result<(u32, u32)> {
    let (width, height) = decoder.dimensions();
    ensure!(
        (1..=MAX_SIDE).contains(&width)
            && (1..=MAX_SIDE).contains(&height)
            && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "the image is {width}×{height}; at most {MAX_SIDE} pixels per side and {} megapixels are supported",
        MAX_PIXELS / 1_000_000
    );
    Ok((width, height))
}

fn decode_still(decoder: impl ImageDecoder) -> Result<()> {
    let size = decoder.total_bytes();
    ensure!(size <= MAX_ALLOC, "decoded image exceeds allocation limit");
    decoder.read_image(&mut vec![0; usize::try_from(size)?])?;
    Ok(())
}

fn count_frames(frames: Frames<'_>, (width, height): (u32, u32)) -> Result<u64> {
    let per_frame = u64::from(width) * u64::from(height);
    let budget = MAX_FRAMES.min(MAX_ANIMATION_PIXELS / per_frame);
    let mut count = 0;
    for frame in frames {
        ensure!(count < budget, "animation exceeds frame or canvas budget");
        frame?;
        count += 1;
    }
    ensure!(count > 0, "image has no decodable frames");
    Ok(count)
}

// The PNG image decoder can stop after the decoded pixels, before reading IEND.
// Check container framing and use acTL to verify we decoded every declared frame.
fn png_frames(mut chunks: &[u8]) -> Result<Option<u64>> {
    let mut declared_frames = None;
    let mut frame_controls = 0;
    loop {
        ensure!(chunks.len() >= 12, "PNG missing complete IEND chunk");
        let len = u32::from_be_bytes(chunks[..4].try_into()?) as usize;
        ensure!(len <= chunks.len() - 12, "truncated PNG chunk");
        match &chunks[4..8] {
            b"acTL" => {
                ensure!(len == 8 && declared_frames.is_none(), "invalid PNG acTL");
                let count = u64::from(u32::from_be_bytes(chunks[8..12].try_into()?));
                ensure!((1..=MAX_FRAMES).contains(&count), "invalid PNG frame count");
                declared_frames = Some(count);
            }
            b"fcTL" => {
                frame_controls += 1;
                ensure!(
                    len == 26 && declared_frames.is_some_and(|count| frame_controls <= count),
                    "invalid PNG frame control"
                );
            }
            b"IEND" => {
                ensure!(
                    chunks == b"\0\0\0\0IEND\xae\x42\x60\x82",
                    "invalid PNG IEND or trailing bytes"
                );
                ensure!(
                    frame_controls == declared_frames.unwrap_or(0),
                    "PNG animation frame count mismatch"
                );
                return Ok(declared_frames);
            }
            _ => {}
        }
        chunks = &chunks[12 + len..];
    }
}

/// Verify an original raster within fixed input, canvas and animation budgets.
/// Unsupported, malformed or over-budget inputs fail; ordinary rule mismatches
/// are returned as reasons so a caller can decide whether to retain the original.
/// APNG and animated WebP use their container animation signals; a GIF is
/// animated when it contains more than one frame.
pub fn inspect(bytes: &[u8], rules: &FileRules) -> Result<Inspection> {
    ensure!(
        bytes.len() <= MAX_FILE_BYTES,
        "image file exceeds byte limit"
    );
    let recognized = image::guess_format(bytes).context("unrecognized image format")?;
    let format = Format::from_image(recognized)
        .with_context(|| format!("unsupported image format {recognized:?}"))?;
    let ((width, height), image_type) = match format {
        Format::Png => decode_png(bytes),
        Format::Gif => decode_gif(bytes),
        Format::WebP => decode_webp(bytes),
        Format::Jpeg => {
            ensure!(
                bytes.ends_with(b"\xff\xd9"),
                "JPEG missing end-of-image marker"
            );
            decode_single(bytes, recognized)
        }
        Format::Bmp => decode_single(bytes, recognized),
    }?;
    let mut inspection = Inspection {
        format,
        width,
        height,
        image_type,
        reasons: Vec::new(),
    };
    inspection.reasons = rules.mismatches(&inspection);
    Ok(inspection)
}

type Decoded = ((u32, u32), ImageType);

fn decode_png(bytes: &[u8]) -> Result<Decoded> {
    let expected = png_frames(&bytes[8..])?;
    let decoder = PngDecoder::with_limits(Cursor::new(bytes), limits())?;
    let dims = checked_dimensions(&decoder)?;
    let Some(expected) = expected else {
        decode_still(decoder)?;
        return Ok((dims, ImageType::Still));
    };
    ensure!(decoder.is_apng()?, "invalid PNG animation control");
    ensure!(
        expected * u64::from(dims.0) * u64::from(dims.1) <= MAX_ANIMATION_PIXELS,
        "animation exceeds canvas budget"
    );
    ensure!(
        count_frames(decoder.apng()?.into_frames(), dims)? == expected,
        "PNG animation frame count mismatch"
    );
    Ok((dims, ImageType::Animated))
}

fn decode_gif(bytes: &[u8]) -> Result<Decoded> {
    ensure!(bytes.ends_with(b";"), "GIF missing trailer");
    let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
    decoder.set_limits(limits())?;
    let dims = checked_dimensions(&decoder)?;
    let image_type = if count_frames(decoder.into_frames(), dims)? > 1 {
        ImageType::Animated
    } else {
        ImageType::Still
    };
    Ok((dims, image_type))
}

fn decode_webp(bytes: &[u8]) -> Result<Decoded> {
    let length = bytes.get(4..8).context("truncated WebP header")?;
    let length = u64::from(u32::from_le_bytes(length.try_into()?));
    ensure!(length + 8 == bytes.len() as u64, "invalid WebP RIFF length");
    let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
    decoder.set_limits(limits())?;
    let dims = checked_dimensions(&decoder)?;
    if decoder.has_animation() {
        count_frames(decoder.into_frames(), dims)?;
        return Ok((dims, ImageType::Animated));
    }
    decode_still(decoder)?;
    Ok((dims, ImageType::Still))
}

/// A format that always holds exactly one picture.
fn decode_single(bytes: &[u8], format: ImageFormat) -> Result<Decoded> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    let decoder = reader.into_decoder()?;
    let dims = checked_dimensions(&decoder)?;
    decode_still(decoder)?;
    Ok((dims, ImageType::Still))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use image::{DynamicImage, Frame, RgbaImage, codecs::gif::GifEncoder};

    pub(crate) fn raster_fixture(format: ImageFormat, width: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(width, 2)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    pub(crate) fn gif(frames: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        GifEncoder::new(&mut bytes)
            .encode_frames((0..frames).map(|_| Frame::new(RgbaImage::new(1, 1))))
            .unwrap();
        bytes
    }

    #[test]
    fn detects_raster_format_and_dimensions_from_bytes() {
        for (format, expected) in [
            (ImageFormat::Png, Format::Png),
            (ImageFormat::Jpeg, Format::Jpeg),
            (ImageFormat::Gif, Format::Gif),
            (ImageFormat::WebP, Format::WebP),
            (ImageFormat::Bmp, Format::Bmp),
        ] {
            let bytes = raster_fixture(format, 3);
            let info = inspect(&bytes, &FileRules::default()).unwrap();
            assert_eq!((info.format, info.width, info.height), (expected, 3, 2));
            assert_eq!(info.image_type, ImageType::Still);
            assert!(info.reasons.is_empty());
        }
    }

    #[test]
    fn distinguishes_animation_and_returns_specific_rule_mismatches() {
        let bytes = gif(2);
        let rules = FileRules {
            min_width: Some(2),
            max_height: Some(0),
            allowed_formats: vec!["jpg".into()],
            allowed_types: vec!["still".into()],
            ..Default::default()
        };
        let info = inspect(&bytes, &rules).unwrap();
        assert_eq!(info.image_type, ImageType::Animated);
        assert_eq!(info.reasons.len(), 4);
        assert!(
            inspect(&gif(1), &FileRules::default()).is_ok_and(|i| i.image_type == ImageType::Still)
        );
        assert!(inspect(&gif(MAX_FRAMES + 1), &FileRules::default()).is_err());
    }

    #[test]
    fn recognizes_apng_and_animated_webp() {
        // Two 2×1 lossless frames, one red and one green, in each container.
        for (format, fixture) in [
            (
                Format::Png,
                concat!(
                    "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAACGFjVEwAAAACAAAAAPONk3AAAAAa",
                    "ZmNUTAAAAAAAAAACAAAAAQAAAAAAAAAAAAEACgAA+Sm2eQAAAA5JREFUeJxj+M/A8B+EARH3A/3j",
                    "xfXvAAAAGmZjVEwAAAABAAAAAgAAAAEAAAAAAAAAAAABAAoAAGJaXK0AAAAQZmRBVAAAAAJ4nGNg",
                    "+A+BAA/5A/24D15ZAAAAAElFTkSuQmCC",
                ),
            ),
            (
                Format::WebP,
                concat!(
                    "UklGRoQAAABXRUJQVlA4WAoAAAACAAAAAQAAAAAAQU5JTQYAAAD/////AABBTk1GKAAAAAAAAAAA",
                    "AAEAAAAAAGQAAAJWUDhMDwAAAC8BAAAABxD9j/4HIqL/AQBBTk1GKAAAAAAAAAAAAAEAAAAAAGQA",
                    "AABWUDhMDwAAAC8BAAAAB9D/iP4HIqL/AQA=",
                ),
            ),
        ] {
            let bytes = STANDARD.decode(fixture).unwrap();
            let info = inspect(&bytes, &FileRules::default()).unwrap();
            assert_eq!((info.format, info.width, info.height), (format, 2, 1));
            assert_eq!(info.image_type, ImageType::Animated);
        }
    }

    #[test]
    fn rejects_spoofed_truncated_and_oversize_rasters() {
        let rules = FileRules::default();
        assert!(inspect(b"<svg xmlns='http://www.w3.org/2000/svg'/>", &rules).is_err());
        assert!(inspect(b"GIF89a;", &rules).is_err());
        let mut png = raster_fixture(ImageFormat::Png, 2);
        png.truncate(png.len() - 12);
        assert!(inspect(&png, &rules).is_err());
        assert!(inspect(&raster_fixture(ImageFormat::Bmp, MAX_SIDE + 1), &rules).is_err());
    }

    #[test]
    fn accepts_large_pictures() {
        // Wider than the old 8,192-pixel bound, and a 4000×6000 photo's pixel count.
        let wide = raster_fixture(ImageFormat::Png, 20_000);
        assert_eq!(inspect(&wide, &FileRules::default()).unwrap().width, 20_000);
        assert!(checked_dimensions_of(4000, 6000).is_ok());
        assert!(checked_dimensions_of(40_000, 2).is_err());
        assert!(checked_dimensions_of(16_000, 16_000).is_err());
    }

    fn checked_dimensions_of(width: u32, height: u32) -> Result<(u32, u32)> {
        let bytes = raster_fixture(ImageFormat::Png, 1);
        let decoder = PngDecoder::new(Cursor::new(&bytes[..])).unwrap();
        struct Sized<D>(D, u32, u32);
        impl<D: ImageDecoder> ImageDecoder for Sized<D> {
            fn dimensions(&self) -> (u32, u32) {
                (self.1, self.2)
            }
            fn color_type(&self) -> image::ColorType {
                self.0.color_type()
            }
            fn read_image(self, buf: &mut [u8]) -> image::ImageResult<()> {
                self.0.read_image(buf)
            }
            fn read_image_boxed(self: Box<Self>, buf: &mut [u8]) -> image::ImageResult<()> {
                (*self).read_image(buf)
            }
        }
        checked_dimensions(&Sized(decoder, width, height))
    }
}
