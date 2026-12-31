use super::*;
#[cfg(target_os = "linux")]
use std::collections::HashMap;

// 只在私有快照中递归，外部程序不会重新枚举用户目录或解释单个名称。
#[cfg(target_os = "linux")]
pub(super) struct Tree {
    pub root: File,
    owned: Vec<(PathBuf, u128, bool)>,
}

#[cfg(target_os = "linux")]
impl Drop for Tree {
    fn drop(&mut self) {
        for (p, id, dir) in self.owned.iter().rev() {
            let _ = linux::remove(p, *id, *dir);
        }
    }
}

#[cfg(target_os = "linux")]
impl Tree {
    pub fn build(stage: &Stage, files: &[FileItem], c: &Control) -> Result<Self> {
        c.begin("stage.rar_sources", None)?;
        let size = files.iter().fold(65536u64, |s, f| {
            s.saturating_add(f.size).saturating_add(4096)
        });
        check_space(stage.path(), size.saturating_mul(2))?;
        let guard = stage.checked_dir()?;
        let base = stage.path().join("inputs");
        linux::mkdir(guard.leaf(), &base)?;
        let root = linux::child(
            guard.leaf(),
            "inputs".as_ref(),
            &base,
            libc::O_DIRECTORY | libc::O_PATH,
        )?;
        let root_id = file_identity(&root, &base)?;
        let mut tree = Self {
            root,
            owned: vec![(base.clone(), root_id, true)],
        };
        let mut dirs = HashMap::from([(base.clone(), root_id)]);
        let mut buf = vec![0; 256 * 1024];
        for f in files {
            c.check()?;
            if f.path.contains('\\') || relative(&f.path)? != f.path {
                return Err(Error::option("inputs.name").at(&f.disk));
            }
            let target = base.join(&f.path);
            let parent = target.parent().unwrap();
            let dir = DirGuard::take(parent, false)?;
            let changed = || Error::msg(Code::Changed, "inputs.changed").at(&f.disk);
            if dirs.get(parent) != Some(&file_identity(dir.leaf(), parent)?) {
                return Err(changed());
            }
            let name = target.file_name().unwrap();
            if f.dir {
                linux::mkdir(dir.leaf(), &target)?;
                let sub =
                    linux::child(dir.leaf(), name, &target, libc::O_DIRECTORY | libc::O_PATH)?;
                let id = file_identity(&sub, &target)?;
                dirs.insert(target.clone(), id);
                tree.owned.push((target, id, true));
                continue;
            }
            let mut src = linux::open(&f.disk, libc::O_RDONLY | libc::O_NONBLOCK)?;
            let meta = src.metadata()?;
            if !meta.is_file()
                || file_identity(&src, &f.disk)? != f.source_id
                || meta.len() != f.size
            {
                return Err(changed());
            }
            let mut dst = linux::child(
                dir.leaf(),
                name,
                &target,
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            )?;
            tree.owned
                .push((target.clone(), file_identity(&dst, &target)?, false));
            let mut hash = Sha256::new();
            let mut left = f.size;
            while left != 0 {
                c.check()?;
                let len = left.min(buf.len() as u64) as usize;
                src.read_exact(&mut buf[..len])?;
                dst.write_all(&buf[..len])?;
                hash.update(&buf[..len]);
                left -= len as u64;
                c.update(|p| p.done += len as u64)?;
            }
            let expected: [u8; 32] = hash.finalize().into();
            use std::io::Seek;
            dst.rewind()?;
            if crate::extract::hash_open(&dst, c)? != expected
                || stamp(&f.disk)?.changed != f.source_change
            {
                return Err(changed());
            }
            dst.set_modified(meta.modified()?)?;
        }
        Ok(tree)
    }
}

/// Windows 上按路径复制来源。每一项都在复制前后核对身份与长度，
/// 暂存目录只留在本次任务的私有目录里。
#[cfg(windows)]
pub(super) struct Tree {
    pub root: PathBuf,
    owned: Vec<PathBuf>,
}

#[cfg(windows)]
impl Drop for Tree {
    fn drop(&mut self) {
        for p in self.owned.iter().rev() {
            let _ = fs::remove_file(p);
        }
    }
}

#[cfg(windows)]
impl Tree {
    pub fn build(stage: &Stage, files: &[FileItem], c: &Control) -> Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        c.begin("stage.rar_sources", None)?;
        let size = files.iter().fold(65536u64, |s, f| {
            s.saturating_add(f.size).saturating_add(4096)
        });
        check_space(stage.path(), size.saturating_mul(2))?;
        let base = stage.path().join("inputs");
        fs::create_dir(&base).map_err(|e| Error::io(e, &base))?;
        let mut tree = Self {
            root: base.clone(),
            owned: vec![base.clone()],
        };
        let mut buf = vec![0; 256 * 1024];
        for f in files {
            c.check()?;
            if f.path.contains('\\') || relative(&f.path)? != f.path {
                return Err(Error::option("inputs.name").at(&f.disk));
            }
            let target = base.join(&f.path);
            let changed = || Error::msg(Code::Changed, "inputs.changed").at(&f.disk);
            if f.dir {
                fs::create_dir_all(&target).map_err(|e| Error::io(e, &target))?;
                tree.owned.push(target);
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| Error::io(e, parent))?;
            }
            let (meta, source) = stamped_metadata(&f.disk)?;
            if !meta.is_file() || source.id != f.source_id || meta.len() != f.size {
                return Err(changed());
            }
            let mut src = File::options()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&f.disk)
                .map_err(|e| Error::io(e, &f.disk))?;
            if file_identity(&src, &f.disk)? != f.source_id {
                return Err(changed());
            }
            let mut dst = File::create_new(&target).map_err(|e| Error::io(e, &target))?;
            tree.owned.push(target.clone());
            let mut hash = Sha256::new();
            let mut left = f.size;
            while left != 0 {
                c.check()?;
                let len = left.min(buf.len() as u64) as usize;
                src.read_exact(&mut buf[..len])?;
                dst.write_all(&buf[..len])?;
                hash.update(&buf[..len]);
                left -= len as u64;
                c.update(|p| p.done += len as u64)?;
            }
            let expected: [u8; 32] = hash.finalize().into();
            dst.sync_all()?;
            drop(dst);
            if crate::extract::hash_open(&File::open(&target)?, c)? != expected
                || stamp(&f.disk)?.changed != f.source_change
            {
                return Err(changed());
            }
            let dst = File::options().write(true).open(&target)?;
            dst.set_modified(meta.modified()?)?;
        }
        Ok(tree)
    }
}
