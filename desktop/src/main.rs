#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod local_video;

use std::{path::{Path, PathBuf}, sync::Arc};

use anyhow::{ensure, Context, Result};
use serde::Serialize;
use tauri::{
    http::{header, Method, Response},
    Emitter, Manager, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use wisp_common::{valid_id, Visibility};
use wisp_publisher::{
    ConnectionCheck, Details, Edit, Encoder, IconSearch, OwnerStatus, Progress, Publisher, PublisherKey, ScanResult, Snapshot,
    SshSettings, TranscodeOptions,
};

type Ipc<T> = std::result::Result<T, String>;

fn publisher(window: &WebviewWindow) -> Result<Arc<Publisher>> {
    ensure!(window.label() == "main", "Publisher window required");
    Ok(window.state::<Arc<Publisher>>().inner().clone())
}

async fn background<T: Send + 'static>(
    window: WebviewWindow,
    work: impl FnOnce(Arc<Publisher>) -> Result<T> + Send + 'static,
) -> Ipc<T> {
    let publisher = publisher(&window).map_err(message)?;
    tauri::async_runtime::spawn_blocking(move || work(publisher).map_err(message))
        .await.map_err(|error| format!("The publisher task ended early: {error}"))?
}

fn message(error: anyhow::Error) -> String { format!("{error:#}") }

#[tauri::command]
async fn owner_status(window: WebviewWindow) -> Ipc<OwnerStatus> {
    background(window, |app| app.status()).await
}

#[tauri::command]
async fn create_owner(window: WebviewWindow, password: String) -> Ipc<()> {
    background(window, move |app| app.create_owner(&password)).await
}

#[tauri::command]
async fn unlock(window: WebviewWindow, password: String) -> Ipc<()> {
    background(window, move |app| app.unlock(&password)).await
}

#[tauri::command]
async fn lock(window: WebviewWindow) -> Ipc<()> {
    background(window, |app| app.lock()).await
}

#[tauri::command]
async fn snapshot(window: WebviewWindow) -> Ipc<Snapshot> {
    background(window, |app| app.snapshot()).await
}

#[tauri::command]
async fn scan(window: WebviewWindow) -> Ipc<ScanResult> {
    background(window, |app| app.scan()).await
}

#[tauri::command]
async fn pick_folder(window: WebviewWindow) -> Ipc<bool> {
    background(window.clone(), move |app| {
        let token = app.owner_token()?;
        let Some(folder) = window.dialog().file().set_parent(&window)
            .set_title("Choose a capture folder").blocking_pick_folder() else { return Ok(false) };
        app.add_folder(&token, folder.into_path().context("Choose a local folder")?)?;
        Ok(true)
    }).await
}

#[tauri::command]
async fn pick_files(window: WebviewWindow) -> Ipc<Option<ScanResult>> {
    background(window.clone(), move |app| {
        let token = app.owner_token()?;
        let Some(files) = window.dialog().file().set_parent(&window)
            .set_title("Choose captures")
            .add_filter("Captures", wisp_common::EXTENSIONS)
            .add_filter("All files", &["*"])
            .blocking_pick_files() else { return Ok(None) };
        let files = files.into_iter().map(|entry| entry.into_path()).collect::<std::result::Result<Vec<PathBuf>, _>>()?;
        Ok(Some(app.add_files(&token, files)?))
    }).await
}

#[tauri::command]
async fn pick_ssh_key(window: WebviewWindow) -> Ipc<Option<String>> {
    background(window.clone(), move |app| {
        let token = app.owner_token()?;
        let Some(file) = window.dialog().file().set_parent(&window)
            .set_title("Choose the dedicated SSH private key").blocking_pick_file() else { return Ok(None) };
        ensure!(app.owner_token()? == token, "Unlock Wisp again");
        let path = file.into_path().context("Choose a local SSH key file")?;
        Ok(Some(path.into_os_string().into_string().map_err(|_| anyhow::anyhow!("Choose a Unicode key path"))?))
    }).await
}

#[tauri::command]
async fn publisher_public_key(window: WebviewWindow, path: String) -> Ipc<String> {
    background(window, move |app| app.publisher_public_key(Path::new(&path))).await
}

