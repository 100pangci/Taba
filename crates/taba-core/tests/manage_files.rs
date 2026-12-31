use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use taba_core::manage::{Location, Plan};
use taba_core::*;

fn wait_for(c: &Control, ready: impl Fn(&Progress) -> bool) -> Progress {
    let started = Instant::now();
    loop {
        let progress = c.snapshot();
        if ready(&progress) {
            return progress;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "timeout, last state {progress:?}"
        );
        thread::yield_now();
    }
}

fn pattern(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| ((index * 31 + 17) % 251) as u8)
        .collect()
}

fn create_archive(root: &Path, name: &str) -> std::path::PathBuf {
    let source = root.join("seed");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("seed.txt"), b"seed").unwrap();
    let archive = root.join(name);
    create(
        &archive,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    archive
}

#[test]
fn disk_copy_previews_conflicts_and_only_accepts_the_unchanged_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let dest = temp.path().join("dest");
    fs::create_dir_all(source.join("sub")).unwrap();
    fs::create_dir(source.join("empty")).unwrap();
    fs::create_dir(&dest).unwrap();
    fs::write(source.join("a.txt"), b"new").unwrap();
    fs::write(source.join("sub/b.txt"), b"child").unwrap();
    fs::write(dest.join("a.txt"), b"old").unwrap();

    let c = Control::default();
    let plan = Plan::transfer(
        Location::Disk(source.clone()),
        vec!["a.txt".into(), "sub".into(), "empty".into()],
        Location::Disk(dest.clone()),
        false,
        &c,
    )
    .unwrap();
    assert_eq!(plan.paths(), ["a.txt", "empty", "sub", "sub/b.txt"]);
    assert_eq!(plan.conflicts(), ["a.txt"]);

    assert_eq!(
        plan.commit(false, &Control::default()).unwrap_err().code,
        Code::Conflict
    );
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"old");
    assert!(!dest.join("sub").exists());

    fs::write(dest.join("a.txt"), b"external").unwrap();
    assert_eq!(
        plan.commit(true, &Control::default()).unwrap_err().code,
        Code::Conflict
    );
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"external");
    assert!(!dest.join("sub").exists());

    let fresh = Plan::transfer(
        Location::Disk(source.clone()),
        vec!["a.txt".into(), "sub".into(), "empty".into()],
        Location::Disk(dest.clone()),
        false,
        &Control::default(),
    )
    .unwrap();
    assert_eq!(fresh.conflicts(), ["a.txt"]);
    let report = fresh.commit(true, &Control::default()).unwrap();
    assert!(report.completed.contains(&"a.txt".to_owned()));
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"new");
    assert_eq!(fs::read(dest.join("sub/b.txt")).unwrap(), b"child");
    assert!(dest.join("empty").is_dir());
    assert_eq!(fs::read(source.join("a.txt")).unwrap(), b"new");
}

#[test]
fn disk_rename_and_multiselect_delete_use_rechecked_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("one/nested")).unwrap();
    fs::create_dir(root.join("two")).unwrap();
    fs::write(root.join("a.txt"), b"a").unwrap();
    fs::write(root.join("taken.txt"), b"taken").unwrap();
    fs::write(root.join("one/nested/data.txt"), b"data").unwrap();
    fs::write(root.join("keep.txt"), b"keep").unwrap();
    fs::create_dir_all(root.join("folder/sub")).unwrap();
    fs::write(root.join("folder/sub/file.txt"), b"moved dir").unwrap();

    let c = Control::default();
    let conflict = Plan::rename(Location::Disk(root.to_owned()), "a.txt", "taken.txt", &c).unwrap();
    assert_eq!(conflict.paths(), ["taken.txt"]);
    assert_eq!(conflict.conflicts(), ["taken.txt"]);
    assert_eq!(
        conflict.commit(true, &Control::default()).unwrap_err().code,
        Code::Conflict
    );
    assert_eq!(fs::read(root.join("a.txt")).unwrap(), b"a");
    assert_eq!(fs::read(root.join("taken.txt")).unwrap(), b"taken");

    let rename = Plan::rename(
        Location::Disk(root.to_owned()),
        "a.txt",
        "renamed.txt",
        &Control::default(),
    )
    .unwrap();
    let report = rename.commit(false, &Control::default()).unwrap();
    assert_eq!(
        report.renamed,
        [("a.txt".to_owned(), "renamed.txt".to_owned())]
    );
    assert!(!root.join("a.txt").exists());
    assert_eq!(fs::read(root.join("renamed.txt")).unwrap(), b"a");
    assert_eq!(
        Plan::rename(
            Location::Disk(root.to_owned()),
            "renamed.txt",
            "bad/name",
            &Control::default()
        )
        .unwrap_err()
        .code,
        Code::InvalidOption
    );
    let directory_rename = Plan::rename(
        Location::Disk(root.to_owned()),
        "folder",
        "renamed-dir",
        &Control::default(),
    )
    .unwrap();
    directory_rename.commit(false, &Control::default()).unwrap();
    assert!(!root.join("folder").exists());
    assert_eq!(
        fs::read(root.join("renamed-dir/sub/file.txt")).unwrap(),
        b"moved dir"
    );

    assert_eq!(
        Plan::delete(
            Location::Disk(root.to_owned()),
            vec!["one".into(), "one/nested".into()],
            &Control::default()
        )
        .unwrap_err()
        .code,
        Code::Ambiguous
    );
    let delete = Plan::delete(
        Location::Disk(root.to_owned()),
        vec!["one".into(), "two".into()],
        &Control::default(),
    )
    .unwrap();
    assert_eq!(delete.paths(), ["one", "two"]);
    assert_eq!(
        delete.affected().collect::<Vec<_>>(),
        ["one", "one/nested", "one/nested/data.txt", "two"]
    );
    let report = delete.commit(false, &Control::default()).unwrap();
    assert_eq!(
        report.completed,
        ["one", "one/nested", "one/nested/data.txt", "two"]
    );
    assert!(!root.join("one").exists());
    assert!(!root.join("two").exists());
    assert!(root.join("keep.txt").is_file());

    let stale = Plan::delete(
        Location::Disk(root.to_owned()),
        vec!["keep.txt".into()],
        &Control::default(),
    )
    .unwrap();
    fs::write(root.join("keep.txt"), b"changed").unwrap();
    assert_eq!(
        stale.commit(false, &Control::default()).unwrap_err().code,
        Code::Changed
    );
    assert_eq!(fs::read(root.join("keep.txt")).unwrap(), b"changed");
}

