use super::*;

pub(super) struct Directory {
    handles: Vec<File>,
    names: Vec<CString>,
    path: PathBuf,
}

pub(super) struct Snapshot {
    file: File,
    pub(super) entry: Entry,
}

struct Scratch<'directory> {
    directory: &'directory Directory,
    name: CString,
    file: File,
}

impl Directory {
    pub(super) fn open(path: &Path, create: bool, data_home: &Path) -> Result<Option<Self>> {
        let mut directory = Self {
            handles: vec![File::open("/")?],
            names: Vec::new(),
            path: PathBuf::from("/"),
        };
        for part in path.components() {
            let Component::Normal(part) = part else {
                if part == Component::RootDir {
                    continue;
                }
                return Err(changed().at(path));
            };
            let name = name(part)?;
            directory.path.push(part);
            let mut created = false;
            let opened = match open_at(directory.leaf(), &name, libc::O_DIRECTORY | libc::O_RDONLY)
            {
                Ok(Some(file)) => file,
                Ok(None) if create => {
                    directory.verify()?;
                    if unsafe { libc::mkdirat(directory.leaf().as_raw_fd(), name.as_ptr(), 0o700) }
                        != 0
                    {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(Error::io(error, &directory.path));
                        }
                    } else {
                        created = true;
                        directory.leaf().sync_all()?;
                    }
                    open_at(directory.leaf(), &name, libc::O_DIRECTORY | libc::O_RDONLY)
                        .map_err(|error| store_error(error, &directory.path))?
                        .ok_or_else(|| changed().at(&directory.path))?
                }
                Ok(None) => return Ok(None),
                Err(error) => return Err(store_error(error, &directory.path)),
            };
            let metadata = opened
                .metadata()
                .map_err(|error| Error::io(error, &directory.path))?;
            if !metadata.is_dir()
                || ((created || directory.path.starts_with(data_home))
                    && (metadata.uid() != unsafe { libc::geteuid() }
                        || metadata.mode() & 0o022 != 0))
            {
                return Err(changed().at(&directory.path));
            }
            directory.handles.push(opened);
            directory.names.push(name);
        }
        directory.verify()?;
        Ok(Some(directory))
    }

    fn leaf(&self) -> &File {
        self.handles.last().unwrap()
    }

    pub(super) fn external_anchor(&self) -> PathBuf {
        PathBuf::from(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            self.leaf().as_raw_fd()
        ))
    }

    fn anchor(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.leaf().as_raw_fd()))
    }

    pub(super) fn verify(&self) -> Result<()> {
        for (index, name) in self.names.iter().enumerate() {
            let current = open_at(&self.handles[index], name, libc::O_DIRECTORY | libc::O_PATH)
                .map_err(|error| store_error(error, &self.path))?
                .ok_or_else(|| changed().at(&self.path))?;
            if !same_inode(&current.metadata()?, &self.handles[index + 1].metadata()?) {
                return Err(changed().at(&self.path));
            }
        }
        Ok(())
    }

    pub(super) fn check_cache(&self) -> Result<()> {
        let cache = name(OsStr::new("mimeinfo.cache"))?;
        let path = self.path.join("mimeinfo.cache");
        let Some(file) = open_at(self.leaf(), &cache, libc::O_RDONLY | libc::O_NONBLOCK)
            .map_err(|error| store_error(error, &path))?
        else {
            return Ok(());
        };
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != unsafe { libc::geteuid() }
            || !matches!(metadata.mode() & 0o7777, 0o600 | 0o640 | 0o644 | 0o755)
        {
            return Err(changed().at(path));
        }
        check_attributes(&file, &path)
    }

    pub(super) fn read(&self, leaf: &OsStr) -> Result<Option<Snapshot>> {
        self.read_name(&name(leaf)?)
    }

    fn exists(&self, name: &CString) -> Result<bool> {
        open_at(self.leaf(), name, libc::O_PATH)
            .map(|entry| entry.is_some())
            .map_err(|error| store_error(error, &self.path))
    }

    pub(super) fn reclaim(&self, name: &CString, owned: impl Fn(&Entry) -> bool) -> Result<()> {
        let path = self.path.join(OsStr::from_bytes(name.as_bytes()));
        self.verify()?;
        if !self.exists(name)? {
            return self.verify();
        }
        let captured = self.read_name(name)?.ok_or_else(|| changed().at(&path))?;
        if !owned(&captured.entry) {
            return Err(changed().at(&path));
        }
        self.unlink_snapshot(name, &captured)?;
        self.leaf()
            .sync_all()
            .map_err(|error| Error::io(error, &path))?;
        self.verify()
    }

    fn read_name(&self, name: &CString) -> Result<Option<Snapshot>> {
        let path = self.path.join(OsStr::from_bytes(name.as_bytes()));
        let Some(mut file) = open_at(self.leaf(), name, libc::O_RDONLY | libc::O_NONBLOCK)
            .map_err(|error| store_error(error, &path))?
        else {
            return Ok(None);
        };
        let before = file.metadata().map_err(|error| Error::io(error, &path))?;
        if !before.is_file()
            || before.nlink() != 1
            || before.uid() != unsafe { libc::geteuid() }
            || !matches!(before.mode() & 0o7777, 0o600 | 0o640 | 0o644 | 0o755)
            || before.len() > MAX_ENTRY
        {
            return Err(changed().at(path));
        }
        check_attributes(&file, &path)?;
        let mut data = Vec::with_capacity(before.len() as usize);
        Read::by_ref(&mut file)
            .take(MAX_ENTRY + 1)
            .read_to_end(&mut data)
            .map_err(|error| Error::io(error, &path))?;
        let after = file.metadata()?;
        let named = open_at(self.leaf(), name, libc::O_PATH)
            .map_err(|error| store_error(error, &path))?
            .ok_or_else(|| changed().at(&path))?;
        if data.len() as u64 > MAX_ENTRY
            || !same_metadata(&before, &after)
            || !same_metadata(&after, &named.metadata()?)
        {
            return Err(changed().at(path));
        }
        Ok(Some(Snapshot {
            file,
            entry: Entry {
                data,
                kind: after.mode() & 0o7777,
            },
        }))
    }

    pub(super) fn replace(
        &self,
        leaf: &OsStr,
        id: &str,
        before: Option<&Entry>,
        after: Option<&Entry>,
        token: Option<&str>,
    ) -> Result<()> {
        let destination = self.path.join(leaf);
        let path = destination.as_path();
        let target = name(leaf)?;
        self.verify()?;
        let original = self.read_name(&target)?;
        if original.as_ref().map(|snapshot| &snapshot.entry) != before {
            return Err(changed().at(path));
        }
        let mut scratch = Scratch::new(self, token, id, path)?;
        if let Some(after) = after {
            scratch
                .file
                .write_all(&after.data)
                .map_err(|error| Error::io(error, path))?;
            scratch
                .file
                .set_permissions(fs::Permissions::from_mode(after.kind))?;
            scratch.file.sync_all()?;
            self.verify()?;
            let staged = self.read_name(&scratch.name)?;
            if staged
                .as_ref()
                .is_none_or(|snapshot| snapshot.entry != *after)
                || !self.names_file(&scratch.name, &scratch.file)?
            {
                return Err(changed().at(path));
            }
            let current = self.read_name(&target)?;
            if !same_snapshot(current.as_ref(), original.as_ref())? {
                return Err(changed().at(path));
            }
            let flags = if before.is_some() {
                libc::RENAME_EXCHANGE
            } else {
                libc::RENAME_NOREPLACE
            };
            rename(self.leaf(), &scratch.name, self.leaf(), &target, flags)
                .map_err(|error| store_error(error, path))?;
            let checked = (|| {
                self.verify()?;
                let published = self.read_name(&target)?;
                if published
                    .as_ref()
                    .is_none_or(|snapshot| snapshot.entry != *after)
                    || !self.names_file(&target, &scratch.file)?
                {
                    return Err(changed().at(path));
                }
                if before.is_some() {
                    let captured = self.read_name(&scratch.name)?;
                    if !same_snapshot(captured.as_ref(), original.as_ref())? {
                        return Err(changed().at(path));
                    }
                }
                self.leaf().sync_all()?;
                Ok(())
            })();
            if let Err(error) = checked {
                if self.names_file(&target, &scratch.file).unwrap_or(false) {
                    let flags = if before.is_some() {
                        libc::RENAME_EXCHANGE
                    } else {
                        libc::RENAME_NOREPLACE
                    };
                    let _ = rename(self.leaf(), &target, self.leaf(), &scratch.name, flags);
                }
                return Err(error);
            }
            if let Some(original) = original
                && let Err(error) = self.unlink_snapshot(&scratch.name, &original)
            {
                if self.names_file(&target, &scratch.file).unwrap_or(false) {
                    let _ = rename(
                        self.leaf(),
                        &target,
                        self.leaf(),
                        &scratch.name,
                        libc::RENAME_EXCHANGE,
                    );
                }
                return Err(error);
            }
        } else {
            scratch.vacate()?;
            self.verify()?;
            rename(
                self.leaf(),
                &target,
                self.leaf(),
                &scratch.name,
                libc::RENAME_NOREPLACE,
            )
            .map_err(|error| store_error(error, path))?;
            let checked = (|| {
                self.verify()?;
                let captured = self.read_name(&scratch.name)?;
                if !same_snapshot(captured.as_ref(), original.as_ref())?
                    || self.read_name(&target)?.is_some()
                {
                    return Err(changed().at(path));
                }
                self.leaf().sync_all()?;
                Ok(())
            })();
            if let Err(error) = checked {
                let _ = rename(
                    self.leaf(),
                    &scratch.name,
                    self.leaf(),
                    &target,
                    libc::RENAME_NOREPLACE,
                );
                return Err(error);
            }
            if let Err(error) = self.unlink_snapshot(&scratch.name, original.as_ref().unwrap()) {
                let _ = rename(
                    self.leaf(),
                    &scratch.name,
                    self.leaf(),
                    &target,
                    libc::RENAME_NOREPLACE,
                );
                return Err(error);
            }
        }
        self.leaf()
            .sync_all()
            .map_err(|error| Error::io(error, path))?;
        self.verify()
    }

    fn names_file(&self, name: &CString, file: &File) -> Result<bool> {
        Ok(open_at(self.leaf(), name, libc::O_PATH)
            .map_err(|error| store_error(error, &self.path))?
            .is_some_and(|current| {
                current
                    .metadata()
                    .ok()
                    .zip(file.metadata().ok())
                    .is_some_and(|(current, expected)| same_inode(&current, &expected))
            }))
    }

    fn unlink_snapshot(&self, name: &CString, expected: &Snapshot) -> Result<()> {
        self.verify()?;
        let current = self.read_name(name)?;
        if !same_snapshot(current.as_ref(), Some(expected))? {
            return Err(changed().at(self.path.join(OsStr::from_bytes(name.as_bytes()))));
        }
        self.verify()?;
        if !self.names_file(name, &expected.file)? {
            return Err(changed().at(self.path.join(OsStr::from_bytes(name.as_bytes()))));
        }
        unlink(self.leaf(), name, false).map_err(|error| store_error(error, &self.path))
    }
}

