//! Request and response helpers for the local server.

use std::{
    collections::hash_map::RandomState,
    fs,
    hash::{BuildHasher, Hasher},
    io::{Cursor, Read},
    net::IpAddr,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Request, Response};

pub(super) type Reply = Response<Cursor<Vec<u8>>>;

const TOKEN_HEADER: &str = "X-Archive-Token";
/// The largest JSON request body.
const MAX_JSON: usize = 4096;

/// Accept loopback names on any port (so a Docker port mapping works), and
/// the bind address itself when it is a specific IP. Anything else could be a
/// DNS-rebinding page and is refused.
pub(super) fn host_allowed(host: &str, bind: IpAddr) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    };
    if name.eq_ignore_ascii_case("localhost") {
        return true;
    }
    name.parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_loopback() || (!bind.is_unspecified() && ip == bind))
}

pub(super) fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv(name))
        .map(|header| header.value.as_str())
}

/// Whether the request carries the per-launch token. The comparison takes
/// the same time wherever the first difference is.
pub(super) fn authorized(request: &Request, token: &str) -> bool {
    header(request, TOKEN_HEADER).is_some_and(|value| {
        value.len() == token.len()
            && value
                .bytes()
                .zip(token.bytes())
                .fold(0, |difference, (a, b)| difference | (a ^ b))
                == 0
    })
}

/// Read a request body of at most `max` bytes.
pub(super) fn read_body(request: &mut Request, max: usize) -> Result<Vec<u8>, Reply> {
    let too_large = || error(413, "the request body is too large");
    if request.body_length().is_some_and(|length| length > max) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    let reader = request.as_reader();
    if reader.take(max as u64 + 1).read_to_end(&mut body).is_err() {
        return Err(error(400, "could not read the request body"));
    }
    if body.len() > max {
        return Err(too_large());
    }
    Ok(body)
}

pub(super) fn read_json<T: DeserializeOwned>(request: &mut Request) -> Result<T, Reply> {
    let is_json =
        header(request, "Content-Type").is_some_and(|value| value.starts_with("application/json"));
    if !is_json {
        return Err(error(415, "expected JSON"));
    }
    let body = read_body(request, MAX_JSON)?;
    serde_json::from_slice(&body).map_err(|parse| error(400, &parse.to_string()))
}

// std seeds each RandomState from the OS; mixing a few gives an unguessable token.
pub(super) fn token() -> String {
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

/// Map a request path to an archived media file, accepting only the archive's naming scheme.
pub(super) fn media(path: &str) -> Option<(&str, &'static str)> {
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

/// Let a served gallery talk to this server and tell it the token.
pub(super) fn inject(html: &str, token: &str) -> String {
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

pub(super) fn file(dir: &Path, relative: &str, mime: &str) -> Reply {
    match fs::symlink_metadata(dir.join(relative)) {
        Ok(metadata) if metadata.is_file() => match fs::read(dir.join(relative)) {
            Ok(bytes) => respond(200, mime, bytes),
            Err(_) => text(500, "unreadable file"),
        },
        _ => text(404, "not found"),
    }
}

pub(super) fn respond(status: u16, mime: &str, body: impl Into<Vec<u8>>) -> Reply {
    let mut response = Response::from_data(body.into()).with_status_code(status);
    for (name, value) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
    ] {
        add_header(&mut response, name, value);
    }
    response
}

pub(super) fn redirect(location: &str) -> Reply {
    let mut response = text(308, "moved");
    add_header(&mut response, "Location", location);
    response
}

fn add_header(response: &mut Reply, name: &str, value: &str) {
    if let Ok(header) = Header::from_bytes(name.as_bytes().to_vec(), value.as_bytes().to_vec()) {
        response.add_header(header);
    }
}

pub(super) fn text(status: u16, message: &str) -> Reply {
    respond(status, "text/plain; charset=utf-8", message)
}

pub(super) fn json(status: u16, value: &impl Serialize) -> Reply {
    respond(
        status,
        "application/json",
        serde_json::to_vec(value).unwrap_or_default(),
    )
}

/// An API error, as the pages read it: `{"error": message}`.
pub(super) fn error(status: u16, message: &str) -> Reply {
    json(status, &serde_json::json!({ "error": message }))
}

/// An API error with its whole cause chain.
pub(super) fn failure(status: u16, cause: &anyhow::Error) -> Reply {
    error(status, &format!("{cause:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_http::TestRequest;

    fn request(content_type: &str, body: &'static str) -> Request {
        TestRequest::new()
            .with_method(tiny_http::Method::Post)
            .with_header(Header::from_bytes("Content-Type", content_type).unwrap())
            .with_body(body)
            .into()
    }

    fn error_of(reply: Reply) -> (u16, String) {
        let status = reply.status_code().0;
        let body: serde_json::Value =
            serde_json::from_slice(reply.into_reader().get_ref()).unwrap();
        (status, body["error"].as_str().unwrap().to_owned())
    }

    #[test]
    fn only_the_exact_token_is_authorized() {
        let with = |value: &str| -> Request {
            TestRequest::new()
                .with_header(Header::from_bytes(TOKEN_HEADER, value).unwrap())
                .into()
        };
        assert!(authorized(&with("abcd"), "abcd"));
        for value in ["abce", "abc", "abcde", ""] {
            assert!(!authorized(&with(value), "abcd"), "{value}");
        }
        assert!(!authorized(&TestRequest::new().into(), "abcd"));
    }

    #[test]
    fn request_body_errors_are_json_the_pages_can_show() {
        #[derive(serde::Deserialize, Debug)]
        struct Body {
            id: u32,
        }
        let Ok(parsed) = read_json::<Body>(&mut request("application/json", r#"{"id":7}"#)) else {
            panic!("valid JSON is refused");
        };
        assert_eq!(parsed.id, 7);

        let wrong_type = read_json::<Body>(&mut request("text/plain", "{}"))
            .err()
            .unwrap();
        assert_eq!(error_of(wrong_type), (415, "expected JSON".into()));

        let large: &'static str =
            Box::leak(format!(r#"{{"id":1,"x":"{}"}}"#, "a".repeat(MAX_JSON)).into_boxed_str());
        let too_large = read_json::<Body>(&mut request("application/json", large))
            .err()
            .unwrap();
        assert_eq!(error_of(too_large).0, 413);

        let invalid = read_json::<Body>(&mut request("application/json", "{"))
            .err()
            .unwrap();
        assert_eq!(error_of(invalid).0, 400);

        let upload = read_body(&mut request("image/png", "12345"), 4)
            .err()
            .unwrap();
        assert_eq!(error_of(upload).0, 413);
    }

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

    #[test]
    fn only_loopback_names_and_the_bind_address_are_trusted() {
        let any: IpAddr = "0.0.0.0".parse().unwrap();
        let lan: IpAddr = "192.168.1.5".parse().unwrap();
        for host in [
            "localhost:8787",
            "127.0.0.1:9000",
            "[::1]:80",
            "LOCALHOST",
            "127.0.0.1",
        ] {
            assert!(host_allowed(host, any), "{host}");
        }
        for host in [
            "evil.example:8787",
            "localhost.evil.example",
            "192.168.1.5:8787",
            "",
        ] {
            assert!(!host_allowed(host, any), "{host}");
        }
        assert!(host_allowed("192.168.1.5:8787", lan));
    }
}
