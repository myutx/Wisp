use std::{
    collections::HashSet,
    fs,
    io::{self, BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    thread,
};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::media::quiet_command;

#[cfg(target_os = "linux")]
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp9,
}

impl VideoCodec {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Vp9 => "webm",
            _ => "mp4",
        }
    }

    fn decoder_name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "hevc",
            Self::Av1 => "av1",
            Self::Vp9 => "vp9",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoder {
    Auto,
    Cpu,
    Amd,
    Nvidia,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct VideoInfo {
    pub stream_index: u32,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub color_transfer: Option<String>,
}

impl VideoInfo {
    pub fn is_hdr(&self) -> bool {
        matches!(
            self.color_transfer.as_deref(),
            Some("smpte2084" | "arib-std-b67")
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct TranscodeOptions {
    pub codec: VideoCodec,
    pub encoder: Encoder,
    pub hdr_to_sdr: bool,
    pub target_height: Option<u16>,
    pub eight_bit: bool,
}

enum EncodingBackend {
    Cpu(&'static [&'static str]),
    Nvidia,
    Amd,
    #[cfg(target_os = "linux")]
    Vaapi(PathBuf),
}

struct Candidate {
    name: &'static str,
    backend: EncodingBackend,
}

impl Candidate {
    fn pixel_format(&self, bit_depth: u8) -> &'static str {
        match (&self.backend, bit_depth) {
            (EncodingBackend::Cpu(_), 8) => "yuv420p",
            (EncodingBackend::Cpu(_), _) => "yuv420p10le",
            (_, 8) => "nv12",
            (_, _) => "p010le",
        }
    }

    fn apply_quality(&self, command: &mut Command, codec: VideoCodec, max_bitrate: Option<u32>) {
        match &self.backend {
            EncodingBackend::Cpu(quality) => {
                command.args(*quality);
            }
            EncodingBackend::Nvidia => {
                command.args(["-preset", "p5", "-rc", "vbr", "-cq", "20", "-b:v", "0"]);
            }
            EncodingBackend::Amd if max_bitrate.is_some() => {
                command.args(["-quality", "balanced", "-rc", "vbr_peak"]);
            }
            EncodingBackend::Amd => {
                let (i, p) = if codec == VideoCodec::Av1 {
                    ("70", "80")
                } else {
                    ("18", "20")
                };
                command.args(["-quality", "balanced", "-rc", "cqp", "-qp_i", i, "-qp_p", p]);
            }
            #[cfg(target_os = "linux")]
            EncodingBackend::Vaapi(_) if max_bitrate.is_some() => {
                command.args(["-rc_mode", "VBR"]);
            }
            #[cfg(target_os = "linux")]
            EncodingBackend::Vaapi(_) => {
                let quality = if codec == VideoCodec::Vp9 { "80" } else { "20" };
                command.args(["-rc_mode", "CQP", "-global_quality:v", quality]);
                if codec == VideoCodec::Vp9 {
                    command.args(["-bf:v", "0"]);
                }
            }
        }
        if let Some(max) = max_bitrate {
            if !matches!(self.backend, EncodingBackend::Cpu(_)) {
                command.args(["-b:v", &(max * 3 / 4).to_string()]);
            }
            command.args([
                "-maxrate:v",
                &max.to_string(),
                "-bufsize:v",
                &(max * 2).to_string(),
            ]);
        }
    }
}

fn candidates(codec: VideoCodec, engine: Encoder) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    if matches!(engine, Encoder::Auto | Encoder::Nvidia) {
        let name = match codec {
            VideoCodec::H264 => Some("h264_nvenc"),
            VideoCodec::H265 => Some("hevc_nvenc"),
            VideoCodec::Av1 => Some("av1_nvenc"),
            VideoCodec::Vp9 => None,
        };
        if let Some(name) = name {
            candidates.push(Candidate {
                name,
                backend: EncodingBackend::Nvidia,
            });
        }
    }
    if matches!(engine, Encoder::Auto | Encoder::Amd) {
        #[cfg(target_os = "linux")]
        {
            let name = match codec {
                VideoCodec::H264 => "h264_vaapi",
                VideoCodec::H265 => "hevc_vaapi",
                VideoCodec::Av1 => "av1_vaapi",
                VideoCodec::Vp9 => "vp9_vaapi",
            };
            candidates.extend(amd_render_nodes().into_iter().map(|device| Candidate {
                name,
                backend: EncodingBackend::Vaapi(device),
            }));
        }
        let name = match codec {
            VideoCodec::H264 => Some("h264_amf"),
            VideoCodec::H265 => Some("hevc_amf"),
            VideoCodec::Av1 => Some("av1_amf"),
            VideoCodec::Vp9 => None,
        };
        if let Some(name) = name {
            candidates.push(Candidate {
                name,
                backend: EncodingBackend::Amd,
            });
        }
    }
    if matches!(engine, Encoder::Auto | Encoder::Cpu) {
        let software: &[(&str, &[&str])] = match codec {
            VideoCodec::H264 => &[("libx264", &["-preset", "veryfast", "-crf", "18"])],
            VideoCodec::H265 => &[(
                "libx265",
                &[
                    "-preset",
                    "fast",
                    "-crf",
                    "20",
                    "-x265-params",
                    "log-level=error",
                ],
            )],
            VideoCodec::Av1 => &[
                ("libsvtav1", &["-preset", "8", "-crf", "25"]),
                (
                    "libaom-av1",
                    &["-cpu-used", "6", "-row-mt", "1", "-crf", "25", "-b:v", "0"],
                ),
            ],
            VideoCodec::Vp9 => &[(
                "libvpx-vp9",
                &[
                    "-deadline",
                    "good",
                    "-cpu-used",
                    "4",
                    "-row-mt",
                    "1",
                    "-crf",
                    "25",
                    "-b:v",
                    "0",
                ],
            )],
        };
        candidates.extend(software.iter().map(|(name, quality)| Candidate {
            name,
            backend: EncodingBackend::Cpu(quality),
        }));
    }
    candidates
}

#[cfg(target_os = "linux")]
fn amd_render_nodes() -> Vec<PathBuf> {
    let Ok(directory) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut devices = Vec::new();
    for entry in directory.flatten() {
        let name = entry.file_name();
        let is_render_node = name
            .to_str()
            .and_then(|name| name.strip_prefix("renderD"))
            .is_some_and(|number| number.parse::<u32>().is_ok());
        if is_render_node
            && fs::read_to_string(entry.path().join("device/vendor"))
                .is_ok_and(|vendor| vendor.trim() == "0x1002")
        {
            let device = Path::new("/dev/dri").join(name);
            if device.exists() {
                devices.push(device);
            }
        }
    }
    devices.sort();
    devices
}

/// Encodes to a new file in the caller's private temporary directory.
pub fn encode(
    source: &Path,
    output: &Path,
    video: &VideoInfo,
    options: &TranscodeOptions,
    mut progress: impl FnMut(f64),
) -> Result<String> {
    ensure!(
        video.width >= 2 && video.height >= 2,
        "The source video has invalid dimensions"
    );
    ensure!(
        matches!(video.bit_depth, 8 | 10),
        "Wisp transcodes 8-bit and 10-bit video"
    );
    ensure!(
        output
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case(options.codec.extension())),
        "The encoded file needs a .{} extension",
        options.codec.extension()
    );
    match fs::symlink_metadata(output) {
        Ok(_) => bail!("The encoded output already exists"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("Check the encoded output path"),
    }

    let tone_map = options.hdr_to_sdr && video.is_hdr();
    ensure!(
        !options.eight_bit || !video.is_hdr() || tone_map,
        "Enable HDR to SDR for an 8-bit copy of this HDR clip"
    );
    let bit_depth = if tone_map || options.eight_bit {
        8
    } else {
        video.bit_depth
    };
    ensure!(
        options.target_height.is_none_or(|height| height >= 2),
        "The output height must be at least two pixels"
    );
    let target_height = options
        .target_height
        .map(u32::from)
        .filter(|height| *height < video.height)
        .map(|height| height & !1);
    let max_bitrate = target_height.map(|height| match height {
        0..=360 => 750_000,
        361..=480 => 1_400_000,
        481..=720 => 2_800_000,
        721..=1080 => 5_000_000,
        _ => 8_000_000,
    });

    let time_base = source_time_base(source, video.stream_index)?;
    let installed = quiet_command("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .context("Start FFmpeg to find available video encoders")?;
    ensure!(
        installed.status.success(),
        "FFmpeg could not list its video encoders"
    );
    let installed = String::from_utf8_lossy(&installed.stdout);
    let installed: HashSet<_> = installed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let flags = fields.next()?;
            (flags.len() == 6 && flags.starts_with('V'))
                .then(|| fields.next())
                .flatten()
        })
        .collect();

    let mut failures = Vec::new();
    for candidate in candidates(options.codec, options.encoder) {
        if !installed.contains(candidate.name) {
            continue;
        }
        let mut filters = Vec::new();
        if let Some(height) = target_height {
            filters.push(format!("scale=-2:{height}"));
        } else if video.width % 2 != 0 || video.height % 2 != 0 {
            filters.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
        }
        if tone_map {
            filters.push(concat!(
                "zscale=transfer=linear:npl=100,format=gbrpf32le,zscale=primaries=bt709,",
                "tonemap=mobius:desat=2,zscale=transfer=bt709:matrix=bt709:range=limited:dither=error_diffusion,",
                "sidedata=mode=delete:type=MASTERING_DISPLAY_METADATA,",
                "sidedata=mode=delete:type=CONTENT_LIGHT_LEVEL"
            ).into());
        }
        filters.push(format!("format={}", candidate.pixel_format(bit_depth)));

        let mut ffmpeg = quiet_command("ffmpeg");
        ffmpeg.args([
            "-hide_banner",
            "-nostdin",
            "-nostats",
            "-loglevel",
            "error",
            "-n",
            "-xerror",
            "-progress",
            "pipe:1",
        ]);
        #[cfg(target_os = "linux")]
        if let EncodingBackend::Vaapi(device) = &candidate.backend {
            ffmpeg.arg("-vaapi_device").arg(device);
            filters.push("hwupload".into());
        }
        ffmpeg
            .args(["-protocol_whitelist", "file", "-i"])
            .arg(source)
            .args(["-map", &format!("0:{}", video.stream_index), "-map", "0:a?"])
            .args([
                "-map_metadata",
                "-1",
                "-map_chapters",
                "-1",
                "-vf",
                &filters.join(","),
            ])
            .args([
                "-fps_mode",
                "passthrough",
                "-enc_time_base:v",
                &time_base,
                "-c:v",
                candidate.name,
            ]);
        candidate.apply_quality(&mut ffmpeg, options.codec, max_bitrate);
        if options.codec == VideoCodec::Vp9 {
            ffmpeg.args(["-c:a", "libopus", "-f", "webm"]);
        } else {
            ffmpeg.args(["-c:a", "aac", "-movflags", "+faststart", "-f", "mp4"]);
        }
        if options.codec == VideoCodec::H265 {
            ffmpeg.args(["-tag:v", "hvc1"]);
        }
        if tone_map {
            ffmpeg.args([
                "-color_primaries",
                "bt709",
                "-colorspace",
                "bt709",
                "-color_trc",
                "bt709",
                "-color_range",
                "tv",
            ]);
        }

        let result = run(&mut ffmpeg, output, &mut progress)
            .and_then(|_| verify_output(output, options.codec, bit_depth, tone_map, target_height));
        match result {
            Ok(()) => return Ok(candidate.name.into()),
            Err(error) => {
                failures.push(format!("{}: {error:#}", candidate.name));
                match fs::remove_file(output) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).context("Remove the failed temporary encode"),
                }
                progress(0.0);
            }
        }
    }

    let codec = options.codec.decoder_name();
    let encoder = options.encoder;
    ensure!(
        !failures.is_empty(),
        "FFmpeg has no installed {encoder:?} encoder for {codec}"
    );
    let filters = if tone_map {
        " HDR to SDR needs FFmpeg with the zscale and tonemap filters."
    } else {
        ""
    };
    bail!(
        "FFmpeg could not encode {codec} with {encoder:?}.{filters}\n{}",
        failures.join("\n")
    );
}

