//! Version-bound, read-only file access. A compressed member gets one
//! budgeted scratch layer, never an edit checkout or a persistent password.
mod picture;
mod text;
pub use picture::*;
pub use text::*;

use crate::{
    Archive, Code, Control, Error, Result, Stamp, compound::Backing, hex_lower, normal,
    open_snapshot, reparse, stamp, stamped_metadata,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const MAX_STAGED: u64 = 1 << 30;
pub const CONFIRM_STAGE: u64 = 8 << 20;

enum Input {
    Disk(PathBuf),
    Entry {
        archive: Arc<Archive>,
        layer: Box<Backing>,
    },
}

pub struct Viewer {
    name: String,
    version: Stamp,
    input: Input,
    text_index: std::sync::Mutex<text::TextIndex>,
}

impl Viewer {
    pub fn disk(path: &Path, c: &Control) -> Result<Self> {
        c.check()?;
        let path = normal(path)?;
        let (metadata, version) = stamped_metadata(&path)?;
        if !metadata.is_file() || reparse(&metadata) {
            return Err(Error::option("preview.regular").at(path));
        }
        c.check()?;
        Ok(Self {
            name: path.display().to_string(),
            version,
            text_index: Default::default(),
            input: Input::Disk(path),
        })
    }

    pub fn entry(
        archive: Arc<Archive>,
        path: &str,
        password: Option<&str>,
        c: &Control,
    ) -> Result<Self> {
        archive.check_source_with(c)?;
        let member = archive.member(path, c)?;
        if member.size.is_some_and(|n| n > MAX_STAGED) {
            return Err(Error::msg(Code::Limit, "viewer.limit").at(path));
        }
        let mut layer = archive.stage_member(member, Some(MAX_STAGED), password, c)?;
        layer.pin(member)?;
        c.check()?;
        Ok(Self {
            name: member.path.clone(),
            version: layer.stamp.clone(),
            text_index: Default::default(),
            input: Input::Entry {
                archive,
                layer: Box::new(layer),
            },
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn size(&self) -> u64 {
        self.version.size
    }
    pub fn staged(&self) -> bool {
        matches!(self.input, Input::Entry { .. })
    }

    pub(super) fn read_checked<T>(
        &self,
        c: &Control,
        f: impl FnOnce(&mut File) -> Result<T>,
    ) -> Result<T> {
        c.check()?;
        let (path, mut file) = match &self.input {
            Input::Disk(path) => (path, open_snapshot(path, &self.version)?),
            Input::Entry { archive, layer } => {
                archive.check_source_with(c)?;
                (&layer.part, layer.open()?)
            }
        };
        let result = f(&mut file);
        c.check()?;
        if stamp(path)? != self.version {
            return Err(Error::msg(Code::Changed, "engine.changed").at(&self.name));
        }
        if let Input::Entry { archive, layer } = &self.input {
            archive.check_source_with(c)?;
            layer.open()?;
        }
        result
    }

    /// Only a display default. Hex and explicit content encodings always
    /// override this sample, independently of the archive name encoding.
    pub fn looks_binary(&self, c: &Control) -> Result<bool> {
        self.read_checked(c, |file| {
            let mut buf = [0; 8192];
            let count = file.read(&mut buf)?;
            let sample = &buf[..count];
            Ok(encoding_rs::Encoding::for_bom(sample).is_none()
                && (sample.contains(&0)
                    || sample
                        .iter()
                        .filter(|&&v| v < 32 && !matches!(v, 9 | 10 | 13))
                        .take(5)
                        .count()
                        == 5))
        })
    }

    pub fn checksums(&self, c: &Control) -> Result<Checksums> {
        self.read_checked(c, |file| {
            c.begin("stage.checksums", Some(self.size()))?;
            let mut crc = crc32fast::Hasher::new();
            let mut md5 = md5::Md5::new();
            let mut sha = Sha256::new();
            let mut buf = vec![0; 256 * 1024];
            let mut total = 0;
            while total < self.size() {
                c.check()?;
                let take = (self.size() - total).min(buf.len() as u64) as usize;
                let n = file.read(&mut buf[..take])?;
                if n == 0 {
                    return Err(Error::msg(Code::Changed, "engine.changed").at(&self.name));
                }
                crc.update(&buf[..n]);
                md5.update(&buf[..n]);
                sha.update(&buf[..n]);
                total += n as u64;
                c.update(|p| {
                    p.bytes = p.bytes.saturating_add(n as u64);
                    p.done = total;
                })?;
            }
            Ok(Checksums {
                crc32: format!("{:08x}", crc.finalize()),
                md5: hex_lower(&md5.finalize()),
                sha256: hex_lower(&sha.finalize()),
            })
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Checksums {
    pub crc32: String,
    pub md5: String,
    pub sha256: String,
}
impl Checksums {
    pub fn matches(&self, reference: &str) -> Result<bool> {
        let reference = reference.trim();
        let bad = || Error::option("viewer.bad_digest");
        if !reference.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let actual = match reference.len() {
            8 => &self.crc32,
            32 => &self.md5,
            64 => &self.sha256,
            _ => return Err(bad()),
        };
        Ok(actual.eq_ignore_ascii_case(reference))
    }
}
