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
        Reply, error, failure, file, header, inject, json, media, read_body, read_json, respond,
        text,
    },
    jobs::{Job, SimilarRequest, Target, Task},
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
    let State { library, jobs, .. } = state;
    match (request.method(), endpoint) {
        (Method::Get, "status") => status(state, None),
        (Method::Get, "galleries") => json(200, &library.galleries()),
        (Method::Get, "job") => json(200, &jobs.latest()),
        (Method::Get, "jobs") => json(200, &jobs.list()),
        (Method::Post, "job/stop") => stop(state, request),
        (Method::Post, "job/continue") => resume(state, request),
        (Method::Post, "job/retry") => {
            started(read_json::<StopRequest>(request).and_then(|retry| {
                let id = retry
                    .id
                    .ok_or_else(|| error(400, "which search to try again?"))?;
                state.jobs.retry(id).map_err(|cause| failure(409, &cause))
            }))
        }
        (Method::Post, "uploads") => started(start_upload(state, None, request)),
        (Method::Post, "uploads/url") => started(start_url_upload(state, None, request)),
        (Method::Post, "galleries") => started(
            read_json::<NewGallery>(request)
                .and_then(|new| start_gallery(state, new).map_err(|cause| failure(409, &cause))),
        ),
        _ => error(404, "not found"),
    }
}

/// The server's defaults and limits, for the library page or one gallery.
fn status(state: &State, gallery: Option<&str>) -> Reply {
    let config = &state.config;
    json(
        200,
        &serde_json::json!({
            "ok": true,
            "gallery": gallery,
            "max_pages": config.max_pages,
            "limit": config.limit,
            "max_upload": config.max_image_bytes(),
        }),
    )
}

/// Which job to stop, cancel, continue, or try again; without an ID, the
/// running one.
#[derive(Default, Deserialize)]
struct StopRequest {
    #[serde(default)]
    id: Option<u64>,
}

fn stop(state: &State, request: &mut Request) -> Reply {
    match read_json::<StopRequest>(request) {
        Ok(stop) => json(
            200,
            &serde_json::json!({ "stopping": state.jobs.stop(stop.id) }),
        ),
        Err(reply) => reply,
    }
}

/// Continue a search paused at a CAPTCHA; without an ID, the paused one.
fn resume(state: &State, request: &mut Request) -> Reply {
    match read_json::<StopRequest>(request) {
        Ok(which) => json(
            200,
            &serde_json::json!({ "continuing": state.jobs.resume(which.id) }),
        ),
        Err(reply) => reply,
    }
}

/// `202 Accepted` with the new job, or the reply that explains the refusal.
fn started(result: Result<Job, Reply>) -> Reply {
    result.map_or_else(|reply| reply, |job| json(202, &job))
}

fn start_gallery(state: &State, request: NewGallery) -> Result<Job> {
    let query = request.query.trim().to_owned();
    ensure!(
        !query.is_empty(),
        "enter a search query or a Yandex Images URL"
    );
    ensure!(query.chars().count() <= MAX_QUERY, "the query is too long");
    let source = Source::parse(&query, &state.config.domain, &state.config.search.query())?;
    let _launching = state.jobs.launching();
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
        return error(403, "missing or invalid token");
    }
    match (method, path) {
        (Method::Get, "/" | "/index.html") => match fs::read_to_string(dir.join(HTML_NAME)) {
            Ok(html) => respond(200, "text/html; charset=utf-8", inject(&html, token)),
            Err(_) => text(404, "index.html is missing; run yandex --render-existing"),
        },
        (Method::Get, "/index.json") => file(dir, "index.json", "application/json"),
        (Method::Get, "/api/status") => status(state, Some(name)),
        (Method::Get, "/api/job") => json(200, &jobs.latest()),
        (Method::Get, "/api/jobs") => json(200, &jobs.list()),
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
        (Method::Post, "/api/similar") => {
            started(read_json::<SimilarRequest>(request).and_then(|parsed| {
                // An upload into this gallery checks that it is idle and then
                // writes to it; do not start a search in between.
                let _launching = jobs.launching();
                let target = Target {
                    dir: dir.to_owned(),
                    gallery: name.to_owned(),
                    max_pages: parsed.max_pages,
                    limit: parsed.limit,
                };
                jobs.prepare(config, &target)
                    .and_then(|config| {
                        jobs.start(config, target, Task::Similar { seed: parsed.id })
                    })
                    .map_err(|cause| failure(409, &cause))
            }))
        }
        (Method::Post, "/api/uploads") => started(start_upload(state, Some((name, dir)), request)),
        (Method::Post, "/api/uploads/url") => {
            started(start_url_upload(state, Some((name, dir)), request))
        }
        (Method::Post, "/api/job/stop") => stop(state, request),
        (Method::Post, "/api/job/continue") => resume(state, request),
        (Method::Post, "/api/job/retry") => {
            started(read_json::<StopRequest>(request).and_then(|retry| {
                let id = retry
                    .id
                    .ok_or_else(|| error(400, "which search to try again?"))?;
                state.jobs.retry(id).map_err(|cause| failure(409, &cause))
            }))
        }
        (_, path) if path.starts_with("/api/") => error(404, "not found"),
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
/// query parameters. Browsers leave the type empty for some files, so a
/// generic binary body is accepted too; the bytes are inspected either way.
fn start_upload(
    state: &State,
    gallery: Option<(&str, &Path)>,
    request: &mut Request,
) -> Result<Job, Reply> {
    let is_image = header(request, "Content-Type").is_some_and(|value| {
        value.starts_with("image/") || value.starts_with("application/octet-stream")
    });
    if !is_image {
        return Err(error(415, "upload a JPEG, PNG, GIF, WebP, or BMP image"));
    }
    let options = query_options(request.url());
    let bytes = read_body(request, state.config.max_image_bytes())?;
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
        .get(url, config.max_image_bytes(), RequestKind::Original)
        .context("download the picture")?;
    response.check().context("download the picture")?;
    Ok(response.body)
}

/// Store the picture in a gallery (a new one from the library page, or the
/// current one) and start a search for images similar to it.
fn store_picture(
    state: &State,
    gallery: Option<(&str, &Path)>,
    options: &UploadOptions,
    bytes: &[u8],
    file_name: &str,
) -> Result<Job> {
    let max_pages = options.max_pages.unwrap_or(state.config.max_pages);
    let _launching = state.jobs.launching();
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
    // Check the limits and the queue before writing anything.
    let config = state.jobs.prepare(&state.config, &target)?;
    // A gallery that a queued or running search writes to is locked or will
    // be; store the picture when this search's turn comes instead.
    let task = if state.jobs.busy(&target.gallery) {
        Task::Upload {
            seed: Archive::image_id(bytes)?,
            bytes: bytes.into(),
            file_name: file_name.to_owned(),
        }
    } else {
        Task::Similar {
            seed: Archive::import_image(&target.dir, bytes, file_name, true)?,
        }
    };
    state.jobs.start(config, target, task)
}
