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
    extract::{Path as RequestPath, Query, RawQuery, State},
    http::{header, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use minijinja::{context, Environment};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use url::Url;
use wisp_common::{byte_range, clean_tag, Kind, Manifest, Visibility};

use store::Store;

const PAGE_SIZE: usize = 24;
const CSP: &str = "default-src 'none'; style-src 'self'; script-src 'self'; font-src 'self'; img-src 'self'; media-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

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
        .route("/media/{id}/{height}", get(rendition))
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
    sort: String,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    page: Option<usize>,
}

impl Filters {
    fn normalized(&self) -> (String, &'static str, &'static str) {
        let q = self.q.trim().chars().take(120).collect();
        let kind = match self.kind.as_str() {
            "video" => "video",
            "image" => "image",
            _ => "",
        };
        let sort = if self.sort == "oldest" { "oldest" } else { "" };
        (q, kind, sort)
    }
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
    watch_url: String,
    video: bool,
}

impl<'a> Card<'a> {
    fn new(item: &'a Manifest, origin: &str) -> Self {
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
            watch_url: format!("{origin}/watch/{}", item.share_id),
            video: item.kind == Kind::Video,
        }
    }
}

fn tag_url(name: &str) -> String {
    format!("/tags/{}", utf8_percent_encode(name, NON_ALPHANUMERIC))
}

fn filter_url(path: &str, q: &str, kind: &str, sort: &str, page: usize) -> String {
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    if !q.is_empty() { form.append_pair("q", q); }
    if !kind.is_empty() { form.append_pair("kind", kind); }
    if !sort.is_empty() { form.append_pair("sort", sort); }
    if page > 1 { form.append_pair("page", &page.to_string()); }
    let params = form.finish();
    if params.is_empty() { path.to_owned() } else { format!("{path}?{params}") }
}

fn watch_query(library_url: &str) -> String {
    if library_url == "/" {
        return String::new();
    }
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("from", library_url);
    format!("?{}", form.finish())
}

