//! The picture that is uploaded for a reverse image search.

use std::io::Cursor;

use anyhow::{Context, Result};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage, codecs::jpeg::JpegEncoder,
};

use super::media::{checked_dimensions, limits};

/// The longest side of the copy uploaded for a reverse image search. Yandex
/// compares pictures at a much smaller size, so more pixels only slow uploads.
const SEARCH_SIDE: u32 = 1600;
/// Pictures within [`SEARCH_SIDE`] are still re-encoded above this size.
const SEARCH_BYTES: usize = 4 * 1024 * 1024;
const SEARCH_QUALITY: u8 = 90;

/// A copy of a picture suited to Yandex's reverse image search, or `None` when
/// the original can be uploaded as it is. Large, heavy, or BMP pictures become
/// a JPEG whose longest side is at most [`SEARCH_SIDE`], with the EXIF
/// orientation applied and transparency flattened onto white. Animations
/// keep only their first frame. The archived original is never changed.
pub(crate) fn search_copy(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let format = image::guess_format(bytes).context("unrecognized image format")?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder()?;
    let (width, height) = checked_dimensions(&decoder)?;
    if width.max(height) <= SEARCH_SIDE && bytes.len() <= SEARCH_BYTES && format != ImageFormat::Bmp
    {
        return Ok(None);
    }
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    if picture.width().max(picture.height()) > SEARCH_SIDE {
        picture = picture.thumbnail(SEARCH_SIDE, SEARCH_SIDE);
    }
    let flat = if picture.color().has_alpha() {
        let rgba = picture.to_rgba8();
        RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let [r, g, b, a] = rgba.get_pixel(x, y).0;
            let over =
                |c: u8| ((u16::from(c) * u16::from(a) + 255 * (255 - u16::from(a))) / 255) as u8;
            Rgb([over(r), over(g), over(b)])
        })
    } else {
        picture.to_rgb8()
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, SEARCH_QUALITY).encode_image(&flat)?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{
        FileRules, Format, inspect,
        media::tests::{gif, raster_fixture},
    };

    #[test]
    fn small_pictures_are_uploaded_as_they_are() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            assert!(search_copy(&raster_fixture(format, 3)).unwrap().is_none());
        }
        assert!(search_copy(&gif(2)).unwrap().is_none());
    }

    #[test]
    fn large_pictures_get_a_smaller_jpeg_copy_for_search() {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(4000, 600)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        let copy = search_copy(out.get_ref()).unwrap().unwrap();
        let info = inspect(&copy, &FileRules::default()).unwrap();
        assert_eq!(
            (info.format, info.width, info.height),
            (Format::Jpeg, 1600, 240)
        );
        // Transparency is flattened onto white, not black.
        let pixel = image::load_from_memory(&copy).unwrap().to_rgb8()[(10, 10)];
        assert!(pixel.0.iter().all(|&c| c > 240), "{pixel:?}");
        // BMP is uncompressed, so even a small one is re-encoded.
        let bmp = search_copy(&raster_fixture(ImageFormat::Bmp, 3))
            .unwrap()
            .unwrap();
        assert_eq!(image::guess_format(&bmp).unwrap(), ImageFormat::Jpeg);
        assert!(search_copy(b"not an image").is_err());
    }
}
