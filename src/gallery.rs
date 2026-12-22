//! The self-contained offline gallery: one HTML file with inline CSS, a hashed
//! inline script, and the archive data embedded as inert JSON.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    config::{DEFAULT_LIMIT, DEFAULT_MAX_PAGES},
    discovery::search_text,
    storage::UPLOAD_SCHEME,
};

pub(crate) const HTML_NAME: &str = "index.html";
const MAX_TITLE: usize = 120;

const TEMPLATE: &str = include_str!("gallery/page.html");
// Each stylesheet and script is a plain file under `gallery/`, joined at
// compile time. The scripts share one function scope, in this order: later
// files may call earlier ones, and code that runs at load must not depend on
// files that come after it.
const STYLE: &str = concat!(
    include_str!("gallery/css/tokens.css"),
    include_str!("gallery/css/base.css"),
    include_str!("gallery/css/header.css"),
    include_str!("gallery/css/grid.css"),
    include_str!("gallery/css/viewer.css"),
    include_str!("gallery/css/dialogs.css"),
    include_str!("gallery/css/responsive.css"),
);
/// Styles shared with the library page served by `yandex --serve`.
pub(crate) const SHARED_STYLE: &str = concat!(
    include_str!("gallery/css/tokens.css"),
    include_str!("gallery/css/base.css"),
    include_str!("gallery/css/header.css"),
    include_str!("gallery/css/dialogs.css"),
);
/// Scripts shared with the library page: helpers and the theme switch.
pub(crate) const SHARED_SCRIPT: &str = concat!(
    include_str!("gallery/js/util.js"),
    include_str!("gallery/js/theme.js"),
    include_str!("gallery/js/activity.js"),
    include_str!("gallery/js/upload.js"),
);
const SCRIPT: &str = concat!(
    "(() => {\n'use strict';\n",
    include_str!("gallery/js/util.js"),
    include_str!("gallery/js/data.js"),
    include_str!("gallery/js/theme.js"),
    include_str!("gallery/js/filters.js"),
    include_str!("gallery/js/grid.js"),
    include_str!("gallery/js/router.js"),
    include_str!("gallery/js/viewer.js"),
    include_str!("gallery/js/activity.js"),
    include_str!("gallery/js/upload.js"),
    include_str!("gallery/js/server.js"),
    include_str!("gallery/js/similar.js"),
    include_str!("gallery/js/jobs.js"),
    include_str!("gallery/js/actions.js"),
    include_str!("gallery/js/main.js"),
    "})();\n",
);
const LOGO: &str = include_str!("../docs/public/logo.svg");

/// Everything the gallery script needs, serialized into the page.
#[derive(Serialize)]
pub(crate) struct Page<'a> {
    pub(crate) source: &'a str,
    /// Unix seconds when this file was written.
    pub(crate) generated: u64,
    /// The archive was still running when this file was written.
    pub(crate) live: bool,
    pub(crate) items: Vec<Item<'a>>,
    /// Seed image ID to related image IDs, restricted to locally available files.
    pub(crate) similar: BTreeMap<&'a str, Vec<&'a str>>,
}

#[derive(Serialize)]
pub(crate) struct Item<'a> {
    pub(crate) id: &'a str,
    /// A validated relative path, or `None` when no local file is available.
    pub(crate) path: Option<&'a str>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) status: &'static str,
    pub(crate) format: &'a str,
    pub(crate) kind: &'static str,
    pub(crate) bytes: usize,
    pub(crate) source: &'a str,
    pub(crate) url: &'a str,
    pub(crate) notes: Vec<&'a str>,
    pub(crate) evaluation: Option<String>,
    /// Only for local files whose original can be reverse-searched.
    pub(crate) command: Option<String>,
}

/// The command that archives Yandex similar results for one local image.
pub(crate) fn similar_command(id: &str) -> String {
    format!(
        "yandex --similar-to {id} --output . --offline --progress \
         --max-pages {DEFAULT_MAX_PAGES} --limit {DEFAULT_LIMIT}"
    )
}

pub(crate) fn render(page: &Page<'_>) -> anyhow::Result<String> {
    let script = SCRIPT.replace("\r\n", "\n");
    let script_hash = script_hash(&script);
    let query = gallery_title(page.source);
    let title = escape(query.as_deref().unwrap_or("Image archive"));
    let document_title = if query.is_some() {
        format!("{title} · Image archive")
    } else {
        title.clone()
    };
    let data = script_safe_json(&serde_json::to_string(page)?);
    let favicon = favicon();
    fill(TEMPLATE, |key| {
        Some(match key {
            "document_title" => &document_title,
            "title" => &title,
            "style" => STYLE,
            "script" => &script,
            "script_hash" => &script_hash,
            "data" => &data,
            "favicon" => &favicon,
            _ => return None,
        })
    })
}

/// A gallery's title: the search text, or the name of an uploaded picture.
pub(crate) fn gallery_title(source: &str) -> Option<String> {
    query_title(source).or_else(|| {
        let url = Url::parse(source).ok()?;
        if url.scheme() != UPLOAD_SCHEME {
            return None;
        }
        let name = percent_encoding::percent_decode_str(url.path()).decode_utf8_lossy();
        Some(format!("Similar to {}", name.trim()))
    })
}