#[test]
fn disk_copy_cancellation_removes_staging_and_leaves_both_sides() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let dest = temp.path().join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&dest).unwrap();
    let bytes = pattern(2 * 1024 * 1024);
    fs::write(source.join("large.bin"), &bytes).unwrap();

    let plan = Plan::transfer(
        Location::Disk(source.clone()),
        vec!["large.bin".into()],
        Location::Disk(dest.clone()),
        false,
        &Control::default(),
    )
    .unwrap();
    let c = Control::default();
    c.pause_at_bytes("制作同卷临时副本", 131_072);
    let worker = c.clone();
    let job = thread::spawn(move || plan.commit(false, &worker));
    wait_for(&c, |progress| progress.phase == Phase::Paused);
    c.cancel();
    let error = job.join().unwrap().unwrap_err();
    assert_eq!(error.code, Code::Cancelled);
    assert!(!dest.join("large.bin").exists());
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    assert_eq!(fs::read(source.join("large.bin")).unwrap(), bytes);
}

#[test]
fn disk_move_refuses_descendants_and_reports_the_independent_source_step() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let source = root.join("folder");
    let inside = source.join("child");
    let dest = temp.path().join("dest");
    fs::create_dir_all(&inside).unwrap();
    fs::create_dir(&dest).unwrap();
    fs::write(inside.join("nested.txt"), b"nested").unwrap();

    assert_eq!(
        Plan::transfer(
            Location::Disk(root.clone()),
            vec!["folder".into()],
            Location::Disk(inside.clone()),
            true,
            &Control::default()
        )
        .unwrap_err()
        .code,
        Code::UnsafePath
    );
    assert!(inside.join("nested.txt").is_file());

    let source_dir = temp.path().join("source");
    fs::create_dir(&source_dir).unwrap();
    let original = pattern(512 * 1024);
    fs::write(source_dir.join("move.bin"), &original).unwrap();
    let plan = Plan::transfer(
        Location::Disk(source_dir.clone()),
        vec!["move.bin".into()],
        Location::Disk(dest.clone()),
        true,
        &Control::default(),
    )
    .unwrap();
    #[cfg(unix)]
    let original_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let metadata = fs::metadata(&source_dir).unwrap();
        let mode = metadata.permissions().mode();
        fs::set_permissions(&source_dir, fs::Permissions::from_mode(0o555)).unwrap();
        fs::Permissions::from_mode(mode)
    };
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(source_dir.join("move.bin"))
            .unwrap()
    };
    let error = plan.commit(false, &Control::default()).unwrap_err();
    #[cfg(unix)]
    fs::set_permissions(&source_dir, original_permissions).unwrap();
    #[cfg(windows)]
    drop(held);
    assert_eq!(error.code, Code::Changed);
    assert!(error.message.contains("目标已交付"), "{error}");
    assert!(error.message.contains("两份"), "{error}");
    let partial = error
        .partial
        .expect("the delivered target must be reported");
    assert_eq!(partial.completed, ["move.bin"]);
    assert_eq!(partial.failed, ["move.bin"]);
    assert_eq!(fs::read(dest.join("move.bin")).unwrap(), original);
    assert_eq!(fs::read(source_dir.join("move.bin")).unwrap(), original);
}

