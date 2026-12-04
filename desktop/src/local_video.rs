use std::{future, io::SeekFrom, net::Ipv4Addr, sync::Arc};

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use futures_util::StreamExt;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use wisp_common::byte_range;
use wisp_publisher::Publisher;

pub struct Origin(pub Result<String, String>);

pub fn start(publisher: Arc<Publisher>) -> Origin {
    let origin = tauri::async_runtime::block_on(async {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        tauri::async_runtime::spawn(async move {
            if let Err(error) = axum::serve(listener, router(publisher)).await {
                eprintln!("Local video server stopped: {error}");
            }
        });
        Ok::<_, std::io::Error>(format!("http://{address}"))
    });
    Origin(origin.map_err(|error| format!("Local video playback is unavailable: {error}")))
}

fn router(publisher: Arc<Publisher>) -> Router {
    Router::new()
        .route("/{token}/{id}/clip", get(clip))
        .with_state(publisher)
}

async fn clip(
    State(publisher): State<Arc<Publisher>>,
    Path((token, id)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let catalog = Arc::clone(&publisher);
    let session = token.clone();
    let Ok(Ok((file, mime))) =
        tokio::task::spawn_blocking(move || catalog.open_preview_media(&session, &id)).await
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !matches!(mime, "video/mp4" | "video/webm") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut file = tokio::fs::File::from_std(file);
    let Ok(metadata) = file.metadata().await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let size = metadata.len();
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ACCEPT_RANGES, "bytes");
    let mut start = 0;
    let mut length = size;
    if method == Method::GET && !headers.contains_key(header::IF_RANGE) {
        if let Some(range) = headers.get(header::RANGE) {
            let Some(range) = range
                .to_str()
                .ok()
                .and_then(|value| byte_range(value, size).ok())
            else {
                return builder
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .body(Body::empty())
                    .expect("valid range response");
            };
            let end = *range.end();
            start = *range.start();
            length = end - start + 1;
            builder = builder
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        }
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return StatusCode::NOT_FOUND.into_response();
        }
        let stream =
            ReaderStream::with_capacity(file.take(length), 64 * 1024).take_while(move |_| {
                future::ready(publisher.owner_token().is_ok_and(|active| active == token))
            });
        Body::from_stream(stream)
    };
    builder
        .header(header::CONTENT_LENGTH, length)
        .body(body)
        .expect("valid video response")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use anyhow::{Context, Result};
    use axum::{body::to_bytes, http::Request};
    use tower::ServiceExt;

    use super::*;

    #[test]
    fn previews_use_byte_ranges_and_stop_when_the_owner_locks() -> Result<()> {
        tauri::async_runtime::block_on(async {
            let trial = tempfile::tempdir()?;
            let capture = trial.path().join("preview.mp4");
            let bytes = b"sample preview bytes";
            fs::write(&capture, bytes)?;
            let publisher = Arc::new(Publisher::open(&trial.path().join("catalog"))?);
            publisher.create_owner("isolated preview fixture")?;
            let token = publisher.owner_token()?;
            assert_eq!(publisher.add_files(&token, vec![capture])?.discovered, 1);
            let snapshot = serde_json::to_value(publisher.snapshot()?)?;
            let id = snapshot["items"][0]["id"]
                .as_str()
                .context("fixture capture ID")?;
            let path = format!("/{token}/{id}/clip");
            let app = router(Arc::clone(&publisher));

            let request = Request::head(&path).body(Body::empty())?;
            let head = app.clone().oneshot(request).await?;
            assert_eq!(head.status(), StatusCode::OK);
            assert_eq!(
                head.headers()[header::CONTENT_LENGTH],
                bytes.len().to_string()
            );
            assert_eq!(head.headers()[header::CACHE_CONTROL], "no-store");
            assert!(to_bytes(head.into_body(), 64).await?.is_empty());

            let request = Request::get(&path)
                .header(header::RANGE, "bytes=2-6")
                .body(Body::empty())?;
            let range = app.clone().oneshot(request).await?;
            assert_eq!(range.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(
                range.headers()[header::CONTENT_RANGE],
                format!("bytes 2-6/{}", bytes.len())
            );
            assert_eq!(
                to_bytes(range.into_body(), 64).await?.as_ref(),
                &bytes[2..7]
            );

            let request = Request::get(&path)
                .header(header::RANGE, "bytes=4000-")
                .body(Body::empty())?;
            let unsatisfiable = app.clone().oneshot(request).await?;
            assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);
            assert_eq!(
                unsatisfiable.headers()[header::CONTENT_RANGE],
                format!("bytes */{}", bytes.len())
            );

            let request = Request::get(format!("/unknown/{id}/clip")).body(Body::empty())?;
            assert_eq!(
                app.clone().oneshot(request).await?.status(),
                StatusCode::NOT_FOUND
            );
            let request = Request::get(&path).body(Body::empty())?;
            let open_stream = app.clone().oneshot(request).await?;
            assert_eq!(open_stream.status(), StatusCode::OK);
            publisher.lock()?;
            assert!(to_bytes(open_stream.into_body(), 64).await?.is_empty());
            let request = Request::get(&path).body(Body::empty())?;
            assert_eq!(app.oneshot(request).await?.status(), StatusCode::NOT_FOUND);
            Ok(())
        })
    }
}
