use std::{
    cell::RefCell,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result};
use tempfile::tempdir;
use url::Url;
use wisp_common::{Format, Manifest, Rendition, Visibility, MANIFEST, RENDITION_SCHEMA_VERSION};

use super::{catalog, sftp::Sftp, Action, Edit, Encoder, Publisher, SshSettings, TranscodeOptions, VideoCodec};

const PASSWORD: &str = "an isolated test owner passphrase";

#[test]
fn gallery_origin_accepts_lan_http_and_requires_https_for_public_hosts() -> Result<()> {
    let settings = SshSettings {
        host: "192.168.1.20".into(),
        port: 22,
        user: "wisp-publisher".into(),
        key_path: std::env::temp_dir().join("publisher-key").to_string_lossy().into_owned(),
        fingerprint: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
        public_url: String::new(),
    };
    for origin in [
        "http://192.168.1.20:8080",
        "http://10.2.3.4:8080",
        "http://172.16.0.5",
        "http://127.0.0.1",
        "http://localhost:8080",
        "http://[::1]",
        "https://clips.example.com",
    ] {
        let candidate = SshSettings { public_url: format!(" {origin}/ "), ..settings.clone() };
        assert_eq!(candidate.normalized()?.public_url, origin);
    }
    for origin in [
        "http://clips.example.com",
        "http://203.0.113.5",
        "http://172.32.0.5",
        "http://192.168.1.20/gallery",
        "http://192.168.1.20?filter=clips",
        "ftp://192.168.1.20",
    ] {
        let candidate = SshSettings { public_url: origin.into(), ..settings.clone() };
        assert!(candidate.normalized().is_err(), "accepted {origin}");
    }
    Ok(())
}

struct Endpoint {
    process: Arc<Mutex<Child>>,
    input: ChildStdin,
    output: ChildStdout,
}

impl Read for Endpoint {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { self.output.read(buf) }
}

