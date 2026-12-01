use std::{
    fs::File,
    io::Read,
    path::Path,
};

use anyhow::{ensure, Context, Result};
use rustix::fs::{self, Dir, Mode, OFlags};
use wisp_common::{valid_id, Manifest, MANIFEST, MAX_MANIFEST, POSTER};

pub struct Store {
    root: File,
}

pub struct Item {
    pub manifest: Manifest,
    pub media: File,
    pub poster: File,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let fd = fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("Open the published directory")?;
        Ok(Self { root: fd.into() })
    }

    pub fn get(&self, id: &str) -> Result<Item> {
        ensure!(valid_id(id), "Invalid share ID");
        let fd = fs::openat(
            &self.root,
            id,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let dir = File::from(fd);
        let manifest_file = regular(&dir, MANIFEST)?;
        ensure!(manifest_file.metadata()?.len() <= MAX_MANIFEST, "Manifest is too large");
        let mut data = Vec::new();
        manifest_file.take(MAX_MANIFEST + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= MAX_MANIFEST, "Manifest is too large");
        let manifest: Manifest = serde_json::from_slice(&data)?;
        manifest.validate(id)?;
        let media = regular(&dir, manifest.format.file_name())?;
        let poster = regular(&dir, POSTER)?;
        Ok(Item { manifest, media, poster })
    }

    pub fn public(&self) -> Result<Vec<Manifest>> {
        let mut items = Vec::new();
        for entry in Dir::read_from(&self.root)? {
            let entry = entry?;
            let Ok(id) = entry.file_name().to_str() else { continue };
            if let Ok(item) = self.get(id) {
                if item.manifest.visibility == wisp_common::Visibility::Public {
                    items.push(item.manifest);
                }
            }
        }
        items.sort_by(|a, b| b.captured_at.cmp(&a.captured_at).then_with(|| a.share_id.cmp(&b.share_id)));
        Ok(items)
    }
}

fn regular(dir: &File, path: &str) -> Result<File> {
    let fd = fs::openat(
        dir,
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let file = File::from(fd);
    let info = file.metadata()?;
    ensure!(info.is_file() && info.len() != 0, "Incomplete item");
    Ok(file)
}
