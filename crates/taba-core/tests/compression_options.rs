use std::path::Path;
use taba_core::*;

#[test]
fn reject_options_whose_effect_the_selected_writer_cannot_preserve() {
    let valid = CreateOptions {
        format: Format::Seven,
        solid: true,
        threads: Some(2),
        algorithm: Algorithm::Lzma2,
        ..Default::default()
    };
    valid.validate(Path::new("out.7z")).unwrap();
    for bad in [
        CreateOptions {
            threads: Some(0),
            ..valid.clone()
        },
        CreateOptions {
            threads: Some(u32::MAX),
            ..valid.clone()
        },
        CreateOptions {
            algorithm: Algorithm::Deflate,
            ..valid.clone()
        },
        CreateOptions {
            level: Level::Store,
            ..valid.clone()
        },
        CreateOptions {
            recovery_volumes: Some(1),
            ..valid.clone()
        },
        CreateOptions {
            sfx: true,
            ..valid.clone()
        },
    ] {
        assert!(bad.validate(Path::new("out.7z")).is_err());
    }
    let tar_gz = CreateOptions {
        format: Format::Gzip,
        ..Default::default()
    };
    tar_gz.validate(Path::new("game.tar.gz")).unwrap();
    assert!(tar_gz.validate(Path::new("game.gz")).is_err());
    assert!(
        CreateOptions {
            password: Some(Secret::new("unused".into())),
            ..tar_gz
        }
        .validate(Path::new("game.tar.gz"))
        .is_err()
    );
    assert_eq!(
        suggested_name(&["game".into()], true, Format::Gzip),
        "game.tar.gz"
    );
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Control) {
    #[cfg(windows)]
    {
        static SETUP: std::sync::Once = std::sync::Once::new();
        SETUP.call_once(|| {
            let path = backend_path();
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engine/7z.dll");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            if !path.is_file() {
                std::fs::copy(&source, &path).unwrap();
            }
            assert_eq!(std::fs::read(source).unwrap(), std::fs::read(path).unwrap());
        });
    }
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("drivers");
    std::fs::create_dir_all(src.join("旧")).unwrap();
    std::fs::create_dir(src.join("empty")).unwrap();
    std::fs::write(src.join("灰.cat"), b"signature").unwrap();
    std::fs::write(src.join("setup.INF"), b"setup").unwrap();
    std::fs::write(src.join("旧/old.cat"), b"unused").unwrap();
    std::fs::write(src.join(".hidden"), b"hidden").unwrap();
    (root, src, Control::default())
}

#[test]
fn create_filtered_tree_and_refuse_empty_selection() {
    let (root, src, c) = fixture();
    let opts = CreateOptions {
        include: vec!["*.cat;*.inf".into()],
        exclude: vec!["旧".into()],
        ..Default::default()
    };
    let archive = root.path().join("sys.zip");
    create(&archive, std::slice::from_ref(&src), &opts, &c).unwrap();
    let check = Control::default();
    let a = list(&archive, None, &check).unwrap();
    let mut paths = a
        .entries
        .iter()
        .map(|e| e.path.as_str())
        .collect::<Vec<_>>();
    paths.sort();
    assert_eq!(paths, ["drivers", "drivers/setup.INF", "drivers/灰.cat"]);
    test(&a, None, &check).unwrap();
    let skip = root.path().join("missing/no.zip");
    let empty = CreateOptions {
        include: vec!["*.missing".into()],
        ..opts
    };
    assert_eq!(
        create(&skip, &[src], &empty, &Control::default())
            .unwrap_err()
            .code,
        Code::MissingEntry
    );
    assert!(!skip.parent().unwrap().exists());
}

#[cfg(target_os = "linux")]
#[test]
fn queue_round_trip_carries_filters_and_does_not_store_password() {
    let (root, src, c) = fixture();
    let opts = CreateOptions {
        include: vec!["*.inf".into()],
        threads: Some(2),
        algorithm: Algorithm::Deflate,
        password: Some(Secret::new("fake-secret".into())),
        ..Default::default()
    };
    let path = root.path().join("q.zip");
    let plan = queue::Plan::create(path.clone(), vec![src], &opts).unwrap();
    let json = serde_json::to_string(&plan).unwrap();
    assert!(!json.contains("fake-secret"));
    let plan = serde_json::from_str(&json).unwrap();
    queue::run(&plan, opts.password.as_deref().map(String::as_str), &c).unwrap();
    let a = list(&path, None, &Control::default()).unwrap();
    assert_eq!(a.entries.len(), 2);
    assert!(
        a.entries
            .iter()
            .any(|e| e.path == "drivers/setup.INF" && e.encrypted)
    );
}

