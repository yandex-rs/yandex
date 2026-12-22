//! Read the originals and the next page out of a listing document.

use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use super::{
    Mode, Source, is_challenge, is_http, is_search_path, is_yandex, listing_mode, replace_pair,
    selector,
};

static STATE_ELEMENTS: LazyLock<Selector> =
    LazyLock::new(|| selector("[data-state], [data-bem], script[type='application/json']"));
static NEXT_LINKS: LazyLock<Selector> =
    LazyLock::new(|| selector("a[rel~='next'], link[rel~='next']"));

/// The image viewer loaded but offered no related images to follow.
#[derive(Debug)]
pub(crate) struct NoRelatedFeed;

impl std::fmt::Display for NoRelatedFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Yandex viewer did not expose a related-images feed or related results")
    }
}

impl std::error::Error for NoRelatedFeed {}

#[derive(Debug, Default)]
pub(crate) struct Page {
    pub(crate) originals: Vec<Url>,
    pub(crate) next: Option<Url>,
}

fn is_rim_path(url: &Url) -> bool {
    matches!(
        url.path(),
        "/images-apphost/images-rim" | "/images-apphost/yarec-rim"
    )
}

/// Read one listing response: its original image URLs and the next page.
pub(crate) fn parse_page(source: &Source, final_url: &Url, html: &str) -> Result<Page> {
    ensure!(
        is_yandex(final_url),
        "unexpected host in Yandex Images response"
    );
    ensure!(
        !is_challenge(final_url, html),
        "Yandex verification challenge"
    );
    if source.mode == Mode::Viewer && is_rim_path(final_url) {
        return parse_rim(source, final_url, html);
    }
    ensure!(
        is_search_path(final_url),
        "unexpected path in Yandex Images response"
    );
    if source.mode == Mode::Similar {
        ensure!(
            listing_mode(final_url) == Some(Mode::Similar),
            "Yandex redirected away from the dedicated similar-images results"
        );
    }
    let doc = Html::parse_document(html);
    let states = embedded_states(&doc);
    let app = states
        .iter()
        .filter_map(|value| value.get("initialState"))
        .find(|state| state.get("serpList").is_some() || state.get("viewer").is_some());
    if source.mode == Mode::Viewer {
        parse_viewer(source, final_url, &states, app)
    } else {
        parse_results(source, final_url, &doc, &states, app)
    }
}

/// Every JSON value the page embeds for its own scripts.
fn embedded_states(doc: &Html) -> Vec<Value> {
    let mut states = Vec::new();
    for element in doc.select(&STATE_ELEMENTS) {
        let attributes = ["data-state", "data-bem"]
            .into_iter()
            .filter_map(|name| element.value().attr(name));
        states.extend(attributes.filter_map(|data| serde_json::from_str::<Value>(data).ok()));
        if element.value().name() == "script" {
            states.extend(serde_json::from_str::<Value>(
                &element.text().collect::<String>(),
            ));
        }
    }
    states
}

/// A viewer's text SERP is only the backdrop. The selected item links to its
/// own lazy-loaded "related images" (RIM) feed. Never take the seed, its
/// preview, or the backdrop's page links as related results.
fn parse_viewer(
    source: &Source,
    final_url: &Url,
    states: &[Value],
    app: Option<&Value>,
) -> Result<Page> {
    let app = app.ok_or(NoRelatedFeed)?;
    let mut page = Page::default();
    let mut seed = seed_urls(source, final_url);
    let selected = app
        .pointer("/viewer/selected")
        .and_then(Value::as_str)
        .and_then(|id| app.pointer("/serpList/items/entities")?.get(id));
    if let Some(item) = selected {
        seed.extend(result_original(item).and_then(|value| image_url(final_url, value)));
        page.next = viewer_feed(states, app, item, final_url);
    }
    for path in ["/related/data", "/related/redesignData"] {
        if let Some(items) = app.pointer(path) {
            collect_results(items, final_url, &mut seed, &mut page.originals);
        }
    }
    if page.next.is_none() && page.originals.is_empty() {
        return Err(NoRelatedFeed.into());
    }
    Ok(page)
}

