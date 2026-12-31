use std::{
    fs,
    path::{Path, PathBuf},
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

fn create_output(output: &Path, sources: &[PathBuf], options: &CreateOptions) -> Report {
    create(output, sources, options, &control()).unwrap()
}

#[test]
fn successful_retirement_removes_the_verified_full_source_tree() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::write(source.join("keep.txt"), b"keep bytes").unwrap();
    fs::write(source.join("nested/data.bin"), [0x5au8; 8192]).unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let preview = retirement.preview();
    assert_eq!(preview.items().len(), 4);

    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    let proof = retirement
        .verify(&output, None, &delivered, &control())
        .unwrap();
    let report = retirement.finish(preview, proof, true, &control()).unwrap();

    assert!(!source.exists());
    assert_eq!(
        report
            .completed
            .iter()
            .filter(|path| path.starts_with("source"))
            .count(),
        4
    );
    assert!(fs::metadata(output).unwrap().len() > 0);
}

#[test]
fn filtered_retirement_removes_only_packed_files_and_keeps_other_tree_content() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::write(source.join("remove.txt"), b"remove").unwrap();
    fs::write(source.join("keep.txt"), b"keep").unwrap();
    fs::write(source.join("nested/keep.bin"), b"keep nested").unwrap();
    let output = temp.path().join("filtered.zip");
    let options = CreateOptions {
        include: vec!["remove.txt".into()],
        ..CreateOptions::default()
    };
    let mut retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    retirement
        .set_filter(&options.include, &options.exclude, &control())
        .unwrap();
    let preview = retirement.preview();
    assert_eq!(
        preview
            .items()
            .iter()
            .map(|item| item.archive_path.as_str())
            .collect::<Vec<_>>(),
        ["source/remove.txt"]
    );

    let delivered = create_output(&output, std::slice::from_ref(&source), &options);
    let proof = retirement
        .verify(&output, None, &delivered, &control())
        .unwrap();
    retirement.finish(preview, proof, true, &control()).unwrap();

    assert!(!source.join("remove.txt").exists());
    assert_eq!(fs::read(source.join("keep.txt")).unwrap(), b"keep");
    assert_eq!(
        fs::read(source.join("nested/keep.bin")).unwrap(),
        b"keep nested"
    );
    assert!(source.join("nested").is_dir());
}

#[test]
fn cli_style_single_directory_plan_accepts_a_filtered_delete_root() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.inf"), b"installer").unwrap();
    fs::write(source.join("b.cat"), b"catalog").unwrap();
    fs::write(source.join("logo.bin"), b"image").unwrap();
    let output = temp.path().join("tmp.zip");
    let options = CreateOptions {
        include: vec!["*.cat".into()],
        ..CreateOptions::default()
    };

    let plan =
        CreationWithRemoval::plan(&output, std::slice::from_ref(&source), &options, &control())
            .unwrap();
    assert_eq!(plan.items().len(), 1);
    assert_eq!(plan.items()[0].archive_path, "source/b.cat");
    assert_eq!(plan.confirmation_id().unwrap().len(), 64);
    plan.commit(true, None, &control(), |c| c.check()).unwrap();

    assert!(!source.join("b.cat").exists());
    assert_eq!(fs::read(source.join("a.inf")).unwrap(), b"installer");
    assert_eq!(fs::read(source.join("logo.bin")).unwrap(), b"image");
}

#[test]
fn changed_output_archive_is_rejected_without_retiring_sources() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"original source bytes").unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let preview = retirement.preview();
    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    fs::write(&output, b"changed archive").unwrap();

    assert!(
        retirement
            .verify(&output, None, &delivered, &control())
            .is_err()
    );
    assert_eq!(fs::read(&source).unwrap(), b"original source bytes");
    assert_eq!(preview.items().len(), 1);
}

#[test]
fn replaced_source_with_the_same_name_is_rejected_and_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"original source bytes").unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let preview = retirement.preview();
    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    let replacement = temp.path().join("replacement.txt");
    fs::write(&replacement, b"original source bytes").unwrap();
    fs::remove_file(&source).unwrap();
    fs::rename(&replacement, &source).unwrap();

    assert!(
        retirement
            .verify(&output, None, &delivered, &control())
            .is_err()
    );
    assert_eq!(fs::read(&source).unwrap(), b"original source bytes");
    assert_eq!(preview.items().len(), 1);
}

#[test]
fn cancellation_during_verification_keeps_sources() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"original source bytes").unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let _preview = retirement.preview();
    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    let cancelled = control();
    cancelled.cancel();

    let error = retirement
        .verify(&output, None, &delivered, &cancelled)
        .err()
        .expect("cancelled verification must fail");
    assert_eq!(error.code, Code::Cancelled);
    assert_eq!(fs::read(&source).unwrap(), b"original source bytes");
}

