use super::{media::tests::raster_fixture, *};
use crate::gallery::{HTML_NAME, embedded_data};
use image::ImageFormat;

#[test]
fn publishes_empty_and_incremental_index_and_preserves_originals_on_collision() {
    let dir = tempfile::tempdir().unwrap();
    let source = Url::parse("https://example.com/search").unwrap();
    let url = Url::parse("https://example.com/not-a-png.jpg#first").unwrap();
    let other_url = Url::parse("https://other.example/same-image").unwrap();
    let third_url = Url::parse("https://third.example/same-image").unwrap();
    let bytes = raster_fixture(ImageFormat::Png, 2);
    let rules = FileRules::default();
    let mut archive = Archive::open(dir.path(), &source, false).unwrap();
    assert!(read_index(dir.path()).unwrap().entries.is_empty());
    assert!(Archive::open(dir.path(), &source, false).is_err());

    let group = dir.path().join("images");
    fs::create_dir(&group).unwrap();
    let occupied = group.join(format!("{}.png", hex::sha256(&bytes)));
    fs::write(&occupied, b"do not overwrite").unwrap();
    assert!(
        archive
            .record(
                &url,
                &bytes,
                inspect(&bytes, &rules).unwrap(),
                Disposition::Keep.into()
            )
            .unwrap()
    );
    assert!(
        !archive
            .record(
                &other_url,
                &bytes,
                inspect(&bytes, &rules).unwrap(),
                Disposition::Review.into()
            )
            .unwrap()
    );
    assert!(archive.remember_duplicate(&third_url, b"unknown").is_err());
    archive.remember_duplicate(&third_url, &bytes).unwrap();
    archive.remember_duplicate(&third_url, &bytes).unwrap();
    assert!(archive.seen_url(&Url::parse("https://example.com/not-a-png.jpg").unwrap()));
    let index = read_index(dir.path()).unwrap();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.aliases.len(), 2);
    assert_eq!(index.aliases[1].url, third_url.as_str());
    assert_eq!(index.aliases[1].sha256, index.entries[0].sha256);
    let entry = &index.entries[0];
    assert_eq!(entry.sha256, hex::sha256(&bytes));
    assert!(entry.path.as_ref().unwrap().ends_with("-1.png"));
    assert_eq!(
        fs::read(dir.path().join(entry.path.as_ref().unwrap())).unwrap(),
        bytes
    );
    assert_eq!(fs::read(occupied).unwrap(), b"do not overwrite");
    archive.finish().unwrap();
    assert!(!dir.path().join(HTML_NAME).exists());
    drop(archive);

    let archive = Archive::open(dir.path(), &source, false).unwrap();
    assert!(archive.seen_url(&url));
    assert!(archive.seen_url(&other_url));
    assert!(archive.seen_url(&third_url));
    assert!(archive.seen_content(&bytes));
}