/// A text-search or similar-results grid.
fn parse_results(
    source: &Source,
    final_url: &Url,
    doc: &Html,
    states: &[Value],
    app: Option<&Value>,
) -> Result<Page> {
    let serp = app.and_then(|state| state.get("serpList"));
    let mut originals = Vec::new();
    let mut seen = seed_urls(source, final_url);
    let mut recognized = false;
    if let Some(serp) = serp {
        if let Some(items) = serp
            .get("items")
            .filter(|items| items.is_array() || items.get("entities").is_some_and(Value::is_object))
        {
            recognized = true;
            collect_results(items, final_url, &mut seen, &mut originals);
        }
        recognized |= serp.get("isEmptyPage").and_then(Value::as_bool) == Some(true);
    }
    if !recognized {
        // Older result markup exposes an explicit original as `img_href` in
        // each BEM card; `img_url` in its viewer link may instead be a thumbnail.
        for item in states.iter().filter_map(|value| value.get("serp-item")) {
            recognized = true;
            push_original(result_original(item), final_url, &mut seen, &mut originals);
        }
    }
    ensure!(recognized, "unrecognized Yandex Images results document");
    Ok(Page {
        originals,
        next: next_results(source, final_url, doc, states, serp),
    })
}

fn next_results(
    source: &Source,
    final_url: &Url,
    doc: &Html,
    states: &[Value],
    serp: Option<&Value>,
) -> Option<Url> {
    let resolve = |raw: &str| {
        resolve_listing(final_url, raw)
            .filter(|url| is_search_path(url) && listing_mode(url) == Some(source.mode))
    };
    // Prefer the app state: in Similar mode the BEM controller can omit the
    // explicit cbir_page marker, while the app link retains it.
    let stated = serp
        .and_then(|value| value.pointer("/navi/next"))
        .or_else(|| {
            states
                .iter()
                .find_map(|value| value.get("serp-controller"))?
                .get("nextPageUrl")
        });
    match stated {
        Some(next) => next.as_str().and_then(resolve),
        None => doc
            .select(&NEXT_LINKS)
            .filter_map(|element| element.value().attr("href"))
            .find_map(resolve),
    }
}

fn resolve_listing(base: &Url, raw: &str) -> Option<Url> {
    if raw.trim().is_empty() {
        return None;
    }
    let mut url = base.join(raw).ok()?;
    url.set_fragment(None);
    (is_yandex(&url) && &url != base).then_some(url)
}

fn seed_urls(source: &Source, base: &Url) -> HashSet<Url> {
    if source.mode == Mode::Search {
        return HashSet::new();
    }
    let key = if source.mode == Mode::Viewer {
        "img_url"
    } else {
        "url"
    };
    source
        .url
        .query_pairs()
        .chain(base.query_pairs())
        .filter_map(|(k, v)| if k == key { image_url(base, &v) } else { None })
        .collect()
}

fn image_url(base: &Url, raw: &str) -> Option<Url> {
    // Some originals embed HTML-escaped query separators even after the
    // surrounding HTML attribute has been unescaped by the HTML parser.
    let raw = if let Some((path, query)) = raw.split_once('?') {
        format!("{path}?{}", query.replace("&amp;", "&"))
    } else {
        raw.to_owned()
    };
    let mut url = if raw.starts_with("//") {
        base.join(&raw).ok()?
    } else {
        Url::parse(&raw).ok()?
    };
    url.set_fragment(None);
    is_http(&url).then_some(url)
}

fn push_original(
    candidate: Option<&str>,
    base: &Url,
    seen: &mut HashSet<Url>,
    results: &mut Vec<Url>,
) {
    if let Some(url) = candidate.and_then(|value| image_url(base, value))
        && seen.insert(url.clone())
    {
        results.push(url);
    }
}

fn result_original(item: &Value) -> Option<&str> {
    ["origUrl", "originalUrl", "img_href"]
        .into_iter()
        .filter_map(|key| item.get(key).and_then(Value::as_str))
        .find(|url| !url.is_empty())
        .or_else(|| item.pointer("/viewerData/img_href").and_then(Value::as_str))
}

