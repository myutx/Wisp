mod store;

use std::{
    collections::BTreeMap,
    fs::File,
    io::SeekFrom,
    path::Path,
    sync::Arc,
};

use anyhow::{ensure, Result};
use axum::{
    body::Body,
    extract::{Path as RequestPath, Query, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use minijinja::{context, Environment};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use url::Url;
use wisp_common::{byte_range, clean_tag, Kind, Manifest, Visibility};

use store::Store;

const PAGE_SIZE: usize = 24;
const CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; media-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

#[derive(Clone)]
struct Gallery {
    store: Arc<Store>,
    templates: Arc<Environment<'static>>,
    public_origin: Arc<str>,
}

pub fn router(published: &Path, public_origin: &str) -> Result<Router> {
    let origin = Url::parse(public_origin)?;
    ensure!(
        matches!(origin.scheme(), "http" | "https")
            && origin.host().is_some()
            && origin.username().is_empty()
            && origin.password().is_none()
            && origin.path() == "/"
            && origin.query().is_none()
            && origin.fragment().is_none(),
        "WISP_PUBLIC_URL must be an HTTP or HTTPS origin"
    );
    let mut templates = Environment::new();
    templates.add_template("base.html", include_str!("../templates/base.html"))?;
    templates.add_template("cards.html", include_str!("../templates/cards.html"))?;
    templates.add_template("gallery.html", include_str!("../templates/gallery.html"))?;
    templates.add_template("watch.html", include_str!("../templates/watch.html"))?;
    templates.add_template("not-found.html", include_str!("../templates/not-found.html"))?;
    let state = Gallery {
        store: Arc::new(Store::open(published)?),
        templates: Arc::new(templates),
        public_origin: Arc::from(origin.origin().ascii_serialization()),
    };
    Ok(Router::new()
        .route("/", get(index))
        .route("/tags/{tag}", get(tag_page))
        .route("/watch/{id}", get(watch))
        .route("/thumbnail/{id}", get(thumbnail))
        .route("/media/{id}", get(media))
        .route("/download/{id}", get(download))
        .route("/assets/{name}", get(asset))
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
        .fallback(not_found)
        .with_state(state)
        .layer(middleware::from_fn(security_headers)))
}

async fn security_headers(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store, max-age=0, must-revalidate"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

#[derive(Default, Deserialize)]
struct Filters {
    #[serde(default)]
    q: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    page: Option<usize>,
}

#[derive(Serialize)]
struct Tag {
    name: String,
    url: String,
    count: usize,
}

#[derive(Serialize)]
struct Card<'a> {
    id: &'a str,
    title: &'a str,
    tags: Vec<Tag>,
    date: String,
    timestamp: String,
    video: bool,
}

impl<'a> Card<'a> {
    fn new(item: &'a Manifest) -> Self {
        Self {
            id: &item.share_id,
            title: &item.title,
            tags: item.tags.iter().map(|name| Tag {
                name: name.clone(),
                url: tag_url(name),
                count: 0,
            }).collect(),
            date: item.captured_at.format("%b %-d, %Y").to_string(),
            timestamp: item.captured_at.to_rfc3339(),
            video: item.kind == Kind::Video,
        }
    }
}

fn tag_url(name: &str) -> String {
    format!("/tags/{}", utf8_percent_encode(name, NON_ALPHANUMERIC))
}

fn filter_url(path: &str, q: &str, kind: &str, page: usize) -> String {
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    if !q.is_empty() { form.append_pair("q", q); }
    if !kind.is_empty() { form.append_pair("kind", kind); }
    if page > 1 { form.append_pair("page", &page.to_string()); }
    let params = form.finish();
    if params.is_empty() { path.to_owned() } else { format!("{path}?{params}") }
}

async fn index(State(gallery): State<Gallery>, Query(filters): Query<Filters>) -> Response {
    show_gallery(gallery, filters, None).await
}

async fn tag_page(
    State(gallery): State<Gallery>,
    RequestPath(tag): RequestPath<String>,
    Query(filters): Query<Filters>,
) -> Response {
    match clean_tag(&tag) {
        Ok(cleaned) if cleaned == tag => show_gallery(gallery, filters, Some(cleaned)).await,
        _ => missing(&gallery),
    }
}

async fn show_gallery(gallery: Gallery, filters: Filters, tag: Option<String>) -> Response {
    let store = gallery.store.clone();
    let items = match tokio::task::spawn_blocking(move || store.public()).await {
        Ok(Ok(items)) => items,
        _ => return (StatusCode::SERVICE_UNAVAILABLE, "The gallery is temporarily unavailable.").into_response(),
    };
    let mut tag_counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let mut videos = 0;
    for item in &items {
        videos += usize::from(item.kind == Kind::Video);
        for name in &item.tags {
            tag_counts.entry(name.to_lowercase()).or_insert_with(|| (name.clone(), 0)).1 += 1;
        }
    }
    let wanted_tag = tag.as_deref().map(str::to_lowercase);
    if wanted_tag.as_ref().is_some_and(|key| !tag_counts.contains_key(key)) {
        return missing(&gallery);
    }
    let display_tag = wanted_tag.as_ref().and_then(|key| tag_counts.get(key)).map(|(name, _)| name.as_str());
    let mut tags = tag_counts.values().map(|(name, count)| Tag { name: name.clone(), url: tag_url(name), count: *count }).collect::<Vec<_>>();
    tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    let q: String = filters.q.trim().chars().take(120).collect();
    let query = q.to_lowercase();
    let kind = match filters.kind.as_str() {
        "video" => "video",
        "image" => "image",
        _ => "",
    };
    let filtered = items.iter().filter(|item| {
        let tags_match = wanted_tag.as_ref().is_none_or(|tag| item.tags.iter().any(|name| name.to_lowercase() == *tag));
        let kind_matches = match kind {
            "video" => item.kind == Kind::Video,
            "image" => item.kind == Kind::Image,
            _ => true,
        };
        tags_match && kind_matches && (
            query.is_empty()
            || item.title.to_lowercase().contains(&query)
            || item.tags.iter().any(|name| name.to_lowercase().contains(&query))
        )
    }).collect::<Vec<_>>();
    let page_count = filtered.len().div_ceil(PAGE_SIZE).max(1);
    let page = filters.page.unwrap_or(1).clamp(1, page_count);
    let cards: Vec<_> = filtered.iter().skip((page - 1) * PAGE_SIZE).take(PAGE_SIZE).map(|item| Card::new(item)).collect();
    let path = display_tag.map_or_else(|| "/".to_owned(), tag_url);
    render(&gallery, "gallery.html", context! {
        items => cards,
        count => filtered.len(),
        videos => videos,
        images => items.len() - videos,
        tags => tags,
        active_tag => display_tag,
        q => &q,
        kind => kind,
        form_path => &path,
        all_url => filter_url(&path, &q, "", 1),
        clips_url => filter_url(&path, &q, "video", 1),
        stills_url => filter_url(&path, &q, "image", 1),
        prev => (page > 1).then(|| filter_url(&path, &q, kind, page - 1)),
        next => (page < page_count).then(|| filter_url(&path, &q, kind, page + 1)),
        page => page,
        pages => page_count,
    })
}

async fn watch(State(gallery): State<Gallery>, RequestPath(id): RequestPath<String>) -> Response {
    let store = gallery.store.clone();
    let item = tokio::task::spawn_blocking(move || {
        let current = store.get(&id)?.manifest;
        let related = if current.tags.is_empty() {
            Vec::new()
        } else {
            let tags: Vec<_> = current.tags.iter().map(|tag| tag.to_lowercase()).collect();
            store.public()?.into_iter().filter(|other| {
                other.share_id != current.share_id
                    && other.tags.iter().any(|tag| tags.contains(&tag.to_lowercase()))
            }).take(3).collect()
        };
        Ok::<_, anyhow::Error>((current, related))
    }).await;
    let Ok(Ok((item, related))) = item else { return missing(&gallery) };
    let unlisted = item.visibility == Visibility::Unlisted;
    let card = Card::new(&item);
    let origin = &gallery.public_origin;
    let response = render(&gallery, "watch.html", context! {
        item => card,
        related => related.iter().map(Card::new).collect::<Vec<_>>(),
        unlisted => unlisted,
        watch_url => format!("{origin}/watch/{}", item.share_id),
        thumbnail_url => format!("{origin}/thumbnail/{}", item.share_id),
        media_url => format!("{origin}/media/{}", item.share_id),
    });
    indexing(response, unlisted)
}

async fn thumbnail(
    State(gallery): State<Gallery>,
    RequestPath(id): RequestPath<String>,
    request: axum::extract::Request,
) -> Response {
    file_route(gallery, id, request, FileRoute::Thumbnail).await
}

async fn media(
    State(gallery): State<Gallery>,
    RequestPath(id): RequestPath<String>,
    request: axum::extract::Request,
) -> Response {
    file_route(gallery, id, request, FileRoute::Media).await
}

async fn download(
    State(gallery): State<Gallery>,
    RequestPath(id): RequestPath<String>,
    request: axum::extract::Request,
) -> Response {
    file_route(gallery, id, request, FileRoute::Download).await
}

enum FileRoute { Thumbnail, Media, Download }

async fn file_route(
    gallery: Gallery,
    id: String,
    request: axum::extract::Request,
    route: FileRoute,
) -> Response {
    let store = gallery.store.clone();
    let Ok(Ok(item)) = tokio::task::spawn_blocking(move || store.get(&id)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let unlisted = item.manifest.visibility == Visibility::Unlisted;
    let (file, mime, filename) = match route {
        FileRoute::Thumbnail => (item.poster, "image/jpeg", None),
        FileRoute::Media => (item.media, item.manifest.format.content_type(), None),
        FileRoute::Download => {
            let extension = item.manifest.format.file_name().trim_start_matches("media.");
            let filename = format!("wisp-{}.{extension}", item.manifest.share_id);
            (item.media, item.manifest.format.content_type(), Some(filename))
        }
    };
    indexing(file_response(file, mime, filename.as_deref(), request).await, unlisted)
}

async fn file_response(file: File, mime: &str, download: Option<&str>, request: axum::extract::Request) -> Response {
    let mut file = tokio::fs::File::from_std(file);
    let Ok(meta) = file.metadata().await else { return StatusCode::NOT_FOUND.into_response() };
    let size = meta.len();
    let range = if request.method() == Method::GET && !request.headers().contains_key(header::IF_RANGE) {
        request.headers().get(header::RANGE).map(|value| {
            value.to_str().ok().and_then(|value| byte_range(value, size).ok())
        })
    } else {
        None
    };
    let (status, start, end) = match range {
        Some(Some(range)) => (StatusCode::PARTIAL_CONTENT, *range.start(), *range.end()),
        Some(None) => {
            return Response::builder().status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .header(header::ACCEPT_RANGES, "bytes")
                .body(Body::empty()).expect("valid range response");
        }
        None => (StatusCode::OK, 0, size.saturating_sub(1)),
    };
    let length = if size == 0 { 0 } else { end - start + 1 };
    let mut response = Response::builder().status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length);
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    if let Some(name) = download {
        response = response.header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""));
    }
    let body = if request.method() == Method::HEAD {
        Body::empty()
    } else {
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return StatusCode::NOT_FOUND.into_response();
        }
        Body::from_stream(ReaderStream::new(file.take(length)))
    };
    response.body(body).expect("valid file response")
}

fn render(gallery: &Gallery, name: &str, values: minijinja::Value) -> Response {
    match gallery.templates.get_template(name).and_then(|template| template.render(values)) {
        Ok(body) => Html(body).into_response(),
        Err(error) => {
            eprintln!("Gallery template {name}: {error}");
            (StatusCode::INTERNAL_SERVER_ERROR, "The gallery could not load this page.").into_response()
        }
    }
}

fn missing(gallery: &Gallery) -> Response {
    let mut response = render(gallery, "not-found.html", context! {});
    *response.status_mut() = StatusCode::NOT_FOUND;
    indexing(response, true)
}

async fn not_found(State(gallery): State<Gallery>) -> Response {
    missing(&gallery)
}

fn indexing(mut response: Response, unlisted: bool) -> Response {
    if unlisted {
        response.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    }
    response
}

async fn asset(RequestPath(name): RequestPath<String>) -> Response {
    let body = match name.as_str() {
        "gallery.css" => include_str!("../../../web/gallery.css"),
        "design-tokens.css" => include_str!("../../../desktop/ui/design-tokens.css"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], body).into_response()
}

#[cfg(test)]
mod tests;
