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
mod routes;
mod uploads;

use std::{
    fs,
    net::{IpAddr, SocketAddr},
    panic::{self, AssertUnwindSafe},
    thread,
};

use anyhow::{Context, Result, anyhow};
use percent_encoding::percent_decode_str;
use tiny_http::{Request, Server};

use self::{
    http::{
        Reply, authorized, error, failure, header, host_allowed, redirect, respond, text, token,
    },
    jobs::Jobs,
    library::Library,
    routes::{GalleryRef, gallery_api, gallery_file, library_api},
};
use crate::{Config, storage::Archive};

/// Requests handled at once. A few are enough for one browser; more than one
/// keeps the pages responsive while a picture is downloaded for a search.
const WORKERS: usize = 4;

/// Serve the folder `config.output` (created if missing) until the process
/// ends. Bind to `127.0.0.1` for local use; port 0 picks a free port. `ready`
/// receives the address to open. Searches started from the pages use
/// `config`, with the page and image limits chosen in the page.
pub fn serve(config: &Config, bind: SocketAddr, ready: impl FnOnce(&str)) -> Result<()> {
    // Fail now rather than on every search started from the pages.
    config.validate()?;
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
    thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                for mut request in server.incoming_requests() {
                    // A panic answers this request with an error instead of
                    // ending the worker thread for every later request.
                    let response =
                        panic::catch_unwind(AssertUnwindSafe(|| handle(&state, &mut request)))
                            .unwrap_or_else(|_| text(500, "internal server error"));
                    let _ = request.respond(response);
                }
            });
        }
    });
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
    if path == "/" || path == "/index.html" {
        return match library::page(&state.token) {
            Ok(html) => respond(200, "text/html; charset=utf-8", html),
            Err(cause) => failure(500, &cause),
        };
    }
    let unauthorized = || error(403, "missing or invalid token");
    if let Some(endpoint) = path.strip_prefix("/api/") {
        if !authorized(request, &state.token) {
            return unauthorized();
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
    let gallery = GalleryRef {
        name: &name,
        dir: &dir,
    };
    match inner.strip_prefix("api/") {
        Some(_) if !authorized(request, &state.token) => unauthorized(),
        Some(endpoint) => gallery_api(state, gallery, endpoint, request),
        None => gallery_file(state, gallery, inner, request),
    }
}
