//! A small local server for a folder of galleries.
//!
//! `/` lists every archive in the folder and can start a new one from a
//! search query. Each archive is served at `/g/<name>/` with actions to move
//! or delete images and to search for similar images.
//!
//! The server refuses Host names other than loopback names and its own bind
//! address, serves only archive files, and accepts changes only with a
//! per-launch token that the pages it serves receive. A copy of `index.html`
//! opened from disk has no token, so its server-only controls stay hidden.

mod http;
mod jobs;
mod library;

use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::Path,
};

use anyhow::{Context, Result, anyhow, ensure};
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tiny_http::{Method, Request, Server};

use self::{
    http::{
        Reply, authorized, failure, file, header, host_allowed, inject, json, media, read_json,
        redirect, respond, text, token,
    },
    jobs::{Jobs, SimilarRequest, Target, Task},
    library::Library,
};
use crate::{
    Config,
    discovery::Source,
    gallery::HTML_NAME,
    storage::{Archive, Manage},
};

const MAX_QUERY: usize = 2000;

/// Serve the folder `config.output` (created if missing) until the process
/// ends. Bind to `127.0.0.1` for local use; port 0 picks a free port. `ready`
/// receives the address to open. Searches started from the pages use
/// `config`, with the page and image limits chosen in the page.
pub fn serve(config: &Config, bind: SocketAddr, ready: impl FnOnce(&str)) -> Result<()> {
    fs::create_dir_all(&config.output)
        .with_context(|| format!("create {}", config.output.display()))?;
    let root = config
        .output
        .canonicalize()
        .context("open the library folder")?;
    let library = Library::new(root.clone());
    // Bring existing galleries up to date with this version, unless a run is
    // writing one of them right now.
    for gallery in library.galleries() {
        if let Some(dir) = library.resolve(&gallery.name) {
            let _ = Archive::generate_offline(&dir);
        }
    }
    let server = Server::http(bind).map_err(|error| anyhow!("{error}"))?;
    let address = server
        .server_addr()
        .to_ip()
        .context("server has no IP address")?;
    let state = State {
        library,
        bind: address.ip(),
        token: token(),
        config: Config {
            output: root,
            ..config.clone()
        },
        jobs: Jobs::default(),
    };
    let host = match address.ip() {
        ip if ip.is_unspecified() || ip.is_loopback() => "localhost".to_owned(),
        IpAddr::V6(ip) => format!("[{ip}]"),
        IpAddr::V4(ip) => ip.to_string(),
    };
    ready(&format!("http://{host}:{}/", address.port()));
    for mut request in server.incoming_requests() {
        let response = handle(&state, &mut request);
        let _ = request.respond(response);
    }
    Ok(())
}

struct State {
    library: Library,
    bind: IpAddr,
    token: String,
    config: Config,
    jobs: Jobs,
}

fn handle(state: &State, request: &mut Request) -> Reply {
    if !host_allowed(header(request, "Host").unwrap_or_default(), state.bind) {
        return text(403, "forbidden host");
    }
    let path = request
        .url()
        .split(['?', '#'])
        .next()
        .unwrap_or("/")
        .to_owned();
    let authorized = authorized(request, &state.token);
    if path == "/" || path == "/index.html" {
        return match library::page(&state.token) {
            Ok(html) => respond(200, "text/html; charset=utf-8", html),
            Err(error) => failure(500, &error),
        };
    }
    if let Some(endpoint) = path.strip_prefix("/api/") {
        if !authorized {
            return text(403, "missing or invalid token");
        }
        return library_api(state, endpoint, request);
    }
    let Some(rest) = path.strip_prefix("/g/") else {
        return text(404, "not found");
    };
    let Some((encoded, inner)) = rest.split_once('/') else {
        // Relative links in a gallery need the trailing slash.
        return redirect(&format!("{path}/"));
    };
    let Ok(name) = percent_decode_str(encoded).decode_utf8() else {
        return text(404, "not found");
    };
    let Some(dir) = state.library.resolve(&name) else {
        return text(404, "no such gallery");
    };
    gallery_route(
        state,
        &name,
        &dir,
        &format!("/{inner}"),
        authorized,
        request,
    )
}

#[derive(Deserialize)]
struct NewGallery {
    query: String,
    #[serde(default)]
    name: Option<String>,
    max_pages: usize,
    limit: usize,
}

fn library_api(state: &State, endpoint: &str, request: &mut Request) -> Reply {
    let State {
        library,
        config,
        jobs,
        ..
    } = state;
    match (request.method(), endpoint) {
        (Method::Get, "status") => json(
            200,
            &serde_json::json!({ "ok": true, "max_pages": config.max_pages, "limit": config.limit }),
        ),
        (Method::Get, "galleries") => json(200, &library.galleries()),
        (Method::Get, "job") => json(200, &jobs.latest()),
        (Method::Post, "job/stop") => json(200, &serde_json::json!({ "stopping": jobs.stop() })),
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

fn gallery_route(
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
