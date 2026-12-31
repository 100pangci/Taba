use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use taba_core::*;

fn setup_engine() {
    #[cfg(windows)]
    {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            let dll = backend_path();
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engine/7z.dll");
            fs::create_dir_all(dll.parent().unwrap()).unwrap();
            if !dll.exists() {
                fs::copy(&source, &dll).unwrap();
            }
            assert_eq!(fs::read(dll).unwrap(), fs::read(source).unwrap());
        });
    }
}

fn control() -> Control {
    setup_engine();
    Control::default()
}

fn write_file(path: &Path, contents: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn set_time(path: &Path, seconds: i64) {
    let modified = UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).unwrap());
    restore_time(path, modified);
}

fn restore_time(path: &Path, modified: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
}

fn create_archive(path: &Path, source: &Path, format: Format) {
    create(
        path,
        &[source.to_owned()],
        &CreateOptions {
            format,
            ..CreateOptions::default()
        },
        &control(),
    )
    .unwrap();
}

fn extract_to(archive_path: &Path, destination: &Path) {
    let archive = list(archive_path, None, &control()).unwrap();
    extract(
        &archive,
        &ExtractRequest {
            selection: Selection::all(),
            dest: destination.to_owned(),
            conflict: Conflict::Overwrite,
        },
        None,
        &control(),
    )
    .unwrap();
}

fn minimal_unknown_time_zip(path: &Path, member: &str, contents: &[u8]) {
    let name = member.as_bytes();
    let crc = crc32fast::hash(contents);
    let size = u32::try_from(contents.len()).unwrap();
    let name_size = u16::try_from(name.len()).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"PK\x03\x04");
    bytes.extend_from_slice(&20u16.to_le_bytes());
    bytes.extend_from_slice(&0x800u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&crc.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&name_size.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(name);
    bytes.extend_from_slice(contents);
    let directory_offset = u32::try_from(bytes.len()).unwrap();
    bytes.extend_from_slice(b"PK\x01\x02");
    bytes.extend_from_slice(&20u16.to_le_bytes());
    bytes.extend_from_slice(&20u16.to_le_bytes());
    bytes.extend_from_slice(&0x800u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&crc.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&name_size.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0x81a4_0000u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(name);
    let directory_size = u32::try_from(bytes.len()).unwrap() - directory_offset;
    bytes.extend_from_slice(b"PK\x05\x06");
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&directory_size.to_le_bytes());
    bytes.extend_from_slice(&directory_offset.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    fs::write(path, bytes).unwrap();
}

#[test]
fn add_replaces_existing_and_adds_missing_members_under_base() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/base");
    write_file(&seed.join("same.txt"), b"before");
    let archive_path = root.path().join("modes.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let source = root.path().join("incoming");
    write_file(&source.join("same.txt"), b"after!");
    write_file(&source.join("new.txt"), b"new");

    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Add,
        "base",
        &[source.join("same.txt"), source.join("new.txt")],
        &NameFilter::default(),
        &control(),
    )
    .unwrap();
    let preview = plan.preview();
    assert_eq!(preview.deletions, Vec::<String>::new());
    assert_eq!(preview.changes.len(), 2);
    assert_eq!(
        preview
            .changes
            .iter()
            .filter(|change| change.path == "base/same.txt")
            .count(),
        1
    );
    assert_eq!(plan.replacements(), 1);
    plan.commit(&archive, true, &control()).unwrap();

    let destination = root.path().join("out");
    extract_to(&archive_path, &destination);
    assert_eq!(
        fs::read(destination.join("base/same.txt")).unwrap(),
        b"after!"
    );
    assert_eq!(fs::read(destination.join("base/new.txt")).unwrap(), b"new");
}