#[test]
fn disk_copy_full_volume_fails_before_writing_the_target() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let dest = temp.path().join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&dest).unwrap();
    let free = fs2::available_space(&dest).unwrap();
    // Keep a wide margin over transient space reclaimed by parallel tests and
    // system activity between measuring and planning.
    let length = free.saturating_mul(2).saturating_add(1024 * 1024);
    let sparse = source.join("too-large.bin");
    let file = File::create(&sparse).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE};
        let mut returned = 0;
        // SAFETY: a new private file, a synchronous handle valid for the
        // duration of the call, no payload and a live byte-count pointer.
        let sparse_enabled = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(sparse_enabled, 0, "{}", std::io::Error::last_os_error());
    }
    file.set_len(length).unwrap();
    drop(file);

    let error = Plan::transfer(
        Location::Disk(source.clone()),
        vec!["too-large.bin".into()],
        Location::Disk(dest.clone()),
        false,
        &Control::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, Code::Space, "{error}");
    assert_eq!(fs::metadata(&sparse).unwrap().len(), length);
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
}

#[test]
fn archive_transfer_previews_conflicts_and_keeps_sources_on_copy() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let payload = root.join("payload");
    fs::create_dir_all(payload.join("dir")).unwrap();
    fs::write(payload.join("a.txt"), b"archive-a").unwrap();
    fs::write(payload.join("dir/b.txt"), b"archive-b").unwrap();
    fs::write(payload.join("keep.txt"), b"keep").unwrap();
    let path = root.join("book.zip");
    create(
        &path,
        std::slice::from_ref(&payload),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let archive = Arc::new(list(&path, None, &Control::default()).unwrap());
    let before = fs::read(&path).unwrap();
    let dest = root.join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("a.txt"), b"old").unwrap();

    let plan = Plan::transfer(
        Location::Archive(archive.clone(), "payload".into()),
        vec!["a.txt".into(), "dir".into()],
        Location::Disk(dest.clone()),
        false,
        &Control::default(),
    )
    .unwrap();
    assert_eq!(plan.paths(), ["a.txt", "dir", "dir/b.txt"]);
    assert_eq!(plan.conflicts(), ["a.txt"]);
    assert_eq!(
        plan.commit(false, &Control::default()).unwrap_err().code,
        Code::Conflict
    );
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"old");
    plan.commit(true, &Control::default()).unwrap();
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"archive-a");
    assert!(dest.join("dir/b.txt").exists());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn archive_rename_delete_and_move_use_archive_change_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let payload = root.join("payload");
    fs::create_dir_all(payload.join("dir")).unwrap();
    fs::write(payload.join("a.txt"), b"a").unwrap();
    fs::write(payload.join("keep.txt"), b"keep").unwrap();
    fs::write(payload.join("dir/b.txt"), b"b").unwrap();
    let path = root.join("book.zip");
    create(
        &path,
        std::slice::from_ref(&payload),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();

    let archive = Arc::new(list(&path, None, &Control::default()).unwrap());
    let conflict = Plan::rename(
        Location::Archive(archive.clone(), "payload".into()),
        "a.txt",
        "dir",
        &Control::default(),
    )
    .unwrap();
    assert_eq!(conflict.conflicts(), ["dir"]);
    assert_eq!(
        conflict
            .commit(false, &Control::default())
            .unwrap_err()
            .code,
        Code::Conflict
    );
    let rename = Plan::rename(
        Location::Archive(archive.clone(), "payload".into()),
        "a.txt",
        "renamed.txt",
        &Control::default(),
    )
    .unwrap();
    rename.commit(false, &Control::default()).unwrap();
    assert!(
        list(&path, None, &Control::default())
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.path == "payload/renamed.txt")
    );

    let archive = Arc::new(list(&path, None, &Control::default()).unwrap());
    let delete = Plan::delete(
        Location::Archive(archive.clone(), "payload".into()),
        vec!["dir".into()],
        &Control::default(),
    )
    .unwrap();
    let mut affected = delete.affected().collect::<Vec<_>>();
    affected.sort();
    assert_eq!(affected, ["dir", "dir/b.txt"]);
    delete.commit(false, &Control::default()).unwrap();
    let listed = list(&path, None, &Control::default()).unwrap();
    assert!(
        listed
            .entries
            .iter()
            .all(|entry| entry.path != "payload/dir" && !entry.path.starts_with("payload/dir/"))
    );

    let archive = Arc::new(list(&path, None, &Control::default()).unwrap());
    let dest = root.join("moved-out");
    fs::create_dir(&dest).unwrap();
    let move_out = Plan::transfer(
        Location::Archive(archive, "payload".into()),
        vec!["renamed.txt".into()],
        Location::Disk(dest.clone()),
        true,
        &Control::default(),
    )
    .unwrap();
    move_out.commit(false, &Control::default()).unwrap();
    assert_eq!(fs::read(dest.join("renamed.txt")).unwrap(), b"a");
    let listed = list(&path, None, &Control::default()).unwrap();
    assert!(
        listed
            .entries
            .iter()
            .all(|entry| entry.path != "payload/renamed.txt")
    );
}