impl Write for Endpoint {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> { self.input.write(buf) }
    fn flush(&mut self) -> io::Result<()> { self.input.flush() }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Ok(mut child) = self.process.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn server_path() -> Result<PathBuf> {
    if let Some(executable) = std::env::var_os("WISP_SFTP_SERVER") {
        return Ok(executable.into());
    }
    #[cfg(windows)]
    if let Some(system) = std::env::var_os("WINDIR") {
        let executable = PathBuf::from(system).join("System32/OpenSSH/sftp-server.exe");
        if executable.is_file() {
            return Ok(executable);
        }
    }
    ["/usr/lib/openssh/sftp-server", "/usr/lib/ssh/sftp-server", "/usr/libexec/openssh/sftp-server"]
        .into_iter().map(PathBuf::from).find(|path| path.is_file())
        .context("Set WISP_SFTP_SERVER to the absolute path of OpenSSH sftp-server")
}

fn endpoint(server: &Path, root: &Path, process: &RefCell<Option<Arc<Mutex<Child>>>>) -> Result<Sftp> {
    let mut child = Command::new(server).arg("-d").arg(root)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let handle = Arc::new(Mutex::new(child));
    *process.borrow_mut() = Some(handle.clone());
    Sftp::start(Box::new(Endpoint { process: handle, input, output }))
}

fn cut(process: &RefCell<Option<Arc<Mutex<Child>>>>) {
    let process = process.borrow();
    let mut child = process.as_ref().unwrap().lock().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
}

fn fixtures(folder: &Path) -> Result<(PathBuf, PathBuf)> {
    let video = folder.join("peak_test-run.mp4");
    let still = folder.join("peak_test-frame.png");
    let supplied = std::env::var_os("WISP_TEST_CLIP").map(PathBuf::from);
    if let Some(path) = supplied {
        fs::copy(path, &video)?;
    } else {
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30",
                   "-f", "lavfi", "-i", "sine=frequency=420", "-t", "2.5", "-c:v", "libx264",
                   "-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "+faststart"])
            .arg(&video).status()?;
        anyhow::ensure!(status.success(), "Generate the test clip");
    }
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-ss", "0.5", "-i"]).arg(&video)
        .args(["-frames:v", "1", "-threads", "1", "-update", "1"]).arg(&still).status()?;
    anyhow::ensure!(status.success(), "Generate the test screenshot");
    Ok((video, still))
}

#[test]
fn full_path_recovers_around_commit_and_offline_unpublish() -> Result<()> {
    let root = tempdir()?;
    let media = root.path().join("captures");
    let data = root.path().join("catalog");
    let host = root.path().join("remote");
    let live = host.join("published");
    fs::create_dir(&media)?;
    fs::create_dir_all(host.join("staging"))?;
    fs::create_dir(&live)?;
    let (video, still) = fixtures(&media)?;
    let server = server_path()?;
    let key = root.path().join("placeholder.key");
    fs::write(&key, "A test endpoint over stdio does not use a private SSH key")?;
    let publisher = Publisher::open(&data)?;
    publisher.create_owner(PASSWORD)?;
    let token = publisher.owner_token()?;
    publisher.add_folder(&token, media.clone())?;
    assert_eq!(publisher.scan()?.discovered, 2);
    assert_eq!(publisher.scan()?.discovered, 0);
    assert_eq!(fs::read_dir(&live)?.count(), 0);
    assert_eq!(fs::read_dir(host.join("staging"))?.count(), 0);
    let snapshot = publisher.snapshot()?;
    let folder = &snapshot.folders[0];
    let clip = snapshot.items.iter().find(|item| item.video).unwrap().id.clone();
    let image = snapshot.items.iter().find(|item| !item.video).unwrap().id.clone();
    assert_eq!(snapshot.items[0].game.as_deref(), Some("PEAK"));
    publisher.set_folder_game(&folder.id, "Co-op")?;
    assert_eq!(publisher.snapshot()?.items[0].game.as_deref(), Some("Co-op"));
    publisher.edit(&clip, Edit { title: "Approved title".into(), game: "Chosen game".into(), tags: vec!["Highlights".into()] })?;
    assert_eq!(publisher.snapshot()?.items.iter().find(|item| item.id == clip).unwrap().game.as_deref(), Some("Chosen game"));

    assert!(publisher.inspect(&clip)?.duration_seconds > 0.5);
    let data_range = publisher.preview(&token, &clip, false, Some("bytes=8-31"), false)?;
    assert_eq!(data_range.status, 206);
    assert_eq!(data_range.bytes, fs::read(&video)?[8..32]);
    let screenshot = publisher.preview(&token, &image, false, None, false)?;
    assert_eq!(screenshot.mime, "image/png");
    assert_eq!(screenshot.bytes, fs::read(&still)?);
    publisher.lock()?;
    assert!(publisher.snapshot().is_err());
    assert!(publisher.preview(&token, &clip, false, Some("bytes=0-1"), false).is_err());
    assert!(publisher.edit(&clip, Edit { title: "Blocked".into(), game: String::new(), tags: vec![] }).is_err());
    assert!(publisher.publish(&clip, Visibility::Public, |_| {}).is_err());
    publisher.unlock(PASSWORD)?;
    assert!(publisher.preview(&token, &clip, false, None, false).is_err());

    publisher.save_settings(SshSettings {
        host: "127.0.0.1".into(), port: 2210, user: "wisp-publisher".into(),
        key_path: key.to_string_lossy().into_owned(),
        fingerprint: format!("SHA256:{}", "A".repeat(43)), public_url: "http://127.0.0.1:8080".into(),
    })?;
    let process = RefCell::new(None);
    let connect = |_: &SshSettings| endpoint(&server, &host, &process);
    let mut stopped = false;
    let during_upload = publisher.run(&clip, Some(Visibility::Public), false, connect, |progress| {
        if progress.phase == "uploading" && !stopped {
            cut(&process);
            stopped = true;
        }
    });
    assert!(stopped && during_upload.is_err());
    assert_eq!(fs::read_dir(&live)?.count(), 0);
    assert!(publisher.confirmed_link(&clip).is_err());
    let prepared = catalog::get(&*publisher.db()?, &clip)?.publication;
    let share = prepared.share_id.unwrap();
    assert!(prepared.pending.is_some());

    let after_rename = publisher.run(&clip, None, true, connect, |progress| {
        if progress.phase == "confirming" { cut(&process); }
    });
    assert!(after_rename.is_err());
    assert!(live.join(&share).is_dir());
    assert_eq!(fs::read_dir(&live)?.count(), 1);
    assert!(publisher.confirmed_link(&clip).is_err());
    drop(publisher);

    let publisher = Publisher::open(&data)?;
    assert!(!publisher.status()?.unlocked);
    publisher.unlock(PASSWORD)?;
    publisher.run(&clip, None, true, connect, |_| {})?;
    let link = publisher.confirmed_link(&clip)?;
    assert!(link.ends_with(&share));
    assert_eq!(fs::read_dir(&live)?.count(), 1);
    assert_eq!(fs::read(live.join(&share).join("media.mp4"))?, fs::read(&video)?);
    assert_eq!(fs::read_dir(live.join(&share))?.count(), 3);

    publisher.run(&image, Some(Visibility::Public), false, connect, |_| {})?;
    assert!(publisher.confirmed_link(&image)?.contains("/watch/"));
    assert_eq!(fs::read_dir(&live)?.count(), 2);
    publisher.edit(&clip, Edit { title: "New approved title".into(), game: "Chosen game".into(), tags: vec![] })?;
    publisher.run(&clip, Some(Visibility::Unlisted), false, connect, |_| {})?;
    assert_eq!(publisher.confirmed_link(&clip)?, link);
    let manifest: Manifest = serde_json::from_slice(&fs::read(live.join(&share).join(MANIFEST))?)?;
    assert_eq!(manifest.title, "New approved title");
    assert_eq!(manifest.revision, 2);
    assert_eq!(manifest.visibility, Visibility::Unlisted);
    assert_eq!(fs::read(live.join(&share).join("media.mp4"))?, fs::read(&video)?);

    let offline = publisher.run(&clip, None, false, |_| anyhow::bail!("Test host is offline"), |_| {});
    assert!(offline.is_err());
    let state = catalog::get(&*publisher.db()?, &clip)?.publication;
    assert!(state.live.is_some());
    assert!(state.pending.is_some_and(|job| job.action == Action::Unpublish));
    assert!(live.join(&share).is_dir());
    assert!(publisher.confirmed_link(&clip).is_err());
    publisher.run(&clip, None, true, connect, |_| {})?;
    assert!(!live.join(&share).exists());
    assert_eq!(fs::read_dir(host.join("staging"))?.count(), 0);
    assert!(video.exists());
    publisher.trash(&clip, true)?;
    assert!(video.exists());
    publisher.trash(&clip, false)?;
    assert!(video.exists());
    Ok(())
}

#[test]
fn high10_sdr_keeps_original_video_for_preview_and_publish() -> Result<()> {
    let root = tempdir()?;
    let captures = root.path().join("captures");
    let host = root.path().join("remote");
    let published = host.join("published");
    fs::create_dir(&captures)?;
    fs::create_dir_all(host.join("staging"))?;
    fs::create_dir(&published)?;

    let clip_path = captures.join("peak_high10.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
            "testsrc2=size=160x90:rate=90", "-f", "lavfi", "-i", "sine=frequency=420", "-t",
            "0.6", "-c:v", "libx264", "-pix_fmt", "yuv420p10le", "-colorspace", "bt709",
            "-color_primaries", "bt709", "-color_trc", "bt709", "-c:a", "aac",
        ])
        .arg(&clip_path)
        .status()?;
    anyhow::ensure!(status.success(), "Generate the 10-bit H.264 fixture");
    let original = fs::read(&clip_path)?;
    let probe_file = |path: &Path| -> Result<serde_json::Value> {
        let output = Command::new("ffprobe")
            .args([
                "-v", "error", "-show_entries", "stream=codec_name,pix_fmt,avg_frame_rate,nb_frames",
                "-of", "json",
            ])
            .arg(path)
            .output()?;
        anyhow::ensure!(output.status.success(), "Probe clip at {}", path.display());
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let source = probe_file(&clip_path)?;
    let source_video = &source["streams"][0];
    assert_eq!(source_video["pix_fmt"], "yuv420p10le");
    assert_eq!(source_video["avg_frame_rate"], "90/1");
    let source_frames = source_video["nb_frames"].as_str().context("Read source frame count")?;

    let publisher = Publisher::open(&root.path().join("catalog"))?;
    publisher.create_owner(PASSWORD)?;
    let token = publisher.owner_token()?;
    publisher.add_folder(&token, captures)?;
    assert_eq!(publisher.scan()?.discovered, 1);
    let clip = publisher.snapshot()?.items[0].id.clone();
    assert!(publisher.inspect(&clip)?.duration_seconds > 0.5);

    let thumbnail = publisher.preview(&token, &clip, true, None, false)?;
    assert_eq!((thumbnail.status, thumbnail.mime), (200, "image/jpeg"));
    assert!(thumbnail.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    let preview = publisher.preview(&token, &clip, false, None, false)?;
    assert_eq!((preview.status, preview.mime), (200, "video/mp4"));
    assert_eq!(preview.bytes, original);
    let range = publisher.preview(&token, &clip, false, Some("bytes=8-31"), false)?;
    assert_eq!(range.status, 206);
    assert_eq!(range.bytes, preview.bytes[8..32]);

    let placeholder = root.path().join("placeholder.key");
    fs::write(&placeholder, "A test endpoint over stdio does not use a private SSH key")?;
    publisher.save_settings(SshSettings {
        host: "127.0.0.1".into(),
        port: 2210,
        user: "wisp-publisher".into(),
        key_path: placeholder.to_string_lossy().into_owned(),
        fingerprint: format!("SHA256:{}", "A".repeat(43)),
        public_url: "http://127.0.0.1:8080".into(),
    })?;
    let server = server_path()?;
    let process = RefCell::new(None);
    let connect = |_: &SshSettings| endpoint(&server, &host, &process);
    publisher.run(&clip, Some(Visibility::Unlisted), false, connect, |_| {})?;

    let link = publisher.confirmed_link(&clip)?;
    let (_, share) = link.rsplit_once('/').context("Read the confirmed share ID")?;
    let hosted = published.join(share).join("media.mp4");
    assert_eq!(fs::read(&hosted)?, preview.bytes);
    let probe = probe_file(&hosted)?;
    assert_eq!(probe["streams"][0]["codec_name"], "h264");
    assert_eq!(probe["streams"][0]["pix_fmt"], "yuv420p10le");
    assert_eq!(probe["streams"][0]["avg_frame_rate"], source_video["avg_frame_rate"]);
    assert_eq!(probe["streams"][0]["nb_frames"], source_frames);
    assert_eq!(probe["streams"][1]["codec_name"], "aac");

    publisher.run(&clip, None, false, connect, |_| {})?;
    assert_eq!(fs::read_dir(&published)?.count(), 0);
    assert_eq!(fs::read(&clip_path)?, original);
    Ok(())
}

fn short_sdr_clip(path: &Path, size: &str) -> Result<()> {
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
            &format!("testsrc2=size={size}:rate=15"), "-f", "lavfi", "-i", "sine=frequency=420",
            "-t", "0.6", "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
            "-c:a", "aac",
        ])
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "Generate an SDR MP4 fixture");
    Ok(())
}

