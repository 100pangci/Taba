use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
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

fn request(dest: &Path, conflict: Conflict) -> ExtractRequest {
    ExtractRequest {
        selection: Selection::all(),
        dest: dest.to_owned(),
        conflict,
    }
}

fn make_archive(dir: &Path, name: &str, sources: &[PathBuf], c: &Control) -> Archive {
    let path = dir.join(name);
    create(&path, sources, &CreateOptions::default(), c).unwrap();
    list(&path, None, c).unwrap()
}

fn make_root_archive(dir: &Path, archive_name: &str, root_name: &str, c: &Control) -> Archive {
    let root = dir.join(root_name);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("content.txt"), b"synthetic data").unwrap();
    make_archive(dir, archive_name, &[root], c)
}

fn set_mtime(path: &Path, time: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    let times = fs::FileTimes::new().set_modified(time);
    file.set_times(times).unwrap();
}

#[test]
fn same_named_single_root_is_extracted_once() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "bundle.zip", "bundle", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("bundle"));
    assert_eq!(
        plan.mappings()
            .iter()
            .map(|mapping| mapping.output.as_str())
            .collect::<Vec<_>>(),
        ["content.txt"]
    );
    assert_eq!(plan.temp_required(), Some(b"synthetic data".len() as u64));
    assert!(plan.temp_available() > 0);
    plan.execute(&archive, &req, None, None, &c).unwrap();
    assert_eq!(
        fs::read(parent.join("bundle/content.txt")).unwrap(),
        b"synthetic data"
    );
    assert!(!parent.join("bundle/bundle").exists());
}

#[test]
fn differently_named_single_root_keeps_its_name() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "download.zip", "Project", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("Project"));
    assert_eq!(plan.mappings()[0].output, "content.txt");
    plan.execute(&archive, &req, None, None, &c).unwrap();
    assert!(parent.join("Project/content.txt").is_file());
    assert!(!parent.join("download/Project").exists());
}

#[test]
fn inferred_single_root_survives_missing_explicit_directory_entry() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let mut archive = make_root_archive(temp.path(), "archive.zip", "folder", &c);
    archive.entries.retain(|entry| entry.path != "folder");
    for (index, entry) in archive.entries.iter_mut().enumerate() {
        entry.index = index as u32;
    }
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("folder"));
    assert_eq!(plan.mappings()[0].output, "content.txt");
}

#[test]
fn scattered_hidden_files_use_archive_folder_and_preserve_names() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let first = temp.path().join("visible.txt");
    let hidden = temp.path().join(".hidden");
    fs::write(&first, b"visible").unwrap();
    fs::write(&hidden, b"hidden").unwrap();
    let archive = make_archive(temp.path(), "loose.zip", &[first, hidden], &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("loose"));
    let mut outputs = plan
        .mappings()
        .iter()
        .map(|mapping| mapping.output.as_str())
        .collect::<Vec<_>>();
    outputs.sort_unstable();
    assert_eq!(outputs, [".hidden", "visible.txt"]);
    plan.execute(&archive, &req, None, None, &c).unwrap();
    assert_eq!(fs::read(parent.join("loose/.hidden")).unwrap(), b"hidden");
    assert_eq!(
        fs::read(parent.join("loose/visible.txt")).unwrap(),
        b"visible"
    );
}

#[test]
fn multiple_roots_use_archive_folder_and_keep_each_root() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let first = temp.path().join("alpha");
    let second = temp.path().join("beta");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join("a.txt"), b"alpha").unwrap();
    fs::write(second.join("b.txt"), b"beta").unwrap();
    let archive = make_archive(temp.path(), "packages.zip", &[first, second], &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("packages"));
    assert_eq!(
        plan.mappings()
            .iter()
            .map(|mapping| mapping.output.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "alpha/a.txt", "beta", "beta/b.txt"]
    );
    plan.execute(&archive, &req, None, None, &c).unwrap();
    assert_eq!(
        fs::read(parent.join("packages/alpha/a.txt")).unwrap(),
        b"alpha"
    );
    assert_eq!(
        fs::read(parent.join("packages/beta/b.txt")).unwrap(),
        b"beta"
    );
}

#[test]
fn scattered_archive_uses_the_suggested_name() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let mut archive = make_archive(temp.path(), "bundle.zip", &[first, second], &c);
    archive.suggested = temp.path().join("collection");
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("collection"));
}

