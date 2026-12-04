use std::{
    fs::File,
    io::Read,
    path::Path,
};

use anyhow::{ensure, Context, Result};
use wisp_common::{valid_id, Manifest, MANIFEST, MAX_MANIFEST, POSTER};

#[cfg(unix)]
#[path = "store/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "store/windows.rs"]
mod platform;

use platform::Directory;

pub struct Store {
    root: Directory,
}

pub struct Item {
    pub manifest: Manifest,
    pub media: File,
    pub poster: File,
    directory: Directory,
}

impl Item {
    pub fn open_rendition(&self, height: u16) -> Result<File> {
        let rendition = self.manifest.renditions.iter().find(|rendition| rendition.height == height)
            .context("This quality is not published")?;
        regular(&self.directory, &rendition.file_name())
    }

    pub fn available_qualities(&self) -> Vec<u16> {
        self.manifest.renditions.iter()
            .filter(|rendition| regular(&self.directory, &rendition.file_name()).is_ok())
            .map(|rendition| rendition.height)
            .collect()
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let root = Directory::open_root(path).context("Open the published directory")?;
        Ok(Self { root })
    }

    pub fn get(&self, id: &str) -> Result<Item> {
        ensure!(valid_id(id), "Invalid share ID");
        let dir = self.root.open_dir(id)?;
        let manifest_file = regular(&dir, MANIFEST)?;
        ensure!(manifest_file.metadata()?.len() <= MAX_MANIFEST, "Manifest is too large");
        let mut data = Vec::new();
        manifest_file.take(MAX_MANIFEST + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= MAX_MANIFEST, "Manifest is too large");
        let manifest: Manifest = serde_json::from_slice(&data)?;
        manifest.validate(id)?;
        let media = regular(&dir, manifest.format.file_name())?;
        let poster = regular(&dir, POSTER)?;
        Ok(Item { manifest, media, poster, directory: dir })
    }

    pub fn public(&self) -> Result<Vec<Manifest>> {
        let mut items = Vec::new();
        for name in self.root.names()? {
            let name = name?;
            let Some(id) = name.to_str() else { continue };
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

fn regular(dir: &Directory, path: &str) -> Result<File> {
    let file = dir.open_file(path)?;
    let info = file.metadata()?;
    ensure!(info.is_file() && info.len() != 0, "Incomplete item");
    Ok(file)
}