fn encoded_streams(path: &Path) -> Result<serde_json::Value> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_name,pix_fmt,height", "-of", "json"])
        .arg(path)
        .output()?;
    anyhow::ensure!(output.status.success(), "Probe the encoded file at {}", path.display());
    Ok(serde_json::from_slice::<serde_json::Value>(&output.stdout)?["streams"].take())
}

#[test]
fn manual_transcode_creates_inspectable_webm_and_preserves_existing_files() -> Result<()> {
    let root = tempdir()?;
    let source = root.path().join("peak_source.mp4");
    short_sdr_clip(&source, "160x90")?;
    let original = fs::read(&source)?;
    let publisher = Publisher::open(&root.path().join("catalog"))?;
    publisher.create_owner(PASSWORD)?;
    let token = publisher.owner_token()?;
    assert_eq!(publisher.add_files(&token, vec![source.clone()])?.discovered, 1);
    let clip = publisher.snapshot()?.items[0].id.clone();
    let options = TranscodeOptions {
        codec: VideoCodec::Vp9,
        encoder: Encoder::Cpu,
        hdr_to_sdr: false,
        target_height: None,
        eight_bit: false,
    };

    let existing = root.path().join("protected.webm");
    let marker = b"the owner saved this file while encoding";
    let mut created = false;
    let result = publisher.transcode_to(&clip, &existing, &options, |_| {
        if !created {
            fs::write(&existing, marker).expect("Write concurrent destination");
            created = true;
        }
    });
    assert!(created && result.is_err());
    assert_eq!(fs::read(&existing)?, marker);

    let exported = root.path().join("encoded.webm");
    publisher.transcode_to(&clip, &exported, &options, |_| {})?;
    let streams = encoded_streams(&exported)?;
    assert_eq!(streams[0]["codec_name"], "vp9");
    assert_eq!(streams[1]["codec_name"], "opus");
    assert_eq!(publisher.add_files(&token, vec![exported])?.discovered, 1);
    let snapshot = publisher.snapshot()?;
    let copy = snapshot.items.iter().find(|item| item.filename == "encoded.webm")
        .context("Find the encoded copy in the catalog")?;
    let details = publisher.inspect(&copy.id)?;
    assert!(details.video && !details.hdr && details.duration_seconds > 0.5);
    assert_eq!(publisher.preview(&token, &copy.id, false, None, true)?.mime, "video/webm");
    assert_eq!(fs::read(&source)?, original);
    Ok(())
}