/// The search text of a Yandex results URL, shortened for a title.
pub(crate) fn query_title(source: &str) -> Option<String> {
    let text = search_text(&Url::parse(source).ok()?)?;
    Some(text.chars().take(MAX_TITLE).collect())
}

/// The CSP hash for an inline script.
pub(crate) fn script_hash(script: &str) -> String {
    STANDARD.encode(Sha256::digest(script.as_bytes()))
}

/// Replace each `{{key}}` in a template with `value(key)`.
pub(crate) fn fill<'a>(
    template: &str,
    value: impl Fn(&str) -> Option<&'a str>,
) -> anyhow::Result<String> {
    let mut html = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let (before, after) = rest.split_at(start);
        let end = after
            .find("}}")
            .ok_or_else(|| anyhow::anyhow!("unterminated template placeholder"))?;
        let key = &after[2..end];
        html.push_str(before);
        html.push_str(value(key).ok_or_else(|| anyhow::anyhow!("unknown placeholder {key}"))?);
        rest = &after[end + 2..];
    }
    html.push_str(rest);
    Ok(html)
}

/// The project logo as an attribute-safe SVG data URI.
pub(crate) fn favicon() -> String {
    let svg: String = LOGO
        .lines()
        .map(str::trim)
        .collect::<String>()
        .replace('"', "'")
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('<', "%3C")
        .replace('>', "%3E");
    format!("data:image/svg+xml,{svg}")
}

pub(crate) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(c),
        }
    }
    escaped
}

// JSON is valid inside a non-executed <script> block as long as it cannot
// close the element or open a comment; escaping these keeps the JSON equivalent.
fn script_safe_json(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Extract the embedded archive data from a rendered page.
#[cfg(test)]
pub(crate) fn embedded_data(html: &str) -> serde_json::Value {
    let (_, data) = html
        .split_once(r#"<script id="archive-data" type="application/json">"#)
        .expect("archive data block");
    let (data, _) = data.split_once("</script>").expect("closed data block");
    serde_json::from_str(data).expect("valid archive data")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample_html() -> String {
        render(&page("https://example.com/", "")).unwrap()
    }

    fn page<'a>(source: &'a str, note: &'a str) -> Page<'a> {
        Page {
            source,
            generated: 0,
            live: false,
            items: vec![Item {
                id: "a",
                path: Some("images/a.png"),
                width: 2,
                height: 1,
                status: "keep",
                format: "png",
                kind: "still",
                bytes: 3,
                source,
                url: "https://example.com/a.png",
                notes: vec![note],
                evaluation: None,
                command: Some(similar_command("a")),
            }],
            similar: BTreeMap::new(),
        }
    }

    #[test]
    fn data_cannot_break_out_of_its_script_block() {
        let html = render(&page(
            "https://example.com/?text=%3C%2Fscript%3E",
            "</script><script>alert(1)</script>\u{2028}",
        ))
        .unwrap();
        assert!(!html.contains("<script>alert"));
        assert_eq!(html.matches("</script>").count(), 2);
        assert!(html.contains("<title>&lt;/script&gt; · Image archive</title>"));
        let data = embedded_data(&html);
        assert_eq!(
            data["items"][0]["notes"][0],
            "</script><script>alert(1)</script>\u{2028}"
        );
    }

    #[test]
    fn titles_are_shortened_but_search_text_is_kept_whole() {
        let query = "fox ".repeat(50);
        let mut source = Url::parse("https://yandex.com/images/search").unwrap();
        source.query_pairs_mut().append_pair("text", &query);
        assert_eq!(
            query_title(source.as_str()).unwrap().chars().count(),
            MAX_TITLE
        );
        assert_eq!(search_text(&source).unwrap(), query.trim());
        assert!(query_title("upload:fox.png").is_none());
        assert_eq!(
            gallery_title("upload:Red%20fox.png").unwrap(),
            "Similar to Red fox.png"
        );
    }

    #[test]
    fn only_the_hashed_script_can_execute() {
        let html = render(&page("https://example.com/", "")).unwrap();
        let (header, script) = html
            .split_once(r#"<script type="text/javascript">"#)
            .unwrap();
        let (script, _) = script.split_once("</script>").unwrap();
        let digest = STANDARD.encode(Sha256::digest(script.as_bytes()));
        assert!(header.contains(&format!("script-src 'sha256-{digest}'")));
        assert_eq!(html.matches("<script").count(), 2);
        assert_eq!(
            html.matches(r#"<script id="archive-data" type="application/json">"#)
                .count(),
            1
        );
        assert!(!html.contains("{{"));
        let icon = html
            .split(r#"<link rel="icon" type="image/svg+xml" href=""#)
            .nth(1)
            .unwrap();
        let icon = icon.split('"').next().unwrap();
        assert!(icon.starts_with("data:image/svg+xml,%3Csvg"));
        assert!(!icon.contains(['<', '>', '&']));
    }
}
