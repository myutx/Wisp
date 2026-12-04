use std::{ops::RangeInclusive, path::Path};

use anyhow::{ensure, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u8 = 1;
pub const RENDITION_SCHEMA_VERSION: u8 = 2;
pub const MANIFEST: &str = "item.json";
pub const POSTER: &str = "thumbnail.jpg";
pub const MAX_MANIFEST: u64 = 16 * 1024;
pub const EXTENSIONS: &[&str] = &["mp4", "webm", "jpg", "jpeg", "png", "webp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Mp4,
    Webm,
    Jpeg,
    Png,
    Webp,
}

impl Format {
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "mp4" => Some(Self::Mp4),
            "webm" => Some(Self::Webm),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub fn is_video(self) -> bool {
        matches!(self, Self::Mp4 | Self::Webm)
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Mp4 => "media.mp4",
            Self::Webm => "media.webm",
            Self::Jpeg => "media.jpg",
            Self::Png => "media.png",
            Self::Webp => "media.webp",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::Webm => "video/webm",
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }

    pub fn kind(self) -> Kind {
        if self.is_video() { Kind::Video } else { Kind::Image }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Video,
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Unlisted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rendition {
    pub height: u16,
}

impl Rendition {
    pub fn lower_than(source_height: u32) -> Vec<Self> {
        [720, 480, 360].into_iter()
            .filter(|height| u32::from(*height) < source_height)
            .map(|height| Self { height })
            .collect()
    }

    pub fn file_name(self) -> String {
        format!("quality-{}p.mp4", self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u8,
    pub share_id: String,
    pub revision: u64,
    pub kind: Kind,
    pub format: Format,
    pub title: String,
    pub tags: Vec<String>,
    pub captured_at: DateTime<Utc>,
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renditions: Vec<Rendition>,
}

impl Manifest {
    pub fn validate(&self, directory: &str) -> Result<()> {
        ensure!(matches!(self.schema_version, SCHEMA_VERSION | RENDITION_SCHEMA_VERSION), "Unsupported manifest version");
        ensure!(
            self.schema_version == RENDITION_SCHEMA_VERSION || (self.renditions.is_empty() && self.format != Format::Webm),
            "The manifest version does not support this media"
        );
        ensure!(valid_id(directory) && self.share_id == directory, "Invalid share ID");
        ensure!(self.revision > 0, "Invalid manifest revision");
        ensure!(self.kind == self.format.kind(), "Media kind and format disagree");
        ensure!(clean_title(&self.title)? == self.title, "Invalid manifest title");
        ensure!(clean_tags(&self.tags)? == self.tags, "Invalid manifest tags");
        ensure!(self.renditions.is_empty() || self.format.is_video(), "Only videos can have quality versions");
        let mut previous = u16::MAX;
        for rendition in &self.renditions {
            ensure!(matches!(rendition.height, 720 | 480 | 360) && rendition.height < previous, "Invalid quality list");
            previous = rendition.height;
        }
        Ok(())
    }
}

pub fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn clean_title(raw: &str) -> Result<String> {
    let title = raw.trim();
    ensure!(
        !title.is_empty() && title.chars().count() <= 160 && !title.chars().any(char::is_control),
        "Enter a title with 1 to 160 characters"
    );
    Ok(title.to_owned())
}

pub fn clean_tag(raw: &str) -> Result<String> {
    let tag = raw.trim();
    ensure!(
        !tag.is_empty()
            && tag != "."
            && tag != ".."
            && tag.chars().count() <= 40
            && !tag.chars().any(|c| c.is_control() || matches!(c, ',' | '/' | '\\')),
        "Use tags of 1 to 40 characters without commas or slashes"
    );
    Ok(tag.to_owned())
}

pub fn clean_tags(raw: &[String]) -> Result<Vec<String>> {
    ensure!(raw.len() <= 12, "Use at most 12 tags");
    let mut tags = Vec::with_capacity(raw.len());
    let mut seen = std::collections::HashSet::new();
    for entry in raw {
        let tag = clean_tag(entry)?;
        if seen.insert(tag.to_lowercase()) {
            tags.push(tag);
        }
    }
    Ok(tags)
}

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidRange;

fn decimal(value: &str) -> Result<u64, InvalidRange> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(InvalidRange);
    }
    value.parse().map_err(|_| InvalidRange)
}

pub fn byte_range(value: &str, size: u64) -> Result<RangeInclusive<u64>, InvalidRange> {
    let (unit, range) = value.trim().split_once('=').ok_or(InvalidRange)?;
    if !unit.eq_ignore_ascii_case("bytes") || size == 0 {
        return Err(InvalidRange);
    }
    let (start, end) = range.split_once('-').ok_or(InvalidRange)?;
    if start.is_empty() {
        let suffix = decimal(end)?;
        if suffix == 0 {
            return Err(InvalidRange);
        }
        return Ok(size.saturating_sub(suffix)..=size - 1);
    }
    let start = decimal(start)?;
    let end = if end.is_empty() { size - 1 } else { decimal(end)?.min(size - 1) };
    if start > end {
        return Err(InvalidRange);
    }
    Ok(start..=end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_ranges_cover_seek_suffix_and_invalid_requests() {
        assert_eq!(byte_range("bytes=5-", 16), Ok(5..=15));
        assert_eq!(byte_range("bytes=-5", 16), Ok(11..=15));
        assert_eq!(byte_range("BYTES=2-99", 16), Ok(2..=15));
        assert_eq!(byte_range("bytes=-99", 16), Ok(0..=15));
        for range in ["bytes=16-", "bytes=7-3", "bytes=-0", "bytes=0-2,4-5", "bytes=+1-", "n=0-1"] {
            assert_eq!(byte_range(range, 16), Err(InvalidRange));
        }
        assert_eq!(byte_range("bytes=0-", 0), Err(InvalidRange));
    }

    #[test]
    fn validates_ids_and_deduplicates_tags() {
        assert!(valid_id("0123456789abcdef0123456789abcdef"));
        assert!(!valid_id("../../tmp"));
        assert!(!valid_id("0123456789abcdeF0123456789abcdef"));
        assert_eq!(
            clean_tags(&[" PEAK ".into(), "Peak".into(), "co-op".into()]).unwrap(),
            ["PEAK", "co-op"]
        );
        assert!(clean_tag("foo/bar").is_err());
    }
}
