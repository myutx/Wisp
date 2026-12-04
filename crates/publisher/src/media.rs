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

use crate::{new_id, transcode::VideoInfo};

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
    pub video: Option<VideoInfo>,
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
        let format = Format::from_path(path).context("Wisp supports MP4, WebM, JPEG, PNG, and WebP")?;
        let file = File::open(path).context("Open the source capture")?;
        let stamp = Stamp::of(file.metadata()?)?;
        if wait {
            thread::sleep(Duration::from_millis(1200));
            ensure!(stamp == Stamp::of(file.metadata()?)?, "The recorder is still writing. Retry when the capture is finished");
        }
        let (duration_seconds, video) = probe(path, format)?;
        let source = Self { file, stamp, format, duration_seconds, video };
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
            let stream = if let Some(video) = &self.video {
                let timestamp = (self.duration_seconds * 0.16).min(4.0);
                ffmpeg.args(["-ss", &format!("{timestamp:.3}")]);
                format!("0:{}", video.stream_index)
            } else {
                "0:v:0".to_owned()
            };
            let output = ffmpeg.arg("-i").arg(path)
                .args(["-map", &stream, "-frames:v", "1", "-map_metadata", "-1",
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

pub(crate) fn quiet_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(target_os = "linux")]
    if let (Some(app_dir), Some(library_path)) = (std::env::var_os("APPDIR"), std::env::var_os("LD_LIBRARY_PATH")) {
        keep_host_libraries(&mut command, Path::new(&app_dir), &library_path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

#[cfg(target_os = "linux")]
fn keep_host_libraries(command: &mut Command, app_dir: &Path, library_path: &std::ffi::OsStr) {
    if !app_dir.is_absolute() {
        return;
    }

    // The AppImage launcher adds its own libraries, which may conflict with the system FFmpeg tools.
    let paths = std::env::split_paths(library_path)
        .filter(|path| !path.as_os_str().is_empty() && !path.starts_with(app_dir));
    let host_libraries = std::env::join_paths(paths).expect("rejoin Linux library paths");
    if host_libraries.is_empty() {
        command.env_remove("LD_LIBRARY_PATH");
    } else {
        command.env("LD_LIBRARY_PATH", host_libraries);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn system_media_tools_skip_appimage_libraries() {
        let app_dir = Path::new("/tmp/wisp.AppDir");
        for (libraries, expected) in [
            ("/tmp/wisp.AppDir/usr/lib:/tmp/wisp.AppDir/lib:", None),
            (
                "/tmp/wisp.AppDir/usr/lib:/opt/ffmpeg/lib:/tmp/wisp.AppDir-extra/lib",
                Some("/opt/ffmpeg/lib:/tmp/wisp.AppDir-extra/lib"),
            ),
        ] {
            let mut command = Command::new("ffprobe");
            keep_host_libraries(&mut command, app_dir, OsStr::new(libraries));
            assert_eq!(
                command.get_envs().find(|(key, _)| *key == "LD_LIBRARY_PATH"),
                Some((OsStr::new("LD_LIBRARY_PATH"), expected.map(OsStr::new))),
            );
        }
    }
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    format: Container,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: String,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    color_transfer: Option<String>,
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

fn probe(path: &Path, format: Format) -> Result<(f64, Option<VideoInfo>)> {
    let output = quiet_command("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=index,codec_type,codec_name,pix_fmt,width,height,color_transfer:stream_disposition=attached_pic:format=format_name,duration:format_tags=major_brand", "-of", "json", "-i"])
        .arg(path).output().context("Install FFmpeg and make ffprobe available on PATH")?;
    let convert = "Use MP4 with H.264, H.265, AV1, or VP9 and AAC audio, WebM with AV1 or VP9 and Opus or Vorbis audio, or a JPEG, PNG, or WebP screenshot";
    ensure!(output.status.success(), "FFprobe could not read the capture. {convert}");
    let probe: Probe = serde_json::from_slice(&output.stdout).context("FFprobe returned invalid media information")?;
    let Some(image) = probe.streams.iter().find(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0) else {
        bail!("The capture does not contain an image or video stream. {convert}");
    };
    let codec = image.codec_name.as_deref().unwrap_or("");
    match format {
        Format::Mp4 | Format::Webm => {
            let container = probe.format.format_name.split(',');
            let compatible = if format == Format::Mp4 {
                container.clone().any(|name| name == "mp4")
                    && probe.format.tags.get("major_brand").is_some_and(|brand| brand.trim() != "qt")
                    && matches!(codec, "h264" | "hevc" | "av1" | "vp9")
            } else {
                container.clone().any(|name| name == "webm") && matches!(codec, "av1" | "vp9")
            };
            let audio = probe.streams.iter().filter(|stream| stream.codec_type == "audio");
            ensure!(compatible && audio.clone().all(|stream| match format {
                Format::Mp4 => stream.codec_name.as_deref() == Some("aac"),
                _ => matches!(stream.codec_name.as_deref(), Some("opus" | "vorbis")),
            }), "{convert}");
            let bit_depth = match image.pix_fmt.as_deref() {
                Some("yuv420p" | "yuvj420p") => 8,
                Some("yuv420p10le" | "yuv420p10be") => 10,
                _ => bail!("Use 8-bit or 10-bit 4:2:0 video"),
            };
            let duration: f64 = probe.format.duration.as_deref().unwrap_or("0").parse().unwrap_or(0.0);
            ensure!(duration.is_finite() && duration > 0.0, "The clip has no playable duration");
            let width = image.width.filter(|size| *size > 0).context("The clip has no video width")?;
            let height = image.height.filter(|size| *size > 0).context("The clip has no video height")?;
            Ok((duration, Some(VideoInfo {
                stream_index: image.index,
                width,
                height,
                bit_depth,
                color_transfer: image.color_transfer.clone(),
            })))
        }
        Format::Jpeg if codec == "mjpeg" => Ok((0.0, None)),
        Format::Png if codec == "png" || codec == "apng" => Ok((0.0, None)),
        Format::Webp if codec == "webp" => Ok((0.0, None)),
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