#[tauri::command]
async fn create_publisher_key(window: WebviewWindow) -> Ipc<PublisherKey> {
    background(window, |app| app.create_publisher_key()).await
}

#[tauri::command]
async fn probe_fingerprint(window: WebviewWindow, host: String, port: u16) -> Ipc<String> {
    background(window, move |app| app.probe_fingerprint(&host, port)).await
}

#[tauri::command]
async fn test_connection(window: WebviewWindow, settings: SshSettings) -> Ipc<ConnectionCheck> {
    background(window, move |app| app.test_connection(settings)).await
}

#[tauri::command]
async fn pick_game_icon(window: WebviewWindow, game: String) -> Ipc<bool> {
    background(window.clone(), move |app| {
        let token = app.owner_token()?;
        let Some(file) = window.dialog().file().set_parent(&window)
            .set_title("Choose an icon for ".to_owned() + game.trim())
            .add_filter("Images", &["png", "jpg", "jpeg", "webp", "ico", "bmp", "gif"])
            .blocking_pick_file() else { return Ok(false) };
        app.set_game_icon(&token, &game, &file.into_path().context("Choose a local image")?)?;
        Ok(true)
    }).await
}

#[tauri::command]
async fn remove_game_icon(window: WebviewWindow, game: String) -> Ipc<()> {
    background(window, move |app| app.remove_game_icon(&game)).await
}

#[tauri::command]
async fn find_game_icons(window: WebviewWindow) -> Ipc<IconSearch> {
    background(window, |app| app.find_game_icons()).await
}

#[tauri::command]
async fn find_game_icon(window: WebviewWindow, game: String) -> Ipc<bool> {
    background(window, move |app| app.find_game_icon(&game)).await
}

#[tauri::command]
async fn folder_rule(window: WebviewWindow, id: String, game: String) -> Ipc<()> {
    background(window, move |app| app.set_folder_game(&id, &game)).await
}

#[tauri::command]
async fn remove_folder(window: WebviewWindow, id: String) -> Ipc<()> {
    background(window, move |app| app.remove_folder(&id)).await
}

#[tauri::command]
async fn save_settings(window: WebviewWindow, settings: SshSettings) -> Ipc<()> {
    background(window, move |app| app.save_settings(settings)).await
}

#[tauri::command]
async fn edit(window: WebviewWindow, id: String, edit: Edit) -> Ipc<()> {
    background(window, move |app| app.edit(&id, edit)).await
}

#[tauri::command]
async fn trash(window: WebviewWindow, id: String, trashed: bool) -> Ipc<()> {
    background(window, move |app| app.trash(&id, trashed)).await
}

#[tauri::command]
async fn inspect(window: WebviewWindow, id: String) -> Ipc<PreviewDetails> {
    let origin = window.state::<local_video::Origin>().0.clone();
    background(window, move |app| {
        let details = app.inspect(&id)?;
        let video_url = if details.video {
            let origin = origin.map_err(anyhow::Error::msg)?;
            let token = app.owner_token()?;
            Some(format!("{origin}/{token}/{id}/clip"))
        } else {
            None
        };
        Ok(PreviewDetails { details, video_url })
    }).await
}

#[derive(Serialize)]
struct PreviewDetails {
    #[serde(flatten)]
    details: Details,
    video_url: Option<String>,
}

#[derive(Clone, Serialize)]
struct Transfer<'a> {
    id: &'a str,
    progress: Progress,
}

fn reporter(window: &WebviewWindow, id: &str) -> impl FnMut(Progress) + Send + 'static {
    let window = window.clone();
    let id = id.to_owned();
    move |progress| { let _ = window.emit_to("main", "transfer", Transfer { id: &id, progress }); }
}

#[tauri::command]
async fn publish(window: WebviewWindow, id: String, visibility: Visibility, rendition_encoder: Option<Encoder>) -> Ipc<()> {
    let report = reporter(&window, &id);
    background(window, move |app| app.publish_with_renditions(&id, visibility, rendition_encoder, report)).await
}

