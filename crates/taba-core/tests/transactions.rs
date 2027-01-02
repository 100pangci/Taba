// Real 7-Zip callbacks and Windows file sharing. Every test has its own workspace.
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use taba_core::*;

fn sandbox() -> tempfile::TempDir {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        #[cfg(windows)]
        {
            let dll = backend_path();
            fs::create_dir_all(dll.parent().unwrap()).unwrap();
            if !dll.is_file() {
                fs::copy("../../engine/7z.dll", dll).unwrap();
            }
        }
        fs::create_dir_all("../../qa").unwrap();
    });
    tempfile::tempdir_in("../../qa").unwrap()
}
fn driver(c: &Control) -> Archive {
    list(Path::new("tests/data/打印机驱动.zip"), None, c).unwrap()
}
fn request(dir: &Path) -> ExtractRequest {
    ExtractRequest {
        selection: Selection {
            base: "Drivers/x64".into(),
            entries: vec!["打印机.cat".into(), "打印机.inf".into()],
        },
        dest: dir.into(),
        conflict: Conflict::Ask,
    }
}
fn wait(c: &Control, ready: impl Fn(&Progress) -> bool) -> Progress {
    let started = Instant::now();
    loop {
        let p = c.snapshot();
        if ready(&p) {
            return p;
        }
        assert!(
            started.elapsed() < Duration::from_secs(12),
            "timeout, last state {p:?}"
        );
        thread::yield_now();
    }
}
#[test]
fn changes_during_conflict_are_not_authorized() {
    for action in [Some(Conflict::Overwrite), None] {
        let dir = sandbox();
        let dest = dir.path().join("打印机.cat");
        fs::write(&dest, b"first version").unwrap();
        let c = Control::default();
        let a = driver(&c);
        let req = request(dir.path());
        let w = c.clone();
        let job = thread::spawn(move || extract(&a, &req, None, &w));
        let pending = wait(&c, |v| v.phase == Phase::Waiting);
        let question = pending.collision.unwrap();
        assert!(question.path.ends_with("打印机.cat"));
        assert!(
            question
                .source
                .ends_with("打印机驱动.zip » /Drivers/x64/打印机.cat")
        );
        fs::write(&dest, b"new content belongs to a different process").unwrap();
        if let Some(action) = action {
            c.answer(action, true)
        } else {
            c.cancel()
        }
        let err = job.join().unwrap().unwrap_err();
        assert_eq!(
            err.code,
            if action.is_some() {
                Code::Conflict
            } else {
                Code::Cancelled
            }
        );
        assert_eq!(
            fs::read(&dest).unwrap(),
            b"new content belongs to a different process"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
#[test]
fn concurrent_arrival_is_reported_as_partial() {
    let dir = sandbox();
    let c = Control::default();
    let a = driver(&c);
    let req = request(dir.path());
    let inf = dir.path().join("打印机.inf");
    let cat = dir.path().join("打印机.cat");
    fs::write(&inf, b"ask on last file").unwrap();
    let w = c.clone();
    let job = thread::spawn(move || extract(&a, &req, None, &w));
    wait(&c, |v| v.phase == Phase::Waiting);
    fs::write(&cat, b"concurrent").unwrap();
    c.answer(Conflict::Skip, false);
    let err = job.join().unwrap().unwrap_err();
    assert_eq!(err.code, Code::Conflict);
    assert_eq!(err.exit_code(), 4);
    let partial = err.partial.unwrap();
    assert!(partial.completed.is_empty());
    assert_eq!(partial.failed, ["打印机.cat"]);
    assert_eq!(partial.skipped, ["打印机.inf"]);
    assert_eq!(fs::read(&cat).unwrap(), b"concurrent");
    assert_eq!(fs::read(&inf).unwrap(), b"ask on last file");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
#[test]
#[cfg(windows)]
fn occupied_target_never_erases_old_content_and_lists_prior_writes() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let dir = sandbox();
    let inf = dir.path().join("打印机.inf");
    fs::write(&inf, b"do not replace").unwrap();
    let lock = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&inf)
        .unwrap();
    let mut req = request(dir.path());
    req.conflict = Conflict::Overwrite;
    let c = Control::default();
    let a = driver(&c);
    let err = extract(&a, &req, None, &c).unwrap_err();
    assert_eq!(err.exit_code(), 4);
    let partial = err.partial.unwrap();
    assert_eq!(partial.completed, ["打印机.cat"]);
    assert_eq!(partial.failed, ["打印机.inf"]);
    assert_eq!(fs::read(&inf).unwrap(), b"do not replace");
    drop(lock);
    let c = Control::default();
    let r = extract(&a, &req, None, &c).unwrap();
    assert_eq!(r.completed.len(), 2);
    assert_eq!(fs::read(&inf).unwrap(), b"Taba demo, inert x64 text\r\n");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
#[cfg(any(target_os = "linux", windows))]
#[test]
fn sidecar_must_not_detach_an_idle_writer() {
    let dir = sandbox();
    let path = dir.path().join("settings.json");
    fs::write(&path, b"first").unwrap();
    let mut writer = File::options().write(true).open(&path).unwrap();
    let before = stamp(&path).unwrap();
    let saved = save_sidecar(&path, Some(&before), b"draft");
    writer.write_all(b"other").unwrap();
    writer.sync_all().unwrap();
    drop(writer);
    assert_eq!(fs::read(&path).unwrap(), b"other");
    assert_eq!(stamp(&path).unwrap().id, before.id);
    assert!(saved.is_err());
    let mut reader = File::open(&path).unwrap();
    save_sidecar(&path, Some(&stamp(&path).unwrap()), b"merged").unwrap();
    assert_eq!(std::io::read_to_string(&mut reader).unwrap(), "other");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    drop(reader);
    assert_eq!(fs::read(&path).unwrap(), b"merged");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn extraction_must_not_detach_an_idle_writer() {
    let dir = sandbox();
    let path = dir.path().join("打印机.inf");
    fs::write(&path, b"first").unwrap();
    let mut writer = File::options().write(true).open(&path).unwrap();
    let before = stamp(&path).unwrap();
    let c = Control::default();
    let a = driver(&c);
    let mut req = request(dir.path());
    req.selection.entries = vec!["打印机.inf".into()];
    req.conflict = Conflict::Overwrite;
    let result = extract(&a, &req, None, &c);
    writer.write_all(b"other").unwrap();
    writer.sync_all().unwrap();
    drop(writer);
    assert_eq!(fs::read(&path).unwrap(), b"other");
    assert_eq!(stamp(&path).unwrap().id, before.id);
    assert!(result.is_err());
    let mut reader = File::open(&path).unwrap();
    extract(&a, &req, None, &Control::default()).unwrap();
    assert_eq!(std::io::read_to_string(&mut reader).unwrap(), "other");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    drop(reader);
    assert_eq!(fs::read(&path).unwrap(), b"Taba demo, inert x64 text\r\n");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn mismatched_directory_has_separate_policy() {
    let dir = sandbox();
    let c = Control::default();
    let a = driver(&c);
    let mut req = request(dir.path());
    req.selection = Selection::all();
    let file = dir.path().join("Drivers");
    fs::write(&file, b"do not replace").unwrap();
    req.conflict = Conflict::Overwrite;
    assert_eq!(
        extract(&a, &req, None, &c).unwrap_err().code,
        Code::Conflict
    );
    req.conflict = Conflict::Rename;
    let r = extract(&a, &req, None, &c).unwrap();
    assert_eq!(r.renamed.len(), 5);
    assert!(dir.path().join("Drivers (1)/空目录").is_dir());
    assert_eq!(fs::read(file).unwrap(), b"do not replace");
    assert!(r.completed.iter().all(|v| v.starts_with("Drivers (1)/")));
}
#[test]
fn cannot_overwrite_the_open_archive() {
    let dir = sandbox();
    let c = Control::default();
    let nested = dir.path().join("inner");
    fs::create_dir(&nested).unwrap();
    let source = nested.join("outer.zip");
    fs::write(&source, b"same name").unwrap();
    let path = dir.path().join("outer.zip");
    create(&path, &[source], &CreateOptions::default(), &c).unwrap();
    let before = fs::read(&path).unwrap();
    let c = Control::default();
    let a = list(&path, None, &c).unwrap();
    let req = ExtractRequest {
        selection: Selection::all(),
        dest: dir.path().into(),
        conflict: Conflict::Overwrite,
    };
    assert_eq!(
        extract(&a, &req, None, &c).unwrap_err().code,
        Code::UnsafePath
    );
    assert_eq!(fs::read(path).unwrap(), before);
}
fn noise(path: &Path) {
    let mut data = vec![0; 262144];
    let mut val = 0x1366d93cu32;
    for bytes in data.as_chunks_mut::<4>().0 {
        val ^= val << 13;
        val ^= val >> 17;
        val ^= val << 5;
        bytes.copy_from_slice(&val.to_le_bytes());
    }
    let mut f = File::create_new(path).unwrap();
    for _ in 0..96 {
        f.write_all(&data).unwrap()
    }
}
fn pause_and_observe(control: &Control, stage: &str, resume: bool) {
    wait(control, |p| p.stage == stage && p.bytes >= 131072);
    let before = wait(control, |p| p.phase == Phase::Paused);
    thread::sleep(Duration::from_millis(160));
    let after = control.snapshot();
    assert_eq!(
        (before.bytes, before.done, before.items, before.elapsed),
        (after.bytes, after.done, after.items, after.elapsed)
    );
    assert_eq!(after.phase, Phase::Paused);
    eprintln!(
        "{stage} / 160 ms: {} -> {} physical bytes, progress {} -> {}, resume={resume}",
        before.bytes, after.bytes, before.done, after.done
    );
    if resume {
        control.resume()
    } else {
        control.cancel()
    }
}
#[test]
fn real_backend_work_stops_and_resumes_or_cancels() {
    let dir = sandbox();
    let source = dir.path().join("随机 数据.bin");
    let path = dir.path().join("延后创建/下一级/pause.zip");
    noise(&source);
    for resume in [false, true] {
        let c = Control::default();
        c.pause_at_bytes("压缩", 131072);
        let w = c.clone();
        let p = path.clone();
        let src = source.clone();
        let job = thread::spawn(move || {
            create(
                &p,
                &[src],
                &CreateOptions {
                    level: Level::Store,
                    ..Default::default()
                },
                &w,
            )
        });
        pause_and_observe(&c, "压缩", resume);
        let res = job.join().unwrap();
        if resume {
            res.unwrap();
        } else {
            assert_eq!(res.unwrap_err().code, Code::Cancelled);
            assert!(!path.exists());
            assert!(
                !dir.path().join("延后创建").exists(),
                "cancel created empty parents"
            );
            eprintln!("Cancelled before publish, no destination parents created");
        }
    }
    let a = Arc::new(list(&path, None, &Control::default()).unwrap());
    let dest = dir.path().join("out");
    for resume in [false, true] {
        let c = Control::default();
        c.pause_at_bytes("测试压缩包", 131072);
        let w = c.clone();
        let arc = a.clone();
        let job = thread::spawn(move || test(&arc, None, &w));
        pause_and_observe(&c, "测试压缩包", resume);
        let res = job.join().unwrap();
        if resume {
            res.unwrap();
        } else {
            assert_eq!(res.unwrap_err().code, Code::Cancelled);
        }
        let c = Control::default();
        c.pause_at_bytes("解压并校验", 131072);
        let w = c.clone();
        let arc = a.clone();
        let req = ExtractRequest {
            selection: Selection::all(),
            dest: dest.clone(),
            conflict: Conflict::Fail,
        };
        let job = thread::spawn(move || extract(&arc, &req, None, &w));
        pause_and_observe(&c, "解压并校验", resume);
        let res = job.join().unwrap();
        if resume {
            res.unwrap();
        } else {
            assert_eq!(res.unwrap_err().code, Code::Cancelled);
            assert!(!dest.exists());
        }
    }
    assert_eq!(
        fs::read(source).unwrap(),
        fs::read(dest.join("随机 数据.bin")).unwrap()
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}
#[test]
fn terminal_result_is_sticky_after_cancel_and_commit() {
    let c = Control::default();
    c.commit().unwrap();
    c.cancel();
    assert_eq!(c.snapshot().phase, Phase::Commit);
    c.finish(Phase::Completed);
    c.finish(Phase::Cancelled);
    c.pause();
    c.resume();
    assert_eq!(c.snapshot().phase, Phase::Completed);
    let c = Control::default();
    c.waiting_password();
    c.cancel();
    assert_eq!(c.check().unwrap_err().code, Code::Cancelled);
    c.finish(Phase::Cancelled);
    c.finish(Phase::Failed);
    assert_eq!(c.snapshot().phase, Phase::Cancelled);
}

fn remove_first(a: &Archive) -> DeleteRequest {
    DeleteRequest::prepare(
        a,
        Selection {
            base: String::new(),
            entries: vec![a.entries[0].path.clone()],
        },
    )
    .unwrap()
}

fn unknown_extra() -> Vec<u8> {
    // Insert a legal vendor field on the last central header only.
    let mut bytes = include_bytes!("data/打印机驱动.zip").to_vec();
    let eocd = bytes.len() - 22;
    assert_eq!(&bytes[eocd..eocd + 4], b"PK\x05\x06");
    let last = bytes.windows(4).rposition(|n| n == b"PK\x01\x02").unwrap();
    assert_eq!(&bytes[last + 30..last + 34], &[0; 4]);
    let old = u32::from_le_bytes(bytes[eocd + 12..eocd + 16].try_into().unwrap());
    let field = b"\x37\x13\x02\x00ab";
    bytes[last + 30..last + 32].copy_from_slice(&(field.len() as u16).to_le_bytes());
    bytes[eocd + 12..eocd + 16].copy_from_slice(&(old + field.len() as u32).to_le_bytes());
    bytes.splice(eocd..eocd, field.iter().copied());
    bytes
}

#[test]
fn catalog_blocks_edits_for_unpreservable_zip_metadata_before_activation() {
    let dir = sandbox();
    let path = dir.path().join("opaque.zip");
    let before = unknown_extra();
    fs::write(&path, &before).unwrap();
    let c = Control::default();
    let cat = Catalog::read(&path, None, &c).unwrap();
    let archive = cat.archive.as_ref().unwrap();
    test(archive, None, &c).unwrap();
    assert_eq!(cat.update_block, Some("update.zip"));
    assert_eq!(cat.delete_block, Some("update.zip"));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn a_hidden_block_on_a_renamed_outer_zip_blocks_even_a_writable_inner_zip() {
    let dir = sandbox();
    let leaf = dir.path().join("inner.zip");
    fs::copy("tests/data/打印机驱动.zip", &leaf).unwrap();
    let outer = dir.path().join("outer.zip");
    create(
        &outer,
        &[leaf],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let mut place = Place::disk(&outer);
    place.chain.push("inner.zip".into());
    let open = || Catalog::navigate(&place, None, None, &Control::default()).unwrap();
    assert!(open().update_block.is_none());
    // Inert stand-in for an opaque record between data and the directory.
    // The decoder still opens the outer ZIP and its contents independently.
    let mut bytes = fs::read(&outer).unwrap();
    let end = bytes.len() - 22;
    assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
    let start = u32::from_le_bytes(bytes[end + 16..end + 20].try_into().unwrap());
    let gap = b"unrecognized block";
    bytes[end + 16..end + 20].copy_from_slice(&(start + gap.len() as u32).to_le_bytes());
    bytes.splice(start as usize..start as usize, gap.iter().copied());
    fs::write(&outer, &bytes).unwrap();
    let cat = open();
    assert!(cat.update_block.is_some());
    assert!(cat.delete_block.is_some());
    test(cat.archive.as_ref().unwrap(), None, &Control::default()).unwrap();
    assert_eq!(fs::read(outer).unwrap(), bytes);
}

#[cfg(target_os = "linux")]
#[test]
fn a_readable_zip_under_a_non_writable_directory_only_offers_read_operations() {
    use std::os::unix::fs::PermissionsExt;
    let dir = sandbox();
    let path = dir.path().join("readable.zip");
    fs::copy("tests/data/打印机驱动.zip", &path).unwrap();
    let mode = dir.path().metadata().unwrap().permissions();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    // Root can still write here, so compare the actual effective permissions.
    let denied = File::create_new(dir.path().join("probe")).is_err();
    let read = Catalog::read(&path, None, &Control::default());
    fs::set_permissions(dir.path(), mode).unwrap();
    let cat = read.unwrap();
    assert_eq!(cat.update_block.is_some(), denied);
    assert_eq!(cat.delete_block.is_some(), denied);
    assert!(!cat.rows.is_empty());
}

#[test]
fn deletion_never_silently_discards_unknown_zip_metadata() {
    let dir = sandbox();
    let path = dir.path().join("opaque.zip");
    let before = unknown_extra();
    fs::write(&path, &before).unwrap();
    let c = Control::default();
    let a = list(&path, None, &c).unwrap();
    let result = DeleteRequest::prepare_with_control(
        &a,
        Selection {
            base: String::new(),
            entries: vec![a.entries[0].path.clone()],
        },
        &c,
    )
    .and_then(|request| delete(&a, &request, &c));
    let after = fs::read(path).unwrap();
    assert!(
        after.windows(6).any(|n| n == b"\x37\x13\x02\x00ab"),
        "lost vendor field"
    );
    assert_eq!(result.unwrap_err().code, Code::ReadOnly);
    assert_eq!(after, before);
}

#[cfg(target_os = "linux")]
#[test]
fn deletion_preserves_archive_permissions_and_refuses_aliases() {
    use std::os::unix::fs::PermissionsExt;

    let dir = sandbox();
    let path = dir.path().join("archive.zip");
    fs::copy("tests/data/打印机驱动.zip", &path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let a = list(&path, None, &Control::default()).unwrap();
    delete(&a, &remove_first(&a), &Control::default()).unwrap();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    let alias = dir.path().join("alias.zip");
    fs::hard_link(&path, &alias).unwrap();
    let before = fs::read(&path).unwrap();
    let a = list(&path, None, &Control::default()).unwrap();
    assert_eq!(
        delete(&a, &remove_first(&a), &Control::default())
            .unwrap_err()
            .code,
        Code::ReadOnly
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(&alias).unwrap(), before);
}

#[test]
#[cfg(windows)]
fn cannot_replace_a_busy_archive() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let dir = sandbox();
    let archive = dir.path().join("occupied.zip");
    fs::copy("tests/data/打印机驱动.zip", &archive).unwrap();
    let before = fs::read(&archive).unwrap();
    let a = list(&archive, None, &Control::default()).unwrap();
    let guard = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&archive)
        .unwrap();
    let err = delete(&a, &remove_first(&a), &Control::default()).unwrap_err();
    assert!(matches!(
        err.code,
        Code::Conflict | Code::Permission | Code::Io
    ));
    assert_eq!(fs::read(&archive).unwrap(), before);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    drop(guard);
    test(&a, None, &Control::default()).unwrap();
}

#[test]
fn replacement_mid_delete_is_detected_and_preserved() {
    let dir = sandbox();
    let data = dir.path().join("retained.bin");
    noise(&data);
    let other = dir.path().join("remove.txt");
    fs::write(&other, "only this one").unwrap();
    let path = dir.path().join("two.zip");
    create(
        &path,
        &[other, data],
        &CreateOptions {
            level: Level::Store,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    let a = list(&path, None, &Control::default()).unwrap();
    let req = remove_first(&a);
    let c = Control::default();
    let copy = c.clone();
    let worker = thread::spawn(move || delete(&a, &req, &copy));
    wait(&c, |p| p.stage == "制作同卷临时副本" && p.bytes >= 262144);
    c.pause();
    wait(&c, |p| p.phase == Phase::Paused);
    let previous = path.with_extension("prior");
    let moved = fs::rename(&path, &previous);
    if let Err(e) = moved {
        c.cancel();
        let _ = worker.join();
        panic!("could not simulate a competing rename: {e}");
    }
    fs::copy("tests/data/打印机驱动.zip", &path).unwrap();
    let incoming = fs::read(&path).unwrap();
    c.resume();
    assert_eq!(worker.join().unwrap().unwrap_err().code, Code::Changed);
    assert_eq!(fs::read(&path).unwrap(), incoming);
    assert!(!fs::read_dir(dir.path()).unwrap().any(|f| {
        f.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".taba-")
    }));
}

#[test]
fn replaced_source_with_same_length_and_timestamp_cannot_enter_new_archive() {
    let dir = sandbox();
    let first = dir.path().join("first.bin");
    noise(&first);
    let second = dir.path().join("second.txt");
    fs::write(&second, b"previous").unwrap();
    let incoming = dir.path().join("incoming.txt");
    fs::write(&incoming, b"switched").unwrap();
    let old = stamp(&second).unwrap();
    let time = fs::metadata(&second).unwrap().modified().unwrap();
    File::options()
        .write(true)
        .open(&incoming)
        .unwrap()
        .set_modified(time)
        .unwrap();
    let new = stamp(&incoming).unwrap();
    assert_eq!((old.modified, old.size), (new.modified, new.size));
    assert_ne!(old.id, new.id);
    let zip = dir.path().join("group.zip");
    let c = Control::default();
    let w = c.clone();
    let out = zip.clone();
    let src = second.clone();
    let job = thread::spawn(move || {
        create(
            &out,
            &[first, src],
            &CreateOptions {
                level: Level::Store,
                ..Default::default()
            },
            &w,
        )
    });
    wait(&c, |p| p.stage == "压缩" && p.bytes >= 262144);
    c.pause();
    wait(&c, |p| p.phase == Phase::Paused);
    let swap = fs::rename(&second, second.with_extension("prior"))
        .and_then(|_| fs::rename(&incoming, &second));
    c.resume();
    let result = job.join().unwrap();
    swap.unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.code, Code::Changed, "{error}");
    assert!(error.path.unwrap().ends_with("second.txt"));
    assert_eq!(fs::read(second).unwrap(), b"switched");
    assert!(!zip.exists());
}

#[test]
fn cancelled_sdk_job_removes_only_its_own_files_and_reports_unknown_paths() {
    let dir = sandbox();
    let source = dir.path().join("isolated.bin");
    let output = dir.path().join("cancelled.zip");
    noise(&source);
    let c = Control::default();
    let w = c.clone();
    let p = output.clone();
    let job = thread::spawn(move || {
        create(
            &p,
            &[source],
            &CreateOptions {
                level: Level::Store,
                ..Default::default()
            },
            &w,
        )
    });
    wait(&c, |p| p.stage == "压缩" && p.bytes >= 131072);
    c.pause();
    wait(&c, |p| p.phase == Phase::Paused);
    let stage = normal(dir.path())
        .unwrap()
        .read_dir()
        .unwrap()
        .map(|x| x.unwrap().path())
        .find(|p| {
            p.is_dir()
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".taba-")
        })
        .unwrap();
    assert!(stage.join("taba.zip").is_file());
    let sentinel = stage.join("unrelated.txt");
    fs::write(&sentinel, b"unrelated").unwrap();
    c.cancel();
    let e = job.join().unwrap().unwrap_err();
    assert_eq!(e.exit_code(), 130);
    assert!(e.message.contains(&stage.display().to_string()));
    assert!(!output.exists());
    assert_eq!(stage.read_dir().unwrap().count(), 2);
    assert!(stage.join("Taba 暂存说明.txt").is_file());
    assert_eq!(fs::read(&sentinel).unwrap(), b"unrelated");
    eprintln!(
        "Cancelled a paused SDK writer. Its file was removed. A foreign sentinel was preserved and its directory was reported."
    );
}

#[test]
fn skipped_before_a_later_cancel_is_visible_without_publishing_anything() {
    let dir = sandbox();
    let c = Control::default();
    let a = driver(&c);
    let req = request(dir.path());
    let cat = dir.path().join("打印机.cat");
    let inf = dir.path().join("打印机.inf");
    fs::write(&cat, b"CAT").unwrap();
    fs::write(&inf, b"INF").unwrap();
    let w = c.clone();
    let job = thread::spawn(move || extract(&a, &req, None, &w));
    let first = wait(&c, |p| p.phase == Phase::Waiting);
    assert!(first.collision.unwrap().path.ends_with(".cat"));
    c.answer(Conflict::Skip, false);
    let second = wait(&c, |p| p.phase == Phase::Waiting);
    assert!(second.collision.unwrap().path.ends_with(".inf"));
    c.cancel();
    let error = job.join().unwrap().unwrap_err();
    assert_eq!(error.exit_code(), 130);
    assert_eq!(&*error.unprocessed, &["打印机.inf"]);
    let report = error.partial.expect("The first file was already skipped");
    assert_eq!(report.skipped, ["打印机.cat"]);
    assert!(report.failed.is_empty() && report.completed.is_empty());
    assert_eq!(fs::read(cat).unwrap(), b"CAT");
    assert_eq!(fs::read(inf).unwrap(), b"INF");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn same_length_change_with_restored_last_write_time_invalidates_consent() {
    let dir = sandbox();
    let c = Control::default();
    let a = driver(&c);
    let req = request(dir.path());
    let dest = dir.path().join("打印机.cat");
    fs::write(&dest, b"version A").unwrap();
    let original_time = dest.metadata().unwrap().modified().unwrap();
    let w = c.clone();
    let job = thread::spawn(move || extract(&a, &req, None, &w));
    wait(&c, |p| p.phase == Phase::Waiting);
    // Some editors restore the timestamp when saving over an existing file.
    // A preflight decision must not approve the unseen version.
    thread::sleep(Duration::from_millis(30));
    let mut f = File::options().write(true).open(&dest).unwrap();
    f.write_all(b"version B").unwrap();
    f.set_modified(original_time).unwrap();
    drop(f);
    assert_eq!(dest.metadata().unwrap().modified().unwrap(), original_time);
    c.answer(Conflict::Overwrite, false);
    let result = job.join().unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"version B");
    assert_eq!(result.unwrap_err().exit_code(), 3);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn changes_during_a_later_prompt_are_caught_before_the_first_publish() {
    let dir = sandbox();
    let c = Control::default();
    let a = driver(&c);
    let mut req = request(dir.path());
    req.selection.entries.push("说明.txt".into());
    let cat = dir.path().join("打印机.cat");
    let inf = dir.path().join("打印机.inf");
    let readme = dir.path().join("说明.txt");
    fs::write(&readme, b"already exists").unwrap();
    let w = c.clone();
    let job = thread::spawn(move || extract(&a, &req, None, &w));
    let last = wait(&c, |p| p.phase == Phase::Waiting);
    assert!(last.collision.unwrap().path.ends_with("说明.txt"));
    fs::write(&inf, b"concurrent arrival").unwrap();
    c.answer(Conflict::Skip, false);
    let err = job.join().unwrap().unwrap_err();
    assert_eq!(err.code, Code::Conflict);
    assert!(
        !cat.exists(),
        "a detectable conflict should stop every new write"
    );
    let report = err.partial.unwrap();
    assert!(report.completed.is_empty());
    assert_eq!(report.skipped, ["说明.txt"]);
    assert_eq!(report.failed, ["打印机.inf"]);
    assert_eq!(fs::read(inf).unwrap(), b"concurrent arrival");
    assert_eq!(fs::read(readme).unwrap(), b"already exists");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn implicit_parent_inventory_excludes_existing_and_explicit_folders() {
    let dir = sandbox();
    let c = Control::default();
    let a = driver(&c);
    let mut req = request(dir.path());
    req.selection = Selection {
        base: String::new(),
        entries: vec!["Drivers/x64/打印机.cat".into()],
    };
    req.conflict = Conflict::Fail;
    let r = extract(&a, &req, None, &c).unwrap();
    assert_eq!(r.created_parents, ["Drivers", "Drivers/x64"]);
    assert_eq!(r.completed, ["Drivers/x64/打印机.cat"]);
    req.selection = Selection::all();
    req.conflict = Conflict::Skip;
    let r = extract(&a, &req, None, &c).unwrap();
    assert_eq!(r.created_parents, ["Drivers/arm64"]);
    let empty = a.entries.iter().find(|e| e.dir()).unwrap();
    assert!(r.completed.contains(&empty.path));
    assert!(dir.path().join(&empty.path).is_dir());
    assert_eq!(r.skipped, ["Drivers/x64/打印机.cat"]);
    assert!(!r.created_parents.contains(&empty.path));
}

#[test]
fn nested_source_replacement_or_cancel_never_redirects_a_saved_selection() {
    let root = sandbox();
    let source = root.path().join("outer.zip");
    let input = root.path().join("inner.zip");
    fs::copy("tests/data/打印机驱动.zip", &input).unwrap();
    create(
        &source,
        &[input],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let outer = Arc::new(list(&source, None, &Control::default()).unwrap());
    let cancelled = Control::default();
    cancelled.cancel();
    assert_eq!(
        outer.enter("inner.zip", None, &cancelled).unwrap_err().code,
        Code::Cancelled
    );
    let inner = outer.enter("inner.zip", None, &Control::default()).unwrap();
    let unchanged = fs::read(&source).unwrap();
    fs::rename(&source, root.path().join("old.zip")).unwrap();
    fs::write(&source, &unchanged).unwrap();
    let dest = root.path().join("out");
    for result in [
        inner.check_source(),
        test(&inner, None, &Control::default()),
        extract(&inner, &request(&dest), None, &Control::default()).map(drop),
        outer
            .enter("inner.zip", None, &Control::default())
            .map(drop),
    ] {
        assert_eq!(result.unwrap_err().code, Code::Changed);
    }
    assert!(!dest.exists());
    assert_eq!(fs::read(&source).unwrap(), unchanged);
}

#[test]
fn append_replace_merge_and_replay_are_bound_to_exact_ordinary_members() {
    for format in [Format::Zip, Format::Seven] {
        let root = sandbox();
        let dir = root.path();
        let archive = dir.join(format!("work.{}", format.extension()));
        for path in ["a/empty", "b", "delta/more/empty", "delta/more/data"] {
            fs::create_dir_all(dir.join(path)).unwrap();
        }
        for (name, data) in [
            ("a/same.txt", "first"),
            ("b/same.txt", "second"),
            ("delta/same.txt", "changed"),
            ("delta/more/data/new", "new"),
        ] {
            fs::write(dir.join(name), data).unwrap();
        }
        create(
            &archive,
            &[dir.join("a"), dir.join("b")],
            &CreateOptions {
                format,
                ..Default::default()
            },
            &Control::default(),
        )
        .unwrap();
        let read = || list(&archive, None, &Control::default()).unwrap();
        let sources = [dir.join("delta/same.txt"), dir.join("delta/more")];
        let a = read();
        let before = fs::read(&archive).unwrap();
        let p = UpdatePlan::append(&a, "a", &sources, &Control::default()).unwrap();
        assert_eq!(p.replacements(), 1);
        let first = p.targets().iter().find(|t| t.path == "a/same.txt").unwrap();
        assert_eq!(
            first.replace_index,
            Some(a.member("a/same.txt", &Control::default()).unwrap().index)
        );
        assert_eq!(
            p.commit(&a, false, &Control::default()).unwrap_err().code,
            Code::Conflict
        );
        let cancelled = Control::default();
        cancelled.cancel();
        assert_eq!(
            p.commit(&a, true, &cancelled).unwrap_err().code,
            Code::Cancelled
        );
        assert_eq!(fs::read(&archive).unwrap(), before);
        p.commit(&a, true, &Control::default()).unwrap();
        let updated = fs::read(&archive).unwrap();
        assert_ne!(before, updated);
        assert_eq!(
            p.commit(&a, true, &Control::default()).unwrap_err().code,
            Code::Changed
        );
        assert_eq!(fs::read(&archive).unwrap(), updated);
        let a = read();
        let p = UpdatePlan::append(&a, "a", &sources, &Control::default()).unwrap();
        p.commit(&a, true, &Control::default()).unwrap();
        let after = read();
        assert_eq!(a.entries.len(), after.entries.len());
        let dest = dir.join("result");
        extract(
            &after,
            &ExtractRequest {
                selection: Selection::all(),
                dest: dest.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &Control::default(),
        )
        .unwrap();
        assert!(dest.join("a/empty").is_dir() && dest.join("a/more/empty").is_dir());
        for (name, data) in [
            ("a/same.txt", "changed"),
            ("b/same.txt", "second"),
            ("a/more/data/new", "new"),
        ] {
            assert_eq!(fs::read_to_string(dest.join(name)).unwrap(), data);
        }
    }
}

#[test]
fn replacing_the_last_7z_stream_with_an_empty_file_preserves_metadata() {
    let root = sandbox();
    let dir = root.path();
    let archive = dir.join("clear.7z");
    let file = dir.join("doc.txt");
    let empty = dir.join("empty");
    fs::create_dir(&empty).unwrap();
    fs::write(&file, b"original").unwrap();
    create(
        &archive,
        &[file.clone(), empty],
        &CreateOptions {
            format: Format::Seven,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    let read = || list(&archive, None, &Control::default()).unwrap();
    let mut current = read();
    let properties = |a: &Archive| {
        let e = a.entries.iter().find(|e| e.path == "doc.txt").unwrap();
        (e.attributes, e.created, e.modified, e.accessed)
    };
    let original = properties(&current);
    for (n, text) in ["", "", "restored", ""].into_iter().enumerate() {
        fs::write(&file, text).unwrap();
        let c = Control::default();
        let plan = UpdatePlan::append(&current, "", std::slice::from_ref(&file), &c).unwrap();
        assert_eq!(plan.replacements(), 1);
        plan.commit(&current, true, &c).unwrap();
        current = read();
        assert_eq!(properties(&current), original);
        assert_eq!(current.entries.len(), 2);
        let dest = dir.join(format!("read-{n}"));
        extract(
            &current,
            &ExtractRequest {
                selection: Selection::all(),
                dest: dest.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &Control::default(),
        )
        .unwrap();
        assert!(dest.join("empty").is_dir());
        assert_eq!(fs::read(dest.join("doc.txt")).unwrap(), text.as_bytes());
    }
}

#[test]
fn inside_out_commit_rechecks_disk_edit_and_parent_archive() {
    let root = sandbox();
    let dir = root.path();
    let outer = dir.join("outer.zip");
    let inner = dir.join("inner.zip");
    let item = dir.join("doc.txt");
    fs::write(&item, "base").unwrap();
    create(
        &inner,
        std::slice::from_ref(&item),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    create(
        &outer,
        &[inner],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let read = || list_chain(&outer, &["inner.zip".to_owned()], None, &Control::default()).unwrap();
    let original = fs::read(&outer).unwrap();
    let a = read();
    let name = Member {
        path: "doc.txt".to_owned(),
        index: 0,
    };
    fs::write(&item, "edit").unwrap();
    let plan = || UpdatePlan::replace_member(&a, &name, &item, &Control::default()).unwrap();
    let stale = plan();
    fs::write(&item, "next").unwrap();
    assert_eq!(
        stale
            .commit(&a, true, &Control::default())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(fs::read(&outer).unwrap(), original);
    let first = plan();
    let second = plan();
    first.commit(&a, true, &Control::default()).unwrap();
    assert_eq!(
        second
            .commit(&a, true, &Control::default())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(
        preview_entry(&read(), "doc.txt", None, &Control::default())
            .unwrap()
            .text,
        "next"
    );
    assert_eq!(fs::read_to_string(&item).unwrap(), "next");
    assert!(!fs::read_dir(dir).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".taba-")
    }));
}

#[test]
fn durable_editor_replacement_reuse_reopen_rebase_conflict_and_explicit_discard() {
    use edit::Store;
    let root = sandbox();
    let dir = root.path();
    let source = dir.join("data.zip");
    let path = dir.join("edit.txt");
    fs::write(&path, "base").unwrap();
    create(
        &source,
        &[path],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let storage = dir.join("edits");
    let index = list(&source, None, &Control::default()).unwrap();
    let store = Store::open(&storage).unwrap();
    let make = || {
        store
            .checkout(&index, "edit.txt", None, &Control::default())
            .unwrap()
    };
    let first = make();
    let second = make();
    assert_ne!(first.path(), second.path());
    let initial = first.snapshot(&Control::default()).unwrap();
    assert!(!initial.modified());
    let saved_time = fs::metadata(first.path()).unwrap().modified().unwrap();
    fs::write(first.path(), "save").unwrap();
    File::options()
        .write(true)
        .open(first.path())
        .unwrap()
        .set_modified(saved_time)
        .unwrap();
    let stale = first.snapshot(&Control::default()).unwrap();
    assert!(stale.modified());
    let pending = dir.join("save.temp");
    fs::write(&pending, "edit").unwrap();
    fs::rename(&pending, first.path()).unwrap();
    assert_eq!(
        stale.apply(&Control::default()).unwrap_err().code,
        Code::Changed
    );
    assert_eq!(
        initial.discard(&Control::default()).unwrap_err().code,
        Code::Changed
    );
    let restored = Store::open(&storage).unwrap();
    assert_eq!(
        restored
            .inventory(&Control::default())
            .unwrap()
            .copies
            .len(),
        2
    );
    let load = |id: &str| {
        restored
            .load(id)
            .unwrap()
            .snapshot(&Control::default())
            .unwrap()
    };
    let state = load(first.id());
    assert!(state.modified());
    let fresh = state.apply(&Control::default()).unwrap();
    assert!(!load(fresh.id()).modified());
    fs::write(fresh.path(), "more").unwrap();
    let again = load(fresh.id()).apply(&Control::default()).unwrap();
    let current = list(&source, None, &Control::default()).unwrap();
    assert_eq!(current.entries.len(), 1);
    assert_eq!(
        preview_entry(&current, "edit.txt", None, &Control::default())
            .unwrap()
            .text,
        "more"
    );
    fs::write(second.path(), "also").unwrap();
    let conflict = load(second.id());
    assert_eq!(
        conflict.apply(&Control::default()).unwrap_err().code,
        Code::Changed
    );
    let exported = dir.join("other.txt");
    conflict.export(&exported, &Control::default()).unwrap();
    assert_eq!(fs::read_to_string(&exported).unwrap(), "also");
    assert_eq!(
        conflict
            .export(&exported, &Control::default())
            .unwrap_err()
            .code,
        Code::Conflict
    );
    #[cfg(target_os = "linux")]
    {
        let writer = File::options().write(true).open(second.path()).unwrap();
        assert_eq!(
            conflict.discard(&Control::default()).unwrap_err().code,
            Code::Conflict
        );
        assert_eq!(fs::read(second.path()).unwrap(), b"also");
        drop(writer);
    }
    conflict.discard(&Control::default()).unwrap();
    load(again.id()).discard(&Control::default()).unwrap();
    assert!(
        restored
            .inventory(&Control::default())
            .unwrap()
            .copies
            .is_empty()
    );
}
#[test]
fn unknown_editors_leave_no_plaintext_or_incomplete_checkouts() {
    let tmp = sandbox();
    let source = tmp.path().join("sample.txt");
    let archive = tmp.path().join("files.zip");
    let c = Control::default();
    fs::write(&source, "document").unwrap();
    create(&archive, &[source], &CreateOptions::default(), &c).unwrap();
    let before = fs::read(&archive).unwrap();
    let a = list(&archive, None, &c).unwrap();
    let store = edit::Store::open(&tmp.path().join("edits")).unwrap();
    for editor in [
        edit::Editor::Desktop("not-a-viewer".into()),
        edit::Editor::Terminal("vim --help".into()),
    ] {
        let err = store
            .prepare_member(&a, "sample.txt", None, &editor, &c)
            .unwrap_err();
        assert_eq!(err.code, Code::Unsupported);
        let saved = store.inventory(&c).unwrap();
        assert!(saved.copies.is_empty() && saved.damaged.is_empty());
        assert_eq!(fs::read_dir(store.root()).unwrap().count(), 0);
    }
    assert_eq!(fs::read(archive).unwrap(), before);
}

#[test]
fn reject_executables_and_disguised_documents_before_launch_or_retention() {
    let root = sandbox();
    let dir = root.path();
    let store = edit::Store::open(&dir.join("edits")).unwrap();
    let files = [
        ("script.sh", "echo bad"),
        ("shell.txt", "#!/bin/sh\necho test"),
        ("link.desktop", "[Desktop Entry]"),
        ("name.lnk.txt", "ignored"),
        ("fake.txt", "MZ12345"),
        ("bad.pdf", "plain text"),
        ("fake.jpg", "[InternetShortcut]"),
        ("fake.log", "[Desktop Entry]\nType=Application"),
    ];
    let sources = files
        .iter()
        .map(|(name, value)| {
            let p = dir.join(name);
            fs::write(&p, value).unwrap();
            p
        })
        .collect::<Vec<_>>();
    let path = dir.join("test.7z");
    create(
        &path,
        &sources,
        &CreateOptions {
            format: Format::Seven,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    let a = list(&path, None, &Control::default()).unwrap();
    for (name, _) in files {
        assert_eq!(
            store
                .checkout(&a, name, None, &Control::default())
                .unwrap_err()
                .code,
            Code::Unsupported
        );
        assert_eq!(
            edit::Launch::prepare(&dir.join(name), &edit::Editor::Default, &Control::default())
                .unwrap_err()
                .code,
            Code::Unsupported
        );
    }
    assert!(
        store
            .inventory(&Control::default())
            .unwrap()
            .copies
            .is_empty()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn concurrent_zip_directory_reads_keep_identical_timestamps() {
    let _dir = sandbox();
    let reference = driver(&Control::default());
    assert!(reference.entries.iter().all(|v| v.modified.is_some()));
    const THREADS: usize = 12;
    let barrier = std::sync::Barrier::new(THREADS);
    thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                barrier.wait();
                for _ in 0..160 {
                    let actual = driver(&Control::default());
                    assert_eq!(actual.entries.len(), reference.entries.len());
                    for (a, b) in actual.entries.iter().zip(&reference.entries) {
                        assert_eq!(a.modified, b.modified);
                        assert_eq!(a.created, b.created);
                        assert_eq!(a.accessed, b.accessed);
                        assert!(a == b, "directory metadata changed");
                    }
                }
            });
        }
    });
}

#[test]
fn sibling_edits_follow_verified_commits_across_restarts() {
    for format in [Format::Zip, Format::Seven] {
        let root = sandbox();
        let dir = root.path();
        let source = dir.join(format!("outer.{}", format.extension()));
        let create_layer = |target: &Path, inputs: &[std::path::PathBuf]| {
            create(
                target,
                inputs,
                &CreateOptions {
                    format,
                    ..Default::default()
                },
                &Control::default(),
            )
            .unwrap();
        };
        let files = [dir.join("a.txt"), dir.join("b.txt")];
        for file in &files {
            fs::write(file, "base").unwrap();
        }
        let inner = dir.join(format!("inner.{}", format.extension()));
        create_layer(&inner, &files);
        let other = dir.join(format!("other.{}", format.extension()));
        fs::copy(&inner, &other).unwrap();
        create_layer(
            &source,
            &[
                files[0].clone(),
                files[1].clone(),
                inner.clone(),
                other.clone(),
            ],
        );
        let storage = dir.join("edits");
        let store = || edit::Store::open(&storage).unwrap();
        let layer = |p: &Path| vec![p.file_name().unwrap().to_str().unwrap().to_owned()];
        let cases = [
            (vec![], "a.txt"),
            (vec![], "b.txt"),
            (layer(&inner), "a.txt"),
            (layer(&inner), "b.txt"),
            (layer(&other), "a.txt"),
            (vec![], "a.txt"),
        ];
        let read =
            |chain: &[String]| list_chain(&source, chain, None, &Control::default()).unwrap();
        let copies = cases
            .iter()
            .map(|(chain, name)| {
                store()
                    .checkout(&read(chain), name, None, &Control::default())
                    .unwrap()
            })
            .collect::<Vec<_>>();
        for (i, text) in [
            (0, "A"),
            (1, "B"),
            (0, "AA"),
            (2, "inner-A"),
            (3, "inner-B"),
            (4, "other-A"),
            (2, "again"),
        ] {
            fs::write(copies[i].path(), text).unwrap();
            store()
                .load(copies[i].id())
                .unwrap()
                .snapshot(&Control::default())
                .unwrap()
                .apply(&Control::default())
                .unwrap();
        }
        for ((chain, name), expected) in
            cases.iter().zip(["AA", "B", "again", "inner-B", "other-A"])
        {
            assert_eq!(
                preview_entry(&read(chain), name, None, &Control::default())
                    .unwrap()
                    .text,
                expected
            );
        }
        let unchanged = fs::read(&source).unwrap();
        fs::write(copies[5].path(), "conflict").unwrap();
        assert_eq!(
            copies[5]
                .snapshot(&Control::default())
                .unwrap()
                .apply(&Control::default())
                .unwrap_err()
                .code,
            Code::Changed
        );
        assert_eq!(fs::read(&source).unwrap(), unchanged);
        assert_eq!(fs::read(copies[5].path()).unwrap(), b"conflict");
    }
}

#[test]
fn sibling_edits_reject_missing_proof_and_external_replacement() {
    for replace in [false, true] {
        let root = sandbox();
        let dir = root.path();
        let archive = dir.join("work.zip");
        let inputs = [dir.join("a.txt"), dir.join("b.txt")];
        for file in &inputs {
            fs::write(file, "base").unwrap();
        }
        create(
            &archive,
            &inputs,
            &CreateOptions::default(),
            &Control::default(),
        )
        .unwrap();
        let store = edit::Store::open(&dir.join("edits")).unwrap();
        let a = list(&archive, None, &Control::default()).unwrap();
        let checkout = |name| store.checkout(&a, name, None, &Control::default()).unwrap();
        let first = checkout("a.txt");
        let second = checkout("b.txt");
        fs::write(first.path(), "A").unwrap();
        fs::write(second.path(), "B").unwrap();
        let pending = second.snapshot(&Control::default()).unwrap();
        first
            .snapshot(&Control::default())
            .unwrap()
            .apply(&Control::default())
            .unwrap();
        let before = fs::read(&archive).unwrap();
        if replace {
            let external = dir.join("external.zip");
            fs::write(&external, &before).unwrap();
            fs::rename(external, &archive).unwrap();
        } else {
            let proof = fs::read_dir(store.root())
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|e| e == "json"))
                .unwrap();
            fs::remove_file(proof).unwrap();
        }
        assert_eq!(
            pending.apply(&Control::default()).unwrap_err().code,
            Code::Changed
        );
        assert_eq!(fs::read(&archive).unwrap(), before);
        let target = dir.join("export.txt");
        pending.export(&target, &Control::default()).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"B");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn grown_edit_counts_actual_logical_bytes_and_remains_recoverable() {
    let dir = sandbox();
    let archive = dir.path().join("small.zip");
    let input = dir.path().join("sample.txt");
    fs::write(&input, "x").unwrap();
    create(
        &archive,
        &[input],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let a = list(&archive, None, &Control::default()).unwrap();
    let store = edit::Store::open(&dir.path().join("edits")).unwrap();
    let checkout = || store.checkout(&a, "sample.txt", None, &Control::default());
    let first = checkout().unwrap();
    // A sparse edit changes the exact logical quota without allocating 8 GiB.
    let edit = File::options().write(true).open(first.path()).unwrap();
    edit.set_len(edit::TOTAL_BYTES - 1).unwrap();
    let second = checkout().unwrap();
    assert_eq!(checkout().unwrap_err().code, Code::Limit);
    edit.set_len(edit::TOTAL_BYTES + 1).unwrap();
    assert_eq!(checkout().unwrap_err().code, Code::Limit);
    assert_eq!(
        store.inventory(&Control::default()).unwrap().copies.len(),
        2
    );
    let target = dir.path().join("saved.txt");
    second
        .snapshot(&Control::default())
        .unwrap()
        .export(&target, &Control::default())
        .unwrap();
    assert_eq!(fs::read(target).unwrap(), b"x");
    edit.set_len(1).unwrap();
    checkout().unwrap();
}

fn legacy_zip_fixture(archive: &Path) -> Vec<u8> {
    let mut bytes = fs::read(archive).unwrap();
    let names = bytes
        .windows(9)
        .enumerate()
        .filter_map(|(i, s)| (s == b"other.txt").then_some(i))
        .collect::<Vec<_>>();
    assert_eq!(names.len(), 2);
    for i in names {
        bytes[i] = 0x82;
        let flags = if &bytes[i - 30..i - 26] == b"PK\x03\x04" {
            i - 24
        } else {
            i - 38
        };
        bytes[flags + 1] &= !8;
    }
    bytes
}

#[test]
fn legacy_zip_names_survive_selection_and_writeback() {
    let root = sandbox();
    let dir = root.path();
    let archive = dir.join("legacy.zip");
    let input = dir.join("other.txt");
    fs::write(&input, b"hello").unwrap();
    create(
        &archive,
        &[input],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let bytes = legacy_zip_fixture(&archive);
    fs::write(&archive, bytes).unwrap();
    let read = || list(&archive, None, &Control::default()).unwrap();
    let a = read();
    assert_eq!(a.entries[0].path, "éther.txt");
    let store = edit::Store::open(&dir.join("edits")).unwrap();
    let copy = store
        .checkout(&a, "éther.txt", None, &Control::default())
        .unwrap();
    assert_eq!(fs::read(copy.path()).unwrap(), b"hello");
    fs::write(copy.path(), "saved").unwrap();
    copy.snapshot(&Control::default())
        .unwrap()
        .apply(&Control::default())
        .unwrap();
    assert_eq!(
        preview_entry(&read(), "éther.txt", None, &Control::default())
            .unwrap()
            .text,
        "saved"
    );
    assert_eq!(
        fs::read(&archive)
            .unwrap()
            .windows(9)
            .filter(|b| *b == b"\x82ther.txt")
            .count(),
        2
    );
}

#[test]
fn legacy_zip_collision_is_refused_before_editing() {
    let root = sandbox();
    let dir = root.path();
    let archive = dir.join("collision.zip");
    let inputs = [dir.join("other.txt"), dir.join("éther.txt")];
    for item in &inputs {
        fs::write(item, "original").unwrap();
    }
    create(
        &archive,
        &inputs,
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let bytes = legacy_zip_fixture(&archive);
    fs::write(&archive, &bytes).unwrap();
    let a = list(&archive, None, &Control::default()).unwrap();
    assert_eq!(validate_index(&a).unwrap_err().code, Code::Ambiguous);
    let store = edit::Store::open(&dir.join("edits")).unwrap();
    assert!(
        store
            .checkout(&a, "éther.txt", None, &Control::default())
            .is_err()
    );
    assert!(
        store
            .inventory(&Control::default())
            .unwrap()
            .copies
            .is_empty()
    );
    assert_eq!(fs::read(&archive).unwrap(), bytes);
}

#[test]
fn explicit_member_policies_preserve_path_guards_and_cancellation() {
    let mut a = driver(&Control::default());
    let file = a.entries.iter().find(|e| !e.dir()).unwrap().clone();
    a.format = Format::Nsis;
    a.entries = (0..2)
        .map(|index| Entry {
            index,
            path: "doc.txt".into(),
            ..file.clone()
        })
        .collect();
    let plan = |a: &Archive| MemberPolicy::KeepBoth.plan(a, &Control::default());
    assert_eq!(plan(&a).unwrap().mapped[1].output, "doc (2).txt");
    assert_eq!(
        MemberPolicy::SkipDuplicates
            .plan(&a, &Control::default())
            .unwrap()
            .skipped[0]
            .index,
        1
    );
    for name in [
        "../file",
        "con.txt",
        "NUL",
        "COM1",
        "DOC.txt",
        "doc.txt/sub",
    ] {
        a.entries[1].path = name.into();
        assert!(plan(&a).is_err());
    }
    a.format = Format::Lzh;
    a.entries[1].path = "link|../outside".into();
    a.entries[1].method = "-lhd-".into();
    a.entries[1].kind = Kind::Directory;
    a.entries[1].size = Some(0);
    assert!(validate_index(&a).is_err());
    let p = MemberPolicy::SkipLinks
        .plan(&a, &Control::default())
        .unwrap();
    assert_eq!(p.skipped.len(), 1);
    assert_eq!(p.mapped.len(), 1);
    assert_eq!(p.mapped[0].index, 0);
    assert!(plan(&a).is_err());
    let temp = sandbox();
    let req = request(&temp.path().join("output"));
    let cancel = Control::default();
    cancel.cancel();
    assert_eq!(
        extract_with_policy(&a, &req, Some(MemberPolicy::SkipLinks), None, &cancel)
            .unwrap_err()
            .code,
        Code::Cancelled
    );
    assert!(!req.dest.exists());
}

#[test]
fn cleanup_rechecks_open_files_backups_new_saves_and_source() {
    let dir = sandbox();
    let archive = dir.path().join("small.zip");
    let input = dir.path().join("sample.txt");
    fs::write(&input, "x").unwrap();
    create(
        &archive,
        &[input],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let a = list(&archive, None, &Control::default()).unwrap();
    let store = edit::Store::open(&dir.path().join("edits")).unwrap();
    let checkout = || store.checkout(&a, "sample.txt", None, &Control::default());
    let first = checkout().unwrap();

    let c = &Control::default();
    let snap = first.snapshot(c).unwrap();
    snap.cleanup_candidate(c).unwrap();
    let handle = File::open(first.path()).unwrap();
    assert!(snap.clean(c).is_err());
    drop(handle);
    let extra = first.directory().join("backup");
    fs::write(&extra, "backup").unwrap();
    assert!(snap.clean(c).is_err());
    fs::remove_file(extra).unwrap();
    fs::write(first.path(), "new").unwrap();
    assert!(snap.clean(c).is_err());
    let pending = first.snapshot(c).unwrap();
    assert!(pending.clean(c).is_err());
    let updated = pending.apply(c).unwrap();
    let clean = updated.snapshot(c).unwrap();
    assert!(clean.written());
    clean.clean(c).unwrap();
    assert!(clean.clean(c).is_err());
    let other = store
        .checkout(&list(&archive, None, c).unwrap(), "sample.txt", None, c)
        .unwrap();
    let stale = other.snapshot(c).unwrap();
    fs::remove_file(&archive).unwrap();
    assert!(stale.clean(c).is_err());
    assert_eq!(fs::read(other.path()).unwrap(), b"new");
}

#[test]
fn manual_zip_mapping_is_scoped_and_preserves_member_identity() {
    let root = sandbox();
    let archive = root.path().join("manual.zip");
    let input = root.path().join("other.txt");
    fs::write(&input, "text").unwrap();
    let c = &Control::default();
    create(&archive, &[input], &CreateOptions::default(), c).unwrap();
    let mut bytes = legacy_zip_fixture(&archive);
    for i in 0..bytes.len() - 8 {
        if &bytes[i..i + 9] == b"\x82ther.txt" {
            bytes[i..i + 2].copy_from_slice(b"\xd6\xd0")
        }
    }
    fs::write(&archive, &bytes).unwrap();
    let original = std::sync::Arc::new(list(&archive, None, c).unwrap());
    let decoded = original.zip_names("gbk", c).unwrap();
    assert_eq!(decoded.entries[0].path, "中her.txt");
    let json = serde_json::to_value(&decoded.entries[0]).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 12);
    assert_eq!(json["raw_path"], original.entries[0].raw_path());
    assert_eq!(json["path"], "中her.txt");
    assert_eq!(json["crc"], format!("{:08X}", crc32fast::hash(b"text")));
    assert_eq!(json["type"], "file");
    assert_eq!(
        decoded.entries[0].raw_path(),
        original.entries[0].raw_path()
    );
    assert_eq!(
        preview_entry(&decoded, "中her.txt", None, c).unwrap().text,
        "text"
    );
    let other = decoded.zip_names("cp437", c).unwrap();
    assert_eq!(other.entries[0].path, "╓╨her.txt");
    assert!(other.delete_block().is_some() || decoded.delete_block().is_some());
    assert!(original.zip_names("utf-8", c).is_err());
    assert!(std::sync::Arc::ptr_eq(
        &original,
        &other.zip_names("auto", c).unwrap()
    ));
    assert_eq!(fs::read(archive).unwrap(), bytes);
}

#[test]
fn reversible_zip_encoding_reopens_each_layer_and_preserves_original_name_bytes() {
    let root = sandbox();
    let dir = root.path();
    let c = &Control::default();
    let inner = dir.join("old.zip");
    let input = dir.join("other.txt");
    fs::write(&input, "text").unwrap();
    create(&inner, &[input], &CreateOptions::default(), c).unwrap();
    let mut bytes = legacy_zip_fixture(&inner);
    for i in 0..bytes.len() - 8 {
        if &bytes[i..i + 9] == b"\x82ther.txt" {
            bytes[i..i + 2].copy_from_slice(b"\xd6\xd0")
        }
    }
    fs::write(&inner, &bytes).unwrap();
    let outer = dir.join("outer.zip");
    create(
        &outer,
        std::slice::from_ref(&inner),
        &CreateOptions::default(),
        c,
    )
    .unwrap();
    for (source, chain) in [(&inner, vec![]), (&outer, vec![String::from("old.zip")])] {
        let read = || {
            std::sync::Arc::new(list_chain(source, &chain, None, c).unwrap())
                .zip_names("gbk", c)
                .unwrap()
        };
        let store = edit::Store::open(&dir.join("edits")).unwrap();
        let copy = store.checkout(&read(), "中her.txt", None, c).unwrap();
        assert!(copy.writable());
        for text in ["saved", "again"] {
            fs::write(copy.path(), text).unwrap();
            store
                .load(copy.id())
                .unwrap()
                .snapshot(c)
                .unwrap()
                .apply(c)
                .unwrap();
            assert_eq!(
                preview_entry(&read(), "中her.txt", None, c).unwrap().text,
                text
            );
        }
    }
    assert_eq!(
        fs::read(inner)
            .unwrap()
            .windows(9)
            .filter(|b| *b == b"\xd6\xd0her.txt")
            .count(),
        2
    );
}

#[test]
fn sibling_edits_use_raw_zip_members_across_decoders_and_restarts() {
    let root = sandbox();
    let dir = root.path();
    let source = dir.join("mixed.zip");
    let files = [dir.join("aa.txt"), dir.join("bb.txt"), dir.join("c.txt")];
    for file in &files {
        fs::write(file, "base").unwrap();
    }
    let c = &Control::default();
    create(&source, &files, &CreateOptions::default(), c).unwrap();
    let mut data = fs::read(&source).unwrap();
    // Each pair spells 中 in only one of the two reversible views.
    for (placeholder, raw) in [(b"aa.txt", b"\xd6\xd0.txt"), (b"bb.txt", b"\x92\x86.txt")] {
        let mut hits = 0;
        for i in 0..=data.len() - 6 {
            if &data[i..i + 6] == placeholder {
                let flags = if &data[i - 30..i - 26] == b"PK\x03\x04" {
                    i - 24
                } else {
                    i - 38
                };
                data[flags + 1] &= !8;
                data[i..i + 6].copy_from_slice(raw);
                hits += 1;
            }
        }
        assert_eq!(hits, 2);
    }
    fs::write(&source, data).unwrap();
    let read = |encoding: &str| {
        Arc::new(list(&source, None, c).unwrap())
            .zip_names(encoding, c)
            .unwrap()
    };
    let store = || edit::Store::open(&dir.join("edits")).unwrap();
    let checkout = |encoding, name| store().checkout(&read(encoding), name, None, c).unwrap();
    let a = checkout("cp936", "中.txt");
    let b = checkout("cp932", "中.txt");
    let alias = checkout("cp932", "ﾖﾐ.txt");
    let third = checkout("gbk", "c.txt");
    assert_ne!(a.member().index, b.member().index);
    assert_eq!(a.member().index, alias.member().index);
    let apply = |doc: &edit::Copy, text| {
        fs::write(doc.path(), text).unwrap();
        store()
            .load(doc.id())
            .unwrap()
            .snapshot(c)
            .unwrap()
            .apply(&Control::default())
    };
    apply(&a, "first").unwrap();
    apply(&b, "second").unwrap();
    apply(&a, "base").unwrap();
    apply(&third, "third").unwrap();
    // The first writer restored the exact original content. A stale alias
    // must still have lost its right to write, even after another commit.
    let original = fs::read(&source).unwrap();
    assert_eq!(apply(&alias, "stale").unwrap_err().code, Code::Changed);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(alias.path()).unwrap(), b"stale");
    for (codec, name, body) in [
        ("gbk", "中.txt", "base"),
        ("cp932", "中.txt", "second"),
        ("gbk", "c.txt", "third"),
    ] {
        assert_eq!(
            preview_entry(&read(codec), name, None, c).unwrap().text,
            body
        );
    }
}

#[test]
fn sibling_edits_at_different_depths_keep_each_checkout_encoding() {
    let root = sandbox();
    let dir = root.path();
    let source = dir.join("outer.zip");
    let shallow = dir.join("direct.txt");
    let deep = dir.join("inner.zip");
    let doc = dir.join("nested.txt");
    let c = &Control::default();
    fs::write(&shallow, "one").unwrap();
    fs::write(&doc, "two").unwrap();
    create(&deep, &[doc], &CreateOptions::default(), c).unwrap();
    create(&source, &[deep, shallow], &CreateOptions::default(), c).unwrap();
    let store = edit::Store::open(&dir.join("edits")).unwrap();
    let a = Arc::new(list(&source, None, c).unwrap());
    let inner = Arc::new(
        a.zip_names("gbk", c)
            .unwrap()
            .enter("inner.zip", None, c)
            .unwrap(),
    );
    let pair = [
        store.checkout(&a, "direct.txt", None, c).unwrap(),
        store
            .checkout(&inner.zip_names("cp932", c).unwrap(), "nested.txt", None, c)
            .unwrap(),
    ];
    let barrier = Arc::new(std::sync::Barrier::new(2));
    thread::scope(|scope| {
        for (i, copy) in pair.iter().enumerate() {
            let barrier = barrier.clone();
            scope.spawn(move || {
                fs::write(copy.path(), format!("save-{i}")).unwrap();
                let pending = copy.snapshot(&Control::default()).unwrap();
                barrier.wait();
                pending.apply(&Control::default()).unwrap();
            });
        }
    });
    let a = Arc::new(list(&source, None, c).unwrap());
    assert_eq!(
        preview_entry(&a, "direct.txt", None, c).unwrap().text,
        "save-0"
    );
    assert_eq!(
        preview_entry(
            &a.enter("inner.zip", None, c).unwrap(),
            "nested.txt",
            None,
            c
        )
        .unwrap()
        .text,
        "save-1"
    );
}

#[test]
fn manual_conflict_name_is_one_component_and_one_file_only() {
    for (name, valid) in [
        ("copy.cat", true),
        ("打印机.inf", false),
        ("TAKEN.cat", false),
    ] {
        let dir = sandbox();
        let root = dir.path();
        fs::write(root.join("打印机.cat"), b"keep").unwrap();
        fs::write(root.join("taken.cat"), b"reserved").unwrap();
        let c = Control::default();
        let a = driver(&c);
        let req = request(root);
        let w = c.clone();
        let worker = thread::spawn(move || extract(&a, &req, None, &w));
        wait(&c, |p| p.phase == Phase::Waiting);
        assert!(c.rename_once("../escape").is_err());
        c.rename_once(name).unwrap();
        let result = worker.join().unwrap();
        if valid {
            let report = result.unwrap();
            assert_eq!(report.renamed.len(), 1);
            assert_eq!(fs::metadata(root.join(name)).unwrap().len(), 31);
            assert_eq!(fs::metadata(root.join("打印机.inf")).unwrap().len(), 27);
        } else {
            assert_eq!(result.unwrap_err().code, Code::Conflict);
            assert!(!root.join("打印机.inf").exists());
        }
        assert_eq!(fs::read(root.join("打印机.cat")).unwrap(), b"keep");
        assert_eq!(fs::read(root.join("taken.cat")).unwrap(), b"reserved");
    }
}