#[test]
fn rendition_publication_retries_an_interrupted_upload_and_cleans_up_all_versions() -> Result<()> {
    let root = tempdir()?;
    let source = root.path().join("peak_source.mp4");
    short_sdr_clip(&source, "1280x720")?;
    let original = fs::read(&source)?;
    let data = root.path().join("catalog");
    let host = root.path().join("remote");
    let staging = host.join("staging");
    let published = host.join("published");
    fs::create_dir_all(&staging)?;
    fs::create_dir(&published)?;

    let publisher = Publisher::open(&data)?;
    publisher.create_owner(PASSWORD)?;
    let token = publisher.owner_token()?;
    assert_eq!(publisher.add_files(&token, vec![source.clone()])?.discovered, 1);
    let clip = publisher.snapshot()?.items[0].id.clone();
    let placeholder = root.path().join("placeholder.key");
    fs::write(&placeholder, "A test endpoint over stdio does not use a private SSH key")?;
    publisher.save_settings(SshSettings {
        host: "127.0.0.1".into(),
        port: 2210,
        user: "wisp-publisher".into(),
        key_path: placeholder.to_string_lossy().into_owned(),
        fingerprint: format!("SHA256:{}", "A".repeat(43)),
        public_url: "http://127.0.0.1:8080".into(),
    })?;
    let server = server_path()?;
    let process = RefCell::new(None);
    let connect = |_: &SshSettings| endpoint(&server, &host, &process);
    let renditions = [Rendition { height: 480 }, Rendition { height: 360 }];
    let mut interrupted = false;
    let attempt = publisher.run_with_renditions(
        &clip, Some(Visibility::Unlisted), false, Some(Encoder::Cpu), connect, |progress| {
            if progress.phase == "uploading" && progress.bytes > original.len() as u64 && !interrupted {
                cut(&process);
                interrupted = true;
            }
        },
    );
    assert!(interrupted && attempt.is_err());
    assert_eq!(fs::read_dir(&published)?.count(), 0);
    let job = catalog::get(&*publisher.db()?, &clip)?.publication.pending.context("The upload is pending")?;
    assert_eq!(job.rendition_encoder, Some(Encoder::Cpu));
    assert_eq!(job.desired.renditions, renditions);
    assert!(staging.join(&job.id).join(renditions[0].file_name()).is_file());
    drop(publisher);

    let publisher = Publisher::open(&data)?;
    publisher.unlock(PASSWORD)?;
    publisher.run(&clip, None, true, connect, |_| {})?;
    assert!(publisher.confirmed_link(&clip)?.ends_with(&job.desired.share_id));
    let bundle = published.join(&job.desired.share_id);
    let manifest: Manifest = serde_json::from_slice(&fs::read(bundle.join(MANIFEST))?)?;
    assert_eq!(manifest.schema_version, RENDITION_SCHEMA_VERSION);
    assert_eq!(manifest.format, Format::Mp4);
    assert_eq!(manifest.renditions, renditions);
    assert_eq!(fs::read(bundle.join(manifest.format.file_name()))?, original);
    for rendition in renditions {
        let streams = encoded_streams(&bundle.join(rendition.file_name()))?;
        assert_eq!(streams[0]["codec_name"], "h264");
        assert_eq!(streams[0]["pix_fmt"], "yuv420p");
        assert_eq!(streams[0]["height"], rendition.height);
        assert_eq!(streams[1]["codec_name"], "aac");
    }

    publisher.run(&clip, None, false, connect, |_| {})?;
    assert_eq!(fs::read_dir(&published)?.count(), 0);
    assert_eq!(fs::read_dir(&staging)?.count(), 0);
    assert_eq!(fs::read(&source)?, original);
    Ok(())
}

