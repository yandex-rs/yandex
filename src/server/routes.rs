//! Request handlers: the library API at `/api/`, and each gallery at `/g/<name>/`.

use std::{collections::HashMap, fs, path::Path};

use anyhow::{Context, Result, ensure};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tiny_http::{Method, Request};
use url::Url;

use super::{
    State,
    http::{
        Reply, failure, file, header, inject, json, media, read_body, read_json, respond, text,
    },
    jobs::{self, SimilarRequest, Target, Task},
};
use crate::{
    Config,
    discovery::{Source, is_http},
    gallery::HTML_NAME,
    storage::{Archive, Manage},
    transport::{Http, RequestKind, Transport},
};

const MAX_QUERY: usize = 2000;

#[derive(Deserialize)]
struct NewGallery {
    query: String,
    #[serde(default)]
    name: Option<String>,
    max_pages: usize,
    limit: usize,
}

pub(super) fn library_api(state: &State, endpoint: &str, request: &mut Request) -> Reply {
    let State {
        library,
        config,
        jobs,
        ..
    } = state;
    match (request.method(), endpoint) {
        (Method::Get, "status") => json(
            200,
            &serde_json::json!({
                "ok": true,
                "max_pages": config.max_pages,
                "limit": config.limit,
                "max_upload": config.max_image_mib * 1024 * 1024,
            }),
        ),
        (Method::Get, "galleries") => json(200, &library.galleries()),
        (Method::Get, "job") => json(200, &jobs.latest()),
        (Method::Post, "job/stop") => json(200, &serde_json::json!({ "stopping": jobs.stop() })),
        (Method::Post, "uploads") => match start_upload(state, None, request) {
            Ok(job) => json(202, &job),
            Err(reply) => reply,
        },
        (Method::Post, "uploads/url") => match start_url_upload(state, None, request) {
            Ok(job) => json(202, &job),
            Err(reply) => reply,
        },
        (Method::Post, "galleries") => match read_json::<NewGallery>(request) {
            Ok(request) => match start_gallery(state, request) {
                Ok(job) => json(202, &job),
                Err(error) => failure(409, &error),
            },
            Err(reply) => reply,
        },
        _ => text(404, "not found"),
    }
}

fn start_gallery(state: &State, request: NewGallery) -> Result<jobs::Job> {
    let query = request.query.trim().to_owned();
    ensure!(
        !query.is_empty(),
        "enter a search query or a Yandex Images URL"
    );
    ensure!(query.chars().count() <= MAX_QUERY, "the query is too long");
    let source = Source::parse(&query, &state.config.domain, &state.config.search.query())?;
    let name = state.library.new_name(request.name.as_deref(), &query);
    let target = Target {
        dir: state.library.path(&name),
        gallery: name,
        max_pages: request.max_pages,
        limit: request.limit,
    };
    let config = state.jobs.prepare(&state.config, &target)?;
    // Create the archive now, so its gallery page exists as soon as this returns.
    drop(Archive::open(&target.dir, &source.url, true)?);
    state.jobs.start(config, target, Task::Search { query })
}

#[derive(Deserialize)]
struct ManageRequest {
    id: String,
    action: Manage,
}

pub(super) fn gallery_route(
    state: &State,
    name: &str,
    dir: &Path,
    path: &str,
    authorized: bool,
    request: &mut Request,
) -> Reply {
    let State {
        token,
        config,
        jobs,
        ..
    } = state;
    let method = request.method().clone();
    if path.starts_with("/api/") && !authorized {
        return text(403, "missing or invalid token");
    }
    match (method, path) {
        (Method::Get, "/" | "/index.html") => match fs::read_to_string(dir.join(HTML_NAME)) {
            Ok(html) => respond(200, "text/html; charset=utf-8", inject(&html, token)),
            Err(_) => text(404, "index.html is missing; run yandex --render-existing"),
        },
        (Method::Get, "/index.json") => file(dir, "index.json", "application/json"),
        (Method::Get, "/api/status") => json(
            200,
            &serde_json::json!({
                "ok": true,
                "gallery": name,
                "max_pages": config.max_pages,
                "limit": config.limit,
                "max_upload": config.max_image_mib * 1024 * 1024,
            }),
        ),
        (Method::Get, "/api/job") => json(200, &jobs.latest()),
        (Method::Get, "/api/data") => match Archive::gallery_data(dir) {
            Ok(data) => respond(200, "application/json", data),
            Err(error) => failure(500, &error),
        },
        (Method::Post, "/api/manage") => match read_json::<ManageRequest>(request) {
            Ok(parsed) => match Archive::manage(dir, &parsed.id, parsed.action) {
                Ok(state) => json(200, &state),
                Err(error) => failure(409, &error),
            },
            Err(reply) => reply,
        },
        (Method::Post, "/api/similar") => match read_json::<SimilarRequest>(request) {
            Ok(parsed) => {
                let target = Target {
                    dir: dir.to_owned(),
                    gallery: name.to_owned(),
                    max_pages: parsed.max_pages,
                    limit: parsed.limit,
                };
                let started = jobs.prepare(config, &target).and_then(|config| {
                    jobs.start(config, target, Task::Similar { seed: parsed.id })
                });
                match started {
                    Ok(job) => json(202, &job),
                    Err(error) => failure(409, &error),
                }
            }
            Err(reply) => reply,
        },
        (Method::Post, "/api/uploads") => match start_upload(state, Some((name, dir)), request) {
            Ok(job) => json(202, &job),
            Err(reply) => reply,
        },
        (Method::Post, "/api/uploads/url") => {
            match start_url_upload(state, Some((name, dir)), request) {
                Ok(job) => json(202, &job),
                Err(reply) => reply,
            }
        }
        (Method::Post, "/api/job/stop") => {
            json(200, &serde_json::json!({ "stopping": jobs.stop() }))
        }
        (Method::Get, path) => match media(path) {
            Some((relative, mime)) => file(dir, relative, mime),
            None => text(404, "not found"),
        },
        _ => text(405, "method not allowed"),
    }
}