fn source_time_base(source: &Path, stream: u32) -> Result<String> {
    let probe = quiet_command("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
            &stream.to_string(),
            "-show_entries",
            "stream=time_base",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(source)
        .output()
        .context("Start FFprobe to read the video clock")?;
    ensure!(
        probe.status.success(),
        "FFprobe could not read the video clock"
    );
    let stdout = String::from_utf8_lossy(&probe.stdout);
    let (numerator, denominator) = stdout
        .trim()
        .split_once('/')
        .context("Invalid source video clock")?;
    let numerator: u32 = numerator.parse().context("Invalid video clock numerator")?;
    let denominator: u32 = denominator
        .parse()
        .context("Invalid video clock denominator")?;
    ensure!(
        numerator > 0 && denominator > 0,
        "Invalid source video clock"
    );
    Ok(format!("{numerator}:{denominator}"))
}

fn run(command: &mut Command, output: &Path, progress: &mut impl FnMut(f64)) -> Result<()> {
    let mut child = command
        .arg(output)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Start FFmpeg to transcode the video")?;
    let stdout = child
        .stdout
        .take()
        .expect("FFmpeg standard output is piped");
    let stderr = child.stderr.take().expect("FFmpeg standard error is piped");
    let error_reader = thread::spawn(move || error_tail(stderr));
    let progress_result = BufReader::new(stdout)
        .lines()
        .try_for_each(|line| -> io::Result<()> {
            if let Some(microseconds) = line?
                .strip_prefix("out_time_us=")
                .and_then(|time| time.parse::<u64>().ok())
            {
                progress(microseconds as f64 / 1_000_000.0);
            }
            Ok(())
        });
    if progress_result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().context("Wait for FFmpeg to finish");
    let error = error_reader
        .join()
        .map_err(|_| anyhow::anyhow!("Read FFmpeg errors"))?
        .context("Read FFmpeg errors")?;
    progress_result.context("Read FFmpeg progress")?;
    let status = status?;
    ensure!(status.success(), "{status}. {}", error.trim());
    Ok(())
}

fn error_tail(mut input: impl Read) -> io::Result<String> {
    const LIMIT: usize = 2_048;
    let mut tail = Vec::new();
    let mut buffer = [0; LIMIT];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(String::from_utf8_lossy(&tail).into_owned());
        }
        tail.extend_from_slice(&buffer[..count]);
        if tail.len() > LIMIT {
            tail.drain(..tail.len() - LIMIT);
        }
    }
}