#[test]
fn steam_icons_fill_gaps_without_overriding_the_owner() -> Result<()> {
    let root = tempdir()?;
    let data = root.path().join("catalog");
    let publisher = Publisher::open(&data)?;
    publisher.create_owner(PASSWORD)?;
    let token = publisher.owner_token()?;
    for (folder, game) in [("one", "Portal 2"), ("two", "Our Own Game"), ("three", "Tom Clancy's Rainbow Six Siege")] {
        let path = root.path().join(folder);
        fs::create_dir(&path)?;
        image_fixture(&path.join("frame.png"), "64x36")?;
        publisher.add_folder(&token, path)?;
        let added = publisher.snapshot()?.folders.into_iter().find(|entry| entry.path.ends_with(folder)).context("Folder")?;
        publisher.set_folder_game(&added.id, game)?;
    }
    let loose = root.path().join("peak_summit.png");
    image_fixture(&loose, "64x36")?;
    publisher.add_files(&token, vec![loose])?;
    publisher.scan()?;
    let steam_icon = root.path().join("steam.jpg");
    let own_icon = root.path().join("own.png");
    image_fixture(&steam_icon, "32x32")?;
    image_fixture(&own_icon, "80x80")?;
    let jpeg = fs::read(&steam_icon)?;

    let requests = RefCell::new(Vec::new());
    let fetch = |url: &Url| -> Result<Vec<u8>> {
        requests.borrow_mut().push(url.to_string());
        if url.host_str() != Some("steamcommunity.com") {
            return Ok(jpeg.clone());
        }
        Ok(match url.path() {
            "/actions/SearchApps/Portal%202" => r#"[
                {"appid":"1","name":"Portal 2 - The Final Hours","icon":"https://shared.fastly.steamstatic.com/wrong.jpg"},
                {"appid":"620","name":"Portal 2","icon":"https://shared.fastly.steamstatic.com/portal.jpg"}]"#,
            "/actions/SearchApps/PEAK" => r#"[
                {"appid":"2","name":"PEAK","icon":"http://shared.fastly.steamstatic.com/plain.jpg"},
                {"appid":"3","name":"Peak","icon":"https://steamstatic.com.example.net/icon.jpg"}]"#,
            path if path.contains("Rainbow") => r#"[{"appid":"359550","name":"Tom Clancy's Rainbow Six® Siege","icon":"https://media.steampowered.com/siege.jpg"}]"#,
            _ => "[]",
        }.as_bytes().to_vec())
    };

    let search = publisher.find_game_icons_with(&fetch)?;
    assert_eq!((search.found, search.problem), (2, None));
    let games = || -> Result<Vec<String>> { Ok(publisher.snapshot()?.game_icons.into_iter().map(|icon| icon.game).collect()) };
    assert_eq!(games()?, ["portal 2", "tom clancy's rainbow six siege"]);
    let sent = requests.borrow().clone();
    assert!(sent.contains(&"https://shared.fastly.steamstatic.com/portal.jpg".to_owned()));
    assert!(!sent.iter().any(|url| url.contains("wrong") || url.contains("plain") || url.contains("example.net")));
    let icons = data.join("game-icons");
    assert_eq!(fs::read_dir(&icons)?.count(), 2, "downloads must not stay behind");
    assert_eq!(png_size(&icons.join(format!("{}.png", publisher.snapshot()?.game_icons[0].id)))?, (128, 128));

    // Every game was looked up once. A removed icon stays removed until the owner asks again.
    publisher.remove_game_icon("Portal 2")?;
    requests.borrow_mut().clear();
    assert_eq!(publisher.find_game_icons_with(&fetch)?.found, 0);
    assert!(requests.borrow().is_empty());
    assert!(publisher.look_up_icon(&token, "Portal 2", true, &fetch)?);
    assert!(!publisher.look_up_icon(&token, "Our Own Game", true, &fetch)?);
    assert_eq!(games()?.len(), 2);

    // An unreachable Steam leaves the game for later.
    let later = root.path().join("hades_run.png");
    image_fixture(&later, "64x36")?;
    publisher.add_files(&token, vec![later.clone()])?;
    let items = publisher.snapshot()?;
    let capture = items.items.iter().find(|item| item.filename == "hades_run.png").context("Capture")?;
    publisher.edit(&capture.id, Edit { title: "Run".into(), tags: Vec::new(), game: "Hades".into() })?;
    let offline = |_: &Url| -> Result<Vec<u8>> { anyhow::bail!("offline") };
    let search = publisher.find_game_icons_with(&offline)?;
    assert_eq!(search.found, 0);
    assert!(search.problem.is_some_and(|problem| problem.contains("offline")));

    // An image the owner picks while Wisp is looking wins.
    let racing = |url: &Url| -> Result<Vec<u8>> {
        if url.host_str() == Some("steamcommunity.com") {
            return Ok(br#"[{"appid":"1145360","name":"Hades","icon":"https://shared.fastly.steamstatic.com/hades.jpg"}]"#.to_vec());
        }
        publisher.set_game_icon(&token, "Hades", &own_icon)?;
        Ok(jpeg.clone())
    };
    assert_eq!(publisher.find_game_icons_with(&racing)?.found, 0);
    assert_eq!(games()?.len(), 3);
    assert_eq!(fs::read_dir(&icons)?.count(), 3);

    publisher.lock()?;
    assert!(publisher.find_game_icons_with(&fetch).is_err());
    Ok(())
}

