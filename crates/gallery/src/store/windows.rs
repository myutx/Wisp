use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use anyhow::{ensure, Result};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::Dir;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub struct Directory(Dir);

impl Directory {
    pub fn open_root(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            // Keep the configured directory in place for capability-relative opens.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Self::from_file(file)
    }

    pub fn open_dir(&self, name: &str) -> Result<Self> {
        Self::from_file(self.0.open_dir_nofollow(name)?.into_std_file())
    }

    pub fn open_file(&self, name: &str) -> Result<File> {
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        let file = self.0.open_with(name, &options)?.into_std();
        ensure!(
            file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "The published file is a reparse point"
        );
        Ok(file)
    }

    pub fn names(&self) -> Result<impl Iterator<Item = Result<OsString>>> {
        Ok(self.0.entries()?.map(|entry| Ok(entry?.file_name())))
    }

    fn from_file(file: File) -> Result<Self> {
        let info = file.metadata()?;
        ensure!(
            info.is_dir() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "The published directory must be a regular directory"
        );
        Ok(Self(Dir::from_std_file(file)))
    }
}
