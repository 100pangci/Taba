#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use taba_core::backend_path;
use taba_core::{Algorithm, CreateOptions, Format, Level, engine_support};
use taba_core::{Control, create};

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

#[test]
#[cfg(all(debug_assertions, any(windows, target_os = "linux")))]
fn bundled_engine_reports_tar_and_stream_writers() {
    setup_engine();
    let support = engine_support();
    assert!(support.installed, "{}", support.path.display());
    for format in [
        Format::Tar,
        Format::Gzip,
        Format::Bzip2,
        Format::Xz,
        Format::Zstd,
        Format::Rar,
    ] {
        assert!(
            support.can_read(format),
            "missing reader for {}",
            format.tag()
        );
    }
    for format in [
        Format::Zip,
        Format::Seven,
        Format::Tar,
        Format::Gzip,
        Format::Bzip2,
        Format::Xz,
    ] {
        assert!(
            support.can_create(format),
            "missing writer for {}",
            format.tag()
        );
    }
    assert!(!support.can_create(Format::Rar));
    assert!(!support.can_create(Format::Zstd));
    for format in [
        Format::Zip,
        Format::Seven,
        Format::Tar,
        Format::Gzip,
        Format::Bzip2,
        Format::Xz,
    ] {
        assert!(
            support.can_update(format),
            "missing update interface for {}",
            format.tag()
        );
    }
    assert!(!support.can_update(Format::Zstd));
    assert!(!support.can_update(Format::Rar));
}

fn assert_encoded_method(format: Format, algorithm: Algorithm, method: &str) {
    setup_engine();
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("重复内容.txt");
    let bytes = b"taba synthetic compression fixture\n".repeat(8192);
    std::fs::write(&input, bytes).unwrap();
    let output = root
        .path()
        .join(format!("out.{}", format.output_extension()));
    let report = create(
        &output,
        &[input],
        &CreateOptions {
            format,
            level: Level::Normal,
            algorithm,
            threads: Some(2),
            solid: format == Format::Seven,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap_or_else(|error| panic!("{format:?} with {algorithm:?}: {error:?}"));
    let methods = report.compression.unwrap().methods;
    assert!(
        methods.iter().any(|actual| actual
            .to_ascii_lowercase()
            .contains(&method.to_ascii_lowercase())),
        "{format:?} with {algorithm:?} reported {methods:?}"
    );
}

#[test]
#[cfg(all(debug_assertions, any(windows, target_os = "linux")))]
fn archive_methods_match_the_selected_algorithm() {
    for (algorithm, method) in [
        (Algorithm::Deflate, "deflate"),
        (Algorithm::Deflate64, "deflate64"),
        (Algorithm::Bzip2, "bzip2"),
        (Algorithm::Lzma, "lzma"),
        (Algorithm::Ppmd, "ppmd"),
    ] {
        assert_encoded_method(Format::Zip, algorithm, method);
    }
    for (algorithm, method) in [
        (Algorithm::Lzma2, "lzma2"),
        (Algorithm::Lzma, "lzma"),
        (Algorithm::Bzip2, "bzip2"),
        (Algorithm::Ppmd, "ppmd"),
    ] {
        assert_encoded_method(Format::Seven, algorithm, method);
    }
}

#[test]
#[cfg(all(debug_assertions, any(windows, target_os = "linux")))]
fn xz_dictionary_is_passed_as_bytes_through_the_shared_ffi_field() {
    setup_engine();
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("字典测试.txt");
    std::fs::write(&input, b"synthetic xz dictionary fixture\n".repeat(4096)).unwrap();
    let output = root.path().join("out.tar.xz");
    let report = create(
        &output,
        &[input],
        &CreateOptions {
            format: Format::Xz,
            dictionary: Some(64 * 1024),
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap_or_else(|error| panic!("XZ dictionary: {error:?}"));
    assert_eq!(
        report.compression.unwrap().dictionary_limit,
        Some(64 * 1024)
    );
}