#[test]
fn replace_ignores_missing_members_and_update_requires_proven_newer_time() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/scope");
    write_file(&seed.join("same.txt"), b"old");
    set_time(&seed.join("same.txt"), 3000);
    let archive_path = root.path().join("replace.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let incoming = root.path().join("incoming/scope");
    write_file(&incoming.join("same.txt"), b"new");
    write_file(&incoming.join("only-new.txt"), b"ignored");
    set_time(&incoming.join("same.txt"), 4000);
    set_time(&incoming.join("only-new.txt"), 4000);

    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Replace,
        "",
        std::slice::from_ref(&incoming),
        &NameFilter::default(),
        &control(),
    )
    .unwrap();
    assert_eq!(plan.targets().len(), 1);
    assert_eq!(plan.targets()[0].path, "scope/same.txt");
    plan.commit(&archive, true, &control()).unwrap();
    let destination = root.path().join("replace-out");
    extract_to(&archive_path, &destination);
    assert_eq!(
        fs::read(destination.join("scope/same.txt")).unwrap(),
        b"new"
    );
    assert!(!destination.join("scope/only-new.txt").exists());

    let stale_archive_path = root.path().join("stale.zip");
    create_archive(&stale_archive_path, &seed, Format::Zip);
    let stale_source = root.path().join("stale-incoming/scope");
    write_file(&stale_source.join("same.txt"), b"older");
    set_time(&stale_source.join("same.txt"), 2000);
    let stale_archive = list(&stale_archive_path, None, &control()).unwrap();
    assert!(
        stale_archive
            .member("scope/same.txt", &control())
            .unwrap()
            .modified
            .is_some()
    );
    let before = fs::read(&stale_archive_path).unwrap();
    let error = UpdatePlan::append_mode(
        &stale_archive,
        UpdateMode::Update,
        "",
        std::slice::from_ref(&stale_source),
        &NameFilter::default(),
        &control(),
    )
    .unwrap_err();
    assert_eq!(error.code, Code::InvalidOption);
    assert_eq!(fs::read(&stale_archive_path).unwrap(), before);

    let newer_seed = root.path().join("newer-seed/scope");
    write_file(&newer_seed.join("same.txt"), b"archive");
    set_time(&newer_seed.join("same.txt"), 1_600_000_000);
    let newer_archive_path = root.path().join("newer.zip");
    create_archive(&newer_archive_path, &newer_seed, Format::Zip);
    let newer_source = root.path().join("newer-incoming/scope");
    write_file(&newer_source.join("same.txt"), b"replacement");
    write_file(&newer_source.join("only-new.txt"), b"new member");
    set_time(&newer_source.join("same.txt"), 1_700_000_000);
    set_time(&newer_source.join("only-new.txt"), 1_700_000_000);
    let newer_archive = list(&newer_archive_path, None, &control()).unwrap();
    let update = UpdatePlan::append_mode(
        &newer_archive,
        UpdateMode::Update,
        "",
        &[newer_source],
        &NameFilter::default(),
        &control(),
    )
    .unwrap();
    assert_eq!(update.targets().len(), 2);
    assert!(
        update
            .targets()
            .iter()
            .any(|target| { target.path == "scope/same.txt" && target.replace_index.is_some() })
    );
    assert!(
        update.targets().iter().any(|target| {
            target.path == "scope/only-new.txt" && target.replace_index.is_none()
        })
    );
    update.commit(&newer_archive, true, &control()).unwrap();
    let destination = root.path().join("newer-out");
    extract_to(&newer_archive_path, &destination);
    assert_eq!(
        fs::read(destination.join("scope/same.txt")).unwrap(),
        b"replacement"
    );
    assert_eq!(
        fs::read(destination.join("scope/only-new.txt")).unwrap(),
        b"new member"
    );
}

#[test]
fn update_preserves_existing_member_when_archive_time_is_unknown() {
    let root = tempfile::tempdir().unwrap();
    let archive_path = root.path().join("unknown.zip");
    minimal_unknown_time_zip(&archive_path, "file.txt", b"archive");
    let archive = list(&archive_path, None, &control()).unwrap();
    assert_eq!(
        archive.member("file.txt", &control()).unwrap().modified,
        None
    );
    let source = root.path().join("file.txt");
    write_file(&source, b"source");
    set_time(&source, 9000);
    let before = fs::read(&archive_path).unwrap();
    let error = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Update,
        "",
        &[source],
        &NameFilter::default(),
        &control(),
    )
    .unwrap_err();
    assert_eq!(error.code, Code::InvalidOption);
    assert_eq!(fs::read(&archive_path).unwrap(), before);
}

