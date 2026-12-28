use std::path::Path;
use taba_core::*;
fn setup() -> tempfile::TempDir {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        #[cfg(windows)]
        {
            let dll = backend_path();
            std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
            if !dll.exists() {
                std::fs::copy("../../engine/7z.dll", dll).unwrap();
            }
        }
        std::fs::create_dir_all("../../qa").unwrap();
    });
    tempfile::tempdir_in("../../qa").unwrap()
}
#[test]
fn genuine_zip() {
    let tmp = setup();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/打印机驱动.zip");
    let control = Control::default();
    let archive = list(&path, None, &control).unwrap();
    assert_eq!(archive.entries.len(), 5);
    assert_eq!(archive.entries[0].path, "Drivers/x64/打印机.inf");
    assert!(archive.entries[4].dir());
    assert!(archive.entries.iter().all(|e| !e.link));
    test(&archive, None, &control).unwrap();

    let req = ExtractRequest {
        selection: Selection {
            base: "Drivers/x64".into(),
            entries: vec!["打印机.inf".into(), "打印机.cat".into()],
        },
        dest: tmp.path().join("选择 输出"),
        conflict: Conflict::Fail,
    };
    let result = extract(&archive, &req, None, &control).unwrap();
    assert_eq!(result.completed.len(), 2);
    assert_eq!(std::fs::read_dir(&req.dest).unwrap().count(), 2);
    assert_eq!(
        std::fs::read(req.dest.join("打印机.inf")).unwrap(),
        b"Taba demo, inert x64 text\r\n"
    );
    assert_eq!(
        extract(&archive, &req, None, &control).unwrap_err().code,
        Code::Conflict
    );
}

#[test]
fn rar_fixtures() {
    let tmp = setup();
    let files = [
        (
            "rar_subblock",
            "test.txt",
            b"test text document\r\n".to_vec(),
            Format::Rar,
        ),
        (
            "rar_windows",
            "testdir/test.txt",
            b"test text file\r\n".to_vec(),
            Format::Rar,
        ),
        (
            "rar5_stored",
            "helloworld.txt",
            b"hello libarchive test suite!\n".to_vec(),
            Format::Rar5,
        ),
        (
            "rar5_compressed",
            "test.bin",
            (1i32..=300)
                .flat_map(|i| (i * i - 3 * i + 1).max(0).to_le_bytes())
                .collect(),
            Format::Rar5,
        ),
    ];
    for (name, entry, expect, fmt) in files {
        let c = Control::default();
        let path = Path::new("tests/data/libarchive").join(format!("test_read_format_{name}.rar"));
        let a = list(&path, None, &c).unwrap();
        assert_eq!(a.format, fmt);
        assert!(a.delete_reason().is_some());
        test(&a, None, &c).unwrap();
        let output = tmp.path().join(name);
        let req = ExtractRequest {
            dest: output.clone(),
            selection: Selection {
                base: String::new(),
                entries: vec![entry.into()],
            },
            conflict: Conflict::Fail,
        };
        let r = extract(&a, &req, None, &c).unwrap();
        assert_eq!(r.completed, [entry]);
        assert_eq!(std::fs::read(output.join(entry)).unwrap(), expect);
        if name == "rar_windows" {
            assert!(!output.join("test.txt").exists());
            assert!(!output.join("testshortcut.lnk").exists());
        }
    }
}
#[test]
fn delete_exact_file_keep_neighbours() {
    for format in [Format::Zip, Format::Seven] {
        let tmp = setup();
        let root = tmp.path().join("Drivers");
        std::fs::create_dir_all(root.join("x64")).unwrap();
        std::fs::create_dir_all(root.join("arm64")).unwrap();
        for (rel, bytes) in [
            ("arm64/打印机.inf", "ARM"),
            ("x64/打印机.inf", "x64"),
            ("x64/打印机.inf.old", "old"),
        ] {
            std::fs::write(root.join(rel), bytes).unwrap();
        }
        let path = tmp.path().join(format!("copy.{}", format.extension()));
        create(
            &path,
            std::slice::from_ref(&root),
            &CreateOptions {
                format,
                ..Default::default()
            },
            &Control::default(),
        )
        .unwrap();
        let c = Control::default();
        let a = list(&path, None, &c).unwrap();
        let before = std::fs::read(&path).unwrap();
        let req = DeleteRequest::prepare(
            &a,
            Selection {
                base: "Drivers/x64".into(),
                entries: vec!["打印机.inf".into()],
            },
        )
        .unwrap();
        let stop = Control::default();
        stop.cancel();
        assert_eq!(delete(&a, &req, &stop).unwrap_err().code, Code::Cancelled);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(DeleteRequest::prepare(&a, Selection::all()).is_err());
        assert!(
            DeleteRequest::prepare(
                &a,
                Selection {
                    base: String::new(),
                    entries: vec!["Drivers".into()]
                }
            )
            .is_err()
        );
        let r = delete(&a, &req, &c).unwrap();
        assert_eq!(r.completed, ["Drivers/x64/打印机.inf"]);
        let c = Control::default();
        let a = list(&path, None, &c).unwrap();
        assert!(a.entries.iter().all(|e| e.path != "Drivers/x64/打印机.inf"));
        let output = tmp.path().join("out");
        extract(
            &a,
            &ExtractRequest {
                selection: Selection::all(),
                dest: output.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &c,
        )
        .unwrap();
        assert_eq!(
            std::fs::read(output.join("Drivers/arm64/打印机.inf")).unwrap(),
            b"ARM"
        );
        assert_eq!(
            std::fs::read(output.join("Drivers/x64/打印机.inf.old")).unwrap(),
            b"old"
        );
        assert_eq!(std::fs::read(root.join("x64/打印机.inf")).unwrap(), b"x64");
        assert_eq!(
            delete(&a, &req, &Control::default()).unwrap_err().code,
            Code::MissingEntry
        );
    }
}
#[test]
fn stale_archive_not_replaced() {
    let tmp = setup();
    let p = tmp.path().join("copy.zip");
    std::fs::copy("tests/data/打印机驱动.zip", &p).unwrap();
    let c = Control::default();
    let a = list(&p, None, &c).unwrap();
    let request = DeleteRequest::prepare(
        &a,
        Selection {
            base: "Drivers".into(),
            entries: vec!["arm64".into()],
        },
    )
    .unwrap();
    std::fs::write(&p, b"changed externally").unwrap();
    assert_eq!(delete(&a, &request, &c).unwrap_err().code, Code::Changed);
    assert_eq!(std::fs::read(&p).unwrap(), b"changed externally");
}
#[test]
fn reject_ambiguous_names() {
    for name in [
        "../x",
        "x/../a",
        "x//a",
        "/x",
        r"\\files\dir",
        "C:relative",
        "C:/x",
        "dir/a:b",
        "x/CON.txt",
        "Lpt1.",
        "COM2 ",
        "aux",
        "a/b ",
        "a/b.",
        "a\0b",
        "/",
        "x/PRN.log",
    ] {
        assert!(relative(name).is_err(), "{name}");
    }
    assert!(relative("Drivers/arm64/-@測試 & [１].txt").is_ok());
}