#[test]
fn archive_same_panel_copy_and_move_preserve_other_branches() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let payload = root.join("payload");
    fs::create_dir_all(payload.join("dir/sub")).unwrap();
    fs::create_dir_all(payload.join("copy")).unwrap();
    fs::create_dir_all(payload.join("dest")).unwrap();
    fs::write(payload.join("dir/sub/file.txt"), b"payload").unwrap();
    let path = root.join("same.zip");
    create(
        &path,
        std::slice::from_ref(&payload),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();

    let archive = Arc::new(list(&path, None, &Control::default()).unwrap());
    let copy = Plan::transfer(
        Location::Archive(archive.clone(), "payload".into()),
        vec!["dir".into()],
        Location::Archive(archive, "payload/copy".into()),
        false,
        &Control::default(),
    )
    .unwrap();
    copy.commit(false, &Control::default()).unwrap();
    let listed = list(&path, None, &Control::default()).unwrap();
    let paths = listed
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<std::collections::HashSet<_>>();
    assert!(paths.contains("payload/dir/sub/file.txt"));
    assert!(paths.contains("payload/copy/dir/sub/file.txt"));

    let archive = Arc::new(listed);
    let cut = Plan::transfer(
        Location::Archive(archive.clone(), "payload".into()),
        vec!["dir".into()],
        Location::Archive(archive, "payload/dest".into()),
        true,
        &Control::default(),
    )
    .unwrap();
    cut.commit(false, &Control::default()).unwrap();
    let listed = list(&path, None, &Control::default()).unwrap();
    let paths = listed
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<std::collections::HashSet<_>>();
    assert!(!paths.contains("payload/dir"));
    assert!(!paths.contains("payload/dir/sub/file.txt"));
    assert!(paths.contains("payload/dest/dir/sub/file.txt"));
    assert!(paths.contains("payload/copy/dir/sub/file.txt"));

    let archive = Arc::new(listed);
    assert_eq!(
        Plan::transfer(
            Location::Archive(archive.clone(), "payload".into()),
            vec!["dest".into()],
            Location::Archive(archive, "payload/dest/dir/sub".into()),
            true,
            &Control::default(),
        )
        .unwrap_err()
        .code,
        Code::UnsafePath
    );
}

#[test]
fn archive_move_second_step_failure_keeps_target_and_source_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let payload = root.join("payload");
    fs::create_dir_all(&payload).unwrap();
    fs::write(payload.join("move.txt"), b"move").unwrap();
    fs::write(payload.join("keep.txt"), b"keep").unwrap();
    let path = root.join("move.zip");
    create(
        &path,
        std::slice::from_ref(&payload),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let before = fs::read(&path).unwrap();
    let archive = Arc::new(list(&path, None, &Control::default()).unwrap());
    let dest = root.join("dest");
    fs::create_dir(&dest).unwrap();
    let plan = Plan::transfer(
        Location::Archive(archive, "payload".into()),
        vec!["move.txt".into()],
        Location::Disk(dest.clone()),
        true,
        &Control::default(),
    )
    .unwrap();

    #[cfg(unix)]
    let original_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(root).unwrap().permissions().mode();
        fs::set_permissions(root, fs::Permissions::from_mode(0o555)).unwrap();
        fs::Permissions::from_mode(mode)
    };
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap()
    };
    let error = plan.commit(false, &Control::default()).unwrap_err();
    #[cfg(unix)]
    fs::set_permissions(root, original_permissions).unwrap();
    #[cfg(windows)]
    drop(held);
    assert!(error.message.contains("目标已交付"), "{error}");
    assert!(error.message.contains("两份"), "{error}");
    let partial = error
        .partial
        .expect("the delivered target must be reported");
    assert_eq!(partial.completed, ["move.txt"]);
    assert_eq!(partial.failed, ["move.txt"]);
    assert_eq!(fs::read(dest.join("move.txt")).unwrap(), b"move");
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn disk_archive_and_archive_archive_transfers_copy_and_move() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive_path = create_archive(root, "one.zip");
    let other_path = create_archive(root, "two.zip");

    let disk = root.join("disk");
    fs::create_dir(&disk).unwrap();
    fs::write(disk.join("new.txt"), b"new").unwrap();
    let one = Arc::new(list(&archive_path, None, &Control::default()).unwrap());
    let move_in = Plan::transfer(
        Location::Disk(disk.clone()),
        vec!["new.txt".into()],
        Location::Archive(one, String::new()),
        true,
        &Control::default(),
    )
    .unwrap();
    move_in.commit(false, &Control::default()).unwrap();
    assert!(!disk.join("new.txt").exists());
    assert!(
        list(&archive_path, None, &Control::default())
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.path == "new.txt")
    );

    let one = Arc::new(list(&archive_path, None, &Control::default()).unwrap());
    let two = Arc::new(list(&other_path, None, &Control::default()).unwrap());
    let between = Plan::transfer(
        Location::Archive(one, String::new()),
        vec!["new.txt".into()],
        Location::Archive(two, String::new()),
        true,
        &Control::default(),
    )
    .unwrap();
    between.commit(false, &Control::default()).unwrap();
    assert!(
        list(&archive_path, None, &Control::default())
            .unwrap()
            .entries
            .iter()
            .all(|entry| entry.path != "new.txt")
    );
    assert!(
        list(&other_path, None, &Control::default())
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.path == "new.txt")
    );
}

