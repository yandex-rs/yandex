//! What to archive: a text search, an image viewer, or a similar-results page.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use url::Url;

use super::{is_http, is_search_path, is_yandex, listing_mode, replace_pair, supported_host};
use crate::config::SearchFilters;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Search,
    Viewer,
    Similar,
}

#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub(crate) url: Url,
    pub(crate) mode: Mode,
}

/// The search page of a supported domain, without a query.
fn search_url(domain: &str) -> Result<Url> {
    let domain = domain.trim().to_ascii_lowercase();
    ensure!(supported_host(&domain), "unsupported Yandex Images domain");
    let path = if domain.ends_with(".com.tr") {
        "/gorsel/search"
    } else {
        "/images/search"
    };
    Ok(Url::parse(&format!("https://{domain}{path}"))?)
}

/// The complete search text of a Yandex results URL, to search with again.
pub(crate) fn search_text(url: &Url) -> Option<String> {
    url.query_pairs()
        .find(|(key, value)| key == "text" && !value.trim().is_empty())
        .map(|(_, text)| text.trim().to_owned())
}

fn looks_like_url(input: &str) -> bool {
    input.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || (!scheme.contains(char::is_whitespace) && rest.starts_with("//"))
    })
}

impl Source {
    /// A text query for `domain`, or a pasted Yandex Images URL. Filters apply
    /// to text searches only.
    pub(crate) fn parse(input: &str, domain: &str, filters: &SearchFilters) -> Result<Self> {
        let input = input.trim();
        ensure!(!input.is_empty(), "expected a query or a Yandex Images URL");
        let mut source = if input.starts_with("//") {
            Self::from_url(&format!("https:{input}"))?
        } else if looks_like_url(input) {
            Self::from_url(input)?
        } else {
            let mut url = search_url(domain)?;
            url.query_pairs_mut().append_pair("text", input);
            Self {
                url,
                mode: Mode::Search,
            }
        };
        if source.mode == Mode::Search {
            for (key, value) in filters.params() {
                replace_pair(&mut source.url, key, value);
            }
        }
        Ok(source)
    }

    /// A Yandex Images results, viewer, or similar-results URL.
    pub(crate) fn from_url(url: &str) -> Result<Self> {
        let mut url = Url::parse(url).context("invalid Yandex Images URL")?;
        ensure!(
            is_yandex(&url) && is_search_path(&url),
            "unsupported Yandex Images URL"
        );
        let mode = listing_mode(&url).context("URL must specify a text query or an image")?;
        url.set_fragment(None);
        Ok(Self { url, mode })
    }

    /// The image viewer that Yandex opens when a result is clicked in a text
    /// search. Its related-images feed (the images shown around and below the
    /// selected one) needs the search text; it does not need `pos`.
    pub(crate) fn viewer_for(original: &Url, text: &str, domain: &str) -> Result<Self> {
        ensure!(
            is_http(original),
            "the seed must have a public HTTP(S) original URL"
        );
        let text = text.trim();
        ensure!(!text.is_empty(), "the image viewer needs the search text");
        let mut url = search_url(domain)?;
        url.query_pairs_mut()
            .append_pair("img_url", original.as_str())
            .append_pair("rpt", "simage")
            .append_pair("text", text);
        Ok(Self {
            url,
            mode: Mode::Viewer,
        })
    }

    /// Yandex's reverse image search for an original URL (`/search?url=`).
    pub(crate) fn similar_for(original: &Url, domain: &str) -> Result<Self> {
        ensure!(
            is_http(original),
            "the seed must have a public HTTP(S) original URL"
        );
        let mut url = search_url(domain)?;
        url.query_pairs_mut()
            .append_pair("url", original.as_str())
            .append_pair("rpt", "imageview")
            .append_pair("cbir_page", "similar");
        Ok(Self {
            url,
            mode: Mode::Similar,
        })
    }

    /// Where the site's "search by image" form uploads a picture.
    pub(crate) fn upload_url(domain: &str) -> Result<Url> {
        let mut url = search_url(domain)?;
        url.query_pairs_mut()
            .append_pair("rpt", "imageview")
            .append_pair("format", "json")
            .append_pair(
                "request",
                r#"{"blocks":[{"block":"b-page_type_search-by-image__link"}]}"#,
            );
        Ok(url)
    }

    /// The similar-results page for an uploaded picture. The upload response
    /// names Yandex's stored copy (`cbirId`, `originalImageUrl`); results are
    /// served by the host that answered, after any regional redirect.
    pub(crate) fn uploaded(response_url: &Url, body: &str) -> Result<Self> {
        let state: Value =
            serde_json::from_str(body).context("unrecognized Yandex image upload response")?;
        let params = state
            .pointer("/blocks/0/params")
            .context("Yandex did not accept the uploaded image")?;
        let cbir_id = params
            .get("cbirId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .context("Yandex did not return an image ID for the upload")?;
        let mut url = response_url.clone();
        url.query_pairs_mut()
            .clear()
            .append_pair("cbir_id", cbir_id)
            .append_pair("rpt", "imageview");
        if let Some(stored) = params.get("originalImageUrl").and_then(Value::as_str) {
            url.query_pairs_mut().append_pair("url", stored);
        }
        url.query_pairs_mut().append_pair("cbir_page", "similar");
        let source = Self::from_url(url.as_str())?;
        ensure!(
            source.mode == Mode::Similar,
            "unexpected Yandex upload result"
        );
        Ok(source)
    }

    /// Offset is relative to the starting `p` parameter (zero when absent).
    /// A viewer is a seed, not a `p`-indexed result list; use its `Page::next`.
    pub(crate) fn page(&self, offset: usize) -> Result<Url> {
        if offset == 0 {
            return Ok(self.url.clone());
        }
        ensure!(
            self.mode != Mode::Viewer,
            "viewer pagination requires a related-results link"
        );
        let first = self
            .url
            .query_pairs()
            .find(|(k, _)| k == "p")
            .map(|(_, p)| p.parse::<usize>())
            .transpose()
            .context("invalid starting page")?
            .unwrap_or(0);
        let index = first.checked_add(offset).context("page index overflow")?;
        let mut url = self.url.clone();
        replace_pair(&mut url, "p", &index.to_string());
        if self.mode == Mode::Similar {
            // The first dedicated CBIR page uses imageview, its continuation
            // uses imagelike. All other original seed parameters are kept.
            replace_pair(&mut url, "rpt", "imagelike");
        }
        Ok(url)
    }
}