#[test]
fn explicit_nsis_and_lzh_member_policies_are_kept() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let mut nsis = make_root_archive(temp.path(), "installer.zip", "installer", &c);
    nsis.format = Format::Nsis;
    let mut duplicate = nsis
        .entries
        .iter()
        .find(|entry| !entry.dir())
        .unwrap()
        .clone();
    duplicate.index = nsis.entries.len() as u32;
    nsis.entries.push(duplicate);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);
    let plan = SmartPlan::new(&nsis, &req, Some(MemberPolicy::KeepBoth), &[], &c).unwrap();
    assert_eq!(plan.target(), parent.join("installer"));
    assert_eq!(
        plan.mappings()
            .iter()
            .map(|mapping| mapping.output.as_str())
            .collect::<Vec<_>>(),
        ["content.txt", "content (2).txt"]
    );

    let mut lzh = make_root_archive(temp.path(), "links.zip", "links", &c);
    lzh.format = Format::Lzh;
    let mut link = lzh.entries[0].clone();
    link.index = lzh.entries.len() as u32;
    link.path = "links/link|../outside".into();
    assert_eq!(link.raw_path(), link.path);
    link.kind = Kind::Directory;
    link.method = "-lhd-".into();
    link.size = Some(0);
    link.link = false;
    lzh.entries.push(link);
    let req = request(&parent, Conflict::Fail);
    let plan = SmartPlan::new(&lzh, &req, Some(MemberPolicy::SkipLinks), &[], &c).unwrap();
    assert_eq!(plan.target(), parent.join("links"));
    assert_eq!(plan.mappings().len(), 1);
    assert_eq!(plan.skipped().len(), 1);
}

#[test]
fn empty_single_root_creates_the_target_folder() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let root = temp.path().join("empty");
    fs::create_dir(&root).unwrap();
    let archive = make_archive(temp.path(), "empty.zip", &[root], &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("empty"));
    plan.execute(&archive, &req, None, None, &c).unwrap();
    assert!(parent.join("empty").is_dir());
}

#[test]
fn reserved_target_requires_explicit_retargeting() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "bundle.zip", "bundle", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);
    let reserved = [parent.join("BUNDLE")];
    let mut plan = SmartPlan::new(&archive, &req, None, &reserved, &c).unwrap();

    assert_eq!(plan.target(), parent.join("bundle"));
    assert_eq!(
        plan.execute(&archive, &req, None, None, &c)
            .unwrap_err()
            .code,
        Code::Conflict
    );

    assert_eq!(
        plan.set_target(parent.join("subfolder/name"), &c)
            .unwrap_err()
            .code,
        Code::InvalidOption
    );
    plan.set_target(parent.join("bundle-copy"), &c).unwrap();
    assert!(plan.collisions().is_empty());
    plan.execute(&archive, &req, None, None, &c).unwrap();
    assert!(parent.join("bundle-copy/content.txt").is_file());
}

#[test]
fn target_created_after_preview_is_a_collision() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "bundle.zip", "bundle", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Overwrite);
    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();
    fs::create_dir(plan.target()).unwrap();
    fs::write(plan.target().join("keep.txt"), b"existing").unwrap();

    assert_eq!(
        plan.execute(&archive, &req, None, None, &c)
            .unwrap_err()
            .code,
        Code::Conflict
    );
    assert_eq!(
        fs::read(plan.target().join("keep.txt")).unwrap(),
        b"existing"
    );
    assert!(!plan.target().join("content.txt").exists());
}

fn assert_original_directory_only(parent: &Path) {
    // Windows may resolve both spellings to the same directory.
    let entries = fs::read_dir(parent)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    assert_eq!(entries, ["Game"]);
    assert_eq!(fs::read_dir(parent.join("Game")).unwrap().count(), 1);
    assert!(!parent.join("game/content.txt").exists());
    #[cfg(target_os = "linux")]
    assert!(!parent.join("game").exists());
}

#[test]
fn casefolded_disk_collision_is_rechecked_before_directory_creation() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "game.zip", "game", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Overwrite);
    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();
    fs::create_dir(parent.join("Game")).unwrap();
    fs::write(parent.join("Game/keep.txt"), b"existing").unwrap();

    assert_eq!(
        plan.execute(&archive, &req, None, None, &c)
            .unwrap_err()
            .code,
        Code::Conflict
    );
    assert_original_directory_only(&parent);
    assert_eq!(fs::read(parent.join("Game/keep.txt")).unwrap(), b"existing");
}

#[test]
fn casefolded_existing_target_is_reported_in_preview() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "game.zip", "game", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(parent.join("Game")).unwrap();
    fs::write(parent.join("Game/keep.txt"), b"existing").unwrap();
    let req = request(&parent, Conflict::Overwrite);

    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();

    assert_eq!(plan.target(), parent.join("game"));
    assert!(!plan.collisions().is_empty());
    assert_eq!(
        plan.execute(&archive, &req, None, None, &c)
            .unwrap_err()
            .code,
        Code::Conflict
    );
    assert_original_directory_only(&parent);
    assert_eq!(fs::read(parent.join("Game/keep.txt")).unwrap(), b"existing");
}

#[test]
fn archive_change_and_cancellation_invalidate_the_plan() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let mut archive = make_root_archive(temp.path(), "bundle.zip", "bundle", &c);
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);
    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();
    archive.entries[0].path.push_str("/changed");

    assert_eq!(
        plan.execute(&archive, &req, None, None, &c)
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert!(!plan.target().exists());

    let archive = make_root_archive(temp.path(), "second.zip", "second", &c);
    let req = request(&parent, Conflict::Fail);
    let plan = SmartPlan::new(&archive, &req, None, &[], &c).unwrap();
    let cancelled = control();
    cancelled.cancel();
    assert_eq!(
        plan.execute(&archive, &req, None, None, &cancelled)
            .unwrap_err()
            .code,
        Code::Cancelled
    );
    assert!(!plan.target().exists());
}

