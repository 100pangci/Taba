//! Linux directory policy. Inspect supplied roots without creating them.
//! Only the application's own storage may be initialized on first use.
use super::*;
use std::{env, io, os::unix::fs::MetadataExt, path::Component};

#[derive(Clone, Copy)]
pub(crate) enum Area {
    Runtime,
    State,
    Edits,
    Temp,
    Cache,
}

impl Area {
    pub(crate) fn error(self, path: &Path, cause: Error) -> Error {
        let id = match self {
            Self::Runtime => "dir.runtime",
            Self::State => "dir.state",
            Self::Edits => "dir.edits",
            Self::Temp => "dir.temp",
            Self::Cache => "dir.cache",
        };
        let mut e = Error::msg(cause.code, id).at(path);
        if cause.path.is_some() {
            e.path.clone_from(&cause.path);
        }
        e.caused_by(cause)
    }

    pub(crate) fn configured(self, name: &str) -> Result<Option<PathBuf>> {
        let Some(raw) = env::var_os(name).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let path = PathBuf::from(raw);
        self.absolute(&path)?;
        Ok(Some(path.components().collect()))
    }

    fn absolute(self, path: &Path) -> Result<()> {
        if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
            return Err(self.error(path, Error::option("service.absolute")));
        }
        Ok(())
    }

    // Inspect each component before descending. A sticky system temp directory
    // may contain a user-owned child, but cannot itself serve as a private root.
    pub(crate) fn inspect(self, path: &Path, private: bool) -> Result<bool> {
        self.absolute(path)?;
        // SAFETY: geteuid takes no arguments.
        let uid = unsafe { libc::geteuid() };
        for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let m = match part.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(self.error(part, e.into())),
                Ok(m) => m,
            };
            let leaf = part == path;
            let reason = if m.is_symlink() {
                "dir.link"
            } else if !m.is_dir() {
                "dir.file"
            } else if m.uid() != uid && (leaf || (part.parent().is_some() && m.uid() != 0)) {
                "dir.owner"
            } else if (m.mode() & 0o022 != 0 && (leaf || m.mode() & 0o1000 == 0))
                || (leaf && private && m.mode() & 0o077 != 0)
            {
                "dir.mode"
            } else if leaf && m.mode() & 0o100 == 0 {
                "dir.access"
            } else {
                continue;
            };
            return Err(self.error(
                part,
                Error::localized(
                    Code::Permission,
                    reason,
                    [("mode", format!("{:04o}", m.mode() & 0o7777))],
                ),
            ));
        }
        Ok(true)
    }

    pub(crate) fn writable(self, path: &Path) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let raw = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| self.error(path, Error::option("service.absolute")))?;
        // SAFETY: raw is NUL-terminated and remains live through faccessat.
        if unsafe {
            libc::faccessat(
                libc::AT_FDCWD,
                raw.as_ptr(),
                libc::W_OK | libc::X_OK,
                libc::AT_EACCESS,
            )
        } != 0
        {
            return Err(self.error(path, io::Error::last_os_error().into()));
        }
        Ok(())
    }

    pub(crate) fn require(self, root: &Path) -> Result<()> {
        if !self.inspect(root, false)? {
            return Err(self.error(root, Error::msg(Code::NotFound, "paths.folder")));
        }
        Ok(())
    }

    pub(crate) fn private(self, path: PathBuf) -> Result<PathBuf> {
        if !self.inspect(&path, true)? {
            if matches!(self, Self::Runtime | Self::Temp) {
                // Never recreate an externally supplied runtime or temporary root.
                let parent = path
                    .parent()
                    .ok_or_else(|| Error::option("service.absolute"))?;
                let dir = DirGuard::take(parent, false).map_err(|e| self.error(parent, e))?;
                if let Err(e) = linux::mkdir(dir.leaf(), &path)
                    && e.code != Code::Conflict
                {
                    return Err(self.error(&path, e));
                }
            } else {
                linux::shared_directory(&path).map_err(|e| self.error(&path, e))?;
            }
            if !self.inspect(&path, true)? {
                return Err(self.error(&path, Error::msg(Code::Changed, "paths.identity")));
            }
        }
        Ok(path)
    }
}

pub(crate) fn state_path() -> Result<PathBuf> {
    let root = match Area::State.configured("XDG_STATE_HOME")? {
        Some(root) => root,
        None => {
            let home = Area::State
                .configured("HOME")?
                .ok_or_else(|| Error::option("dir.unset"))?;
            Area::State.require(&home)?;
            home.join(".local/state")
        }
    };
    Area::State.inspect(&root, false)?;
    let dir = root.join("taba");
    Area::State.inspect(&dir, true)?;
    Ok(dir)
}

pub(crate) fn runtime_root() -> Result<Option<PathBuf>> {
    let root = Area::Runtime.configured("XDG_RUNTIME_DIR")?;
    if let Some(path) = &root {
        Area::Runtime.require(path)?;
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn supplied_roots_and_private_children_have_different_requirements() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("runtime");
        let area = Area::Runtime;
        assert_eq!(area.require(&root).unwrap_err().code, Code::NotFound);
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        for (mode, usable, private) in [
            (0o700, true, true),
            (0o755, true, false),
            (0o500, true, true),
            (0o775, false, false),
            (0o600, false, false),
        ] {
            fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(area.require(&root).is_ok(), usable);
            assert_eq!(area.inspect(&root, true).is_ok(), private);
            assert_eq!(root.metadata().unwrap().mode() & 0o777, mode);
        }
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        let link = tmp.path().join("alias");
        symlink(&root, &link).unwrap();
        let file = tmp.path().join("file");
        fs::write(&file, b"").unwrap();
        for path in [link, file] {
            let e = area.private(path.join("taba")).unwrap_err();
            assert_eq!(e.code, Code::Permission);
            assert_eq!(e.path.as_deref(), path.to_str());
        }
        assert!(root.read_dir().unwrap().next().is_none());
        let app = area.private(root.join("taba")).unwrap();
        assert_eq!(app.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(root.metadata().unwrap().mode() & 0o777, 0o755);
    }
}
