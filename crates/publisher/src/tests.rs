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
use wisp_common::{Manifest, Visibility, MANIFEST};

use super::{catalog, sftp::Sftp, Action, Edit, Publisher, SshSettings};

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