fn image_fixture(path: &Path, size: &str) -> Result<()> {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", &format!("testsrc2=size={size}"),
               "-frames:v", "1", "-update", "1"])
        .arg(path).status()?;
    anyhow::ensure!(status.success(), "Generate an icon source image");
    Ok(())
}

fn png_size(path: &Path) -> Result<(u32, u32)> {
    let bytes = fs::read(path)?;
    anyhow::ensure!(bytes.len() > 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR", "Expected a PNG file");
    Ok((u32::from_be_bytes(bytes[16..20].try_into()?), u32::from_be_bytes(bytes[20..24].try_into()?)))
}

#[test]
fn game_icons_are_square_owner_only_and_replace_their_previous_file() -> Result<()> {
    let root = tempdir()?;
    let data = root.path().join("catalog");
    let publisher = Publisher::open(&data)?;
    publisher.create_owner(PASSWORD)?;
    let token = publisher.owner_token()?;
    let wide = root.path().join("wide.png");
    let tall = root.path().join("tall.jpg");
    image_fixture(&wide, "300x120")?;
    image_fixture(&tall, "90x200")?;

    publisher.set_game_icon(&token, " PEAK ", &wide)?;
    let first = publisher.snapshot()?.game_icons;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].game, "peak");
    let icons = data.join("game-icons");
    let first_file = icons.join(format!("{}.png", first[0].id));
    assert_eq!(png_size(&first_file)?, (128, 128));
    let served = publisher.icon_preview(&token, &first[0].id, None, false)?;
    assert_eq!(served.mime, "image/png");
    assert_eq!(served.bytes, fs::read(&first_file)?);

    publisher.set_game_icon(&token, "Peak", &tall)?;
    let second = publisher.snapshot()?.game_icons;
    assert_eq!(second.len(), 1);
    assert_ne!(second[0].id, first[0].id);
    assert!(!first_file.exists());
    assert!(publisher.icon_preview(&token, &first[0].id, None, false).is_err());
    assert_eq!(png_size(&icons.join(format!("{}.png", second[0].id)))?, (128, 128));

    let broken = root.path().join("broken.png");
    fs::write(&broken, "not an image")?;
    assert!(publisher.set_game_icon(&token, "Peak", &broken).is_err());
    assert!(publisher.set_game_icon(&token, "bad/name", &wide).is_err());
    assert_eq!(publisher.snapshot()?.game_icons[0].id, second[0].id);
    assert_eq!(fs::read_dir(&icons)?.count(), 1, "failed imports must not leave files behind");

    publisher.lock()?;
    assert!(publisher.icon_preview(&token, &second[0].id, None, false).is_err());
    assert!(publisher.set_game_icon(&token, "Peak", &wide).is_err());
    assert!(publisher.remove_game_icon("Peak").is_err());
    publisher.unlock(PASSWORD)?;
    publisher.remove_game_icon("PEAK")?;
    assert!(publisher.snapshot()?.game_icons.is_empty());
    assert_eq!(fs::read_dir(&icons)?.count(), 0);
    Ok(())
}