pub(super) fn staging_name(token: &str, id: &str) -> Result<CString> {
    if !valid_token(token) {
        return Err(changed());
    }
    let digest = crate::sha256_hex(id.as_bytes());
    CString::new(format!(".taba-integration-{token}-{}", &digest[..16])).map_err(|_| changed())
}

impl<'directory> Scratch<'directory> {
    fn new(
        directory: &'directory Directory,
        token: Option<&str>,
        id: &str,
        path: &Path,
    ) -> Result<Self> {
        directory.verify()?;
        let (file, name) = if let Some(token) = token {
            let name = staging_name(token, id)?;
            if directory.exists(&name)? {
                return Err(changed().at(path));
            }
            let flags =
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let descriptor = unsafe {
                libc::openat(
                    directory.leaf().as_raw_fd(),
                    name.as_ptr(),
                    flags,
                    0o600 as libc::c_uint,
                )
            };
            if descriptor < 0 {
                return Err(store_error(io::Error::last_os_error(), path));
            }
            (unsafe { File::from_raw_fd(descriptor) }, name)
        } else {
            let temporary = tempfile::Builder::new()
                .prefix(".taba-integration-")
                .tempfile_in(directory.anchor())
                .map_err(|error| Error::io(error, &directory.path))?;
            let (file, path) = temporary
                .keep()
                .map_err(|error| Error::io(error.error, &directory.path))?;
            (file, name(path.file_name().unwrap())?)
        };
        Ok(Self {
            directory,
            name,
            file,
        })
    }

