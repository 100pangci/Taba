//! Only a verified disposable *reader* can opt into crash cleanup.
//! No path, source name, password or archive data is stored in the record.
//! Never walk arbitrary temp directories, transaction backups or edits.
use super::*;
use std::{io::Read, sync::Once};

const PIN: &str = "reader.lock";
const RECORD: &str = "reader-v1.json";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    directory: u128,
    index: Option<u32>,
    payload: Stamp,
    note: Stamp,
    pin: Stamp,
}
impl Record {
    fn name(&self) -> String {
        self.index
            .map_or_else(|| "inner.tar".into(), |n| n.to_string())
    }

    fn verify(&self, dir: &Path, revision: &Stamp) -> Result<()> {
        let name = self.name();
        if stamp(dir)?.id != self.directory
            || stamp(&dir.join(&name))? != self.payload
            || stamp(&dir.join(NOTICE))? != self.note
            || stamp(&dir.join(PIN))? != self.pin
            || stamp(&dir.join(RECORD))? != *revision
        {
            return Err(changed(dir));
        }
        for item in fs::read_dir(dir)? {
            let file = item?.file_name();
            if file != PIN && file != RECORD && file != NOTICE && file != name.as_str() {
                return Err(changed(dir));
            }
        }
        Ok(())
    }
}

fn root() -> PathBuf {
    #[cfg(target_os = "linux")]
    // SAFETY: no arguments or memory access.
    let name = format!("taba-layers-{}", unsafe { libc::geteuid() });
    #[cfg(not(target_os = "linux"))]
    let name = "Taba-Layers";
    std::env::temp_dir().join(name)
}

impl Stage {
    pub(crate) fn reading() -> Result<Self> {
        Self::sweep_layers();
        let root = root();
        #[cfg(target_os = "linux")]
        {
            use crate::directories::Area;
            Area::Temp.private(root.clone())?;
            Self::open(&root).map_err(|e| Area::Temp.error(&root, e))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _private = edit::private(&root, true)?;
            Self::open(&root)
        }
    }

    pub(crate) fn sweep_layers() {
        static CHECK: Once = Once::new();
        CHECK.call_once(|| {
            let root = root();
            #[cfg(target_os = "linux")]
            if !matches!(
                crate::directories::Area::Temp.inspect(&root, true),
                Ok(true)
            ) {
                return;
            }
            if let Ok(_private) = edit::private(&root, false)
                && let Ok(entries) = fs::read_dir(&root)
            {
                for dir in entries.take(1024).flatten() {
                    let _ = reap(&dir.path());
                }
            }
        });
    }

    /// Called only after the complete payload has been decoded and validated.
    /// Hold the pin from before the record is visible through final release.
    pub(crate) fn pin_layer(&mut self, index: Option<u32>, payload: &Stamp) -> Result<()> {
        let pin = self.dir.join(PIN);
        drop(self.create(&pin)?);
        self.seal(&pin)?;
        let lease = self.open_owned(&pin, false)?;
        lease.try_lock().map_err(|_| changed(&pin))?;
        let record = Record {
            directory: self.id,
            index,
            payload: payload.clone(),
            note: stamp(&self.dir.join(NOTICE))?,
            pin: stamp(&pin)?,
        };
        let part = self.dir.join(record.name());
        self.seal(&part)?;
        self.open_owned(&part, false)?;
        self.open_owned(&self.dir.join(NOTICE), false)?;
        let path = self.dir.join(RECORD);
        let bytes = serde_json::to_vec(&record).map_err(|_| changed(&path))?;
        self.create(&path)?.write_all(&bytes)?;
        self.seal(&path)?;
        record.verify(&self.dir, &stamp(&path)?)?;
        self.reader = Some(lease);
        Ok(())
    }
}

