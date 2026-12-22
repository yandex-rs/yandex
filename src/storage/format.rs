//! The raster formats the archive keeps, and their names.

use image::ImageFormat;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/gif")]
    Gif,
    #[serde(rename = "image/webp")]
    WebP,
    #[serde(rename = "image/bmp")]
    Bmp,
}

impl Format {
    const ALL: [Self; 5] = [Self::Png, Self::Jpeg, Self::Gif, Self::WebP, Self::Bmp];

    pub fn name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
            Self::WebP => "webp",
            Self::Bmp => "bmp",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
            Self::Bmp => "image/bmp",
        }
    }

    /// The file name extension used in the archive.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            other => other.name(),
        }
    }

    pub(super) fn from_extension(extension: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|format| format.extension() == extension)
    }

    /// Whether a configured format name, extension, or MIME type means this format.
    pub(super) fn is_named(self, name: &str) -> bool {
        [self.name(), self.extension(), self.mime()]
            .into_iter()
            .any(|known| known.eq_ignore_ascii_case(name.trim()))
    }

    /// `None` for formats that `image` recognizes but the archive does not keep.
    pub(super) fn from_image(format: ImageFormat) -> Option<Self> {
        Some(match format {
            ImageFormat::Png => Self::Png,
            ImageFormat::Jpeg => Self::Jpeg,
            ImageFormat::Gif => Self::Gif,
            ImageFormat::WebP => Self::WebP,
            ImageFormat::Bmp => Self::Bmp,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_stores_the_mime_type() {
        for format in Format::ALL {
            assert_eq!(serde_json::to_value(format).unwrap(), format.mime());
            assert_eq!(Format::from_extension(format.extension()), Some(format));
        }
        assert_eq!(Format::from_extension("svg"), None);
    }

    #[test]
    fn configured_names_match_by_name_extension_or_mime_type() {
        for name in ["jpeg", " JPG ", "image/jpeg"] {
            assert!(Format::Jpeg.is_named(name), "{name}");
            assert!(!Format::Png.is_named(name), "{name}");
        }
    }
}
