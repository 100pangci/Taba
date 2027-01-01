use super::*;
use std::{
    cell::RefCell,
    ffi::{CString, OsStr},
    fs::{File, Metadata},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, fs::PermissionsExt},
    },
    path::Component,
};

#[path = "linux/render.rs"]
mod render;
use render::*;
#[path = "linux/store.rs"]
mod store;
use store::*;

const DESKTOP: &str = "applications/taba.desktop";
const DOLPHIN: &str = "kio/servicemenus/taba.desktop";
const SCRIPTS: [&str; 6] = [
    "nautilus/scripts/Taba/1 Open with Taba",
    "nautilus/scripts/Taba/2 Extract here",
    "nautilus/scripts/Taba/3 Extract to named folder",
    "nautilus/scripts/Taba/4 Extract files",
    "nautilus/scripts/Taba/5 Add to archive",
    "nautilus/scripts/Taba/6 Quick add",
];
const DIRECTORIES: [&str; 6] = [
    "applications",
    "kio",
    "kio/servicemenus",
    "nautilus",
    "nautilus/scripts",
    "nautilus/scripts/Taba",
];
const MAX_ENTRY: u64 = 1024 * 1024;

pub(super) struct Platform {
    data_home: PathBuf,
    token: RefCell<Option<String>>,
}

impl Platform {
    pub(super) fn new() -> Result<Self> {
        Self::at(data_home(
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )?)
    }

    fn at(data_home: PathBuf) -> Result<Self> {
        validate_path(&data_home)?;
        Ok(Self {
            data_home,
            token: RefCell::new(None),
        })
    }

    pub(super) fn context(&self) -> String {
        self.data_home.to_str().unwrap().to_owned()
    }

    pub(super) fn render(&self, exe: &Path, selection: &Selection) -> Result<Entries> {
        render_entries(exe, selection)
    }

    /// The transaction ledger must durably record this token before any replace call.
    pub(super) fn begin(&self, token: &str) -> Result<()> {
        if !valid_token(token) {
            return Err(changed());
        }
        *self.token.borrow_mut() = Some(token.to_owned());
        Ok(())
    }

    /// Only the exact stage for this transaction and registration id is considered.
    /// The caller must verify its complete content fingerprint and mode.
    pub(super) fn reclaim(
        &self,
        token: &str,
        id: &str,
        owned: impl Fn(&Entry) -> bool,
    ) -> Result<()> {
        if !valid_token(token) {
            return Err(changed());
        }
        let destination = self.destination(id)?;
        let Some(directory) =
            Directory::open(destination.parent().unwrap(), false, &self.data_home)?
        else {
            return Ok(());
        };
        let scratch = staging_name(token, id)?;
        directory.reclaim(&scratch, owned)
    }

    pub(super) fn legacy(&self, exe: &Path) -> Result<Entries> {
        let quoted = quote_desktop(exe)?;
        Ok([(
            DESKTOP.into(),
            Entry {
                data: format!(
                    "[Desktop Entry]\nType=Application\nName=Taba\nComment=压缩包管理器\nExec={quoted} --gui -- %f\nIcon=taba\nTerminal=false\nCategories=Utility;Archiving;\nMimeType=application/zip;application/x-7z-compressed;application/vnd.rar;application/x-rar;\n"
                )
                .into_bytes(),
                kind: 0o644,
            },
        )]
        .into())
    }

    pub(super) fn read(&self, id: &str) -> Result<Option<Entry>> {
        let destination = self.destination(id)?;
        let Some(directory) =
            Directory::open(destination.parent().unwrap(), false, &self.data_home)?
        else {
            return Ok(None);
        };
        directory.verify()?;
        let snapshot = directory.read(destination.file_name().unwrap())?;
        directory.verify()?;
        Ok(snapshot.map(|snapshot| snapshot.entry))
    }

    pub(super) fn replace(
        &self,
        id: &str,
        before: Option<&Entry>,
        after: Option<&Entry>,
    ) -> Result<()> {
        let destination = self.destination(id)?;
        for entry in before.into_iter().chain(after) {
            if entry.data.len() as u64 > MAX_ENTRY
                || !matches!(entry.kind, 0o600 | 0o640 | 0o644 | 0o755)
            {
                return Err(changed().at(&destination));
            }
        }
        if self.read(id)?.as_ref() != before {
            return Err(changed().at(&destination));
        }
        if before == after {
            return Ok(());
        }
        let Some(directory) = Directory::open(
            destination.parent().unwrap(),
            after.is_some(),
            &self.data_home,
        )?
        else {
            return Err(changed().at(&destination));
        };
        let token = self.token.borrow().clone();
        directory.replace(
            destination.file_name().unwrap(),
            id,
            before,
            after,
            token.as_deref(),
        )
    }

