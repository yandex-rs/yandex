use std::collections::BTreeMap;

use super::{page::Page, *};
use crate::config::SearchFilters;

fn source(input: &str) -> Source {
    Source::parse(input, "yandex.com", &SearchFilters::default()).unwrap()
}

fn query(url: &Url) -> BTreeMap<String, String> {
    url.query_pairs().into_owned().collect()
}

fn originals(page: &Page) -> Vec<&str> {
    page.originals.iter().map(Url::as_str).collect()
}

#[test]
fn upload_response_becomes_a_similar_results_source() {
    let upload = Source::upload_url("yandex.com").unwrap();
    let q = query(&upload);
    assert_eq!(
        (q["rpt"].as_str(), q["format"].as_str()),
        ("imageview", "json")
    );
    assert!(q["request"].contains("b-page_type_search-by-image__link"));

    // Yandex may answer from a regional host after a 307 redirect.
    let answered =
        Url::parse("https://yandex.kz/images/search?rpt=imageview&format=json&lr=162").unwrap();
    let body = r#"{"cnt":"pageview_candidate","blocks":[{"params":{
        "originalImageUrl":"https://avatars.mds.yandex.net/get-images-cbir/1/AbC/orig",
        "cbirId":"1/AbC","bundles":[]},"html":""}]}"#;
    let source = Source::uploaded(&answered, body).unwrap();
    assert_eq!(source.mode, Mode::Similar);
    assert_eq!(source.url.host_str(), Some("yandex.kz"));
    let q = query(&source.url);
    assert_eq!(q["cbir_id"], "1/AbC");
    assert_eq!(q["cbir_page"], "similar");
    assert!(!q.contains_key("lr"));
    // The stored copy of the upload is the seed, never a result.
    let html = r#"<div data-state='{"initialState":{"serpList":{"items":[
        {"origUrl":"https://avatars.mds.yandex.net/get-images-cbir/1/AbC/orig"},
        {"origUrl":"https://origin.example/match.jpg"}]}}}'></div>"#;
    assert_eq!(
        originals(&parse_page(&source, &source.url, html).unwrap()),
        ["https://origin.example/match.jpg"]
    );

    assert!(Source::uploaded(&answered, r#"{"blocks":[]}"#).is_err());
    assert!(Source::uploaded(&answered, "<html>captcha</html>").is_err());
}

#[test]
fn viewer_for_builds_the_clicked_result_viewer() {
    let original = Url::parse("https://origin.example/seed.jpg?x=1&y=2").unwrap();
    let viewer = Source::viewer_for(&original, " red fox ", "yandex.com.tr").unwrap();
    assert_eq!(viewer.mode, Mode::Viewer);
    assert_eq!(viewer.url.path(), "/gorsel/search");
    let q = query(&viewer.url);
    assert_eq!(q["img_url"], original.as_str());
    assert_eq!(
        (q["rpt"].as_str(), q["text"].as_str()),
        ("simage", "red fox")
    );
    assert_eq!(
        Source::parse(viewer.url.as_str(), "yandex.com", &SearchFilters::default())
            .unwrap()
            .mode,
        Mode::Viewer
    );
    assert!(Source::viewer_for(&original, "  ", "yandex.com").is_err());
    let data = Url::parse("data:image/png;base64,AA").unwrap();
    assert!(Source::viewer_for(&data, "fox", "yandex.com").is_err());

    // A viewer with nothing to follow is a distinct, recoverable outcome.
    let error = parse_page(&viewer, &viewer.url, "<html></html>").unwrap_err();
    assert!(error.is::<NoRelatedFeed>());
}

#[test]
fn classifies_supported_urls_and_merges_search_filters() {
    let filters = SearchFilters {
        orientation: Some("vertical".into()),
        format: Some("png".into()),
        ..SearchFilters::default()
    };
    let text = Source::parse(" flowers: gül + garden & rain ", "yandex.com.tr", &filters).unwrap();
    assert_eq!(text.mode, Mode::Search);
    assert_eq!(text.url.path(), "/gorsel/search");
    assert_eq!(query(&text.url)["text"], "flowers: gül + garden & rain");

    let src = Source::parse(
        "https://yandex.kz/images/search?text=flowers&p=2&iorient=horizontal&serpid=xyz#view",
        "not-used.example",
        &filters,
    )
    .unwrap();
    assert_eq!(src.page(0).unwrap(), src.url);
    assert!(src.url.fragment().is_none());
    let q = query(&src.page(3).unwrap());
    assert_eq!(q["p"], "5");
    assert_eq!(q["serpid"], "xyz");
    assert_eq!(q["iorient"], "vertical");
    assert_eq!(q["itype"], "png");

    let similar = source(
        "//www.yandex.com/images/search?url=https%3A%2F%2Fexample.org%2Fseed.jpg&rpt=imageview&cbir_page=similar&cbird=178",
    );
    assert_eq!(similar.mode, Mode::Similar);
    let q = query(&similar.page(1).unwrap());
    assert_eq!(q["url"], "https://example.org/seed.jpg");
    assert_eq!(q["rpt"], "imagelike");
    assert_eq!(q["cbird"], "178");

    let viewer = Source::parse(
        "https://yandex.com/images/search?text=flowers&rpt=simage&img_url=https%3A%2F%2Fexample.org%2Fseed&p=2&pos=9",
        "yandex.com",
        &filters,
    )
    .unwrap();
    assert_eq!(viewer.mode, Mode::Viewer);
    assert!(!query(&viewer.url).contains_key("iorient"));
    assert!(viewer.page(1).is_err());
}

#[test]
fn supports_all_six_regional_domains_for_queries_and_pasted_urls() {
    for (domain, path) in [
        ("yandex.ru", "/images/search"),
        ("yandex.com", "/images/search"),
        ("yandex.by", "/images/search"),
        ("yandex.kz", "/images/search"),
        ("yandex.com.tr", "/gorsel/search"),
        ("yandex.co.il", "/images/search"),
    ] {
        let text = Source::parse("flowers", domain, &SearchFilters::default()).unwrap();
        assert_eq!(
            text.url.as_str(),
            format!("https://{domain}{path}?text=flowers")
        );
        for prefix in ["", "www."] {
            let pasted = source(&format!("https://{prefix}{domain}{path}?text=flowers&p=3"));
            assert_eq!(pasted.url.host_str().unwrap(), format!("{prefix}{domain}"));
            assert_eq!(query(&pasted.page(1).unwrap())["p"], "4");
        }
    }
}

#[test]
fn refuses_non_yandex_or_non_images_urls() {
    for input in [
        "",
        "https://yandex.com.evil.example/images/search?text=flowers",
        "https://bad@yandex.com/images/search?text=flowers",
        "https://yandex.com:8080/images/search?text=flowers",
        "https://yandex.com/search?text=flowers",
        "https://yandex.com/images/search?text=",
        "ftp://yandex.com/images/search?text=flowers",
    ] {
        assert!(
            Source::parse(input, "yandex.com", &SearchFilters::default()).is_err(),
            "{input}"
        );
    }
}

#[test]
fn search_uses_ranked_originals_and_relative_server_pagination() {
    let src = source("red panda");
    let redirected = Url::parse("https://yandex.kz/images/search?text=red+panda&lr=162").unwrap();
    let html = r#"
        <img src='https://preview.example/standalone.jpg'>
        <div data-state='{"initialState":{"serpList":{"items":{"keys":["z","a","c","d","e","missing"],
        "entities":{"a":{"origUrl":"//origin.example/second.jpg?x=1&amp;amp;y=2#ignored"},
        "z":{"origUrl":"https://origin.example/first.jpg","viewerData":{"img_href":"https://origin.example/alternate"}},
        "c":{"image":{"url":"https://preview.example/thumb.jpg"}},
        "d":{"origUrl":"https://origin.example/first.jpg#duplicate"},
        "e":{"origUrl":"javascript:alert(1)"},
        "unranked":{"origUrl":"https://origin.example/unranked.jpg"}}},
        "navi":{"next":"?text=red+panda&amp;lr=162&amp;p=1"}}}}'></div>
    "#;
    let page = parse_page(&src, &redirected, html).unwrap();
    assert_eq!(
        originals(&page),
        [
            "https://origin.example/first.jpg",
            "https://origin.example/second.jpg?x=1&y=2",
        ]
    );
    assert_eq!(
        page.next.unwrap().as_str(),
        "https://yandex.kz/images/search?text=red+panda&lr=162&p=1"
    );
}

