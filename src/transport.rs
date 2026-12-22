//! Bounded fetches, with separate listing and original-media clients.

use std::{
    borrow::Cow,
    io::Read,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    StatusCode,
    blocking::Client,
    header::{CONTENT_TYPE, RETRY_AFTER},
    redirect,
};
use url::Url;

use crate::{
    Challenge, Config, Observer,
    discovery::{is_challenge, is_http, is_yandex},
    hex,
    storage::Format,
};

pub(crate) const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_CHALLENGE_RETRIES: usize = 3;
const MAX_REDIRECTS: usize = 5;

/// One request, with everything needed to repeat it after a challenge.
pub(crate) enum Request<'a> {
    /// A Yandex results page or feed.
    Listing(&'a Url),
    /// Media from any public host, of at most `max` bytes.
    Original { url: &'a Url, max: usize },
    /// An image for a Yandex page, as a `multipart/form-data` field named
    /// `upfile`, the way the site's "search by image" form sends it.
    Upload {
        url: &'a Url,
        image: &'a [u8],
        format: Format,
    },
}

impl Request<'_> {
    /// Whether this response is a Yandex verification page. The body of an
    /// original is media, so only its final URL can tell.
    fn is_challenged(&self, response: &Response) -> bool {
        let html = match self {
            Self::Original { .. } => Cow::Borrowed(""),
            Self::Listing(_) | Self::Upload { .. } => response.text(),
        };
        is_challenge(&response.url, &html)
    }
}

pub(crate) struct Response {
    pub(crate) url: Url,
    pub(crate) status: StatusCode,
    pub(crate) retry_after: Option<String>,
    pub(crate) body: Vec<u8>,
}

impl Response {
    pub(crate) fn check(&self) -> Result<()> {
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

    pub(crate) fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.body)
    }
}

pub(crate) trait Transport {
    fn send(&mut self, request: &Request<'_>) -> Result<Response>;

    /// Listings come from a file saved in a browser, not from Yandex.
    fn is_saved(&self) -> bool {
        false
    }
}

/// Serves one browser-saved results page, and fetches originals with `media`.
pub(crate) struct SavedListing<T> {
    html: Option<Vec<u8>>,
    pub(crate) media: T,
}

impl<T> SavedListing<T> {
    pub(crate) fn new(html: Vec<u8>, media: T) -> Self {
        Self {
            html: Some(html),
            media,
        }
    }
}

impl<T: Transport> Transport for SavedListing<T> {
    fn send(&mut self, request: &Request<'_>) -> Result<Response> {
        match request {
            Request::Original { .. } => self.media.send(request),
            Request::Listing(url) => Ok(Response {
                url: (*url).clone(),
                status: StatusCode::OK,
                retry_after: None,
                body: self
                    .html
                    .take()
                    .context("only one saved results page can be imported per run")?,
            }),
            Request::Upload { .. } => bail!("image uploads need a live connection"),
        }
    }

    fn is_saved(&self) -> bool {
        true
    }
}

/// Send a request, repeating it at a verification challenge for as long as
/// `observer` asks to, up to [`MAX_CHALLENGE_RETRIES`] times.
pub(crate) fn fetch(
    transport: &mut impl Transport,
    request: &Request<'_>,
    can_import_results: bool,
    observer: &mut impl Observer,
) -> Result<Response> {
    let mut retries = 0;
    loop {
        let response = transport.send(request)?;
        if !request.is_challenged(&response) {
            return Ok(response);
        }
        let challenge = Challenge {
            url: response.url,
            can_import_results,
        };
        if retries == MAX_CHALLENGE_RETRIES || !observer.retry_challenge(&challenge) {
            return Err(challenge.into());
        }
        retries += 1;
    }
}

pub(crate) struct Http {
    listings: Client,
    media: Client,
    delay: Duration,
    last: Option<Instant>,
}

/// Install ring as the process-wide rustls provider. reqwest is built without
/// a provider and panics when a client is built before one is installed, so
/// call this before building any client. Repeated calls are harmless.
pub(crate) fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

impl Http {
    pub(crate) fn new(config: &Config) -> Result<Self> {
        install_crypto_provider();
        let build = |cookies: bool, allows: fn(&Url) -> bool| {
            Client::builder()
                .timeout(config.timeout())
                .user_agent(concat!("yandex-archive/", env!("CARGO_PKG_VERSION")))
                .cookie_store(cookies)
                .redirect(redirect::Policy::custom(move |attempt| {
                    if attempt.previous().len() >= MAX_REDIRECTS {
                        attempt.error("redirect limit reached")
                    } else if !allows(attempt.url()) {
                        attempt.error("redirect outside allowed URLs")
                    } else {
                        attempt.follow()
                    }
                }))
                .build()
        };
        Ok(Self {
            listings: build(true, is_yandex)?,
            media: build(false, is_http)?,
            delay: Duration::from_millis(config.request_delay_ms),
            last: None,
        })
    }

    /// Keep the configured minimum interval between request starts.
    fn pace(&mut self) {
        if let Some(last) = self.last {
            thread::sleep(self.delay.saturating_sub(last.elapsed()));
        }
        self.last = Some(Instant::now());
    }
}

impl Transport for Http {
    fn send(&mut self, request: &Request<'_>) -> Result<Response> {
        let (builder, max, failure) = match *request {
            Request::Listing(url) => {
                ensure!(is_yandex(url), "unsupported request URL");
                (
                    self.listings.get(url.clone()),
                    MAX_PAGE_BYTES,
                    "request failed",
                )
            }
            Request::Original { url, max } => {
                ensure!(is_http(url), "unsupported request URL");
                (self.media.get(url.clone()), max, "request failed")
            }
            Request::Upload { url, image, format } => {
                ensure!(is_yandex(url), "unsupported upload URL");
                let (content_type, body) = multipart_image(image, format);
                let upload = self.listings.post(url.clone());
                (
                    upload.header(CONTENT_TYPE, content_type).body(body),
                    MAX_PAGE_BYTES,
                    "upload failed",
                )
            }
        };
        self.pace();
        let response = builder
            .send()
            .map_err(reqwest::Error::without_url)
            .context(failure)?;
        // A challenge page or a failed original has no body worth reading.
        let read_body = match request {
            Request::Listing(_) | Request::Upload { .. } => !is_challenge(response.url(), ""),
            Request::Original { .. } => response.status().is_success(),
        };
        bounded_response(response, max, read_body)
    }
}

/// Keep what the caller needs from a response: read at most `max` body bytes,
/// unless the body is not wanted or the response is a rate limit.
fn bounded_response(
    response: reqwest::blocking::Response,
    max: usize,
    read_body: bool,
) -> Result<Response> {
    let status = response.status();
    let url = response.url().clone();
    let retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let mut body = Vec::new();
    if read_body && status != StatusCode::TOO_MANY_REQUESTS {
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
        url,
        status,
        retry_after,
        body,
    })
}

/// A one-field multipart body. The boundary is derived from the image, so it
/// cannot occur inside it by accident in practice; a collision is rechecked.
fn multipart_image(image: &[u8], format: Format) -> (String, Vec<u8>) {
    let mut boundary = hex::sha256(image);
    boundary.truncate(24);
    while image
        .windows(boundary.len())
        .any(|w| w == boundary.as_bytes())
    {
        boundary.push('x');
    }
    let (extension, mime) = (format.name(), format.mime());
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
        let (content_type, body) = multipart_image(b"\x89PNG data", Format::Png);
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
