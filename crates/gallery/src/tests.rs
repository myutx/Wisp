use std::{fs, path::Path};

use axum::{body::{to_bytes, Body}, http::{header, Method, Request, StatusCode}, response::Response, Router};
use chrono::{DateTime, Utc};
use tempfile::tempdir;
use tower::ServiceExt;
use wisp_common::{Format, Manifest, Rendition, Visibility, MANIFEST, POSTER, RENDITION_SCHEMA_VERSION, SCHEMA_VERSION};

const VIDEO: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const STILL: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const LINK: &str = "cccccccccccccccccccccccccccccccc";

fn bundle(root: &Path, id: &str, title: &str, format: Format, visibility: Visibility, tags: &[&str]) {
    bundle_at(root, id, title, format, visibility, tags, Utc::now());
}

fn bundle_at(
    root: &Path,
    id: &str,
    title: &str,
    format: Format,
    visibility: Visibility,
    tags: &[&str],
    captured_at: DateTime<Utc>,
) {
    let item = root.join(id);
    fs::create_dir_all(&item).unwrap();
    let manifest = Manifest {
        schema_version: if format == Format::Webm { RENDITION_SCHEMA_VERSION } else { SCHEMA_VERSION },
        share_id: id.into(), revision: 1, format,
        kind: format.kind(), title: title.into(), tags: tags.iter().map(|tag| (*tag).into()).collect(),
        captured_at, visibility, renditions: Vec::new(),
    };
    fs::write(item.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(item.join(format.file_name()), b"0123456789abcdefghij").unwrap();
    fs::write(item.join(POSTER), b"poster").unwrap();
}

fn link_dir(source: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, target).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(source, target).unwrap();
}

fn link_file(source: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, target).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(source, target).unwrap();
}

async fn request(app: &Router, method: Method, uri: &str, range: Option<&str>) -> Response {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(range) = range {
        request = request.header(header::RANGE, range);
    }
    app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap()
}

async fn text(response: Response) -> String {
    String::from_utf8(to_bytes(response.into_body(), 1024 * 1024).await.unwrap().to_vec()).unwrap()
}

