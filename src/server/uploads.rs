//! "Search by image": a picture from the browser or from a web address.

use std::collections::HashMap;

use anyhow::{Context, Result};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tiny_http::Request;
use url::Url;

use super::{
    State,
    http::{Reply, error, failure, header, read_body, read_json},
    jobs::{Job, Task},
    routes::{GalleryRef, conflict},
};
use crate::{
    Config,
    discovery::is_http,
    storage::Archive,
    transport::{Http, Request as Fetch, Transport},
};

const UNNAMED: &str = "image";

/// Options from the query string of a file upload, or the body of a URL upload.
#[derive(Default, Deserialize)]
struct UploadOptions {
    name: Option<String>,
    max_pages: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct UrlUpload {
    url: String,
    #[serde(flatten)]
    options: UploadOptions,
}

struct Picture {
    bytes: Vec<u8>,
    file_name: String,
}

/// Search with a file: the body is the image itself; options are query
/// parameters. Browsers leave the type empty for some files, so a generic
/// binary body is accepted too; the bytes are inspected either way.
pub(super) fn upload_file(
    state: &State,
    gallery: Option<GalleryRef<'_>>,
    request: &mut Request,
) -> Result<Job, Reply> {
    let is_image = header(request, "Content-Type").is_some_and(|value| {
        value.starts_with("image/") || value.starts_with("application/octet-stream")
    });
    if !is_image {
        return Err(error(415, "upload a JPEG, PNG, GIF, WebP, or BMP image"));
    }
    let (file_name, options) = query_options(request.url());
    let picture = Picture {
        bytes: read_body(request, state.config.max_image_bytes())?,
        file_name: file_name.unwrap_or_else(|| UNNAMED.to_owned()),
    };
    start(state, gallery, &options, picture).map_err(conflict)
}

/// Search with a web address: the server downloads the picture, as a browser
/// could not fetch it from another site. The body is JSON.
pub(super) fn upload_from_url(
    state: &State,
    gallery: Option<GalleryRef<'_>>,
    request: &mut Request,
) -> Result<Job, Reply> {
    let upload: UrlUpload = read_json(request)?;
    let url = Url::parse(upload.url.trim())
        .ok()
        .filter(is_http)
        .ok_or_else(|| {
            error(
                400,
                "enter a web address that starts with http:// or https://",
            )
        })?;
    let picture = Picture {
        bytes: download(&state.config, &url).map_err(|cause| failure(502, &cause))?,
        file_name: file_name(&url),
    };
    start(state, gallery, &upload.options, picture).map_err(conflict)
}

fn query_options(target: &str) -> (Option<String>, UploadOptions) {
    let query = target.split_once('?').map_or("", |(_, query)| query);
    let mut pairs: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let number = |key: &str| pairs.get(key).and_then(|value| value.parse().ok());
    let (max_pages, limit) = (number("max_pages"), number("limit"));
    let options = UploadOptions {
        name: pairs.remove("name"),
        max_pages,
        limit,
    };
    (pairs.remove("file_name"), options)
}

/// The last path segment of a picture's address.
fn file_name(url: &Url) -> String {
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|segment| !segment.is_empty())
        .map_or_else(
            || UNNAMED.to_owned(),
            |segment| percent_decode_str(segment).decode_utf8_lossy().into_owned(),
        )
}

/// Download one picture with the same bounded client as the archive's media.
fn download(config: &Config, url: &Url) -> Result<Vec<u8>> {
    let request = Fetch::Original {
        url,
        max: config.max_image_bytes(),
    };
    let response = Http::new(config)?
        .send(&request)
        .context("download the picture")?;
    response.check().context("download the picture")?;
    Ok(response.body)
}

/// Store the picture in a gallery (a new one from the library page, or the
/// current one) and start a search for images similar to it.
fn start(
    state: &State,
    gallery: Option<GalleryRef<'_>>,
    options: &UploadOptions,
    picture: Picture,
) -> Result<Job> {
    let State {
        library,
        jobs,
        config,
        ..
    } = state;
    let Picture { bytes, file_name } = picture;
    let _launching = jobs.launching();
    let (name, dir) = match gallery {
        Some(gallery) => (gallery.name.to_owned(), gallery.dir.to_owned()),
        None => {
            let stem = file_name
                .rsplit_once('.')
                .map_or(file_name.as_str(), |(stem, _)| stem);
            let name = library.new_name(options.name.as_deref(), &format!("{stem} similar"));
            let dir = library.path(&name);
            (name, dir)
        }
    };
    // Check the limits and the queue before writing anything.
    let config = jobs.prepare(
        config,
        &dir,
        options.max_pages.unwrap_or(config.max_pages),
        options.limit.unwrap_or(config.limit),
    )?;
    // A gallery that a queued or running search writes to is locked or will
    // be; store the picture when this search's turn comes instead.
    let task = if jobs.busy(&name) {
        Task::Upload {
            seed: Archive::image_id(&bytes)?,
            bytes: bytes.into(),
            file_name,
        }
    } else {
        Task::Similar {
            seed: Archive::import_image(&dir, &bytes, &file_name, true)?,
        }
    };
    jobs.start(name, config, task)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_options_come_from_the_query_string() {
        let (file_name, options) =
            query_options("/api/uploads?file_name=Red%20fox.png&name=Foxes&max_pages=3&limit=x");
        assert_eq!(file_name.as_deref(), Some("Red fox.png"));
        assert_eq!(options.name.as_deref(), Some("Foxes"));
        assert_eq!((options.max_pages, options.limit), (Some(3), None));
        assert!(query_options("/api/uploads").0.is_none());
    }

    #[test]
    fn a_picture_is_named_after_its_address() {
        for (url, name) in [
            ("https://example.com/a/Red%20fox.png?x=1", "Red fox.png"),
            ("https://example.com/", UNNAMED),
        ] {
            assert_eq!(file_name(&Url::parse(url).unwrap()), name);
        }
    }
}