#[derive(Deserialize)]
struct EncodedMedia {
    streams: Vec<EncodedVideo>,
}

#[derive(Deserialize)]
struct EncodedVideo {
    codec_name: String,
    pix_fmt: String,
    height: u32,
    color_primaries: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
}

fn verify_output(
    output: &Path,
    codec: VideoCodec,
    bit_depth: u8,
    tone_map: bool,
    target_height: Option<u32>,
) -> Result<()> {
    let probe = quiet_command("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,pix_fmt,height,color_primaries,color_space,color_transfer",
            "-of",
            "json",
        ])
        .arg(output)
        .output()
        .context("Start FFprobe to verify the encoded video")?;
    ensure!(
        probe.status.success(),
        "FFprobe could not read the encoded video"
    );
    let metadata: EncodedMedia =
        serde_json::from_slice(&probe.stdout).context("Read encoded video properties")?;
    let video = metadata
        .streams
        .first()
        .context("The encoded file has no video stream")?;
    ensure!(
        video.codec_name == codec.decoder_name(),
        "FFmpeg produced a different video codec"
    );
    let valid_depth = match bit_depth {
        8 => matches!(video.pix_fmt.as_str(), "yuv420p" | "yuvj420p" | "nv12"),
        _ => matches!(
            video.pix_fmt.as_str(),
            "yuv420p10le" | "yuv420p10be" | "p010le" | "p010be"
        ),
    };
    ensure!(
        valid_depth,
        "The encoder did not preserve the requested {bit_depth}-bit precision"
    );
    ensure!(
        target_height.is_none_or(|height| video.height == height),
        "The encoder did not use the requested resolution"
    );
    if tone_map {
        ensure!(
            video.color_transfer.as_deref() == Some("bt709")
                && video.color_primaries.as_deref() == Some("bt709")
                && video.color_space.as_deref() == Some("bt709"),
            "The output was not tagged as BT.709 SDR"
        );
    }
    Ok(())
}