fn stage_directory(parent: &Path) -> Option<PathBuf> {
    fs::read_dir(parent)
        .ok()?
        .filter_map(|entry| entry.ok())
        .find_map(|entry| {
            let name = entry.file_name();
            let path = entry.path();
            (name
                .to_str()
                .is_some_and(|value| value.starts_with(".taba-"))
                && path.is_dir())
            .then_some(path)
        })
}

#[test]
fn disk_partial_publish_reports_items_and_preserves_overwrite_backup() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("source");
    let dest = root.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&dest).unwrap();
    fs::write(source.join("a.txt"), b"new-a").unwrap();
    fs::write(dest.join("a.txt"), b"old-a").unwrap();

    #[cfg(unix)]
    let failed_path = {
        fs::create_dir(source.join("locked")).unwrap();
        fs::create_dir(dest.join("locked")).unwrap();
        fs::write(source.join("locked/b.txt"), b"new-b").unwrap();
        "locked/b.txt"
    };
    #[cfg(windows)]
    let failed_path = {
        fs::write(source.join("b.txt"), b"new-b").unwrap();
        fs::write(dest.join("b.txt"), b"old-b").unwrap();
        "b.txt"
    };

    #[cfg(unix)]
    let original_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let locked = dest.join("locked");
        let mode = fs::metadata(&locked).unwrap().permissions().mode();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        fs::Permissions::from_mode(mode)
    };
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(dest.join("b.txt"))
            .unwrap()
    };

    let plan = Plan::transfer(
        Location::Disk(source),
        vec!["a.txt".into(), failed_path.into()],
        Location::Disk(dest.clone()),
        false,
        &Control::default(),
    )
    .unwrap();

    let error = plan.commit(true, &Control::default()).unwrap_err();

    #[cfg(unix)]
    fs::set_permissions(dest.join("locked"), original_permissions).unwrap();
    #[cfg(windows)]
    drop(held);

    #[cfg(unix)]
    assert_eq!(error.code, Code::Permission, "{error}");
    let partial = error.partial.expect("published entry must be reported");
    assert_eq!(partial.completed, ["a.txt"]);
    assert_eq!(partial.failed, [failed_path]);
    assert!(partial.created_parents.is_empty());
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"new-a");
    #[cfg(unix)]
    assert!(!dest.join("locked/b.txt").exists());
    #[cfg(windows)]
    assert_eq!(fs::read(dest.join("b.txt")).unwrap(), b"old-b");

    let stage = stage_directory(&dest).expect("displaced target must retain its backup");
    assert_eq!(fs::read(stage.join("saved-0")).unwrap(), b"old-a");
}

#[cfg(unix)]
#[test]
fn disk_partial_publish_without_overwrite_cleans_stage() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("source");
    let dest = root.join("dest");
    fs::create_dir_all(source.join("locked")).unwrap();
    fs::create_dir_all(dest.join("locked")).unwrap();
    fs::write(source.join("a.txt"), b"new-a").unwrap();
    fs::write(source.join("locked/b.txt"), b"new-b").unwrap();

    let locked = dest.join("locked");
    let mode = fs::metadata(&locked).unwrap().permissions().mode();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let plan = Plan::transfer(
        Location::Disk(source),
        vec!["a.txt".into(), "locked/b.txt".into()],
        Location::Disk(dest.clone()),
        false,
        &Control::default(),
    )
    .unwrap();
    let error = plan.commit(false, &Control::default()).unwrap_err();
    fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();

    assert_eq!(error.code, Code::Permission, "{error}");
    let partial = error.partial.expect("published entry must be reported");
    assert_eq!(partial.completed, ["a.txt"]);
    assert_eq!(partial.failed, ["locked/b.txt"]);
    assert!(dest.join("a.txt").is_file());
    assert!(!dest.join("locked/b.txt").exists());
    assert!(stage_directory(&dest).is_none());
}

