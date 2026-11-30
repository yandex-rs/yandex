//! A small local server that adds management actions to the offline gallery:
//! moving or deleting images and searching for similar images.
//!
//! It binds to the loopback interface only, serves just the archive's own
//! files, and accepts changes only with a per-launch token that the served
//! page receives. A copy of `index.html` opened from disk has no token, so its
//! management buttons stay hidden.

mod jobs;

use std::{
    collections::hash_map::RandomState,
    fs,
    hash::{BuildHasher, Hasher},
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Method, Request, Response, Server};

use self::jobs::{Jobs, SimilarRequest};
use crate::{
    Config,
    gallery::HTML_NAME,
    storage::{Archive, Manage},
};

const TOKEN_HEADER: &str = "X-Archive-Token";
const MAX_BODY: u64 = 4096;

/// Serve the archive in `config.output` at `http://127.0.0.1:<port>/` until
/// the process ends. Pass port 0 to pick a free port. `ready` receives the
/// gallery URL. Similar-image searches started from the gallery use `config`,
/// with the page and image limits chosen in the gallery.
pub fn serve(config: &Config, port: u16, ready: impl FnOnce(&str)) -> Result<()> {
    let dir = config
        .output
        .canonicalize()
        .context("open the archive directory")?;
    anyhow::ensure!(
        dir.join("index.json").is_file(),
        "{} has no index.json; archive something into it first",
        dir.display()
    );
    // Refresh the gallery for the current version, unless a run is writing it.
    if let Err(error) = Archive::generate_offline(&dir)
        && !dir.join(HTML_NAME).is_file()
    {
        return Err(error);
    }
    let server = Server::http(("127.0.0.1", port)).map_err(|error| anyhow!("{error}"))?;
    let port = server
        .server_addr()
        .to_ip()
        .context("server has no IP address")?
        .port();
    let state = State {
        config: Config {
            output: dir.clone(),
            ..config.clone()
        },
        dir,
        port,
        token: token(),
        jobs: Jobs::default(),
    };
    ready(&format!("http://127.0.0.1:{port}/"));
    for mut request in server.incoming_requests() {
        let response = handle(&state, &mut request);
        let _ = request.respond(response);
    }
    Ok(())
}

struct State {
    dir: std::path::PathBuf,
    port: u16,
    token: String,
    config: Config,
    jobs: Jobs,
}

type Reply = Response<std::io::Cursor<Vec<u8>>>;

fn handle(state: &State, request: &mut Request) -> Reply {
    let State {
        dir,
        port,
        token,
        config,
        jobs,
    } = state;
    let dir = dir.as_path();
    // Refuse other Host names so a DNS-rebound page cannot reach the API.
    let host = header(request, "Host").unwrap_or_default();
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return text(403, "forbidden host");
    }
    let path = request
        .url()
        .split(['?', '#'])
        .next()
        .unwrap_or("/")
        .to_owned();
    let authorized = authorized(request, token);
    match (request.method(), path.as_str()) {
        (Method::Get, "/" | "/index.html") => match fs::read_to_string(dir.join(HTML_NAME)) {
            Ok(html) => respond(200, "text/html; charset=utf-8", inject(&html, token)),
            Err(_) => text(404, "index.html is missing; run yandex --render-existing"),
        },
        (Method::Get, "/index.json") => file(dir, "index.json", "application/json"),
        (Method::Get, "/api/status") if authorized => json(
            200,
            &serde_json::json!({
                "ok": true,
                "max_pages": config.max_pages,
                "limit": config.limit,
            }),
        ),
        (Method::Get, "/api/job") if authorized => json(200, &jobs.latest()),
        (Method::Get, "/api/data") if authorized => match Archive::gallery_data(dir) {
            Ok(data) => respond(200, "application/json", data),
            Err(error) => failure(500, &error),
        },
        (Method::Get, path) => match media(path) {
            Some((relative, mime)) => file(dir, relative, mime),
            None => text(404, "not found"),
        },
        (Method::Post, "/api/manage") if authorized => match read_json::<ManageRequest>(request) {
            Ok(parsed) => match Archive::manage(dir, &parsed.id, parsed.action) {
                Ok(state) => json(200, &state),
                Err(error) => failure(409, &error),
            },
            Err(reply) => reply,
        },
        (Method::Post, "/api/similar") if authorized => {
            match read_json::<SimilarRequest>(request) {
                Ok(parsed) => match jobs.start(config, parsed) {
                    Ok(job) => json(202, &job),
                    Err(error) => failure(409, &error),
                },
                Err(reply) => reply,
            }
        }
        (Method::Post, "/api/job/stop") if authorized => {
            json(200, &serde_json::json!({ "stopping": jobs.stop() }))
        }
        (_, path) if path.starts_with("/api/") => text(403, "missing or invalid token"),
        _ => text(405, "method not allowed"),
    }
}