#[tokio::test]
async fn gallery_links_to_the_packaged_wordmark_and_favicons() {
    let published = tempdir().unwrap();
    let app = super::router(published.path(), "https://clips.example.com").unwrap();
    let page = request(&app, Method::GET, "/", None).await;
    assert_eq!(page.status(), StatusCode::OK);
    let markup = text(page).await;
    let png = markup.find(r#"rel="icon" type="image/png" sizes="32x32" href="/assets/wisp-favicon.png""#).unwrap();
    let svg = markup.find(r#"rel="icon" type="image/svg+xml" sizes="any" href="/assets/wisp-favicon.svg""#).unwrap();
    assert!(png < svg);
    assert!(markup.contains(r#"<img class="wisp-wordmark" src="/assets/wisp-wordmark.svg" width="240" height="112" alt="Wisp">"#));

    let assets: [(&str, &str, &[u8]); 3] = [
        ("/assets/wisp-wordmark.svg", "image/svg+xml", include_bytes!("../../../desktop/ui/wisp-wordmark.svg")),
        ("/assets/wisp-favicon.svg", "image/svg+xml", include_bytes!("../../../desktop/ui/wisp-favicon.svg")),
        ("/assets/wisp-favicon.png", "image/png", include_bytes!("../../../desktop/ui/wisp-favicon.png")),
    ];
    for (path, content_type, expected) in assets {
        let response = request(&app, Method::GET, path, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], content_type);
        let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert_eq!(body.as_ref(), expected);
    }
}

#[tokio::test]
async fn current_commits_control_discovery_ranges_and_revocation() {
    let host = tempdir().unwrap();
    let published = host.path().join("published");
    let staging = host.path().join("staging");
    fs::create_dir(&published).unwrap();
    fs::create_dir(&staging).unwrap();
    bundle_at(&published, VIDEO, "Moonlight <script>", Format::Mp4, Visibility::Public, &["Peak"], DateTime::from_timestamp(1_700_000_000, 0).unwrap());
    bundle_at(&published, STILL, "Unlisted fixture", Format::Png, Visibility::Unlisted, &["Peak", "HiddenTag"], DateTime::from_timestamp(1_700_000_001, 0).unwrap());
    bundle(&staging, LINK, "Partial item", Format::Png, Visibility::Public, &[]);
    link_dir(&staging.join(LINK), &published.join(LINK));
    let app = super::router(&published, "https://clips.example.com").unwrap();

    for route in ["/", "/tags/Peak", "/?q=moonlight", "/?kind=video"] {
        let response = request(&app, Method::GET, route, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        let html = text(response).await;
        assert!(html.contains("Moonlight &lt;script&gt;"));
        assert!(html.contains(&format!("data-copy-link=\"https:&#x2f;&#x2f;clips.example.com&#x2f;watch&#x2f;{VIDEO}\"")));
        assert_eq!(html.contains("class=\"wisp-feature\""), route == "/");
        assert!(!html.contains(STILL));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("Unlisted fixture"));
        assert!(!html.contains("HiddenTag"));
        assert!(!html.contains("Partial item"));
    }
    let image_only = text(request(&app, Method::GET, "/?kind=image", None).await).await;
    assert!(!image_only.contains("Moonlight"));
    assert_eq!(request(&app, Method::GET, "/tags/HiddenTag", None).await.status(), StatusCode::NOT_FOUND);
    let watch = request(&app, Method::GET, &format!("/watch/{STILL}"), None).await;
    assert_eq!(watch.status(), StatusCode::OK);
    assert!(watch.headers()["x-robots-tag"].to_str().unwrap().contains("noindex"));
    let html = text(watch).await;
    assert!(html.contains("Unlisted fixture"));
    assert!(html.contains(&format!("data-copy-link=\"https:&#x2f;&#x2f;clips.example.com&#x2f;watch&#x2f;{STILL}\"")));
    assert!(html.contains("Moonlight"));
    let public_watch = text(request(&app, Method::GET, &format!("/watch/{VIDEO}"), None).await).await;
    assert!(public_watch.contains("<video"));
    assert!(public_watch.contains("controls"));
    assert!(!public_watch.contains("Unlisted fixture"));
    assert!(public_watch.contains("/assets/gallery-player.js"));
    assert!(!public_watch.contains("id=\"gallery-quality-choice\""));

    let media = format!("/media/{VIDEO}");
    let ranged = request(&app, Method::GET, &media, Some("bytes=5-8")).await;
    assert_eq!(ranged.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(ranged.headers()[header::CONTENT_RANGE], "bytes 5-8/20");
    assert_eq!(ranged.headers()[header::CONTENT_TYPE], "video/mp4");
    assert!(ranged.headers()[header::CACHE_CONTROL].to_str().unwrap().contains("no-store"));
    assert_eq!(text(ranged).await, "5678");
    let head = request(&app, Method::HEAD, &media, None).await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[header::CONTENT_LENGTH], "20");
    assert!(text(head).await.is_empty());
    assert_eq!(request(&app, Method::GET, &media, Some("bytes=100-")).await.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    let file = published.join(VIDEO).join(MANIFEST);
    let mut manifest: Manifest = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    manifest.title = "Renamed clip".into();
    manifest.visibility = Visibility::Unlisted;
    manifest.revision = 2;
    let replacement = staging.join("new.json");
    fs::write(&replacement, serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::rename(replacement, file).unwrap();
    let html = text(request(&app, Method::GET, &format!("/watch/{VIDEO}"), None).await).await;
    assert!(html.contains("Renamed clip"));
    let index = text(request(&app, Method::GET, "/", None).await).await;
    assert!(!index.contains("Renamed clip"));
    assert!(!index.contains(VIDEO));
    assert!(index.contains("No captures yet"));
    assert!(!index.contains("class=\"wisp-feature\""));

    fs::rename(published.join(VIDEO), staging.join(VIDEO)).unwrap();
    for route in ["watch", "thumbnail", "media", "download"] {
        let url = format!("/{route}/{VIDEO}");
        for (method, range) in [(Method::GET, None), (Method::HEAD, None), (Method::GET, Some("bytes=0-2"))] {
            assert_eq!(request(&app, method, &url, range).await.status(), StatusCode::NOT_FOUND);
        }
        assert_eq!(request(&app, Method::POST, &url, None).await.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(request(&app, Method::GET, &format!("/{route}/{LINK}"), None).await.status(), StatusCode::NOT_FOUND);
    }
    let still_media = published.join(STILL).join("media.png");
    let outside = staging.join("outside.png");
    fs::rename(&still_media, &outside).unwrap();
    link_file(&outside, &still_media);
    assert_eq!(request(&app, Method::GET, &format!("/watch/{STILL}"), None).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn gallery_orders_filtered_captures_before_pagination_and_preserves_query_state() {
    let host = tempdir().unwrap();
    let published = host.path().join("published");
    for number in 0..25 {
        bundle_at(
            &published,
            &format!("{number:032x}"),
            &format!("Peak clip {number:02}"),
            Format::Mp4,
            Visibility::Public,
            &["Peak"],
            DateTime::from_timestamp(1_700_000_000 + number, 0).unwrap(),
        );
    }
    bundle_at(&published, STILL, "Peak clip screenshot", Format::Png, Visibility::Public, &["Peak"], DateTime::from_timestamp(1_700_000_025, 0).unwrap());
    bundle_at(&published, LINK, "Peak clip elsewhere", Format::Mp4, Visibility::Public, &["Highlights"], DateTime::from_timestamp(1_700_000_026, 0).unwrap());
    let app = super::router(&published, "http://localhost:8080").unwrap();

    let opening = text(request(&app, Method::GET, "/", None).await).await;
    let (_, lead) = opening.split_once("class=\"wisp-feature\"").unwrap();
    let (lead, _) = lead.split_once("</article>").unwrap();
    assert!(lead.contains(&format!("src=\"/thumbnail/{LINK}\"")));
    assert!(lead.contains("Peak clip elsewhere"));
    assert_eq!(opening.matches("class=\"wisp-card\"").count(), 23);
    assert_eq!(opening.matches(&format!("href=\"/watch/{LINK}\"")).count(), 1);
    let later = text(request(&app, Method::GET, "/?page=2", None).await).await;
    assert!(!later.contains("class=\"wisp-feature\""));
    assert_eq!(later.matches("class=\"wisp-card\"").count(), 3);

    let filtered = "/tags/Peak?q=peak+clip&kind=video";
    let newest = text(request(&app, Method::GET, filtered, None).await).await;
    assert!(newest.find("Peak clip 24").unwrap() < newest.find("Peak clip 01").unwrap());
    assert!(!newest.contains("Peak clip 00"));

    let oldest_url = format!("{filtered}&sort=oldest");
    let oldest = text(request(&app, Method::GET, &oldest_url, None).await).await.replace("&#x2f;", "/");
    assert!(oldest.find("Peak clip 00").unwrap() < oldest.find("Peak clip 23").unwrap());
    for excluded in ["Peak clip 24", "Peak clip screenshot", "Peak clip elsewhere"] {
        assert!(!oldest.contains(excluded));
    }
    assert!(oldest.contains("action=\"/tags/Peak\""));
    assert!(oldest.contains("name=\"kind\" value=\"video\""));
    assert!(oldest.contains("name=\"q\" value=\"peak clip\""));
    assert!(oldest.contains("<option value=\"oldest\" selected>Oldest</option>"));
    assert!(oldest.contains("href=\"/tags/Peak?q=peak+clip&amp;kind=image&amp;sort=oldest\""));
    assert!(oldest.contains("value=\"Highlights\" data-path=\"/tags/Highlights\""));
    assert!(oldest.contains("value=\"Peak\" data-path=\"/tags/Peak\" selected"));
    assert!(oldest.contains("href=\"/tags/Peak?q=peak+clip&amp;kind=video&amp;sort=oldest&amp;page=2\""));
    let all_oldest = text(request(&app, Method::GET, "/?sort=oldest", None).await).await;
    assert!(!all_oldest.contains("class=\"wisp-feature\""));

    for (tag, path) in [("Highlights", "/tags/Highlights"), ("", "/")] {
        let url = format!("{oldest_url}&tag={tag}");
        let response = request(&app, Method::GET, &url, None).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers()[header::LOCATION].to_str().unwrap(),
            format!("{path}?q=peak+clip&kind=video&sort=oldest"),
        );
    }

    let second_url = format!("{oldest_url}&page=2");
    let second = text(request(&app, Method::GET, &second_url, None).await).await.replace("&#x2f;", "/");
    assert!(second.contains("Peak clip 24"));
    assert!(!second.contains("Peak clip 23"));
    assert!(second.contains("href=\"/tags/Peak?q=peak+clip&amp;kind=video&amp;sort=oldest\""));

    let id = format!("{:032x}", 24);
    let context: String = url::form_urlencoded::byte_serialize(second_url.as_bytes()).collect();
    let watch_path = format!("/watch/{id}?from={context}");
    assert!(second.contains(&format!("href=\"{watch_path}\"")));
    let watch = text(request(&app, Method::GET, &watch_path, None).await).await.replace("&#x2f;", "/");
    assert!(watch.contains("class=\"wisp-back\" href=\"/tags/Peak?q=peak+clip&amp;kind=video&amp;sort=oldest&amp;page=2\""));
    assert!(watch.contains(&format!("href=\"/watch/{STILL}?from={context}\"")));
    let canonical = format!("http://localhost:8080/watch/{id}");
    assert!(watch.contains(&format!("<link rel=\"canonical\" href=\"{canonical}\">")));
    assert!(watch.contains(&format!("data-copy-link=\"{canonical}\"")));
    assert!(watch.contains(&format!("property=\"og:url\" content=\"{canonical}\"")));
}

#[tokio::test]
async fn watch_only_restores_unambiguous_local_library_destinations() {
    let host = tempdir().unwrap();
    let published = host.path().join("published");
    bundle(&published, STILL, "Direct-only screenshot", Format::Png, Visibility::Unlisted, &["Peak"]);
    let app = super::router(&published, "http://localhost:8080").unwrap();
    let direct = format!("/watch/{STILL}");
    let cases = [
        (None, "/"),
        (Some("/?q=+moonlight+&kind=all&sort=unknown&page=0"), "/?q=moonlight"),
        (Some("https://outside.invalid/tags/Peak"), "/"),
        (Some("//outside.invalid"), "/"),
        (Some("/tags/%2F%2Foutside.invalid"), "/"),
        (Some("/tags/../Peak"), "/"),
        (Some("/?q=first&q=second"), "/"),
    ];
    for (requested, expected) in cases {
        let path = requested.map_or_else(|| direct.clone(), |target| {
            let encoded: String = url::form_urlencoded::byte_serialize(target.as_bytes()).collect();
            format!("{direct}?from={encoded}")
        });
        let response = request(&app, Method::GET, &path, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-robots-tag"], "noindex, nofollow");
        let page = text(response).await.replace("&#x2f;", "/");
        assert!(page.contains(&format!("class=\"wisp-back\" href=\"{expected}\"")), "unexpected return for {requested:?}");
    }
}

#[tokio::test]
async fn available_quality_files_share_original_visibility_and_range_rules() {
    let host = tempdir().unwrap();
    let published = host.path().join("published");
    bundle(&published, VIDEO, "Private quality fixture", Format::Webm, Visibility::Unlisted, &[]);
    let item = published.join(VIDEO);
    let manifest_path = item.join(MANIFEST);
    let mut manifest: Manifest = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest.renditions = vec![Rendition { height: 720 }, Rendition { height: 480 }];
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(item.join(Rendition { height: 720 }.file_name()), b"0123456789").unwrap();
    let outside = host.path().join("outside.mp4");
    fs::write(&outside, b"must not be served").unwrap();
    link_file(&outside, &item.join(Rendition { height: 480 }.file_name()));
    fs::write(item.join(Rendition { height: 360 }.file_name()), b"not listed").unwrap();
    let alias = host.path().join("published-alias");
    link_dir(&published, &alias);
    assert!(super::router(&alias, "http://localhost:8080").is_err());
    let app = super::router(&published, "http://localhost:8080").unwrap();

    let watch = format!("/watch/{VIDEO}");
    let response = request(&app, Method::GET, &watch, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("script-src 'self'"));
    let page = text(response).await;
    assert!(page.contains("/assets/gallery-player.js"));
    assert!(page.contains("<option value=\"auto\">Auto</option>"));
    assert!(page.contains(&format!("data-src=\"/media/{VIDEO}/720\"")));
    assert!(!page.contains(&format!("/media/{VIDEO}/480")));
    assert!(!text(request(&app, Method::GET, "/", None).await).await.contains("Private quality fixture"));
    let script = request(&app, Method::GET, "/assets/gallery-player.js", None).await;
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(script.headers()[header::CONTENT_TYPE], "text/javascript; charset=utf-8");

    let original = request(&app, Method::GET, &format!("/download/{VIDEO}"), None).await;
    assert_eq!(original.headers()[header::CONTENT_TYPE], "video/webm");
    assert!(original.headers()[header::CONTENT_DISPOSITION].to_str().unwrap().ends_with(".webm\""));
    assert_eq!(text(original).await, "0123456789abcdefghij");
    let quality = format!("/media/{VIDEO}/720");
    let partial = request(&app, Method::GET, &quality, Some("bytes=2-4")).await;
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(partial.headers()[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(partial.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
    assert_eq!(partial.headers()["x-robots-tag"], "noindex, nofollow");
    assert_eq!(text(partial).await, "234");
    let head = request(&app, Method::HEAD, &quality, None).await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[header::CONTENT_LENGTH], "10");
    assert!(text(head).await.is_empty());
    assert_eq!(request(&app, Method::GET, &quality, Some("bytes=11-")).await.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(request(&app, Method::POST, &quality, None).await.status(), StatusCode::METHOD_NOT_ALLOWED);
    for alternative in ["480", "360", "invalid"] {
        let route = format!("/media/{VIDEO}/{alternative}");
        assert_eq!(request(&app, Method::GET, &route, None).await.status(), StatusCode::NOT_FOUND);
    }

    fs::rename(&item, host.path().join("retired")).unwrap();
    assert_eq!(request(&app, Method::GET, &quality, None).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(request(&app, Method::GET, &watch, None).await.status(), StatusCode::NOT_FOUND);
}