#[test]
fn disk_delete_reports_deleted_children_and_remaining_items() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("batch/locked")).unwrap();
    fs::create_dir_all(root.join("batch/done")).unwrap();
    fs::create_dir_all(root.join("tail")).unwrap();
    fs::write(root.join("batch/a-ok.txt"), b"gone").unwrap();
    fs::write(root.join("batch/done/y.txt"), b"gone-too").unwrap();
    fs::write(root.join("batch/locked/x.txt"), b"stay").unwrap();
    fs::write(root.join("tail/keep.txt"), b"keep").unwrap();

    #[cfg(unix)]
    let original_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let locked = root.join("batch/locked");
        let mode = fs::metadata(&locked).unwrap().permissions().mode();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        fs::Permissions::from_mode(mode)
    };
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(root.join("batch/locked/x.txt"))
            .unwrap()
    };

    let plan = Plan::delete(
        Location::Disk(root.to_owned()),
        vec!["batch".into(), "tail".into()],
        &Control::default(),
    )
    .unwrap();

    let error = plan.commit(false, &Control::default()).unwrap_err();

    #[cfg(unix)]
    fs::set_permissions(root.join("batch/locked"), original_permissions).unwrap();
    #[cfg(windows)]
    drop(held);

    let partial = error.partial.expect("deleted children must be reported");
    // Files are removed before directories so the failure leaves an empty
    // batch/done on disk. It may only appear in the remaining set.
    assert_eq!(partial.completed, ["batch/a-ok.txt", "batch/done/y.txt"]);
    assert!(root.join("batch/done").is_dir());
    assert!(
        fs::read_dir(root.join("batch/done"))
            .unwrap()
            .next()
            .is_none()
    );
    assert!(partial.completed.iter().all(|p| !root.join(p).exists()));
    assert!(partial.failed.iter().all(|p| root.join(p).exists()));
    assert_eq!(
        partial.failed,
        [
            "batch",
            "batch/done",
            "batch/locked",
            "batch/locked/x.txt",
            "tail",
            "tail/keep.txt"
        ]
    );
    assert!(!root.join("batch/a-ok.txt").exists());
    assert!(!root.join("batch/done/y.txt").exists());
    assert!(root.join("batch/locked/x.txt").is_file());
    assert!(root.join("tail/keep.txt").is_file());
}

#[test]
fn disk_move_cut_reports_remaining_source_children() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("source");
    let dest = root.join("dest");
    fs::create_dir_all(source.join("batch/locked")).unwrap();
    fs::create_dir(&dest).unwrap();
    fs::write(source.join("batch/a-ok.txt"), b"a").unwrap();
    fs::write(source.join("batch/locked/x.txt"), b"x").unwrap();

    #[cfg(unix)]
    let original_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let locked = source.join("batch/locked");
        let mode = fs::metadata(&locked).unwrap().permissions().mode();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        fs::Permissions::from_mode(mode)
    };
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(source.join("batch/locked/x.txt"))
            .unwrap()
    };

    let plan = Plan::transfer(
        Location::Disk(source.clone()),
        vec!["batch".into()],
        Location::Disk(dest.clone()),
        true,
        &Control::default(),
    )
    .unwrap();

    let error = plan.commit(false, &Control::default()).unwrap_err();

    #[cfg(unix)]
    fs::set_permissions(source.join("batch/locked"), original_permissions).unwrap();
    #[cfg(windows)]
    drop(held);

    let partial = error.partial.expect("partial move report");
    assert_eq!(
        partial.completed,
        [
            "batch",
            "batch/a-ok.txt",
            "batch/locked",
            "batch/locked/x.txt"
        ]
    );
    assert_eq!(
        partial.failed,
        ["batch", "batch/locked", "batch/locked/x.txt"]
    );
    assert_eq!(fs::read(dest.join("batch/a-ok.txt")).unwrap(), b"a");
    assert_eq!(fs::read(dest.join("batch/locked/x.txt")).unwrap(), b"x");
    assert!(!source.join("batch/a-ok.txt").exists());
    assert!(source.join("batch/locked/x.txt").is_file());
}

#[test]
fn disk_transfer_rejects_parent_dir_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("source");
    let folder = source.join("folder");
    let other = root.join("other");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(folder.join("keep.txt"), b"keep").unwrap();

    let disguised = other.join("..").join("source/folder/sub");
    for cut in [true, false] {
        let error = Plan::transfer(
            Location::Disk(source.clone()),
            vec!["folder".into()],
            Location::Disk(disguised.clone()),
            cut,
            &Control::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, Code::UnsafePath);
    }

    let disguised_source = other.join("..").join("source");
    let error = Plan::transfer(
        Location::Disk(disguised_source.clone()),
        vec!["folder".into()],
        Location::Disk(root.join("dest")),
        false,
        &Control::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, Code::UnsafePath);
    assert_eq!(
        Plan::delete(
            Location::Disk(disguised_source.clone()),
            vec!["folder".into()],
            &Control::default(),
        )
        .unwrap_err()
        .code,
        Code::UnsafePath
    );
    assert_eq!(
        Plan::rename(
            Location::Disk(disguised_source),
            "folder",
            "renamed",
            &Control::default(),
        )
        .unwrap_err()
        .code,
        Code::UnsafePath
    );
    assert!(folder.join("keep.txt").is_file());
    assert!(!folder.join("sub/folder").exists());
}