#[tauri::command]
async fn transcode_capture(window: WebviewWindow, id: String, options: TranscodeOptions) -> Ipc<Option<String>> {
    let mut report = reporter(&window, &id);
    background(window.clone(), move |app| {
        let owner = app.owner_token()?;
        let extension = options.codec.extension();
        let Some(destination) = window.dialog().file().set_parent(&window)
            .set_title("Save encoded copy")
            .set_file_name(format!("wisp-copy.{extension}"))
            .add_filter("Video", &[extension])
            .blocking_save_file() else { return Ok(None) };
        ensure!(app.owner_token()? == owner, "Unlock Wisp again");
        let destination = destination.into_path().context("Choose a local destination")?;
        let encoder = app.transcode_to(&id, &destination, &options, |fraction| {
            report(Progress { phase: "transcoding", bytes: (fraction * 10_000.0) as u64, total: 10_000 });
        })?;
        Ok(Some(encoder))
    }).await
}

#[tauri::command]
async fn unpublish(window: WebviewWindow, id: String) -> Ipc<()> {
    let report = reporter(&window, &id);
    background(window, move |app| app.unpublish(&id, report)).await
}

#[tauri::command]
async fn retry(window: WebviewWindow, id: String) -> Ipc<()> {
    let report = reporter(&window, &id);
    background(window, move |app| app.retry(&id, report)).await
}

#[tauri::command]
async fn retry_cleanup(window: WebviewWindow, id: String) -> Ipc<()> {
    background(window, move |app| app.retry_cleanup(&id)).await
}

#[tauri::command]
async fn copy_link(window: WebviewWindow, id: String) -> Ipc<()> {
    background(window.clone(), move |app| {
        let link = app.confirmed_link(&id)?;
        window.clipboard().write_text(link).context("Copy the confirmed link")
    }).await
}

fn preview(
    app: &Publisher,
    request: tauri::http::Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let error = |status| response(status).body(Vec::new()).expect("valid preview error response");
    let mut parts = request.uri().path().trim_start_matches('/').split('-');
    let (Some(token), Some(id), Some(kind), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return error(404);
    };
    if !valid_id(token) || !valid_id(id) || !matches!(kind, "poster" | "media" | "icon") { return error(404); }
    let head = request.method() == Method::HEAD;
    if !head && request.method() != Method::GET { return error(405); }
    if !app.owner_token().is_ok_and(|current| current == token) { return error(403); }
    let range = request.headers().get(header::RANGE).map(|header| header.to_str().unwrap_or(""));
    let result = if kind == "icon" {
        app.icon_preview(token, id, range, head)
    } else {
        app.preview(token, id, kind == "poster", range, head)
    };
    let Ok(result) = result else { return error(404) };
    let mut builder = response(result.status)
        .header(header::CONTENT_TYPE, result.mime)
        .header(header::CONTENT_LENGTH, result.length)
        .header(header::ACCEPT_RANGES, "bytes");
    if let Some(content_range) = result.content_range {
        builder = builder.header(header::CONTENT_RANGE, content_range);
    }
    builder.body(result.bytes).expect("valid preview response")
}

fn response(status: u16) -> tauri::http::response::Builder {
    Response::builder().status(status)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let catalog = Arc::new(Publisher::open(&app.path().app_local_data_dir()?)?);
            app.manage(local_video::start(Arc::clone(&catalog)));
            app.manage(catalog);
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .on_navigation(|url| {
                    matches!((url.scheme(), url.host_str()),
                        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost")))
                })
                .build()?;
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("wispmedia", |context, request, responder| {
            if context.webview_label() != "main" {
                responder.respond(response(403).body(Vec::<u8>::new()).expect("valid preview response"));
                return;
            }
            let publisher = context.app_handle().state::<Arc<Publisher>>().inner().clone();
            tauri::async_runtime::spawn_blocking(move || responder.respond(preview(&publisher, request)));
        })
        .invoke_handler(tauri::generate_handler![
            owner_status, create_owner, unlock, lock, snapshot, scan, pick_folder, pick_files,
            pick_ssh_key, publisher_public_key, create_publisher_key, probe_fingerprint, test_connection,
            pick_game_icon, remove_game_icon, find_game_icons, find_game_icon, folder_rule, remove_folder, save_settings, edit, trash,
            inspect, publish, transcode_capture, unpublish, retry, retry_cleanup, copy_link
        ])
        .run(tauri::generate_context!())
        .expect("start Wisp Publisher");
}
