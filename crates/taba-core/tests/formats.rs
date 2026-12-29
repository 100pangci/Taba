//! Format samples. Every container the program claims to support must be
//! readable through the engine, and everything else must fail with a code the
//! caller can act on.
use std::path::{Path, PathBuf};
use taba_core::*;

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}
// Cargo 可把每个集成测试放入独立的 build/<crate>/<hash>/out。
// 仅在测试进程内布置已校验的随包 DLL，保持发行程序的加载边界。
fn setup_engine() {
    #[cfg(windows)]
    {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            let dll = backend_path();
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engine/7z.dll");
            std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
            if !dll.exists() {
                std::fs::copy(&source, &dll).unwrap();
            }
            assert_eq!(std::fs::read(dll).unwrap(), std::fs::read(source).unwrap());
        });
    }
}

fn control() -> Control {
    setup_engine();
    Control::default()
}

const ZIP_SAMPLES: [(&str, Format); 4] = [
    ("打印机驱动.zip", Format::Zip),
    ("单字节.zip", Format::Zip),
    ("搜索.zip", Format::Zip),
    ("日期待核对.zip", Format::Zip),
];
const RAR_SAMPLES: [(&str, Format); 4] = [
    ("libarchive/test_read_format_rar_subblock.rar", Format::Rar),
    ("libarchive/test_read_format_rar_windows.rar", Format::Rar),
    ("libarchive/test_read_format_rar5_stored.rar", Format::Rar5),
    (
        "libarchive/test_read_format_rar5_compressed.rar",
        Format::Rar5,
    ),
];

#[test]
fn sample_headers_name_their_format() {
    for (name, format) in ZIP_SAMPLES.into_iter().chain(RAR_SAMPLES) {
        let bytes = std::fs::read(sample(name)).unwrap();
        assert_eq!(Format::detect(&bytes), Some(format), "{name}");
        let archive = list(&sample(name), None, &control()).unwrap();
        assert_eq!(archive.format, format, "{name}");
        assert!(!archive.entries.is_empty(), "{name}");
        test(&archive, None, &control()).unwrap();
    }
}

#[test]
fn tar_and_single_stream_samples_are_recognized_and_readable() {
    let samples = [
        ("样本.tar", Format::Tar),
        ("样本.gz", Format::Gzip),
        ("样本.bz2", Format::Bzip2),
        ("样本.xz", Format::Xz),
        ("样本.zst", Format::Zstd),
    ];
    for (name, format) in samples {
        let bytes = std::fs::read(sample(name)).unwrap();
        let header = &bytes[..bytes.len().min(512)];
        assert_eq!(Format::detect(header), Some(format), "{name}");
        let archive = list(&sample(name), None, &control()).unwrap();
        assert_eq!(archive.format, format, "{name}");
        assert!(!archive.entries.is_empty(), "{name}");
        test(&archive, None, &control()).unwrap();
        let file = archive
            .entries
            .iter()
            .find(|entry| !entry.dir())
            .expect("sample file");
        assert!(
            !file.path.is_empty(),
            "single stream needs a safe name: {name}"
        );
        assert_eq!(relative(&file.path).unwrap(), file.path, "{name}");
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("输出");
        extract(
            &archive,
            &ExtractRequest {
                selection: Selection::all(),
                dest: dest.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &control(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(dest.join(&file.path)).unwrap(),
            b"Taba single-stream sample\n"
        );
    }
}

#[test]
fn zip_samples_extract_their_content() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = list(&sample("打印机驱动.zip"), None, &control()).unwrap();
    assert_eq!(archive.entries.len(), 5);
    assert!(archive.entries.iter().any(|e| e.dir()));
    let dest = tmp.path().join("驱动");
    let report = extract(
        &archive,
        &ExtractRequest {
            selection: Selection::all(),
            dest: dest.clone(),
            conflict: Conflict::Fail,
        },
        None,
        &control(),
    )
    .unwrap();
    assert_eq!(report.completed.len(), 5);
    assert_eq!(
        std::fs::read(dest.join("Drivers/x64/打印机.inf")).unwrap(),
        b"Taba demo, inert x64 text\r\n"
    );
    assert_eq!(
        std::fs::read(dest.join("Drivers/arm64/打印机.inf")).unwrap(),
        b"Taba demo, inert ARM64 text\r\n"
    );
    assert!(dest.join("Drivers/空目录").is_dir());
}

#[test]
fn small_zip_samples_keep_their_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, entry, expected) in [
        ("单字节.zip", "one.txt", &b"x"[..]),
        ("日期待核对.zip", "核对.txt", &b"Taba text"[..]),
    ] {
        let archive = list(&sample(name), None, &control()).unwrap();
        assert_eq!(archive.entries.len(), 1);
        let dest = tmp.path().join(name);
        extract(
            &archive,
            &ExtractRequest {
                selection: Selection {
                    base: String::new(),
                    entries: vec![entry.into()],
                },
                dest: dest.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &control(),
        )
        .unwrap();
        assert_eq!(std::fs::read(dest.join(entry)).unwrap(), expected, "{name}");
    }
}