fn reap(dir: &Path) -> Result<()> {
    if !Stage::marked(dir) {
        return Ok(());
    }
    let guard = edit::private(dir, false)?;
    let pin = dir.join(PIN);
    let held = open_snapshot(&pin, &stamp(&pin)?)?;
    if held.try_lock().is_err() {
        return Ok(());
    }
    let path = dir.join(RECORD);
    let revision = stamp(&path)?;
    if revision.size > 4096 {
        return Err(changed(dir));
    }
    let mut data = Vec::new();
    open_snapshot(&path, &revision)?
        .take(4097)
        .read_to_end(&mut data)?;
    let r: Record = serde_json::from_slice(&data).map_err(|_| changed(dir))?;
    r.verify(dir, &revision)?;
    if file_identity(&held, &pin)? != r.pin.id {
        return Err(changed(dir));
    }
    #[cfg(target_os = "linux")]
    let idle = FileLease::idle(&dir.join(r.name()), &r.payload)?;
    let clean = |folder: &Path| {
        r.verify(folder, &revision)?;
        #[cfg(target_os = "linux")]
        idle.check()?;
        if !remove_verified(&folder.join(r.name()), r.payload.id, false)
            || !remove_verified(&folder.join(RECORD), revision.id, false)
        {
            return Err(changed(folder));
        }
        drop(held);
        if !remove_verified(&folder.join(PIN), r.pin.id, false)
            || !remove_verified(&folder.join(NOTICE), r.note.id, false)
            || !remove_verified(folder, r.directory, true)
        {
            return Err(changed(folder));
        }
        Ok(())
    };
    #[cfg(target_os = "linux")]
    return edit::isolate_private(dir, &guard, clean);
    #[cfg(not(target_os = "linux"))]
    {
        drop(guard);
        clean(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, index: Option<u32>) -> Stage {
        let _private = edit::private(root, true).unwrap();
        let mut stage = Stage::open(root).unwrap();
        let name = index.map_or_else(|| "inner.tar".into(), |i| i.to_string());
        let path = stage.path().join(name);
        stage.create(&path).unwrap().write_all(b"payload").unwrap();
        stage.seal(&path).unwrap();
        stage.pin_layer(index, &stamp(&path).unwrap()).unwrap();
        stage
    }

    fn abandon(mut stage: Stage) -> PathBuf {
        let path = stage.path().to_owned();
        // Leave the files and release the handles, as after a forced exit.
        stage.guard = None;
        path
    }

    #[test]
    fn only_reap_complete_unmodified_layers_after_the_last_reader() {
        #[cfg(target_os = "linux")]
        if crate::lease_test_in_child() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("layers");
        for index in [None, Some(17)] {
            let stage = fixture(&root, index);
            let file = stage
                .path()
                .join(if index.is_none() { "inner.tar" } else { "17" });
            let _ = reap(stage.path());
            assert_eq!(fs::read(&file).unwrap(), b"payload");
            let dir = abandon(stage);
            #[cfg(target_os = "linux")]
            {
                let reader = File::open(&file).unwrap();
                assert!(reap(&dir).is_err());
                assert!(file.is_file());
                drop(reader);
            }
            reap(&dir).unwrap();
            assert!(!dir.exists());
        }
    }

    #[test]
    fn never_infer_cleanup_permission_from_the_folder_name_or_a_partial_record() {
        #[cfg(target_os = "linux")]
        if crate::lease_test_in_child() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("layers");
        for alteration in 0..5 {
            let stage = fixture(&root, Some(9));
            #[cfg(target_os = "linux")]
            let copy = stage.reader.as_ref().unwrap().try_clone().unwrap();
            let dir = abandon(stage);
            let path = dir.join("9");
            match alteration {
                0 => fs::write(dir.join("other"), b"unrelated").unwrap(),
                1 => {
                    fs::rename(&path, root.join("saved")).unwrap();
                    fs::write(&path, b"payload").unwrap();
                }
                2 => fs::write(dir.join(RECORD), b"{").unwrap(),
                3 => fs::write(&path, b"changed").unwrap(),
                _ => fs::remove_file(dir.join(PIN)).unwrap(),
            }
            let before = stamp(&path).unwrap();
            #[cfg(target_os = "linux")]
            {
                if alteration != 4 {
                    reap(&dir).unwrap();
                    assert_eq!(stamp(&path).unwrap(), before);
                    assert!(dir.join(NOTICE).is_file());
                }
                drop(copy);
            }
            assert!(reap(&dir).is_err());
            assert_eq!(stamp(&path).unwrap(), before);
            assert!(dir.join(NOTICE).is_file());
            if alteration == 0 {
                assert_eq!(fs::read(dir.join("other")).unwrap(), b"unrelated");
            }
        }
        let unregistered = Stage::open(&root).unwrap();
        let path = unregistered.path().join("restore.archive");
        unregistered
            .create(&path)
            .unwrap()
            .write_all(b"backup")
            .unwrap();
        let dir = abandon(unregistered);
        let _ = reap(&dir);
        assert_eq!(fs::read(&path).unwrap(), b"backup");
    }
}