#[test]
fn tar_variants_store_one_tree_and_never_replace_an_existing_output() {
    for format in [Format::Tar, Format::Gzip, Format::Bzip2, Format::Xz] {
        let (root, src, c) = fixture();
        let opts = CreateOptions {
            format,
            ..Default::default()
        };
        let out = root
            .path()
            .join(format!("driver.{}", format.output_extension()));
        create(&out, std::slice::from_ref(&src), &opts, &c)
            .unwrap_or_else(|e| panic!("{format:?}: {e:?}"));
        let before = std::fs::read(&out).unwrap();
        let a = list(&out, None, &Control::default()).unwrap();
        assert_eq!(a.format, Format::Tar);
        test(&a, None, &Control::default()).unwrap();
        let dest = root.path().join("out");
        extract(
            &a,
            &ExtractRequest {
                dest: dest.clone(),
                selection: Selection::all(),
                conflict: Conflict::Fail,
            },
            None,
            &Control::default(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(dest.join("drivers/灰.cat")).unwrap(),
            b"signature"
        );
        assert_eq!(
            std::fs::read(dest.join("drivers/.hidden")).unwrap(),
            b"hidden"
        );
        assert!(dest.join("drivers/empty").is_dir());
        assert_eq!(
            create(&out, &[src], &opts, &Control::default())
                .unwrap_err()
                .code,
            Code::Conflict
        );
        assert_eq!(before, std::fs::read(&out).unwrap());
    }
}

#[test]
fn portable_preset_requires_a_new_password_and_excludes_paths_and_authorizations() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("preset.json");
    let o = CreateOptions {
        format: Format::Seven,
        level: Level::Fast,
        algorithm: Algorithm::Lzma2,
        threads: Some(2),
        password: Some(Secret::new("never-write".into())),
        encrypt_names: true,
        include: vec!["*.txt".into()],
        ..Default::default()
    };
    let mut preset = Preset::from_options("资料".into(), &o);
    preset.directory = Some(temp.path().join("sensitive"));
    preset.background = true;
    preset.export(&path).unwrap();
    let bytes = std::fs::read_to_string(&path).unwrap();
    assert!(!bytes.contains("sensitive") && !bytes.contains("never-write"));
    let p = Preset::import(&path).unwrap();
    assert!(p.authorize(None).is_err());
    assert!(p.encrypted && !p.background && p.directory.is_none());
    let loaded = p.authorize(Some(Secret::new("new".into()))).unwrap();
    assert_eq!(loaded.threads, Some(2));
    assert_eq!(loaded.include, ["*.txt"]);
    assert!(preset.export(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
    for bad in [
        r#"{"name":"x","password":"unsafe"}"#,
        r#"{"name":"x","delete_sources":true}"#,
        r#"{"name":"x","threads":0}"#,
        r#"{"name":"x","cache_dir":"/tmp"}"#,
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(Preset::import(&path).is_err());
    }
}

#[test]
fn foreground_batch_deduplicates_only_confirmed_missing_rar_groups() {
    let (root, _, c) = fixture();
    let mut paths = Vec::new();
    for (name, index) in [
        ("broken.part02.rar", 1),
        ("broken.part03.rar", 2),
        ("disguised.part02.rar", 0),
        ("disguised.part03.rar", 0),
    ] {
        let path = root.path().join(name);
        let mut header = b"Rar!\x1a\x07\x01\x00\0\0\0\0".to_vec();
        if index == 0 {
            header.extend_from_slice(&[3, 1, 0, 0]); // single archive
        } else {
            header.extend_from_slice(&[4, 1, 0, 3, index]);
        }
        std::fs::write(&path, header).unwrap();
        paths.push(path);
    }
    let plans = queue::batch(paths, None, "flat", false, false, Conflict::Skip, &c).unwrap();
    assert_eq!(plans.len(), 3);
    assert_eq!(
        plans[0].diagnostic_info.as_ref().unwrap().code,
        Code::MissingVolume
    );
    for plan in &plans[1..] {
        assert!(plan.diagnostic_info.is_none());
        assert_eq!(plan.members, std::slice::from_ref(&plan.source));
    }
}

#[test]
fn smart_batch_keeps_preview_targets_and_never_merges_colliding_archives() {
    use std::fs;
    let (root, src, c) = fixture();
    let dest = root.path().join("out");
    fs::create_dir_all(dest.join("DRIVERS")).unwrap();
    let first = root.path().join("first.zip");
    let last = root.path().join("last.zip");
    create(
        &first,
        std::slice::from_ref(&src),
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    fs::copy(&first, &last).unwrap();
    let c = Control::default();
    let plans = queue::batch(
        vec![last, first],
        Some(dest.clone()),
        "smart",
        false,
        false,
        Conflict::Overwrite,
        &c,
    )
    .unwrap();
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[0].dest, Some(dest.join("drivers (2)")));
    assert_eq!(plans[1].dest, Some(dest.join("drivers (3)")));
    for p in &plans {
        let json = serde_json::to_string(p).unwrap();
        assert!(!json.contains("setup.INF"));
        let restored: queue::Plan = serde_json::from_str(&json).unwrap();
        queue::run(&restored, None, &Control::default()).unwrap();
        let path = p.dest.as_ref().unwrap();
        assert_eq!(fs::read(path.join("setup.INF")).unwrap(), b"setup");
        assert!(path.join("empty").is_dir());
        assert!(!path.join("drivers").exists());
    }
    let error = queue::run(&plans[0], None, &Control::default()).unwrap_err();
    assert_eq!(error.code, Code::Conflict);
    assert_eq!(fs::read_dir(dest.join("DRIVERS")).unwrap().count(), 0);
}

#[test]
fn smart_batch_rejects_changed_source_and_a_destination_occupied_after_preview() {
    let (root, src, c) = fixture();
    let dest = root.path().join("out");
    let archive = root.path().join("source.zip");
    create(&archive, &[src], &CreateOptions::default(), &c).unwrap();
    let c = Control::default();
    let plans = queue::batch(
        vec![archive.clone()],
        Some(dest.clone()),
        "smart",
        false,
        false,
        Conflict::Overwrite,
        &c,
    )
    .unwrap();
    std::fs::create_dir_all(dest.join("drivers")).unwrap();
    let occupied = dest.join("drivers/setup.INF");
    std::fs::write(&occupied, b"before").unwrap();
    let opened = list(&archive, None, &c).unwrap();
    assert_eq!(
        plans[0].preview_mappings(&opened, &c).unwrap_err().code,
        Code::Conflict
    );
    assert_eq!(
        queue::run(&plans[0], None, &c).unwrap_err().code,
        Code::Conflict
    );
    std::fs::write(archive, b"new").unwrap();
    assert_eq!(
        queue::run(&plans[0], None, &Control::default())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(std::fs::read(occupied).unwrap(), b"before");
}