    fn vacate(&self) -> Result<()> {
        if !self.directory.names_file(&self.name, &self.file)? {
            return Err(changed().at(&self.directory.path));
        }
        unlink(self.directory.leaf(), &self.name, false)
            .map_err(|error| store_error(error, &self.directory.path))
    }
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        if self
            .directory
            .names_file(&self.name, &self.file)
            .unwrap_or(false)
        {
            let _ = unlink(self.directory.leaf(), &self.name, false);
        }
    }
}

pub(super) fn remove_empty_directory(path: &Path, data_home: &Path) -> Result<()> {
    let Some(directory) = Directory::open(path, false, data_home)? else {
        return Ok(());
    };
    let metadata = directory.leaf().metadata()?;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
        return Err(changed().at(path));
    }
    directory.verify()?;
    let parent = &directory.handles[directory.handles.len() - 2];
    let name = directory.names.last().unwrap();
    match unlink(parent, name, true) {
        Ok(()) => parent.sync_all().map_err(|error| Error::io(error, path)),
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST)) => {
            Ok(())
        }
        Err(error) => Err(store_error(error, path)),
    }
}

fn same_inode(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn same_metadata(left: &Metadata, right: &Metadata) -> bool {
    same_inode(left, right)
        && left.mode() == right.mode()
        && left.uid() == right.uid()
        && left.gid() == right.gid()
        && left.nlink() == right.nlink()
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

fn same_snapshot(left: Option<&Snapshot>, right: Option<&Snapshot>) -> Result<bool> {
    match (left, right) {
        (None, None) => Ok(true),
        (Some(left), Some(right)) => Ok(left.entry == right.entry
            && same_inode(&left.file.metadata()?, &right.file.metadata()?)),
        _ => Ok(false),
    }
}

fn check_attributes(file: &File, path: &Path) -> Result<()> {
    let mut names = [0u8; 4096];
    let length =
        unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
    if length < 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ENOTSUP) {
            Ok(())
        } else {
            Err(changed().at(path))
        };
    }
    if names[..length as usize]
        .split(|byte| *byte == 0)
        .any(|name| !name.is_empty() && name != b"security.selinux")
    {
        return Err(changed().at(path));
    }
    Ok(())
}