#[test]
fn publisher_key_is_created_once_and_its_public_half_stays_readable() -> Result<()> {
    let root = tempdir()?;
    let publisher = Publisher::open(&root.path().join("catalog"))?;
    assert!(publisher.create_publisher_key().is_err());
    publisher.create_owner(PASSWORD)?;
    let key = publisher.create_publisher_key()?;
    let private = Path::new(&key.path);
    assert!(private.is_absolute() && private.is_file());
    assert!(key.public_key.starts_with("ssh-ed25519 "));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(private)?.permissions().mode() & 0o077, 0);
    }
    let again = publisher.create_publisher_key()?;
    assert_eq!((again.path.as_str(), again.public_key.as_str()), (key.path.as_str(), key.public_key.as_str()));
    assert_eq!(publisher.publisher_public_key(private)?, key.public_key);

    let fields = |line: &str| line.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    fs::remove_file(format!("{}.pub", key.path))?;
    assert_eq!(fields(&publisher.publisher_public_key(private)?), fields(&key.public_key));
    let unrelated = root.path().join("notes.txt");
    fs::write(&unrelated, "not a key")?;
    assert!(publisher.publisher_public_key(&unrelated).is_err());
    Ok(())
}

#[test]
fn gallery_check_distinguishes_a_wisp_gallery_from_other_answers() -> Result<()> {
    use super::setup::{check_gallery, GalleryCheck};

    fn serve_once(reply: &'static [u8]) -> Result<(String, std::thread::JoinHandle<Result<String>>)> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let origin = format!("http://{}", listener.local_addr()?);
        let server = std::thread::spawn(move || -> Result<String> {
            let (mut stream, _) = listener.accept()?;
            let mut request = Vec::new();
            let mut buffer = [0; 512];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer)?;
                anyhow::ensure!(read > 0, "The request ended early");
                request.extend_from_slice(&buffer[..read]);
            }
            stream.write_all(reply)?;
            Ok(String::from_utf8(request)?)
        });
        Ok((origin, server))
    }

    let (origin, server) = serve_once(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")?;
    assert_eq!(check_gallery(&origin), GalleryCheck::Ok);
    let request = server.join().unwrap()?;
    assert!(request.starts_with("GET /healthz HTTP/1.1\r\n"), "{request}");
    assert!(request.contains(&format!("\r\nHost: {}\r\n", origin.trim_start_matches("http://"))), "{request}");

    let (origin, server) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi")?;
    assert_eq!(check_gallery(&origin), GalleryCheck::Unexpected);
    server.join().unwrap()?;

    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    assert_eq!(check_gallery(&format!("http://{closed}")), GalleryCheck::Unreachable);
    Ok(())
}