#[test]
fn disabled_retirement_keeps_sources_after_successful_verification() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"original source bytes").unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let preview = retirement.preview();
    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    let proof = retirement
        .verify(&output, None, &delivered, &control())
        .unwrap();

    let report = retirement
        .finish(preview, proof, false, &control())
        .unwrap();
    assert!(
        report
            .completed
            .iter()
            .any(|path| path.ends_with("bundle.zip"))
    );
    assert_eq!(fs::read(&source).unwrap(), b"original source bytes");
}

#[test]
fn compressed_tar_is_read_back_as_tar_before_source_retirement() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("payload.bin"), [0x35u8; 4096]).unwrap();
    let output = temp.path().join("bundle.tar.gz");
    let options = CreateOptions {
        format: Format::Gzip,
        ..CreateOptions::default()
    };
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let preview = retirement.preview();
    let delivered = create_output(&output, std::slice::from_ref(&source), &options);
    let archive = list(&output, None, &control()).unwrap();
    assert_eq!(archive.format, Format::Tar);
    assert!(!archive.encrypted());

    let proof = retirement
        .verify(&output, None, &delivered, &control())
        .unwrap();
    retirement.finish(preview, proof, true, &control()).unwrap();

    assert!(!source.exists());
}

#[test]
fn partial_delivery_is_rejected_and_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"original source bytes").unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    let mut partial = delivered.clone();
    partial.failed.push("some-other-part".into());

    let error = retirement
        .verify(&output, None, &partial, &control())
        .err()
        .expect("partial delivery must not authorize source deletion");
    assert_eq!(error.code, Code::Changed);
    assert!(
        error
            .partial
            .as_ref()
            .is_some_and(|report| report.is_partial())
    );
    assert_eq!(fs::read(&source).unwrap(), b"original source bytes");
}

#[test]
fn confirmation_id_and_preview_bind_the_full_snapshot_and_filter() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("one.txt"), b"one").unwrap();
    fs::write(source.join("two.txt"), b"two").unwrap();
    let mut retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let all_id = retirement.confirmation_id();
    assert_eq!(all_id.len(), 64);
    assert!(all_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(serde_json::to_value(retirement.preview().items()).is_ok());

    retirement
        .set_filter(&["one.txt".into()], &[], &control())
        .unwrap();
    let filtered_id = retirement.confirmation_id();
    assert_ne!(all_id, filtered_id);
    assert_eq!(retirement.preview().items().len(), 1);
}

#[test]
fn cancellation_after_publication_attaches_the_delivered_report() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.txt");
    fs::write(&source, b"original source bytes").unwrap();
    let output = temp.path().join("bundle.zip");
    let retirement = RetirementPlan::new(std::slice::from_ref(&source), &control()).unwrap();
    let preview = retirement.preview();
    let delivered = create_output(
        &output,
        std::slice::from_ref(&source),
        &CreateOptions::default(),
    );
    let proof = retirement
        .verify(&output, None, &delivered, &control())
        .unwrap();
    let cancelled = control();
    cancelled.cancel();

    let error = retirement
        .finish(preview, proof, true, &cancelled)
        .expect_err("cancellation after publication must be reported");
    assert_eq!(error.code, Code::Cancelled);
    assert!(
        error
            .partial
            .as_ref()
            .is_some_and(|partial| partial.has_output())
    );
    assert_eq!(fs::read(&source).unwrap(), b"original source bytes");
}

#[test]
fn no_retirement_proof_without_an_exact_published_inventory() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("file");
    let out = temp.path().join("result.zip");
    fs::write(&src, b"material").unwrap();
    let plan = RetirementPlan::new(std::slice::from_ref(&src), &control()).unwrap();
    let delivered = create_output(&out, std::slice::from_ref(&src), &CreateOptions::default());
    for completed in [
        vec![],
        vec![temp.path().join("other.zip").display().to_string()],
    ] {
        let mut unrelated = delivered.clone();
        unrelated.completed = completed;
        match plan.verify(&out, None, &unrelated, &control()) {
            Err(error) => assert_eq!(error.code, Code::Changed),
            Ok(_) => panic!("another delivery must not authorize deletion"),
        }
    }
    let proof = plan.verify(&out, None, &delivered, &control()).unwrap();
    let preview = plan.preview();
    let archived = fs::read(&out).unwrap();
    fs::rename(&out, temp.path().join("other.zip")).unwrap();
    fs::write(&out, archived).unwrap();
    let error = plan.finish(preview, proof, true, &control()).unwrap_err();
    assert_eq!(error.code, Code::Changed);
    assert!(error.partial.is_some());
    assert_eq!(fs::read(src).unwrap(), b"material");
}