fn name(value: &OsStr) -> Result<CString> {
    if value.as_bytes().contains(&b'/') || matches!(value.as_bytes(), b"" | b"." | b"..") {
        return Err(changed());
    }
    CString::new(value.as_bytes()).map_err(|_| changed())
}

fn open_at(parent: &File, name: &CString, flags: i32) -> io::Result<Option<File>> {
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(error)
        };
    }
    Ok(Some(unsafe { File::from_raw_fd(descriptor) }))
}

fn rename(
    source: &File,
    from: &CString,
    destination: &File,
    to: &CString,
    flags: u32,
) -> io::Result<()> {
    if unsafe {
        libc::renameat2(
            source.as_raw_fd(),
            from.as_ptr(),
            destination.as_raw_fd(),
            to.as_ptr(),
            flags,
        )
    } != 0
    {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn unlink(parent: &File, name: &CString, directory: bool) -> io::Result<()> {
    if unsafe {
        libc::unlinkat(
            parent.as_raw_fd(),
            name.as_ptr(),
            if directory { libc::AT_REMOVEDIR } else { 0 },
        )
    } != 0
    {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn store_error(error: io::Error, path: &Path) -> Error {
    match error.raw_os_error() {
        Some(
            libc::ELOOP | libc::ENOTDIR | libc::EISDIR | libc::EEXIST | libc::ENXIO | libc::ENODEV,
        ) => changed().at(path),
        Some(libc::ENOSYS | libc::ENOTSUP) => unavailable().at(path),
        _ => Error::io(error, path),
    }
}
