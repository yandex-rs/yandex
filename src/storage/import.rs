//! Add a local picture to an archive, as the seed of a "search by image".

use std::path::Path;

use anyhow::{Context, Result, ensure};
use url::Url;

use super::{Archive, Disposition, hash, media::FileRules};
use crate::storage::inspect;

/// The index URL scheme for pictures that were uploaded rather than downloaded.
pub(crate) const UPLOAD_SCHEME: &str = "upload";

impl Archive {
    /// Check that `bytes` are a supported, decodable picture and return the
    /// image ID [`Archive::import_image`] would give it, without writing.
    pub(crate) fn image_id(bytes: &[u8]) -> Result<String> {
        inspect(bytes, &FileRules::default()).context("not a supported image")?;
        Ok(hash(bytes))
    }

    /// Store a local picture in the archive at `dir` (created if needed) and
    /// return its image ID. The same bytes are stored only once. Uploads are
    /// indexed as `upload:<id>`, with the file name kept in the notes.
    pub fn import_image(
        dir: &Path,
        bytes: &[u8],
        file_name: &str,
        offline: bool,
    ) -> Result<String> {
        // Any supported, decodable image is accepted; file rules are for downloads.
        let info = inspect(bytes, &FileRules::default()).context("not a supported image")?;
        let id = hash(bytes);
        let name = display_name(file_name);
        let mut source = Url::parse(&format!("{UPLOAD_SCHEME}:"))?;
        source.set_path(&name);
        let mut archive = Self::open(dir, &source, offline)?;
        if !archive.seen_content(bytes) {
            let url = Url::parse(&format!("{UPLOAD_SCHEME}:{id}"))?;
            archive.record(
                &url,
                bytes,
                info,
                Disposition::Keep,
                vec![format!("uploaded as {name}")],
                None,
            )?;
        }
        archive.finish()?;
        drop(archive);
        ensure!(
            Self::seed(dir, &id).is_ok(),
            "this picture is in the archive but its file was deleted"
        );
        Ok(id)
    }
}

/// A short, single-line file name for notes and titles.
fn display_name(file_name: &str) -> String {
    let name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>();
    if name.trim().is_empty() {
        "image".to_owned()
    } else {
        name.trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{index::read_index, media::tests::raster_fixture};
    use image::ImageFormat;

    #[test]
    fn imports_a_picture_once_and_refuses_non_images() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = raster_fixture(ImageFormat::Png, 3);
        let id =
            Archive::import_image(dir.path(), &bytes, "C:\\photos\\Red fox.png", true).unwrap();
        assert_eq!(
            Archive::import_image(dir.path(), &bytes, "again.png", true).unwrap(),
            id
        );
        let index = read_index(dir.path()).unwrap();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries[0].url, format!("upload:{id}"));
        assert_eq!(index.entries[0].notes, ["uploaded as Red fox.png"]);
        assert_eq!(index.source, "upload:Red fox.png");
        let seed = Archive::seed(dir.path(), &id).unwrap();
        assert!(seed.text.is_none());
        assert!(seed.file.is_file());
        assert_eq!(seed.mime, "image/png");
        assert!(Archive::import_image(dir.path(), b"not an image", "x.png", true).is_err());
        let html = std::fs::read_to_string(dir.path().join("index.html")).unwrap();
        let data = crate::gallery::embedded_data(&html);
        assert_eq!(
            data["items"][0]["command"],
            crate::gallery::similar_command(&id)
        );
    }
}
