//! Bounded fetches, with separate listing and original-media clients.

use std::{
    io::Read,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{StatusCode, blocking::Client, header::RETRY_AFTER, redirect};
use url::Url;

use crate::{
    Challenge, Config,
    discovery::{is_challenge, is_http, is_yandex},
};

pub(super) const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_CHALLENGE_RETRIES: usize = 3;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestKind {
    Listing,
    Original,
}

impl RequestKind {
    fn allows(self, url: &Url) -> bool {
        match self {
            Self::Listing => is_yandex(url),
            Self::Original => is_http(url),
        }
    }
}

pub(super) struct Response {
    pub(super) url: Url,
    pub(super) status: StatusCode,
    pub(super) retry_after: Option<String>,
    pub(super) body: Vec<u8>,
}

impl Response {
    pub(super) fn check(&self) -> Result<()> {
        if self.status == StatusCode::TOO_MANY_REQUESTS {
            let hint = self
                .retry_after
                .as_deref()
                .map(|value| format!(" (Retry-After: {value})"))
                .unwrap_or_default();
            bail!("HTTP 429 rate limit{hint}; completed work was preserved");
        }
        ensure!(self.status.is_success(), "HTTP {}", self.status);
        Ok(())
    }
}

pub(super) trait Transport {
    fn get(&mut self, url: &Url, max: usize, kind: RequestKind) -> Result<Response>;

    /// Upload an image to a Yandex page as a `multipart/form-data` field named
    /// `upfile`, the way the site's "search by image" form does.
    fn post_image(&mut self, url: &Url, image: &[u8], mime: &str) -> Result<Response> {
        let _ = (url, image, mime);
        bail!("image uploads need a live connection")
    }

    fn is_saved(&self) -> bool {
        false
    }
}

pub(super) struct SavedListing<T> {
    pub(super) html: Option<Vec<u8>>,
    pub(super) media: T,
}

impl<T: Transport> Transport for SavedListing<T> {
    fn get(&mut self, url: &Url, max: usize, kind: RequestKind) -> Result<Response> {
        if kind == RequestKind::Original {
            return self.media.get(url, max, kind);
        }
        let body = self
            .html
            .take()
            .context("only one saved results page can be imported per run")?;
        Ok(Response {
            url: url.clone(),
            status: StatusCode::OK,
            retry_after: None,
            body,
        })
    }

    fn is_saved(&self) -> bool {
        true
    }
}

pub(super) fn request(
    transport: &mut impl Transport,
    url: &Url,
    max: usize,
    kind: RequestKind,
    can_import_results: bool,
    retry: &mut impl FnMut(&Challenge) -> bool,
) -> Result<Response> {
    let mut retries = 0;
    loop {
        let response = transport.get(url, max, kind)?;
        let html = if kind == RequestKind::Listing {
            String::from_utf8_lossy(&response.body)
        } else {
            "".into()
        };
        if !is_challenge(&response.url, &html) {
            return Ok(response);
        }
        let challenge = Challenge {
            url: response.url,
            can_import_results,
        };
        if retries == MAX_CHALLENGE_RETRIES || !retry(&challenge) {
            return Err(challenge.into());
        }
        retries += 1;
    }
}

pub(super) struct Http {
    listings: Client,
    media: Client,
    delay: Duration,
    last: Option<Instant>,
}

impl Http {
    pub(super) fn new(config: &Config) -> Result<Self> {
        // reqwest uses the process-wide rustls provider; ring is the only one
        // compiled in. Installing it again (another client) is harmless.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let build = |kind: RequestKind| {
            Client::builder()
                .timeout(config.timeout())
                .user_agent(concat!("yandex-archive/", env!("CARGO_PKG_VERSION")))
                .cookie_store(kind == RequestKind::Listing)
                .redirect(redirect::Policy::custom(move |attempt| {
                    if attempt.previous().len() >= MAX_REDIRECTS {
                        attempt.error("redirect limit reached")
                    } else if !kind.allows(attempt.url()) {
                        attempt.error("redirect outside allowed URLs")
                    } else {
                        attempt.follow()
                    }
                }))
                .build()
        };
        Ok(Self {
            listings: build(RequestKind::Listing)?,
            media: build(RequestKind::Original)?,
            delay: Duration::from_millis(config.request_delay_ms),
            last: None,
        })
    }
}

impl Http {
    /// Keep the configured minimum interval between request starts.
    fn pace(&mut self) {
        if let Some(last) = self.last {
            thread::sleep(self.delay.saturating_sub(last.elapsed()));
        }
        self.last = Some(Instant::now());
    }
}

impl Transport for Http {
    fn post_image(&mut self, url: &Url, image: &[u8], mime: &str) -> Result<Response> {
        ensure!(is_yandex(url), "unsupported upload URL");
        self.pace();
        let (content_type, body) = multipart_image(image, mime);
        let response = self
            .listings
            .post(url.clone())
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .map_err(reqwest::Error::without_url)
            .context("upload failed")?;
        let status = response.status();
        let result_url = response.url().clone();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut body = Vec::new();
        response
            .take(MAX_PAGE_BYTES as u64 + 1)
            .read_to_end(&mut body)?;
        ensure!(body.len() <= MAX_PAGE_BYTES, "upload response is too large");
        Ok(Response {
            url: result_url,
            status,
            retry_after,
            body,
        })
    }

    fn get(&mut self, url: &Url, max: usize, kind: RequestKind) -> Result<Response> {
        ensure!(kind.allows(url), "unsupported request URL");
        self.pace();
        let client = match kind {
            RequestKind::Listing => &self.listings,
            RequestKind::Original => &self.media,
        };
        let response = client
            .get(url.clone())
            .send()
            .map_err(reqwest::Error::without_url)
            .context("request failed")?;
        let status = response.status();
        let result_url = response.url().clone();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut body = Vec::new();
        let read_body = match kind {
            RequestKind::Listing => !is_challenge(&result_url, ""),
            RequestKind::Original => status.is_success(),
        };
        if status != StatusCode::TOO_MANY_REQUESTS && read_body {
            ensure!(
                response
                    .content_length()
                    .is_none_or(|len| len <= max as u64),
                "response exceeds {max} bytes"
            );
            response.take(max as u64 + 1).read_to_end(&mut body)?;
            ensure!(body.len() <= max, "response exceeds {max} bytes");
        }
        Ok(Response {
            url: result_url,
            status,
            retry_after,
            body,
        })
    }
}

/// A one-field multipart body. The boundary is derived from the image, so it
/// cannot occur inside it by accident in practice; a collision is rechecked.
fn multipart_image(image: &[u8], mime: &str) -> (String, Vec<u8>) {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(image);
    let mut boundary: String = digest[..12].iter().map(|b| format!("{b:02x}")).collect();
    while image
        .windows(boundary.len())
        .any(|w| w == boundary.as_bytes())
    {
        boundary.push('x');
    }
    let extension = mime.strip_prefix("image/").unwrap_or("jpg");
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"upfile\"; filename=\"image.{extension}\"\r\nContent-Type: {mime}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(image);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_body_wraps_the_image_in_one_upfile_field() {
        let (content_type, body) = multipart_image(b"\x89PNG data", "image/png");
        let boundary = content_type
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains(
            "name=\"upfile\"; filename=\"image.png\"\r\nContent-Type: image/png\r\n\r\n"
        ));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
        assert!(body.windows(9).any(|w| w == b"\x89PNG data"));
    }
}