#[test]
fn sync_previews_scoped_deletions_and_keeps_excluded_parent_trees() {
    for format in [Format::Zip, Format::Seven] {
        let root = tempfile::tempdir().unwrap();
        let seed = root.path().join("seed/base");
        write_file(&seed.join("scope/keep.txt"), b"old");
        write_file(&seed.join("scope/gone.txt"), b"remove");
        write_file(&seed.join("scope/excluded/child.txt"), b"preserve");
        write_file(&seed.join("unrelated/keep.txt"), b"unrelated");
        let outside = root.path().join("seed/top-level.txt");
        write_file(&outside, b"outside base");
        let archive_path = root.path().join(format!("sync.{}", format.extension()));
        create(
            &archive_path,
            &[seed.clone(), outside],
            &CreateOptions {
                format,
                ..CreateOptions::default()
            },
            &control(),
        )
        .unwrap();
        let incoming = root.path().join("incoming/scope");
        write_file(&incoming.join("keep.txt"), b"fresh");
        write_file(&incoming.join("added.txt"), b"added");
        let archive = list(&archive_path, None, &control()).unwrap();
        let filter = NameFilter::new(&[], &["excluded".to_owned()]).unwrap();
        let plan = UpdatePlan::append_mode(
            &archive,
            UpdateMode::Sync,
            "base",
            &[incoming],
            &filter,
            &control(),
        )
        .unwrap();
        let preview = plan.preview();
        assert!(
            preview.changes.iter().any(
                |change| change.path == "base/scope/keep.txt" && change.replace_index.is_some()
            )
        );
        assert!(
            preview
                .changes
                .iter()
                .any(|change| change.path == "base/scope/added.txt"
                    && change.replace_index.is_none())
        );
        assert_eq!(preview.deletions, ["base/scope/gone.txt"]);
        let confirmation = plan.confirmation_id();
        assert_eq!(confirmation.len(), 64);
        assert!(
            confirmation
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        assert_eq!(
            plan.commit_confirmed(&archive, true, None, &control())
                .unwrap_err()
                .code,
            Code::Cancelled
        );
        assert_eq!(
            plan.commit_confirmed(&archive, true, Some("wrong-id"), &control())
                .unwrap_err()
                .code,
            Code::Cancelled
        );
        let before = fs::read(&archive_path).unwrap();
        assert_eq!(
            plan.commit(&archive, true, &control()).unwrap_err().code,
            Code::Cancelled
        );
        assert_eq!(fs::read(&archive_path).unwrap(), before);
        plan.commit_confirmed(&archive, true, Some(&confirmation), &control())
            .unwrap();

        let destination = root.path().join("out");
        extract_to(&archive_path, &destination);
        assert_eq!(
            fs::read(destination.join("base/scope/keep.txt")).unwrap(),
            b"fresh"
        );
        assert_eq!(
            fs::read(destination.join("base/scope/added.txt")).unwrap(),
            b"added"
        );
        assert!(!destination.join("base/scope/gone.txt").exists());
        assert_eq!(
            fs::read(destination.join("base/scope/excluded/child.txt")).unwrap(),
            b"preserve"
        );
        assert_eq!(
            fs::read(destination.join("base/unrelated/keep.txt")).unwrap(),
            b"unrelated"
        );
        assert_eq!(
            fs::read(destination.join("top-level.txt")).unwrap(),
            b"outside base"
        );
    }
}

#[test]
fn sync_rejects_source_changes_after_preview_and_case_mismatched_roots() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/base");
    write_file(&seed.join("scope/old.txt"), b"old");
    let archive_path = root.path().join("changed.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let incoming = root.path().join("incoming/scope");
    let new_file = incoming.join("new.txt");
    write_file(&new_file, b"before");
    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Sync,
        "base",
        std::slice::from_ref(&incoming),
        &NameFilter::default(),
        &control(),
    )
    .unwrap();
    let confirmation = plan.confirmation_id();
    let source_modified = fs::metadata(&new_file).unwrap().modified().unwrap();
    fs::write(&new_file, b"change").unwrap();
    restore_time(&new_file, source_modified);
    let before = fs::read(&archive_path).unwrap();
    assert_eq!(
        plan.commit_confirmed(&archive, true, Some(&confirmation), &control())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(fs::read(&archive_path).unwrap(), before);

    let case_archive_path = root.path().join("case.zip");
    let case_seed = root.path().join("case-seed/base");
    write_file(&case_seed.join("Scope/existing.txt"), b"old");
    create_archive(&case_archive_path, &case_seed, Format::Zip);
    let case_source = root.path().join("case-incoming/scope");
    write_file(&case_source.join("new.txt"), b"new");
    let case_archive = list(&case_archive_path, None, &control()).unwrap();
    let error = UpdatePlan::append_mode(
        &case_archive,
        UpdateMode::Sync,
        "base",
        &[case_source],
        &NameFilter::default(),
        &control(),
    )
    .unwrap_err();
    assert_eq!(error.code, Code::Ambiguous);
}

#[test]
fn sync_without_deletions_commits_without_delete_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/base");
    write_file(&seed.join("scope/keep.txt"), b"old");
    let archive_path = root.path().join("no-deletions.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let incoming = root.path().join("incoming/scope");
    write_file(&incoming.join("keep.txt"), b"new");
    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Sync,
        "base",
        &[incoming],
        &NameFilter::default(),
        &control(),
    )
    .unwrap();
    assert!(plan.preview().deletions.is_empty());
    plan.commit_confirmed(&archive, true, None, &control())
        .unwrap();
}