#[test]
fn similar_uses_the_result_grid_not_preview_and_honors_end() {
    let src = source(
        "https://yandex.com/images/search?cbir_page=similar&rpt=imageview&url=https%3A%2F%2Forigin.example%2Fseed.jpg",
    );
    let html = r#"
        <div data-bem='{"serp-controller":{"nextPageUrl":"https://other.example/images/search?text=red&amp;p=1"}}'></div>
        <script type='application/json'>{"initialState":{
            "cbirPreview":{"originalImageUrl":"https://origin.example/seed.jpg"},
            "cbirSimilar":{"thumbs":[{"imageUrl":"https://preview.example/image.jpg"}]},
            "serpList":{"items":[{"origUrl":"https://origin.example/seed.jpg"},
                {"origUrl":"https://origin.example/similar.jpg"}],
                "navi":{"next":""}}
        }}</script>
    "#;
    let page = parse_page(&src, &src.url, html).unwrap();
    assert_eq!(originals(&page), ["https://origin.example/similar.jpg"]);
    assert!(page.next.is_none());
}

#[test]
fn viewer_loads_only_related_feed_and_forwards_its_cursor() {
    let src = source(
        "https://yandex.kz/images/search?text=red+panda&rpt=simage&img_url=https%3A%2F%2Forigin.example%2Fseed.jpg&pos=9",
    );
    let html = r#"
        <div data-state='{"initialState":{
            "viewer":{"selected":"seed"},
            "serpList":{"items":{"keys":["seed","backdrop"],
                "entities":{"seed":{"origUrl":"https://origin.example/seed.jpg",
                    "yarecRimUrl":"/images-rim?profile=example%2Fvalue",
                    "viewerData":{"snippet":{"title":"Wild &amp; free"}}},
                    "backdrop":{"origUrl":"https://origin.example/backdrop.jpg"}}},
                    "navi":{"next":"?text=red+panda&amp;p=1"}}
        }}'></div>
        <div data-state='{"globalContext":{"query":"red panda","reqid":"public-request-id"},
            "viewerData":{"config":{"rim":{"loader":{"host":"https://yandex.kz/images-apphost",
                "numdoc":40}}}}}'></div>
    "#;
    let first = parse_page(&src, &src.url, html).unwrap();
    assert!(first.originals.is_empty());
    let feed = first.next.unwrap();
    assert_eq!(feed.path(), "/images-apphost/images-rim");
    let q = query(&feed);
    assert_eq!(q["profile"], "example/value");
    assert_eq!(q["numdoc"], "40");
    assert_eq!(q["parent-reqid"], "public-request-id");
    assert_eq!(q["text"], "red panda");
    assert_eq!(q["doc_text"], "Wild & free");

    let rim = r#"{"rld":[
        {"s":[{"iu":"https://origin.example/seed.jpg"}]},
        {"s":[{"iu":"https://origin.example/related.jpg","bi":"https://preview.example/big.jpg"},
              {"iu":"https://origin.example/alternate.jpg"}]},
        {"s":[{"i":"https://preview.example/small.jpg"}]}],
        "context_profile":"next+/="}"#;
    let second = parse_page(&src, &feed, rim).unwrap();
    assert_eq!(originals(&second), ["https://origin.example/related.jpg"]);
    let cursor = second.next.unwrap();
    assert_eq!(query(&cursor)["context_profile"], "next+/=");
    assert_eq!(query(&cursor)["profile"], "example/value");
    assert!(parse_page(&src, &cursor, rim).unwrap().next.is_none());
}

#[test]
fn differentiates_challenge_empty_results_and_unknown_documents() {
    let src = source("captchas in the news");
    assert!(!is_challenge(
        &src.url,
        "<p>See Yandex /showcaptcha examples</p>"
    ));
    assert!(is_challenge(
        &src.url,
        "<form action='/checkcaptcha'></form>"
    ));
    assert!(is_challenge(
        &src.url,
        "<div class='CheckboxCaptcha'></div>"
    ));
    assert!(is_challenge(
        &src.url.join("/showcaptcha?key=redacted").unwrap(),
        ""
    ));
    assert!(!is_challenge(&src.url.join("/showcaptchaxyz").unwrap(), ""));
    assert!(parse_page(&src, &src.url, "<html><p>unrecognizable</p></html>").is_err());
    let empty = r#"<div data-state='{"initialState":{"serpList":{"isEmptyPage":true}}}'></div>"#;
    let page = parse_page(&src, &src.url, empty).unwrap();
    assert!(page.originals.is_empty());
    assert!(page.next.is_none());
}