#[test]
fn unsafe_links_and_case_collisions_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let mut archive = make_root_archive(temp.path(), "bundle.zip", "bundle", &c);
    archive.entries[0].link = true;
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let req = request(&parent, Conflict::Fail);
    assert_eq!(
        SmartPlan::new(&archive, &req, None, &[], &c)
            .unwrap_err()
            .code,
        Code::UnsafePath
    );

    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let mut archive = make_archive(temp.path(), "collision.zip", &[first, second], &c);
    archive.entries[0].path = "Folder/first.txt".into();
    archive.entries[1].path = "folder/second.txt".into();
    for (index, entry) in archive.entries.iter_mut().enumerate() {
        entry.index = index as u32;
    }
    assert_eq!(
        SmartPlan::new(&archive, &req, None, &[], &c)
            .unwrap_err()
            .code,
        Code::Ambiguous
    );
}

#[test]
fn newer_conflict_only_replaces_with_known_strictly_newer_file_time() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let source = temp.path().join("document.txt");
    fs::write(&source, b"incoming").unwrap();
    let archive_path = temp.path().join("document.zip");
    create(
        &archive_path,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    let mut archive = list(&archive_path, None, &c).unwrap();
    let destination = temp.path().join("output");
    fs::create_dir(&destination).unwrap();
    let existing = destination.join("document.txt");
    let old_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let new_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    fs::write(&existing, b"existing").unwrap();
    set_mtime(&existing, old_time);
    archive.entries[0].modified = Some(filetime_value(new_time));
    let req = request(&destination, Conflict::Newer);

    extract_with_policy(&archive, &req, None, None, &c).unwrap();
    assert_eq!(fs::read(&existing).unwrap(), b"incoming");

    fs::write(&existing, b"existing").unwrap();
    set_mtime(&existing, new_time);
    archive.entries[0].modified = None;
    let report = extract_with_policy(&archive, &req, None, None, &c).unwrap();
    assert_eq!(fs::read(&existing).unwrap(), b"existing");
    assert_eq!(report.skipped, ["document.txt"]);

    set_mtime(&existing, new_time);
    archive.entries[0].modified = Some(filetime_value(old_time));
    let report = extract_with_policy(&archive, &req, None, None, &c).unwrap();
    assert_eq!(fs::read(&existing).unwrap(), b"existing");
    assert_eq!(report.skipped, ["document.txt"]);

    fs::remove_file(&existing).unwrap();
    fs::create_dir(&existing).unwrap();
    archive.entries[0].modified = Some(filetime_value(new_time));
    let report = extract_with_policy(&archive, &req, None, None, &c).unwrap();
    assert!(existing.is_dir());
    assert_eq!(report.skipped, ["document.txt"]);
}

#[test]
fn preview_binding_rejects_a_different_request_or_source_before_enqueue() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let c = control();
    let original = make_root_archive(root, "one.zip", "one", &c);
    let other = make_root_archive(root, "two.zip", "two", &c);
    let req = request(&root.join("out"), Conflict::Ask);
    let layout = SmartPlan::new(&original, &req, None, &[], &c).unwrap();
    let enqueued = queue::Plan::from_archive(&original, &req, Some(&layout), &c).unwrap();
    assert_eq!(enqueued.dest.as_deref(), Some(layout.target()));
    let elsewhere = request(&root.join("different"), Conflict::Ask);
    let overwrite = request(&req.dest, Conflict::Overwrite);
    for (source, incoming) in [
        (&original, &elsewhere),
        (&original, &overwrite),
        (&other, &req),
    ] {
        let error = queue::Plan::from_archive(source, incoming, Some(&layout), &c)
            .err()
            .expect("stale preview was enqueued");
        assert_eq!(error.code, Code::Changed);
    }
    assert!(!req.dest.exists());
}

#[test]
fn interactive_suggestion_respects_case_and_reservations_without_creating_anything() {
    let temp = tempfile::tempdir().unwrap();
    let c = control();
    let archive = make_root_archive(temp.path(), "bundle.zip", "bundle", &c);
    let root = temp.path().join("out");
    fs::create_dir_all(root.join("BUNDLE")).unwrap();
    fs::create_dir(root.join("bundle (2)")).unwrap();
    let req = request(&root, Conflict::Ask);
    let mut plan = SmartPlan::new(&archive, &req, None, &[root.join("bundle (3)")], &c).unwrap();
    assert!(plan.suggest_sibling(&c).unwrap());
    assert_eq!(plan.target(), root.join("bundle (4)"));
    assert!(!plan.suggest_sibling(&c).unwrap());
    assert!(!plan.target().exists());
    fs::write(plan.target(), b"late").unwrap();
    assert_eq!(
        plan.execute(&archive, &req, None, None, &c)
            .unwrap_err()
            .code,
        Code::Conflict
    );
    assert_eq!(fs::read(root.join("bundle (4)")).unwrap(), b"late");
    assert!(!root.join("bundle (5)").exists());
}
