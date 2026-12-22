//! Names inside an archive folder.

use super::{Disposition, Format};

/// The archive's index, which makes a folder an archive.
pub(crate) const INDEX_NAME: &str = "index.json";

/// The index URL scheme for pictures that were uploaded rather than downloaded.
pub(crate) const UPLOAD_SCHEME: &str = "upload";

/// An image ID is the image's SHA-256 as 64 hexadecimal digits.
pub(super) fn is_image_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A media file's relative path: `<group>/<image ID>[-<serial>].<extension>`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MediaPath<'a> {
    /// The folder's disposition: `images` or `review`.
    pub(super) status: Disposition,
    pub(super) id: &'a str,
    pub(crate) format: Format,
}

impl<'a> MediaPath<'a> {
    /// Accept only the archive's own naming scheme, never an arbitrary path.
    pub(crate) fn parse(path: &'a str) -> Option<Self> {
        let (group, name) = path.split_once('/')?;
        let status = [Disposition::Keep, Disposition::Review]
            .into_iter()
            .find(|status| status.directory() == Some(group))?;
        let (stem, extension) = name.rsplit_once('.')?;
        let id = match stem.split_once('-') {
            Some((id, serial)) => {
                let numbered = !serial.is_empty() && serial.bytes().all(|b| b.is_ascii_digit());
                numbered.then_some(id)?
            }
            None => stem,
        };
        is_image_id(id).then_some(())?;
        Some(Self {
            status,
            id,
            format: Format::from_extension(extension)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_archive_naming_scheme() {
        let id = "a".repeat(64);
        assert_eq!(
            MediaPath::parse(&format!("images/{id}.png")),
            Some(MediaPath {
                status: Disposition::Keep,
                id: &id,
                format: Format::Png,
            })
        );
        let numbered = format!("review/{id}-2.jpg");
        let numbered = MediaPath::parse(&numbered).unwrap();
        assert_eq!(numbered.status, Disposition::Review);
        assert_eq!(numbered.format, Format::Jpeg);
        for path in [
            "images/../index.json".to_owned(),
            format!("other/{id}.png"),
            format!("images/{id}.svg"),
            format!("images/{id}-.png"),
            "images/short.png".to_owned(),
        ] {
            assert!(MediaPath::parse(&path).is_none(), "{path}");
        }
    }
}
