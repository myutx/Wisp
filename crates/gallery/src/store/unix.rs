use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::unix::ffi::OsStrExt,
    path::Path,
};

use anyhow::Result;
use rustix::fs::{self, Dir, Mode, OFlags};

pub struct Directory(File);

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

impl Directory {
    pub fn open_root(path: &Path) -> Result<Self> {
        Ok(Self(fs::open(path, DIRECTORY_FLAGS, Mode::empty())?.into()))
    }

    pub fn open_dir(&self, name: &str) -> Result<Self> {
        Ok(Self(
            fs::openat(&self.0, name, DIRECTORY_FLAGS, Mode::empty())?.into(),
        ))
    }

    pub fn open_file(&self, name: &str) -> Result<File> {
        Ok(fs::openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into())
    }

    pub fn names(&self) -> Result<impl Iterator<Item = Result<OsString>>> {
        Ok(Dir::read_from(&self.0)?.map(|entry| {
            let entry = entry?;
            Ok(OsStr::from_bytes(entry.file_name().to_bytes()).to_os_string())
        }))
    }
}