#[derive(Deserialize)]
struct ManageRequest {
    id: String,
    action: Manage,
}

fn read_json<T: DeserializeOwned>(request: &mut Request) -> Result<T, Reply> {
    let is_json =
        header(request, "Content-Type").is_some_and(|value| value.starts_with("application/json"));
    if !is_json {
        return Err(text(415, "expected JSON"));
    }
    let mut body = Vec::new();
    let reader = request.as_reader();
    if reader.take(MAX_BODY + 1).read_to_end(&mut body).is_err() || body.len() as u64 > MAX_BODY {
        return Err(text(400, "invalid request body"));
    }
    serde_json::from_slice(&body)
        .map_err(|error| json(400, &serde_json::json!({ "error": error.to_string() })))
}

fn failure(status: u16, error: &anyhow::Error) -> Reply {
    json(
        status,
        &serde_json::json!({ "error": format!("{error:#}") }),
    )
}

/// Map a request path to an archived media file, accepting only the archive's naming scheme.
fn media(path: &str) -> Option<(&str, &'static str)> {
    let relative = path.strip_prefix('/')?;
    let (group, name) = relative.split_once('/')?;
    if group != "images" && group != "review" {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.')?;
    let (hash, serial) = stem
        .split_once('-')
        .map_or((stem, None), |(a, b)| (a, Some(b)));
    let valid = hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && serial.is_none_or(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    let mime = match ext {
        "jpg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    };
    valid.then_some((relative, mime))
}

/// Let the served page talk to this server and tell it the token.
fn inject(html: &str, token: &str) -> String {
    html.replacen(
        "default-src 'none';",
        "default-src 'none'; connect-src 'self';",
        1,
    )
    .replacen(
        "<meta charset=\"utf-8\">",
        &format!("<meta charset=\"utf-8\">\n<meta name=\"yandex-server\" content=\"{token}\">"),
        1,
    )
}

fn authorized(request: &Request, token: &str) -> bool {
    header(request, TOKEN_HEADER).is_some_and(|value| value == token)
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv(name))
        .map(|header| header.value.as_str())
}

// std seeds each RandomState from the OS; mixing a few gives an unguessable token.
fn token() -> String {
    let mut seed = Sha256::new();
    for _ in 0..4 {
        seed.update(RandomState::new().build_hasher().finish().to_le_bytes());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    seed.update(now.as_nanos().to_le_bytes());
    seed.update(std::process::id().to_le_bytes());
    seed.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn file(dir: &Path, relative: &str, mime: &str) -> Reply {
    match fs::symlink_metadata(dir.join(relative)) {
        Ok(metadata) if metadata.is_file() => match fs::read(dir.join(relative)) {
            Ok(bytes) => respond(200, mime, bytes),
            Err(_) => text(500, "unreadable file"),
        },
        _ => text(404, "not found"),
    }
}

fn respond(status: u16, mime: &str, body: impl Into<Vec<u8>>) -> Reply {
    let mut response = Response::from_data(body.into()).with_status_code(status);
    for (name, value) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
    ] {
        if let Ok(header) = Header::from_bytes(name.as_bytes().to_vec(), value.as_bytes().to_vec())
        {
            response.add_header(header);
        }
    }
    response
}

fn text(status: u16, message: &str) -> Reply {
    respond(status, "text/plain; charset=utf-8", message)
}

fn json(status: u16, value: &impl serde::Serialize) -> Reply {
    respond(
        status,
        "application/json",
        serde_json::to_vec(value).unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_only_archive_media_names() {
        let id = "a".repeat(64);
        assert_eq!(
            media(&format!("/images/{id}.png")),
            Some((&*format!("images/{id}.png"), "image/png"))
        );
        assert!(media(&format!("/review/{id}-2.jpg")).is_some());
        for path in [
            "/images/../index.json".to_owned(),
            format!("/other/{id}.png"),
            format!("/images/{id}.svg"),
            format!("/images/{id}-.png"),
            "/images/short.png".to_owned(),
        ] {
            assert!(media(&path).is_none(), "{path}");
        }
    }

    #[test]
    fn served_page_receives_token_and_connect_permission() {
        let html = crate::gallery::tests::sample_html();
        let served = inject(&html, "abc");
        assert!(served.contains("connect-src 'self'"));
        assert!(served.contains(r#"<meta name="yandex-server" content="abc">"#));
        assert!(!html.contains(r#"<meta name="yandex-server""#));
        assert!(!html.contains("connect-src"));
    }
}
