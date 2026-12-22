//! Request handlers: the library API at `/api/`, and each gallery at `/g/<name>/`.

use std::{fs, path::Path};

use anyhow::{Result, ensure};
use serde::Deserialize;
use tiny_http::{Method, Request};

use super::{
    State,
    http::{Reply, error, failure, file, inject, json, media, read_json, respond, text},
    jobs::{Job, Task},
    uploads::{upload_file, upload_from_url},
};
use crate::{
    discovery::Source,
    gallery::HTML_NAME,
    storage::{Archive, INDEX_NAME, Manage},
};

/// The longest query or URL accepted for a new gallery, in characters.
const MAX_QUERY: usize = 2000;

/// An existing gallery that a request is about.
#[derive(Clone, Copy)]
pub(super) struct GalleryRef<'a> {
    pub(super) name: &'a str,
    pub(super) dir: &'a Path,
}

/// The library's own endpoints, then the shared ones.
pub(super) fn library_api(state: &State, endpoint: &str, request: &mut Request) -> Reply {
    match (request.method(), endpoint) {
        (Method::Get, "galleries") => json(200, &state.library.galleries()),
        (Method::Post, "galleries") => reply(start_gallery(state, request)),
        _ => shared_api(state, None, endpoint, request),
    }
}

/// One gallery's own endpoints, then the shared ones.
pub(super) fn gallery_api(
    state: &State,
    gallery: GalleryRef<'_>,
    endpoint: &str,
    request: &mut Request,
) -> Reply {
    match (request.method(), endpoint) {
        (Method::Get, "data") => match Archive::gallery_data(gallery.dir) {
            Ok(data) => respond(200, "application/json", data),
            Err(cause) => failure(500, &cause),
        },
        (Method::Post, "manage") => reply(manage(gallery, request)),
        (Method::Post, "similar") => reply(start_similar(state, gallery, request)),
        _ => shared_api(state, Some(gallery), endpoint, request),
    }
}

/// Endpoints that the library page and every gallery offer. Uploads go to
/// `gallery`, or to a new one from the library page.
fn shared_api(
    state: &State,
    gallery: Option<GalleryRef<'_>>,
    endpoint: &str,
    request: &mut Request,
) -> Reply {
    let jobs = &state.jobs;
    match (request.method(), endpoint) {
        (Method::Get, "status") => status(state, gallery),
        (Method::Get, "jobs") => json(200, &jobs.list()),
        (Method::Post, "job/stop") => reply(
            read_json::<JobRef>(request)
                .map(|job| json(200, &serde_json::json!({ "stopping": jobs.stop(job.id) }))),
        ),
        (Method::Post, "job/continue") => reply(read_json::<JobRef>(request).map(|job| {
            json(
                200,
                &serde_json::json!({ "continuing": jobs.resume(job.id) }),
            )
        })),
        (Method::Post, "job/retry") => reply(retry(state, request)),
        (Method::Post, "uploads") => reply(upload_file(state, gallery, request).and_then(queued)),
        (Method::Post, "uploads/url") => {
            reply(upload_from_url(state, gallery, request).and_then(queued))
        }
        _ => error(404, "not found"),
    }
}

/// A gallery's page and files.
pub(super) fn gallery_file(
    state: &State,
    gallery: GalleryRef<'_>,
    path: &str,
    request: &Request,
) -> Reply {
    if *request.method() != Method::Get {
        return text(405, "method not allowed");
    }
    let dir = gallery.dir;
    if path.is_empty() || path == HTML_NAME {
        return match fs::read_to_string(dir.join(HTML_NAME)) {
            Ok(html) => respond(200, "text/html; charset=utf-8", inject(&html, &state.token)),
            Err(_) => text(404, "index.html is missing; run yandex --render-existing"),
        };
    }
    if path == INDEX_NAME {
        return file(dir, INDEX_NAME, "application/json");
    }
    match media(path) {
        Some(mime) => file(dir, path, mime),
        None => text(404, "not found"),
    }
}

