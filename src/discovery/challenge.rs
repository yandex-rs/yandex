//! Recognize Yandex verification pages.

use std::sync::LazyLock;

use scraper::{Html, Selector};
use url::Url;

use super::{is_yandex, selector};

static FORMS: LazyLock<Selector> = LazyLock::new(|| selector("form[action]"));
static WIDGETS: LazyLock<Selector> =
    LazyLock::new(|| selector("form.captcha__form, .CheckboxCaptcha, .AdvancedCaptcha"));

fn challenge_path(url: &Url) -> bool {
    is_yandex(url)
        && matches!(
            url.path().split('/').nth(1),
            Some("showcaptcha" | "checkcaptcha" | "captcha")
        )
}

/// Detect a final challenge response, not an intermediate redirect or the word
/// CAPTCHA in ordinary results.
pub(crate) fn is_challenge(url: &Url, html: &str) -> bool {
    if challenge_path(url) {
        return true;
    }
    if !is_yandex(url) || !html.trim_start().starts_with('<') {
        return false;
    }
    // Every marker below contains "captcha"; skip parsing a large results
    // document that cannot contain one.
    if !html
        .as_bytes()
        .windows(b"captcha".len())
        .any(|window| window.eq_ignore_ascii_case(b"captcha"))
    {
        return false;
    }
    // Form action and widget class are structural markers; URLs or words inside
    // embedded data, scripts, titles or result descriptions are not sufficient.
    let doc = Html::parse_document(html);
    doc.select(&WIDGETS).next().is_some()
        || doc
            .select(&FORMS)
            .filter_map(|form| form.value().attr("action"))
            .filter_map(|action| url.join(action).ok())
            .any(|action| challenge_path(&action))
}