#[test]
fn sync_binds_source_scope_and_archive_snapshot_to_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/base");
    write_file(&seed.join("scope/old.txt"), b"old");
    let archive_path = root.path().join("snapshot.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let incoming = root.path().join("incoming/scope");
    fs::create_dir_all(&incoming).unwrap();
    let archive = list(&archive_path, None, &control()).unwrap();
    let filter = NameFilter::new(&["old.txt".to_owned()], &[]).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Sync,
        "base",
        std::slice::from_ref(&incoming),
        &filter,
        &control(),
    )
    .unwrap();
    assert_eq!(plan.preview().deletions, ["base/scope/old.txt"]);
    let confirmation = plan.confirmation_id();
    write_file(&incoming.join("old.txt"), b"appeared after preview");
    let before = fs::read(&archive_path).unwrap();
    assert_eq!(
        plan.commit_confirmed(&archive, true, Some(&confirmation), &control())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(fs::read(&archive_path).unwrap(), before);

    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Sync,
        "base",
        &[incoming],
        &NameFilter::default(),
        &control(),
    )
    .unwrap();
    let confirmation = plan.confirmation_id();
    let archive_modified = fs::metadata(&archive_path).unwrap().modified().unwrap();
    let mut bytes = fs::read(&archive_path).unwrap();
    bytes[0] ^= 1;
    fs::write(&archive_path, &bytes).unwrap();
    restore_time(&archive_path, archive_modified);
    let before = fs::read(&archive_path).unwrap();
    assert_eq!(
        plan.commit_confirmed(&archive, true, Some(&confirmation), &control())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(fs::read(&archive_path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn add_rejects_case_colliding_source_names() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed");
    write_file(&seed.join("existing.txt"), b"existing");
    let archive_path = root.path().join("duplicates.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let incoming = root.path().join("incoming");
    write_file(&incoming.join("Name.txt"), b"upper");
    write_file(&incoming.join("name.txt"), b"lower");
    let archive = list(&archive_path, None, &control()).unwrap();
    let error = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Add,
        "",
        &[incoming],
        &NameFilter::default(),
        &control(),
    )
    .unwrap_err();
    assert_eq!(error.code, Code::Ambiguous);
}

#[test]
fn legacy_append_keeps_add_and_replace_behavior() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/same.txt");
    write_file(&seed, b"before");
    let archive_path = root.path().join("legacy.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let source = root.path().join("incoming/same.txt");
    write_file(&source, b"after!");
    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append(&archive, "", &[source], &control()).unwrap();
    assert_eq!(plan.replacements(), 1);
    plan.commit(&archive, true, &control()).unwrap();
    let destination = root.path().join("legacy-out");
    extract_to(&archive_path, &destination);
    assert_eq!(fs::read(destination.join("same.txt")).unwrap(), b"after!");
}

#[test]
fn preview_binding_rechecks_filtered_directories_before_sync_deletion() {
    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed/base");
    write_file(&seed.join("A/sub/old.txt"), b"preserve");
    write_file(&seed.join("B/sub/old.txt"), b"preserve");
    let archive_path = root.path().join("sync-filter.zip");
    create_archive(&archive_path, &seed, Format::Zip);
    let left = root.path().join("incoming/A");
    let right = root.path().join("incoming/B");
    write_file(&left.join("sub/new.txt"), b"new");
    write_file(&right.join("sub/ignored.bin"), b"ignored");
    let archive = list(&archive_path, None, &control()).unwrap();
    let plan = UpdatePlan::append_mode(
        &archive,
        UpdateMode::Sync,
        "base",
        &[left, right.clone()],
        &NameFilter::new(&["*.txt".into()], &[]).unwrap(),
        &control(),
    )
    .unwrap();
    assert_eq!(plan.deletions().len(), 2);
    let before = fs::read(&archive_path).unwrap();
    write_file(&right.join("sub/old.txt"), b"new at source");
    #[cfg(unix)]
    fs::File::open(right.join("sub"))
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_610_000_000))
        .unwrap();
    let error = plan
        .commit_confirmed(&archive, true, Some(&plan.confirmation_id()), &control())
        .unwrap_err();
    assert_eq!(error.code, Code::Changed);
    assert_eq!(fs::read(&archive_path).unwrap(), before);
}