fn collect_results(items: &Value, base: &Url, seen: &mut HashSet<Url>, results: &mut Vec<Url>) {
    if let Some(items) = items.as_array() {
        for item in items {
            push_original(result_original(item), base, seen, results);
        }
    } else if let Some(entities) = items.get("entities").and_then(Value::as_object) {
        // The keys array (not the JSON object order) is the SERP ranking.
        if let Some(keys) = items.get("keys").and_then(Value::as_array) {
            for item in keys
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|key| entities.get(key))
            {
                push_original(result_original(item), base, seen, results);
            }
        } else {
            for item in entities.values() {
                push_original(result_original(item), base, seen, results);
            }
        }
    }
}

fn viewer_feed(states: &[Value], app: &Value, item: &Value, base: &Url) -> Option<Url> {
    let path = item
        .get("yarecRimUrl")
        .or_else(|| item.pointer("/viewerData/yarecRimUrl"))?
        .as_str()?;
    let local = base.join(path).ok()?;
    if local.origin() != base.origin() || !matches!(local.path(), "/images-rim" | "/yarec-rim") {
        return None;
    }
    let viewer = states
        .iter()
        .find(|value| value.pointer("/viewerData/config/rim/loader").is_some());
    let loader = viewer
        .and_then(|state| state.pointer("/viewerData/config/rim/loader"))
        .or_else(|| app.pointer("/rim/config/loader"))?;
    let host = Url::parse(loader.get("host")?.as_str()?).ok()?;
    if !is_yandex(&host)
        || host.origin() != base.origin()
        || host.path().trim_end_matches('/') != "/images-apphost"
    {
        return None;
    }
    let mut url = host
        .join(&format!("/images-apphost{}", local.path()))
        .ok()?;
    url.set_query(local.query());
    // Request fields from the public viewer state. They select the result feed;
    // they are not verification tokens. No challenge form is ever submitted.
    let mut params = BTreeMap::new();
    let global = viewer.and_then(|state| state.get("globalContext"));
    let from_global = |k| global.and_then(|v| v.get(k)).and_then(Value::as_str);
    if let Some(reqid) = from_global("reqid") {
        params.insert("parent-reqid", reqid.to_owned());
    }
    if let Some(numdoc) = loader.get("numdoc").and_then(Value::as_u64) {
        params.insert("numdoc", numdoc.to_string());
    }
    for key in ["text", "parent-reqid"] {
        if let Some(value) = loader
            .get("urlParams")
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
        {
            params.insert(key, value.to_owned());
        }
    }
    if let Some(text) = from_global("query") {
        params.insert("text", text.to_owned());
    }
    if let Some(title) = item
        .pointer("/viewerData/snippet/title")
        .or_else(|| item.pointer("/snippet/title"))
        .and_then(Value::as_str)
    {
        params.insert("doc_text", title.to_owned());
    }
    url.query_pairs_mut().extend_pairs(params);
    Some(url)
}

fn parse_rim(source: &Source, url: &Url, body: &str) -> Result<Page> {
    // The current viewer returns rld[] with source variants in s[]. `iu` is the
    // published image URL; `i` and `bi` are thumbnail/proxy representations.
    // Keep the first original per result rather than archiving every variant.
    if body.trim().is_empty() {
        return Ok(Page::default());
    }
    let state: Value =
        serde_json::from_str(body).context("invalid Yandex related-images response")?;
    let items = state
        .get("rld")
        .and_then(Value::as_array)
        .context("unrecognized Yandex related-images response")?;
    let mut seen = seed_urls(source, url);
    let mut originals = Vec::new();
    for item in items {
        let candidate = item
            .get("s")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|variant| variant.get("iu").and_then(Value::as_str))
            .find_map(|raw| image_url(url, raw));
        if let Some(candidate) = candidate
            && seen.insert(candidate.clone())
        {
            originals.push(candidate);
        }
    }
    let next = state
        .get("context_profile")
        .and_then(Value::as_str)
        .filter(|value| !items.is_empty() && !value.is_empty())
        .and_then(|value| {
            if url
                .query_pairs()
                .any(|(k, v)| k == "context_profile" && v == value)
            {
                return None;
            }
            let mut next = url.clone();
            replace_pair(&mut next, "context_profile", value);
            Some(next)
        });
    Ok(Page { originals, next })
}