/// A handler's answer, or the reply that explains why it stopped early.
fn reply(result: Result<Reply, Reply>) -> Reply {
    result.unwrap_or_else(|refusal| refusal)
}

/// `202 Accepted` with the new job.
fn queued(job: Job) -> Result<Reply, Reply> {
    Ok(json(202, &job))
}

/// Refuse a change that conflicts with the archive's or the queue's state.
pub(super) fn conflict(cause: anyhow::Error) -> Reply {
    failure(409, &cause)
}

/// The server's defaults and limits, for the library page or one gallery.
fn status(state: &State, gallery: Option<GalleryRef<'_>>) -> Reply {
    let config = &state.config;
    json(
        200,
        &serde_json::json!({
            "ok": true,
            "gallery": gallery.map(|gallery| gallery.name),
            "max_pages": config.max_pages,
            "limit": config.limit,
            "max_upload": config.max_image_bytes(),
        }),
    )
}

/// Which job to stop, cancel, continue, or try again; without an ID, the
/// running or paused one.
#[derive(Deserialize)]
struct JobRef {
    id: Option<u64>,
}

fn retry(state: &State, request: &mut Request) -> Result<Reply, Reply> {
    let id = read_json::<JobRef>(request)?
        .id
        .ok_or_else(|| error(400, "which search to try again?"))?;
    queued(state.jobs.retry(id).map_err(conflict)?)
}

#[derive(Deserialize)]
struct NewGallery {
    query: String,
    name: Option<String>,
    max_pages: usize,
    limit: usize,
}

fn start_gallery(state: &State, request: &mut Request) -> Result<Reply, Reply> {
    let new = read_json::<NewGallery>(request)?;
    queued(create_gallery(state, &new).map_err(conflict)?)
}

fn create_gallery(state: &State, new: &NewGallery) -> Result<Job> {
    let query = new.query.trim();
    ensure!(
        !query.is_empty(),
        "enter a search query or a Yandex Images URL"
    );
    ensure!(query.chars().count() <= MAX_QUERY, "the query is too long");
    let source = Source::parse(query, &state.config.domain, &state.config.search)?;
    let _launching = state.jobs.launching();
    let name = state.library.new_name(new.name.as_deref(), query);
    let dir = state.library.path(&name);
    let config = state
        .jobs
        .prepare(&state.config, &dir, new.max_pages, new.limit)?;
    // Create the archive now, so its gallery page exists as soon as this returns.
    drop(Archive::open(&dir, &source.url, true)?);
    let query = query.to_owned();
    state.jobs.start(name, config, Task::Search { query })
}

#[derive(Deserialize)]
struct ManageRequest {
    id: String,
    action: Manage,
}

fn manage(gallery: GalleryRef<'_>, request: &mut Request) -> Result<Reply, Reply> {
    let ManageRequest { id, action } = read_json(request)?;
    let managed = Archive::manage(gallery.dir, &id, action).map_err(conflict)?;
    Ok(json(200, &managed))
}

/// What a gallery asks for when it searches for similar images.
#[derive(Deserialize)]
struct SimilarRequest {
    id: String,
    max_pages: usize,
    limit: usize,
}

fn start_similar(
    state: &State,
    gallery: GalleryRef<'_>,
    request: &mut Request,
) -> Result<Reply, Reply> {
    let SimilarRequest {
        id: seed,
        max_pages,
        limit,
    } = read_json(request)?;
    // An upload into this gallery checks that it is idle and then writes to
    // it; do not start a search in between.
    let _launching = state.jobs.launching();
    let job = state
        .jobs
        .prepare(&state.config, gallery.dir, max_pages, limit)
        .and_then(|config| {
            state
                .jobs
                .start(gallery.name.to_owned(), config, Task::Similar { seed })
        })
        .map_err(conflict)?;
    queued(job)
}