fn build_nested_outer(root: &Path, name: &str) -> PathBuf {
    let c = Control::default();
    let build = root.join(format!("{name}-build"));
    fs::create_dir_all(build.join("a-dir")).unwrap();
    fs::write(build.join("doc.txt"), b"alpha").unwrap();
    fs::write(build.join("a-dir/keep.txt"), b"keep").unwrap();
    fs::write(build.join("existing.txt"), b"existing").unwrap();
    fs::write(build.join("outer-keep.txt"), b"outer").unwrap();

    let inner_a = build.join("a.zip");
    let inner_b = build.join("b.zip");
    create(
        &inner_a,
        &[build.join("doc.txt"), build.join("a-dir")],
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    create(
        &inner_b,
        std::slice::from_ref(&build.join("existing.txt")),
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    let outer = root.join(format!("{name}.zip"));
    create(
        &outer,
        &[inner_a, inner_b, build.join("outer-keep.txt")],
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    outer
}

#[test]
fn nested_same_outer_routes_copy_and_move() {
    let temp = tempfile::tempdir().unwrap();
    let outer_path = build_nested_outer(temp.path(), "routes");
    let c = Control::default();

    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    let a = Arc::new(outer.clone().enter("a.zip", None, &c).unwrap());
    let b = Arc::new(outer.clone().enter("b.zip", None, &c).unwrap());
    let copy = Plan::transfer(
        Location::Archive(a, String::new()),
        vec!["doc.txt".into()],
        Location::Archive(b, String::new()),
        false,
        &c,
    )
    .unwrap();
    copy.commit(false, &c).unwrap();

    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    assert!(
        outer
            .entries
            .iter()
            .any(|entry| entry.path == "outer-keep.txt")
    );
    let a = Arc::new(outer.clone().enter("a.zip", None, &c).unwrap());
    let b = Arc::new(outer.clone().enter("b.zip", None, &c).unwrap());
    assert!(a.entries.iter().any(|entry| entry.path == "doc.txt"));
    assert!(b.entries.iter().any(|entry| entry.path == "doc.txt"));
    assert!(b.entries.iter().any(|entry| entry.path == "existing.txt"));

    let cut = Plan::transfer(
        Location::Archive(a, String::new()),
        vec!["a-dir".into()],
        Location::Archive(b, String::new()),
        true,
        &c,
    )
    .unwrap();
    cut.commit(false, &c).unwrap();

    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    test(&outer, None, &c).unwrap();
    let a = outer.clone().enter("a.zip", None, &c).unwrap();
    let b = outer.clone().enter("b.zip", None, &c).unwrap();
    assert!(
        a.entries
            .iter()
            .all(|entry| entry.path != "a-dir" && !entry.path.starts_with("a-dir/"))
    );
    assert!(b.entries.iter().any(|entry| entry.path == "a-dir/keep.txt"));
    assert!(b.entries.iter().any(|entry| entry.path == "doc.txt"));
    assert!(
        outer
            .entries
            .iter()
            .any(|entry| entry.path == "outer-keep.txt")
    );
}

#[test]
fn nested_ancestor_routes_copy_move_and_reject_carrier_overlap() {
    let temp = tempfile::tempdir().unwrap();
    let outer_path = build_nested_outer(temp.path(), "ancestor");
    let c = Control::default();

    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    let a = Arc::new(outer.clone().enter("a.zip", None, &c).unwrap());
    let out = Plan::transfer(
        Location::Archive(a, String::new()),
        vec!["doc.txt".into()],
        Location::Archive(outer, String::new()),
        true,
        &c,
    )
    .unwrap();
    out.commit(false, &c).unwrap();
    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    assert!(outer.entries.iter().any(|entry| entry.path == "doc.txt"));
    let a = Arc::new(outer.clone().enter("a.zip", None, &c).unwrap());
    assert!(a.entries.iter().all(|entry| entry.path != "doc.txt"));
    assert!(a.entries.iter().any(|entry| entry.path == "a-dir/keep.txt"));

    let desc = Plan::transfer(
        Location::Archive(outer, String::new()),
        vec!["outer-keep.txt".into()],
        Location::Archive(a, String::new()),
        true,
        &c,
    )
    .unwrap();
    desc.commit(false, &c).unwrap();
    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    test(&outer, None, &c).unwrap();
    assert!(
        outer
            .entries
            .iter()
            .all(|entry| entry.path != "outer-keep.txt")
    );
    assert!(outer.entries.iter().any(|entry| entry.path == "doc.txt"));
    let a = outer.clone().enter("a.zip", None, &c).unwrap();
    assert!(a.entries.iter().any(|entry| entry.path == "outer-keep.txt"));

    let outer = Arc::new(list(&outer_path, None, &c).unwrap());
    let a = Arc::new(outer.clone().enter("a.zip", None, &c).unwrap());
    let error = Plan::transfer(
        Location::Archive(outer, String::new()),
        vec!["a.zip".into()],
        Location::Archive(a, String::new()),
        true,
        &c,
    )
    .unwrap_err();
    assert_eq!(error.code, Code::UnsafePath);

    let contents = temp.path().join("contents");
    fs::create_dir_all(&contents).unwrap();
    fs::write(contents.join("a.zip"), b"decoy").unwrap();
    fs::write(contents.join("doc.txt"), b"doc").unwrap();
    let parts = temp.path().join("parts");
    fs::create_dir_all(&parts).unwrap();
    let inner_with_decoy = parts.join("a.zip");
    create(
        &inner_with_decoy,
        &[contents.join("a.zip"), contents.join("doc.txt")],
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    fs::write(parts.join("plain.txt"), b"plain").unwrap();
    let outer_decoy = temp.path().join("outer-decoy.zip");
    create(
        &outer_decoy,
        &[inner_with_decoy, parts.join("plain.txt")],
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    let outer_decoy = Arc::new(list(&outer_decoy, None, &c).unwrap());
    let inner = Arc::new(outer_decoy.clone().enter("a.zip", None, &c).unwrap());
    let error = Plan::transfer(
        Location::Archive(inner, String::new()),
        vec!["a.zip".into()],
        Location::Archive(outer_decoy, String::new()),
        false,
        &c,
    )
    .unwrap_err();
    assert_eq!(error.code, Code::UnsafePath);
}

#[test]
fn an_editor_holding_the_source_open_cannot_lose_its_next_save() {
    use std::io::Write;
    for cut in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let source = root.join("source");
        let dest = root.join("dest");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&dest).unwrap();
        let file = source.join("editing.txt");
        fs::write(&file, b"original").unwrap();
        let c = Control::default();
        let from = Location::Disk(source.clone());
        let selected = vec!["editing.txt".to_owned()];
        let plan = if cut {
            Plan::transfer(from, selected, Location::Disk(dest.clone()), true, &c)
        } else {
            Plan::delete(from, selected, &c)
        }
        .unwrap();
        let mut editor = File::options().append(true).open(&file).unwrap();
        let error = plan.commit(false, &c).unwrap_err();
        editor.write_all(b" next save").unwrap();
        drop(editor);
        assert_eq!(fs::read(&file).unwrap(), b"original next save");
        let partial = error.partial.unwrap();
        assert_eq!(partial.failed, ["editing.txt"]);
        if cut {
            assert_eq!(partial.completed, ["editing.txt"]);
            assert_eq!(fs::read(dest.join("editing.txt")).unwrap(), b"original");
        } else {
            assert!(partial.completed.is_empty());
        }
        assert!(stage_directory(&source).is_none());
    }
}

#[test]
fn cancelling_the_second_move_step_keeps_both_copies_on_disk_and_in_archives() {
    for route in [
        "disk",
        "archive-to-disk",
        "disk-to-archive",
        "archive",
        "same",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let payload = root.join("payload");
        let dest = payload.join("dest");
        fs::create_dir_all(&dest).unwrap();
        fs::write(payload.join("driver.inf"), b"[Version]").unwrap();
        fs::write(payload.join("driver.cat"), b"keep").unwrap();
        let src = root.join("src.zip");
        let dst = root.join("dst.zip");
        let opts = CreateOptions::default();
        create(
            &src,
            std::slice::from_ref(&payload),
            &opts,
            &Control::default(),
        )
        .unwrap();
        create(
            &dst,
            std::slice::from_ref(&dest),
            &opts,
            &Control::default(),
        )
        .unwrap();
        let open = |p: &Path| Arc::new(list(p, None, &Control::default()).unwrap());
        let source = if matches!(route, "disk" | "disk-to-archive") {
            Location::Disk(payload.clone())
        } else {
            Location::Archive(open(&src), "payload".into())
        };
        let target = match route {
            "disk" | "archive-to-disk" => Location::Disk(dest.clone()),
            "same" => Location::Archive(open(&src), "payload/dest".into()),
            _ => Location::Archive(open(&dst), "dest".into()),
        };
        let c = Control::default();
        let plan = Plan::transfer(source, vec!["driver.inf".into()], target, true, &c).unwrap();
        c.pause_at_bytes(Language::Chinese.text("stage.recheck"), 0);
        let worker = c.clone();
        let job = thread::spawn(move || plan.commit(false, &worker));
        let started = Instant::now();
        while !job.is_finished()
            && c.snapshot().phase != Phase::Paused
            && started.elapsed() < Duration::from_secs(10)
        {
            thread::sleep(Duration::from_millis(1));
        }
        let checkpoint = c.snapshot();
        c.cancel();
        let result = job.join().unwrap();
        assert_eq!(checkpoint.phase, Phase::Paused, "{route} {result:?}");
        let error = result.unwrap_err();
        assert_eq!(error.code, Code::Cancelled, "{route}");
        let report = error.partial.unwrap();
        assert_eq!(report.completed, ["driver.inf"], "{route}");
        assert_eq!(report.failed, ["driver.inf"], "{route}");
        let unpack = |archive: &Path, folder: &str| {
            let output = root.join(folder);
            extract(
                &open(archive),
                &ExtractRequest {
                    dest: output.clone(),
                    selection: Selection::all(),
                    conflict: Conflict::Fail,
                },
                None,
                &Control::default(),
            )
            .unwrap();
            output
        };
        let readback = unpack(&src, "source-readback").join("payload");
        assert_eq!(fs::read(readback.join("driver.inf")).unwrap(), b"[Version]");
        assert_eq!(fs::read(readback.join("driver.cat")).unwrap(), b"keep");
        assert_eq!(fs::read(payload.join("driver.inf")).unwrap(), b"[Version]");
        let delivered = match route {
            "disk" | "archive-to-disk" => dest,
            "same" => readback.join("dest"),
            _ => unpack(&dst, "destination-readback").join("dest"),
        };
        assert_eq!(
            fs::read(delivered.join("driver.inf")).unwrap(),
            b"[Version]",
            "{route}"
        );
    }
}
