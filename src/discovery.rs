//! Discovery from public result documents, without executing page scripts.

mod challenge;
mod page;
mod source;

use std::collections::BTreeMap;

use scraper::Selector;
use url::Url;

pub(crate) use self::{
    challenge::is_challenge,
    page::{NoRelatedFeed, parse_page},
    source::{Mode, Source, search_text},
};

/// Supported base domains for Yandex Images.
pub const SUPPORTED_DOMAINS: [&str; 6] = [
    "yandex.ru",
    "yandex.com",
    "yandex.by",
    "yandex.kz",
    "yandex.com.tr",
    "yandex.co.il",
];

/// Parse a selector written in this module; a typo is a programming error.
fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("valid CSS selector")
}

fn supported_host(host: &str) -> bool {
    SUPPORTED_DOMAINS.contains(&host.strip_prefix("www.").unwrap_or(host))
}

pub(crate) fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn is_yandex(url: &Url) -> bool {
    is_http(url) && url.port().is_none() && url.host_str().is_some_and(supported_host)
}

fn is_search_path(url: &Url) -> bool {
    matches!(
        url.path().trim_end_matches('/'),
        "/images/search" | "/gorsel/search"
    )
}

fn listing_mode(url: &Url) -> Option<Mode> {
    let params: BTreeMap<_, _> = url.query_pairs().collect();
    let get = |key| params.get(key).map(|v| v.as_ref()).unwrap_or_default();
    let rpt = get("rpt");
    if !get("img_url").is_empty() || (rpt == "simage" && !get("text").trim().is_empty()) {
        Some(Mode::Viewer)
    } else if get("cbir_page") == "similar" || rpt == "imagelike" {
        (!get("url").is_empty() || !get("cbir_id").is_empty()).then_some(Mode::Similar)
    } else if !get("text").trim().is_empty() {
        Some(Mode::Search)
    } else {
        None
    }
}

/// Replace every `key` parameter with a single one at the end of the query.
fn replace_pair(url: &mut Url, key: &str, value: &str) {
    let pairs: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(k, _)| k != key)
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(pairs)
        .append_pair(key, value);
}

#[cfg(test)]
mod tests;
