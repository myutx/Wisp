use std::{fs, path::Path};

use axum::{body::{to_bytes, Body}, http::{header, Method, Request, StatusCode}, response::Response, Router};
use chrono::Utc;
use tempfile::tempdir;
use tower::ServiceExt;
use wisp_common::{Format, Manifest, Visibility, MANIFEST, POSTER, SCHEMA_VERSION};

const VIDEO: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const STILL: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const LINK: &str = "cccccccccccccccccccccccccccccccc";

fn bundle(root: &Path, id: &str, title: &str, format: Format, visibility: Visibility, tags: &[&str]) {
    let item = root.join(id);
    fs::create_dir_all(&item).unwrap();
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION, share_id: id.into(), revision: 1, format,
        kind: format.kind(), title: title.into(), tags: tags.iter().map(|tag| (*tag).into()).collect(),
        captured_at: Utc::now(), visibility,
    };
    fs::write(item.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(item.join(format.file_name()), b"0123456789abcdefghij").unwrap();
    fs::write(item.join(POSTER), b"poster").unwrap();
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
async fn current_commits_control_discovery_ranges_and_revocation() {
    let host = tempdir().unwrap();
    let published = host.path().join("published");
    let staging = host.path().join("staging");
    fs::create_dir(&published).unwrap();
    fs::create_dir(&staging).unwrap();
    bundle(&published, VIDEO, "Moonlight <script>", Format::Mp4, Visibility::Public, &["Peak"]);
    bundle(&published, STILL, "Unlisted fixture", Format::Png, Visibility::Unlisted, &["Peak", "HiddenTag"]);
    bundle(&staging, LINK, "Partial item", Format::Png, Visibility::Public, &[]);
    std::os::unix::fs::symlink(staging.join(LINK), published.join(LINK)).unwrap();
    let app = super::router(&published, "https://clips.example.com").unwrap();

    for route in ["/", "/tags/Peak", "/?q=moonlight", "/?kind=video"] {
        let response = request(&app, Method::GET, route, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        let html = text(response).await;
        assert!(html.contains("Moonlight &lt;script&gt;"));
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
    assert!(html.contains("Moonlight"));
    let public_watch = text(request(&app, Method::GET, &format!("/watch/{VIDEO}"), None).await).await;
    assert!(public_watch.contains("<video"));
    assert!(public_watch.contains("controls"));
    assert!(!public_watch.contains("Unlisted fixture"));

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
    std::os::unix::fs::symlink(outside, still_media).unwrap();
    assert_eq!(request(&app, Method::GET, &format!("/watch/{STILL}"), None).await.status(), StatusCode::NOT_FOUND);
}