/// Options for "Search by image", from the query string or the JSON body.
#[derive(Default, Deserialize)]
struct UploadOptions {
    file_name: Option<String>,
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

/// "Search by image" from a file: the body is the image itself; options are
/// query parameters.
fn start_upload(
    state: &State,
    gallery: Option<(&str, &Path)>,
    request: &mut Request,
) -> Result<jobs::Job, Reply> {
    let is_image = header(request, "Content-Type").is_some_and(|value| value.starts_with("image/"));
    if !is_image {
        return Err(text(415, "upload a JPEG, PNG, GIF, WebP, or BMP image"));
    }
    let options = query_options(request.url());
    let bytes = read_body(request, picture_limit(&state.config))?;
    let file_name = options
        .file_name
        .clone()
        .unwrap_or_else(|| "image".to_owned());
    store_picture(state, gallery, &options, &bytes, &file_name)
        .map_err(|error| failure(409, &error))
}

/// "Search by image" from a web address: the server downloads the picture, as a
/// browser could not fetch it from another site. The body is JSON.
fn start_url_upload(
    state: &State,
    gallery: Option<(&str, &Path)>,
    request: &mut Request,
) -> Result<jobs::Job, Reply> {
    let upload: UrlUpload = read_json(request)?;
    let url = Url::parse(upload.url.trim())
        .ok()
        .filter(is_http)
        .ok_or_else(|| {
            text(
                400,
                "enter a web address that starts with http:// or https://",
            )
        })?;
    let file_name = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
        .filter(|segment| !segment.is_empty())
        .unwrap_or_else(|| "image".to_owned());
    let bytes = fetch_picture(&state.config, &url).map_err(|error| failure(502, &error))?;
    store_picture(state, gallery, &upload.options, &bytes, &file_name)
        .map_err(|error| failure(409, &error))
}

fn query_options(target: &str) -> UploadOptions {
    let pairs: HashMap<String, String> = target
        .split_once('?')
        .map(|(_, query)| {
            url::form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    let number = |key: &str| pairs.get(key).and_then(|value| value.parse::<usize>().ok());
    UploadOptions {
        file_name: pairs.get("file_name").cloned(),
        name: pairs.get("name").cloned(),
        max_pages: number("max_pages"),
        limit: number("limit"),
    }
}

/// Download one picture with the same bounded client as the archive's media.
fn fetch_picture(config: &Config, url: &Url) -> Result<Vec<u8>> {
    let mut http = Http::new(config)?;
    let response = http
        .get(url, picture_limit(config), RequestKind::Original)
        .context("download the picture")?;
    response.check().context("download the picture")?;
    Ok(response.body)
}

fn picture_limit(config: &Config) -> usize {
    config.max_image_mib * 1024 * 1024
}

/// Store the picture in a gallery (a new one from the library page, or the
/// current one) and start a search for images similar to it.
fn store_picture(
    state: &State,
    gallery: Option<(&str, &Path)>,
    options: &UploadOptions,
    bytes: &[u8],
    file_name: &str,
) -> Result<jobs::Job> {
    let max_pages = options.max_pages.unwrap_or(state.config.max_pages);
    let limit = options.limit.unwrap_or(state.config.limit);
    let target = match gallery {
        Some((name, dir)) => Target {
            dir: dir.to_owned(),
            gallery: name.to_owned(),
            max_pages,
            limit,
        },
        None => {
            let stem = file_name
                .rsplit_once('.')
                .map_or(file_name, |(stem, _)| stem);
            let name = state
                .library
                .new_name(options.name.as_deref(), &format!("{stem} similar"));
            Target {
                dir: state.library.path(&name),
                gallery: name,
                max_pages,
                limit,
            }
        }
    };
    // Check the limits and that no search is running before writing anything.
    let config = state.jobs.prepare(&state.config, &target)?;
    let seed = Archive::import_image(&target.dir, bytes, file_name, true)?;
    state.jobs.start(config, target, Task::Similar { seed })
}
