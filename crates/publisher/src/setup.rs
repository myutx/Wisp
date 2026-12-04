//! Helpers for first-run setup: game icons, the publisher's SSH key and gallery checks.

use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{media::quiet_command, new_id};

const MAX_ICON_SOURCE: u64 = 32 * 1024 * 1024;
const ICON_SIZE: u32 = 128;
const KEY_NAME: &str = "wisp-publisher";
const GALLERY_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Serialize)]
pub struct PublisherKey {
    pub path: String,
    pub public_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GalleryCheck {
    /// The address answered like a Wisp gallery.
    Ok,
    /// An HTTPS address accepted a connection; Wisp does not verify TLS here.
    Reachable,
    /// Something answered, but not like a Wisp gallery.
    Unexpected,
    /// Nothing answered at the address.
    Unreachable,
}

#[derive(Serialize)]
pub struct ConnectionCheck {
    pub gallery: GalleryCheck,
}

#[derive(Deserialize)]
struct Streams {
    streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: String,
    width: Option<u32>,
    height: Option<u32>,
}

/// Converts any common image into a 128px square PNG in `directory` and returns the temporary file.
pub fn convert_icon(source: &Path, directory: &Path) -> Result<PathBuf> {
    let info = fs::metadata(source).context("Open the selected image")?;
    ensure!(info.is_file() && info.len() > 0, "Choose an image file");
    ensure!(info.len() <= MAX_ICON_SOURCE, "Choose an image smaller than 32 MB");
    fs::create_dir_all(directory).context("Create the game icon folder")?;
    let unreadable = "Wisp could not read that image. Choose a PNG, JPEG, WebP, ICO, BMP or GIF file";

    // Icon files can hold several sizes; use the largest one.
    let probe = quiet_command("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=index,codec_type,width,height", "-of", "json", "-i"])
        .arg(source).output().context("Install FFmpeg and make ffprobe available on PATH")?;
    ensure!(probe.status.success(), "{unreadable}");
    let streams: Streams = serde_json::from_slice(&probe.stdout).context(unreadable)?;
    let largest = streams.streams.iter()
        .filter(|stream| stream.codec_type == "video")
        .max_by_key(|stream| u64::from(stream.width.unwrap_or(0)) * u64::from(stream.height.unwrap_or(0)))
        .context(unreadable)?;

    let temporary = directory.join(format!(".{}.png", new_id()));
    let size = ICON_SIZE.to_string();
    let filter = format!("scale={size}:{size}:force_original_aspect_ratio=increase:flags=lanczos,crop={size}:{size}");
    let output = quiet_command("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"]).arg(source)
        .args(["-map", &format!("0:{}", largest.index), "-frames:v", "1", "-map_metadata", "-1",
               "-vf", &filter, "-c:v", "png", "-pix_fmt", "rgba", "-f", "image2", "-update", "1"])
        .arg(&temporary).output();
    let created = output.as_ref().is_ok_and(|output| output.status.success())
        && temporary.metadata().is_ok_and(|meta| meta.len() > 0);
    if !created {
        let _ = fs::remove_file(&temporary);
        output.context("Install FFmpeg and make ffmpeg available on PATH")?;
        bail!("{unreadable}");
    }
    Ok(temporary)
}

fn public_path(private_key: &Path) -> PathBuf {
    let mut name = OsString::from(private_key.as_os_str());
    name.push(".pub");
    PathBuf::from(name)
}

/// Creates Wisp's own Ed25519 publisher key once and returns it.
pub fn create_key(directory: &Path) -> Result<PublisherKey> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    fs::create_dir_all(directory)?;

    let private_key = directory.join(KEY_NAME);
    if !private_key.is_file() {
        let temporary = directory.join(format!(".{}", new_id()));
        let output = quiet_command("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", KEY_NAME, "-f"])
            .arg(&temporary).output()
            .context("Wisp needs ssh-keygen from OpenSSH to create a key. Install the OpenSSH client, or choose an existing key")?;
        let created = output.status.success() && temporary.is_file() && public_path(&temporary).is_file();
        if !created {
            let _ = fs::remove_file(&temporary);
            let _ = fs::remove_file(public_path(&temporary));
            bail!("ssh-keygen could not create a key: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        fs::rename(public_path(&temporary), public_path(&private_key))?;
        fs::rename(&temporary, &private_key)?;
    }
    let public_key = public_key(&private_key)?;
    let path = private_key.into_os_string().into_string()
        .map_err(|_| anyhow::anyhow!("Wisp's data folder needs a Unicode path"))?;
    Ok(PublisherKey { path, public_key })
}

/// Reads the public half of an SSH private key from its .pub file or from the key itself.
pub fn public_key(private_key: &Path) -> Result<String> {
    ensure!(private_key.is_file(), "Choose the publisher's SSH private key");
    let text = match fs::read_to_string(public_path(private_key)) {
        Ok(text) => text,
        Err(_) => {
            let output = quiet_command("ssh-keygen").args(["-y", "-f"]).arg(private_key).output()
                .context("Install the OpenSSH client so Wisp can read this key")?;
            ensure!(output.status.success(), "This file is not a passphrase-free SSH private key");
            String::from_utf8(output.stdout).context("The public key is not valid text")?
        }
    };
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).context("The public key file is empty")?;
    let mut fields = line.split_whitespace();
    let kind = fields.next().unwrap_or_default();
    let data = fields.next().unwrap_or_default();
    ensure!(
        line.len() <= 1024 && (kind.starts_with("ssh-") || kind.starts_with("ecdsa-"))
            && !data.is_empty() && data.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')),
        "This file is not an SSH public key"
    );
    Ok(line.to_owned())
}

/// Checks whether a gallery origin answers its health route.
pub fn check_gallery(origin: &str) -> GalleryCheck {
    let Ok(url) = Url::parse(origin) else { return GalleryCheck::Unreachable };
    let Ok(addresses) = url.socket_addrs(|| None) else { return GalleryCheck::Unreachable };
    let Some(mut stream) = addresses.iter()
        .find_map(|address| TcpStream::connect_timeout(address, GALLERY_TIMEOUT).ok())
    else {
        return GalleryCheck::Unreachable;
    };
    if url.scheme() != "http" {
        return GalleryCheck::Reachable;
    }
    let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
    let request = format!("GET /healthz HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: Wisp\r\nConnection: close\r\n\r\n");
    let mut status = [0; 12];
    let answered = stream.set_read_timeout(Some(GALLERY_TIMEOUT)).is_ok()
        && stream.set_write_timeout(Some(GALLERY_TIMEOUT)).is_ok()
        && stream.write_all(request.as_bytes()).is_ok()
        && stream.read_exact(&mut status).is_ok();
    if !answered {
        return GalleryCheck::Unexpected;
    }
    if matches!(&status, b"HTTP/1.1 204" | b"HTTP/1.0 204") { GalleryCheck::Ok } else { GalleryCheck::Unexpected }
}