#[test]
fn many_entries_sample_stays_complete() {
    let archive = list(&sample("搜索.zip"), None, &control()).unwrap();
    assert_eq!(archive.entries.len(), 128);
    let last = archive.entries.last().unwrap();
    assert_eq!(last.path, "资料/日本語/目标说明.txt");
    assert_eq!(last.size, Some(7600));
}

#[test]
fn rar_samples_are_read_only() {
    for (name, format) in RAR_SAMPLES {
        let archive = list(&sample(name), None, &control()).unwrap();
        assert_eq!(archive.format, format, "{name}");
        assert!(archive.delete_reason().is_some(), "{name}");
        assert!(!format.capabilities(Level::Normal).delete, "{name}");
    }
    // RAR5 cannot be written at all, RAR only on Linux.
    assert!(!Format::Rar5.capabilities(Level::Normal).create);
    assert!(Format::Zip.capabilities(Level::Normal).delete);
    assert!(Format::Seven.capabilities(Level::Normal).create);
}

#[test]
fn unsupported_and_broken_inputs_get_clear_codes() {
    let tmp = tempfile::tempdir().unwrap();
    let plain = tmp.path().join("说明.txt");
    std::fs::write(&plain, b"not an archive").unwrap();
    assert_eq!(
        list(&plain, None, &control()).unwrap_err().code,
        Code::Unsupported
    );
    let broken = tmp.path().join("损坏.zip");
    std::fs::write(&broken, b"PK\x03\x04 not really a zip").unwrap();
    assert_eq!(
        list(&broken, None, &control()).unwrap_err().code,
        Code::Corrupt
    );
}

#[test]
fn engine_reports_the_formats_it_can_use() {
    setup_engine();
    let support = engine_support();
    eprintln!("engine: {support:?}");
    for format in [
        Format::Zip,
        Format::Seven,
        Format::Rar,
        Format::Rar5,
        Format::Tar,
        Format::Gzip,
        Format::Bzip2,
        Format::Xz,
        Format::Zstd,
    ] {
        assert!(support.can_read(format), "{format:?}");
    }
    assert!(support.can_create(Format::Zip));
    assert!(support.can_create(Format::Seven));
    if support.installed {
        assert!(support.read.zip && support.read.seven);
        assert!(support.create.zip && support.create.seven);
    }
}