fn watch_return_url(query: &str) -> Option<String> {
    let mut destinations = url::form_urlencoded::parse(query.as_bytes())
        .filter_map(|(key, value)| (key == "from").then_some(value));
    let requested = destinations.next()?;
    if destinations.next().is_some() || !requested.starts_with('/') || requested.contains('#') {
        return None;
    }
    let uri: Uri = requested.parse().ok()?;
    if uri.scheme().is_some() || uri.authority().is_some() {
        return None;
    }
    let path = uri.path();
    if path != "/" {
        let encoded_tag = path.strip_prefix("/tags/")?;
        let decoded_tag = percent_decode_str(encoded_tag).decode_utf8().ok()?;
        let tag = clean_tag(&decoded_tag).ok()?;
        if tag_url(&tag) != path {
            return None;
        }
    }
    let Query(filters) = Query::<Filters>::try_from_uri(&uri).ok()?;
    if filters.tag.is_some() {
        return None;
    }
    let (q, kind, sort) = filters.normalized();
    Some(filter_url(path, &q, kind, sort, filters.page.unwrap_or(1)))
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
    let (q, kind, sort) = filters.normalized();
    if let Some(selected_tag) = filters.tag {
        let path = if selected_tag.is_empty() {
            "/".to_owned()
        } else {
            let Ok(cleaned) = clean_tag(&selected_tag) else { return missing(&gallery) };
            tag_url(&cleaned)
        };
        return Redirect::to(&filter_url(&path, &q, kind, sort, 1)).into_response();
    }

    let store = gallery.store.clone();
    let items = match tokio::task::spawn_blocking(move || store.public()).await {
        Ok(Ok(items)) => items,
        _ => return (StatusCode::SERVICE_UNAVAILABLE, "The gallery is temporarily unavailable.").into_response(),
    };
    let mut tag_counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for item in &items {
        for name in &item.tags {
            tag_counts.entry(name.to_lowercase()).or_insert_with(|| (name.clone(), 0)).1 += 1;
        }
    }
    let wanted_tag = tag.as_deref().map(str::to_lowercase);
    if wanted_tag.as_ref().is_some_and(|key| !tag_counts.contains_key(key)) {
        return missing(&gallery);
    }
    let display_tag = wanted_tag.as_ref().and_then(|key| tag_counts.get(key)).map(|(name, _)| name.as_str());
    let query = q.to_lowercase();
    let mut tags = tag_counts.values().map(|(name, count)| Tag {
        name: name.clone(),
        url: tag_url(name),
        count: *count,
    }).collect::<Vec<_>>();
    tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    let mut filtered = items.iter().filter(|item| {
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
    if sort == "oldest" {
        filtered.sort_by(|a, b| a.captured_at.cmp(&b.captured_at));
    }
    let page_count = filtered.len().div_ceil(PAGE_SIZE).max(1);
    let page = filters.page.unwrap_or(1).clamp(1, page_count);
    let cards: Vec<_> = filtered.iter().skip((page - 1) * PAGE_SIZE).take(PAGE_SIZE)
        .map(|item| Card::new(item, &gallery.public_origin)).collect();
    let opening = page == 1 && q.is_empty() && kind.is_empty() && sort.is_empty() && display_tag.is_none();
    let (lead, cards) = match cards.split_first() {
        Some((lead, rest)) if opening => (Some(lead), rest),
        _ => (None, cards.as_slice()),
    };
    let path = display_tag.map_or_else(|| "/".to_owned(), tag_url);
    render(&gallery, "gallery.html", context! {
        items => cards,
        lead => lead,
        count => filtered.len(),
        tags => tags,
        active_tag => display_tag,
        q => &q,
        kind => kind,
        sort => sort,
        watch_query => watch_query(&filter_url(&path, &q, kind, sort, page)),
        form_path => &path,
        clear_url => filter_url(&path, "", "", sort, 1),
        all_url => filter_url(&path, &q, "", sort, 1),
        clips_url => filter_url(&path, &q, "video", sort, 1),
        stills_url => filter_url(&path, &q, "image", sort, 1),
        prev => (page > 1).then(|| filter_url(&path, &q, kind, sort, page - 1)),
        next => (page < page_count).then(|| filter_url(&path, &q, kind, sort, page + 1)),
        page => page,
        pages => page_count,
    })
}

async fn watch(
    State(gallery): State<Gallery>,
    RequestPath(id): RequestPath<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let store = gallery.store.clone();
    let item = tokio::task::spawn_blocking(move || {
        let item = store.get(&id)?;
        let qualities = item.available_qualities();
        let current = item.manifest;
        let related = if current.tags.is_empty() {
            Vec::new()
        } else {
            let tags: Vec<_> = current.tags.iter().map(|tag| tag.to_lowercase()).collect();
            store.public()?.into_iter().filter(|other| {
                other.share_id != current.share_id
                    && other.tags.iter().any(|tag| tags.contains(&tag.to_lowercase()))
            }).take(3).collect()
        };
        Ok::<_, anyhow::Error>((current, qualities, related))
    }).await;
    let Ok(Ok((item, qualities, related))) = item else { return missing(&gallery) };
    let unlisted = item.visibility == Visibility::Unlisted;
    let origin = &gallery.public_origin;
    let card = Card::new(&item, origin);
    let back_url = query.as_deref().and_then(watch_return_url).unwrap_or_else(|| "/".into());
    let response = render(&gallery, "watch.html", context! {
        item => card,
        related => related.iter().map(|item| Card::new(item, origin)).collect::<Vec<_>>(),
        qualities => qualities,
        unlisted => unlisted,
        back_url => &back_url,
        watch_query => watch_query(&back_url),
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

async fn rendition(
    State(gallery): State<Gallery>,
    RequestPath((id, height)): RequestPath<(String, String)>,
    request: axum::extract::Request,
) -> Response {
    let Ok(height) = height.parse() else { return StatusCode::NOT_FOUND.into_response() };
    file_route(gallery, id, request, FileRoute::Rendition(height)).await
}

async fn download(
    State(gallery): State<Gallery>,
    RequestPath(id): RequestPath<String>,
    request: axum::extract::Request,
) -> Response {
    file_route(gallery, id, request, FileRoute::Download).await
}

enum FileRoute { Thumbnail, Media, Rendition(u16), Download }

async fn file_route(
    gallery: Gallery,
    id: String,
    request: axum::extract::Request,
    route: FileRoute,
) -> Response {
    let store = gallery.store.clone();
    let file = tokio::task::spawn_blocking(move || {
        let item = store.get(&id)?;
        let unlisted = item.manifest.visibility == Visibility::Unlisted;
        let (file, mime, filename) = match route {
            FileRoute::Thumbnail => (item.poster, "image/jpeg", None),
            FileRoute::Media => (item.media, item.manifest.format.content_type(), None),
            FileRoute::Rendition(height) => (item.open_rendition(height)?, "video/mp4", None),
            FileRoute::Download => {
                let extension = item.manifest.format.file_name().trim_start_matches("media.");
                let filename = format!("wisp-{}.{extension}", item.manifest.share_id);
                (item.media, item.manifest.format.content_type(), Some(filename))
            }
        };
        Ok::<_, anyhow::Error>((file, mime, filename, unlisted))
    }).await;
    let Ok(Ok((file, mime, filename, unlisted))) = file else {
        return StatusCode::NOT_FOUND.into_response();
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
    let (content_type, body): (&str, &[u8]) = match name.as_str() {
        "gallery.css" => ("text/css; charset=utf-8", include_bytes!("../../../web/gallery.css")),
        "design-tokens.css" => ("text/css; charset=utf-8", include_bytes!("../../../desktop/ui/design-tokens.css")),
        "workspace.css" => ("text/css; charset=utf-8", include_bytes!("../../../desktop/ui/workspace.css")),
        "select.css" => ("text/css; charset=utf-8", include_bytes!("../../../desktop/ui/select.css")),
        "video-player.css" => ("text/css; charset=utf-8", include_bytes!("../../../desktop/ui/video-player.css")),
        "select.js" => ("text/javascript; charset=utf-8", include_bytes!("../../../desktop/ui/select.js")),
        "video-player.js" => ("text/javascript; charset=utf-8", include_bytes!("../../../desktop/ui/video-player.js")),
        "geist-sans.woff2" => ("font/woff2", include_bytes!("../../../desktop/ui/geist-sans.woff2")),
        "geist-serif.woff2" => ("font/woff2", include_bytes!("../../../desktop/ui/geist-serif.woff2")),
        "GEIST-LICENSE.txt" => ("text/plain; charset=utf-8", include_bytes!("../../../desktop/ui/GEIST-LICENSE.txt")),
        "gallery.js" => ("text/javascript; charset=utf-8", include_bytes!("../../../web/gallery.js")),
        "gallery-player.js" => ("text/javascript; charset=utf-8", include_bytes!("../../../web/gallery-player.js")),
        "wisp-wordmark.svg" => ("image/svg+xml", include_bytes!("../../../desktop/ui/wisp-wordmark.svg")),
        "wisp-favicon.svg" => ("image/svg+xml", include_bytes!("../../../desktop/ui/wisp-favicon.svg")),
        "wisp-favicon.png" => ("image/png", include_bytes!("../../../desktop/ui/wisp-favicon.png")),
        "wisp-atmosphere.webp" => ("image/webp", include_bytes!("../../../desktop/ui/wisp-atmosphere.webp")),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

#[cfg(test)]
mod tests;