#[test]
fn offline_gallery_embeds_metadata_safely_and_links_only_local_files() {
    let dir = tempfile::tempdir().unwrap();
    let source = Url::parse("https://example.com/?x=1&y=2").unwrap();
    let url = Url::parse("javascript:alert(1)").unwrap();
    let discard_url = Url::parse("https://example.com/discard").unwrap();
    let bytes = raster_fixture(ImageFormat::Png, 1);
    let discarded = raster_fixture(ImageFormat::Png, 2);
    let rules = FileRules::default();
    let mut archive = Archive::open(dir.path(), &source, true).unwrap();
    let path = dir.path().join(HTML_NAME);
    let live = embedded_data(&fs::read_to_string(&path).unwrap());
    assert_eq!(live["live"], true);
    assert_eq!(live["items"], serde_json::json!([]));
    archive
        .record(
            &url,
            &bytes,
            inspect(&bytes, &rules).unwrap(),
            Decision {
                evaluation: Some(serde_json::json!({"text": "</pre>"})),
                ..Decision::from(Disposition::Review).with_note("<script>alert('x')</script>")
            },
        )
        .unwrap();
    // Each checkpoint refreshes the gallery before the run finishes.
    let checkpoint = embedded_data(&fs::read_to_string(&path).unwrap());
    assert_eq!(checkpoint["items"].as_array().unwrap().len(), 1);
    archive
        .record(
            &discard_url,
            &discarded,
            inspect(&discarded, &rules).unwrap(),
            Disposition::Discard.into(),
        )
        .unwrap();
    let mut index = read_index(dir.path()).unwrap();
    assert!(index.entries[1].path.is_none());
    assert!(archive.seen_content(&discarded));
    archive.finish().unwrap();
    drop(archive);
    let html = fs::read_to_string(&path).unwrap();
    assert!(!html.contains("<script>alert"));
    assert!(!html.contains("</pre>"));
    let data = embedded_data(&html);
    assert_eq!(data["live"], false);
    assert_eq!(data["source"], "https://example.com/?x=1&y=2");
    let items = data["items"].as_array().unwrap();
    assert_eq!(
        items[0]["path"],
        format!("review/{}.png", hex::sha256(&bytes))
    );
    assert_eq!(items[0]["notes"][0], "<script>alert('x')</script>");
    assert!(items[0]["evaluation"].as_str().unwrap().contains("</pre>"));
    // A non-HTTP original cannot be reverse-searched; discarded entries have no file.
    assert!(items[0]["command"].is_null());
    assert!(items[1]["path"].is_null());
    assert!(html.contains(r#"<dialog id="viewer""#));

    index.entries[0].path = Some("review/../../outside.png".into());
    write_index(dir.path(), &index).unwrap();
    fs::remove_file(&path).unwrap();
    Archive::generate_offline(dir.path()).unwrap();
    let html = fs::read_to_string(path).unwrap();
    assert!(!html.contains("outside.png"));
    assert!(embedded_data(&html)["items"][0]["path"].is_null());
}

#[test]
fn managing_moves_between_folders_and_deletes_without_forgetting_the_url() {
    let dir = tempfile::tempdir().unwrap();
    let source = Url::parse("https://example.com/").unwrap();
    let url = Url::parse("https://example.com/a.png").unwrap();
    let bytes = raster_fixture(ImageFormat::Png, 1);
    let mut archive = Archive::open(dir.path(), &source, true).unwrap();
    archive
        .record(
            &url,
            &bytes,
            inspect(&bytes, &FileRules::default()).unwrap(),
            Disposition::Keep.into(),
        )
        .unwrap();
    let id = hex::sha256(&bytes);
    assert!(Archive::manage(dir.path(), &id, Manage::Review).is_err());
    archive.finish().unwrap();
    drop(archive);

    let moved = Archive::manage(dir.path(), &id, Manage::Review).unwrap();
    let review = format!("review/{id}.png");
    assert_eq!(moved.path.as_deref(), Some(review.as_str()));
    assert_eq!(fs::read(dir.path().join(&review)).unwrap(), bytes);
    assert!(!dir.path().join(format!("images/{id}.png")).exists());
    let html = fs::read_to_string(dir.path().join(HTML_NAME)).unwrap();
    assert_eq!(embedded_data(&html)["items"][0]["path"], review);

    let deleted = Archive::manage(dir.path(), &id, Manage::Delete).unwrap();
    assert_eq!((deleted.status, deleted.path), ("discard", None));
    assert!(!dir.path().join(&review).exists());
    assert!(Archive::manage(dir.path(), &id, Manage::Keep).is_err());
    let archive = Archive::open(dir.path(), &source, false).unwrap();
    assert!(archive.seen_url(&url));
}

#[test]
fn opening_removes_staging_files_left_by_a_killed_writer() {
    let dir = tempfile::tempdir().unwrap();
    let source = Url::parse("https://example.com/").unwrap();
    let stale = dir.path().join(".archive-999-0.tmp");
    let unrelated = dir.path().join("notes.tmp");
    fs::write(&stale, b"partial").unwrap();
    fs::write(&unrelated, b"keep").unwrap();
    drop(Archive::open(dir.path(), &source, false).unwrap());
    assert!(!stale.exists());
    assert!(unrelated.exists());
}

#[test]
fn refuses_to_replace_an_unreadable_index() {
    let dir = tempfile::tempdir().unwrap();
    let source = Url::parse("https://example.com/").unwrap();
    let path = dir.path().join(INDEX_NAME);
    fs::write(&path, b"{broken").unwrap();
    assert!(Archive::open(dir.path(), &source, true).is_err());
    assert_eq!(fs::read(path).unwrap(), b"{broken");
}
