use std::{
    fs::{self, File, Metadata},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use wisp_common::{byte_range, Format};

use crate::new_id;

const PREVIEW_CHUNK: u64 = 8 * 1024 * 1024;
const MAX_UNRANGED_PREVIEW: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Stamp {
    len: u64,
    changed: SystemTime,
}

pub struct Source {
    pub file: File,
    pub stamp: Stamp,
    pub format: Format,
    pub duration_seconds: f64,
}

impl Stamp {
    fn of(info: Metadata) -> Result<Self> {
        ensure!(info.is_file(), "The source must be a regular file");
        ensure!(info.len() > 0, "The source is empty. Wait for the recorder to finish");
        Ok(Self { len: info.len(), changed: info.modified()? })
    }

    pub fn len(self) -> u64 { self.len }

    fn key(self) -> String {
        let time = self.changed.duration_since(UNIX_EPOCH);
        let (sign, duration) = match time {
            Ok(duration) => ('p', duration),
            Err(error) => ('n', error.duration()),
        };
        format!("{}-{sign}{}-{}", self.len, duration.as_secs(), duration.subsec_nanos())
    }
}

impl Source {
    pub fn open(path: &Path, wait: bool) -> Result<Self> {
        let format = Format::from_path(path).context("Wisp supports JPEG, PNG, WebP, and H.264 MP4")?;
        let file = File::open(path).context("Open the source capture")?;
        let stamp = Stamp::of(file.metadata()?)?;
        if wait {
            thread::sleep(Duration::from_millis(1200));
            ensure!(stamp == Stamp::of(file.metadata()?)?, "The recorder is still writing. Retry when the capture is finished");
        }
        let duration_seconds = probe(path, format)?;
        let source = Self { file, stamp, format, duration_seconds };
        source.check_unchanged(path)?;
        Ok(source)
    }

    pub fn check_unchanged(&self, path: &Path) -> Result<()> {
        ensure!(
            self.stamp == Stamp::of(self.file.metadata()?)? && self.stamp == Stamp::of(fs::metadata(path)?)?,
            "The source changed while Wisp was reading it. Retry after the recorder finishes"
        );
        Ok(())
    }

    pub fn thumbnail(&self, cache: &Path, id: &str, path: &Path) -> Result<PathBuf> {
        let entry = cache.join(id);
        fs::create_dir_all(&entry)?;
        let thumbnail = entry.join(format!("{}.jpg", self.stamp.key()));
        if thumbnail.is_file() {
            return Ok(thumbnail);
        }

        let temporary = entry.join(format!(".{}.jpg", new_id()));
        let result = (|| {
            let mut ffmpeg = quiet_command("ffmpeg");
            ffmpeg.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            if self.format.is_video() {
                let timestamp = (self.duration_seconds * 0.16).min(4.0);
                ffmpeg.args(["-ss", &format!("{timestamp:.3}")]);
            }
            let output = ffmpeg.arg("-i").arg(path)
                .args(["-map", "0:v:0", "-frames:v", "1", "-map_metadata", "-1",
                       "-vf", "scale='min(640,iw)':-2", "-q:v", "4", "-threads", "1",
                       "-update", "1"])
                .arg(&temporary).output()
                .context("Install FFmpeg and make ffmpeg available on PATH")?;
            ensure!(output.status.success() && temporary.metadata().is_ok_and(|meta| meta.len() > 0),
                "FFmpeg could not create a thumbnail. Check that the capture opens in a video player");
            self.check_unchanged(path)?;
            fs::rename(&temporary, &thumbnail)?;
            for old in (fs::read_dir(&entry)?).flatten() {
                if old.path() != thumbnail {
                    let _ = fs::remove_file(old.path());
                }
            }
            Ok(thumbnail)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

fn quiet_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    format: Container,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: String,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Default, Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct Container {
    format_name: String,
    duration: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

fn probe(path: &Path, format: Format) -> Result<f64> {
    let output = quiet_command("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type,codec_name,pix_fmt:stream_disposition=attached_pic:format=format_name,duration:format_tags=major_brand", "-of", "json", "-i"])
        .arg(path).output().context("Install FFmpeg and make ffprobe available on PATH")?;
    let convert = "Use an H.264 MP4 with 8-bit 4:2:0 video and AAC audio, or a JPEG, PNG, or WebP screenshot";
    ensure!(output.status.success(), "FFprobe could not read the capture. {convert}");
    let probe: Probe = serde_json::from_slice(&output.stdout).context("FFprobe returned invalid media information")?;
    let Some(image) = probe.streams.iter().find(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0) else {
        bail!("The capture does not contain an image or video stream. {convert}");
    };
    let codec = image.codec_name.as_deref().unwrap_or("");
    match format {
        Format::Mp4 => {
            ensure!(
                probe.format.format_name.split(',').any(|name| name == "mp4")
                    && probe.format.tags.get("major_brand").is_some_and(|brand| brand.trim() != "qt")
                    && codec == "h264"
                    && matches!(image.pix_fmt.as_deref(), Some("yuv420p" | "yuvj420p"))
                    && probe.streams.iter().filter(|stream| stream.codec_type == "audio").all(|stream| stream.codec_name.as_deref() == Some("aac")),
                "{convert}"
            );
            let duration: f64 = probe.format.duration.as_deref().unwrap_or("0").parse().unwrap_or(0.0);
            ensure!(duration.is_finite() && duration > 0.0, "The clip has no playable duration");
            Ok(duration)
        }
        Format::Jpeg if codec == "mjpeg" => Ok(0.0),
        Format::Png if codec == "png" || codec == "apng" => Ok(0.0),
        Format::Webp if codec == "webp" => Ok(0.0),
        _ => bail!("The screenshot contents do not match the extension. {convert}"),
    }
}

pub struct Preview {
    pub status: u16,
    pub mime: &'static str,
    pub length: u64,
    pub content_range: Option<String>,
    pub bytes: Vec<u8>,
}

pub fn response(mut file: File, mime: &'static str, range: Option<&str>, head: bool) -> Result<Preview> {
    let size = file.metadata()?.len();
    let (start, length, content_range) = if let Some(range) = range {
        let Ok(range) = byte_range(range, size) else {
            return Ok(Preview { status: 416, mime, length: 0, content_range: Some(format!("bytes */{size}")), bytes: Vec::new() });
        };
        let start = *range.start();
        let end = (*range.end()).min(start.saturating_add(PREVIEW_CHUNK - 1));
        (start, end - start + 1, Some(format!("bytes {start}-{end}/{size}")))
    } else {
        ensure!(head || size <= MAX_UNRANGED_PREVIEW, "The WebView must request byte ranges for previews larger than 256 MiB");
        (0, size, None)
    };
    let mut bytes = Vec::new();
    if !head {
        file.seek(SeekFrom::Start(start))?;
        file.take(length).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == length, "The capture changed during playback");
    }
    Ok(Preview { status: if content_range.is_some() { 206 } else { 200 }, mime, length, content_range, bytes })
}