#[test]
fn created_archives_can_be_read_back() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("来源");
    std::fs::create_dir_all(source.join("子目录")).unwrap();
    std::fs::write(source.join("说明.txt"), "Taba 格式样本\n").unwrap();
    std::fs::write(source.join("子目录/数据.bin"), [7u8; 4096]).unwrap();
    for format in [Format::Zip, Format::Seven] {
        let out = tmp.path().join(format!("样本.{}", format.extension()));
        let report = create(
            &out,
            std::slice::from_ref(&source),
            &CreateOptions {
                format,
                ..Default::default()
            },
            &control(),
        )
        .unwrap();
        assert_eq!(report.completed.len(), 1);
        let archive = list(&out, None, &control()).unwrap();
        assert_eq!(archive.format, format);
        test(&archive, None, &control()).unwrap();
        let dest = tmp.path().join(format!("输出-{}", format.extension()));
        extract(
            &archive,
            &ExtractRequest {
                selection: Selection::all(),
                dest: dest.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &control(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(dest.join("来源/说明.txt")).unwrap(),
            "Taba 格式样本\n".as_bytes()
        );
        assert_eq!(
            std::fs::read(dest.join("来源/子目录/数据.bin")).unwrap(),
            vec![7u8; 4096]
        );
    }
}

#[test]
fn legacy_format_names_still_load() {
    for (text, format) in [
        ("\"zip\"", Format::Zip),
        ("\"7z\"", Format::Seven),
        ("\"rar\"", Format::Rar),
        ("\"rar5\"", Format::Rar5),
        ("\"7zip\"", Format::Seven),
        ("\"rar4\"", Format::Rar),
        ("\"r5\"", Format::Rar5),
        ("\" ZIP \"", Format::Zip),
    ] {
        assert_eq!(
            serde_json::from_str::<Format>(text).unwrap(),
            format,
            "{text}"
        );
    }
    assert!(serde_json::from_str::<Format>("\"magic\"").is_err());
    for (format, text) in [
        (Format::Zip, "\"zip\""),
        (Format::Seven, "\"7z\""),
        (Format::Rar, "\"rar\""),
        (Format::Rar5, "\"rar5\""),
        (Format::Tar, "\"tar\""),
        (Format::Gzip, "\"gzip\""),
        (Format::Bzip2, "\"bzip2\""),
        (Format::Xz, "\"xz\""),
        (Format::Zstd, "\"zstd\""),
    ] {
        assert_eq!(serde_json::to_string(&format).unwrap(), text);
    }
}

#[test]
fn format_names_and_paths_agree() {
    assert_eq!(Format::from_name("7Z"), Some(Format::Seven));
    assert_eq!(Format::from_name("tar"), Some(Format::Tar));
    assert_eq!(Format::from_name("tgz"), Some(Format::Gzip));
    assert_eq!(Format::from_name("bz2"), Some(Format::Bzip2));
    assert_eq!(Format::from_name("xz"), Some(Format::Xz));
    assert_eq!(Format::from_name("zstd"), Some(Format::Zstd));
    assert_eq!(Format::for_path(Path::new("a.zip")), Some(Format::Zip));
    assert_eq!(Format::for_path(Path::new("a.7z")), Some(Format::Seven));
    assert_eq!(Format::for_path(Path::new("a.rar")), Some(Format::Rar));
    assert_eq!(Format::for_path(Path::new("a.7z.001")), Some(Format::Seven));
    assert_eq!(Format::for_path(Path::new("a.txt")), None);
    assert_eq!(Format::for_path(Path::new("a.tar")), Some(Format::Tar));
    assert_eq!(Format::for_path(Path::new("a.gz")), Some(Format::Gzip));
    assert_eq!(Format::for_path(Path::new("a.bz2")), Some(Format::Bzip2));
    assert_eq!(Format::for_path(Path::new("a.xz")), Some(Format::Xz));
    assert_eq!(Format::for_path(Path::new("a.zst")), Some(Format::Zstd));
}

#[test]
fn salvage_is_explicit_and_does_not_publish_bad_crc_data() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("example.rar");
    let out = dir.path().join("rescued");
    let mut bytes = std::fs::read(sample("libarchive/test_read_format_rar5_stored.rar")).unwrap();
    std::fs::write(&src, &bytes).unwrap();
    let report = salvage(&src, &out, None, &control()).unwrap();
    assert!(report.has_output() && report.is_partial());
    let proof = &report.salvage.unwrap()[0];
    assert_eq!(proof.status, SalvageStatus::Verified);
    let good = std::fs::read(out.join("helloworld.txt")).unwrap();
    assert_eq!(proof.sha256.as_ref(), Some(&sha256_hex(&good)));
    let at = bytes.windows(good.len()).position(|b| b == good).unwrap();
    bytes[at] ^= 1;
    std::fs::write(&src, &bytes).unwrap();
    let a = list(&src, None, &control()).unwrap();
    assert_eq!(test(&a, None, &control()).unwrap_err().code, Code::Corrupt);
    assert_eq!(
        salvage(&src, &out, None, &control()).unwrap_err().code,
        Code::Conflict
    );
    let dest = dir.path().join("empty");
    let failed = salvage(&src, &dest, None, &control()).unwrap();
    assert!(failed.is_partial() && !failed.has_output() && !dest.exists());
    assert_eq!(failed.salvage.unwrap()[0].status, SalvageStatus::Failed);
    assert_eq!(std::fs::read(&src).unwrap(), bytes);
    assert_eq!(std::fs::read(out.join("helloworld.txt")).unwrap(), good);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn signatures_override_hints_and_app_containers_reject_destructive_writes() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["demo.apk", "demo.JAR", "demo.ExE"] {
        let p = dir.path().join(name);
        std::fs::copy(sample("打印机驱动.zip"), &p).unwrap();
        let index = list(&p, None, &control()).unwrap();
        assert_eq!(index.format, Format::Zip);
        assert!(index.delete_block().is_some());
        assert!(CreateOptions::default().validate(&p).is_err());
        std::fs::copy(sample("libarchive/test_read_format_rar5_stored.rar"), &p).unwrap();
        assert_eq!(list(&p, None, &control()).unwrap().format, Format::Rar5);
    }
    let catalog = Catalog::read(dir.path(), None, &control()).unwrap();
    assert_eq!(catalog.rows.len(), 3);
    assert!(catalog.rows.iter().all(|r| r.archive_candidate()));
    let unsupported = dir.path().join("unrecognized.exe");
    std::fs::write(&unsupported, b"MZ neither a package nor a program").unwrap();
    assert_eq!(
        list(&unsupported, None, &control()).unwrap_err().code,
        Code::Unsupported
    );
}

#[test]
fn selected_files_are_independent_but_a_collision_never_filters_out_a_requested_entry() {
    let mut archive = list(&sample("打印机驱动.zip"), None, &control()).unwrap();
    let mut entry = archive.entries.iter().find(|e| !e.dir()).unwrap().clone();
    let choice = Selection {
        base: String::new(),
        entries: vec![entry.path.clone()],
    };
    entry.path = "../off-limits".into();
    entry.index = archive.entries.len() as u32;
    archive.entries.push(entry.clone());
    assert_eq!(
        mapping(&archive, &Selection::all()).unwrap_err().code,
        Code::UnsafePath
    );
    assert_eq!(mapping(&archive, &choice).unwrap().len(), 1);
    entry.path = choice.entries[0].clone();
    entry.index += 1;
    archive.entries.push(entry);
    assert_eq!(
        mapping(&archive, &choice).unwrap_err().code,
        Code::Ambiguous
    );
}
