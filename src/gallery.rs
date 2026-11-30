//! The self-contained offline gallery: one HTML file with inline CSS, a hashed
//! inline script, and the archive data embedded as inert JSON.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::config::{DEFAULT_LIMIT, DEFAULT_MAX_PAGES};

pub(crate) const HTML_NAME: &str = "index.html";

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
const SCRIPT: &str = concat!(
    "(() => {\n'use strict';\n",
    include_str!("gallery/js/core.js"),
    include_str!("gallery/js/theme.js"),
    include_str!("gallery/js/filters.js"),
    include_str!("gallery/js/grid.js"),
    include_str!("gallery/js/router.js"),
    include_str!("gallery/js/viewer.js"),
    include_str!("gallery/js/server.js"),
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
    let script_hash = STANDARD.encode(Sha256::digest(script.as_bytes()));
    let query = Url::parse(page.source).ok().and_then(|url| {
        url.query_pairs()
            .find(|(key, value)| key == "text" && !value.trim().is_empty())
            .map(|(_, text)| text.trim().chars().take(120).collect::<String>())
    });
    let title = escape(query.as_deref().unwrap_or("Image archive"));
    let document_title = if query.is_some() {
        format!("{title} · Image archive")
    } else {
        title.clone()
    };
    let data = script_safe_json(&serde_json::to_string(page)?);
    let favicon = favicon();
    let mut html = String::with_capacity(TEMPLATE.len() + STYLE.len() + script.len() + data.len());
    let mut rest = TEMPLATE;
    while let Some(start) = rest.find("{{") {
        let (before, after) = rest.split_at(start);
        let end = after
            .find("}}")
            .ok_or_else(|| anyhow::anyhow!("unterminated gallery placeholder"))?;
        html.push_str(before);
        html.push_str(match &after[2..end] {
            "document_title" => &document_title,
            "title" => &title,
            "style" => STYLE,
            "script" => &script,
            "script_hash" => &script_hash,
            "data" => &data,
            "favicon" => &favicon,
            other => anyhow::bail!("unknown gallery placeholder {other}"),
        });
        rest = &after[end + 2..];
    }
    html.push_str(rest);
    Ok(html)
}

/// The project logo as an attribute-safe SVG data URI.
fn favicon() -> String {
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

fn escape(text: &str) -> String {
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