    pub(super) fn missing_parents(&self, entries: &Entries) -> Result<BTreeSet<String>> {
        self.parents(entries)?
            .into_iter()
            .filter_map(|id| {
                let checked = (|| {
                    let path = self.directory_path(&id)?;
                    Ok(Directory::open(&path, false, &self.data_home)?.is_none())
                })();
                match checked {
                    Ok(true) => Some(Ok(id)),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .collect()
    }

    pub(super) fn parents(&self, entries: &Entries) -> Result<BTreeSet<String>> {
        let mut planned = BTreeSet::new();
        for id in entries.keys() {
            let destination = self.destination(id)?;
            for ancestor in destination.parent().unwrap().ancestors() {
                if !ancestor.starts_with(&self.data_home) {
                    break;
                }
                planned.insert(self.directory_id(ancestor)?);
            }
        }
        Ok(planned)
    }

    pub(super) fn prune(&self, created: &BTreeSet<String>) -> Result<()> {
        let mut directories = Vec::new();
        for id in created {
            let path = self.directory_path(id)?;
            if let Some(directory) = Directory::open(&path, false, &self.data_home)? {
                directory.verify()?;
                directories.push(path);
            }
        }
        directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        for path in directories {
            remove_empty_directory(&path, &self.data_home)?;
        }
        Ok(())
    }

    pub(super) fn notify(&self) -> Result<()> {
        use std::{
            process::Stdio,
            time::{Duration, Instant},
        };
        let applications = self.data_home.join("applications");
        let Some(directory) = Directory::open(&applications, false, &self.data_home)? else {
            return Ok(());
        };
        directory.verify()?;
        directory.check_cache()?;
        let utility = Path::new("/usr/bin/update-desktop-database");
        executable_file(utility)?;
        let mut command = std::process::Command::new(utility);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("HOME", &self.data_home)
            .env("XDG_DATA_HOME", &self.data_home)
            .current_dir("/")
            .arg(directory.external_anchor())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|error| Error::io(error, utility))?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return directory.verify(),
                Ok(Some(_)) => return Err(unavailable().at(utility)),
                Ok(None) if started.elapsed() < Duration::from_secs(2) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                result => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return match result {
                        Err(error) => Err(Error::io(error, utility)),
                        _ => Err(unavailable().at(utility)),
                    };
                }
            }
        }
    }

    fn destination(&self, id: &str) -> Result<PathBuf> {
        if id == DESKTOP || id == DOLPHIN || SCRIPTS.contains(&id) {
            Ok(self.data_home.join(id))
        } else {
            Err(changed())
        }
    }

    fn directory_id(&self, path: &Path) -> Result<String> {
        if path == self.data_home {
            return Ok(".".into());
        }
        if let Ok(relative) = path.strip_prefix(&self.data_home)
            && let Some(relative) = relative.to_str()
            && DIRECTORIES.contains(&relative)
        {
            return Ok(relative.into());
        }
        Err(changed().at(path))
    }

    fn directory_path(&self, id: &str) -> Result<PathBuf> {
        if id == "." {
            return Ok(self.data_home.clone());
        }
        if DIRECTORIES.contains(&id) {
            return Ok(self.data_home.join(id));
        }
        Err(changed())
    }
}

fn valid_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn data_home(data: Option<&OsStr>, home: Option<&OsStr>) -> Result<PathBuf> {
    let path = if let Some(data) = data.filter(|value| !value.is_empty()) {
        PathBuf::from(data)
    } else {
        let home = home
            .filter(|value| !value.is_empty())
            .ok_or_else(unavailable)?;
        let home = Path::new(home);
        validate_path(home)?;
        home.join(".local/share")
    };
    validate_path(&path)?;
    Ok(path)
}

fn validate_path(path: &Path) -> Result<&str> {
    let text = path.to_str().ok_or_else(unavailable)?;
    if !path.is_absolute()
        || path.file_name().is_none()
        || text
            .chars()
            .any(|character| matches!(character, '\0' | '\n' | '\r' | '\t'))
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(unavailable().at(path));
    }
    Ok(text)
}

fn executable_file(path: &Path) -> Result<()> {
    let metadata = fs::metadata(path).map_err(|_| unavailable().at(path))?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        return Err(unavailable().at(path));
    }
    Ok(())
}

fn script_id(action: Action) -> &'static str {
    SCRIPTS[action.index()]
}

fn changed() -> Error {
    Error::msg(Code::Changed, "integration.changed")
}

fn unavailable() -> Error {
    Error::msg(Code::Unsupported, "integration.unavailable")
}

#[cfg(test)]
#[path = "linux/tests.rs"]
mod tests;
