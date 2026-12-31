#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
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

fn synthetic_payload(length: usize) -> Vec<u8> {
    let mut state = 0x7f4a_7c15u32;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn rar_options(volume: bool) -> CreateOptions {
    CreateOptions {
        format: Format::Rar,
        threads: Some(1),
        volume: volume.then_some(65536),
        recovery_volumes: volume.then_some(2),
        ..Default::default()
    }
}

fn copy_group(paths: &[PathBuf], destination: &Path) -> Vec<PathBuf> {
    fs::create_dir(destination).unwrap();
    paths
        .iter()
        .map(|path| {
            let copy = destination.join(path.file_name().unwrap());
            fs::copy(path, &copy).unwrap();
            copy
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn reconstruct(engine: &Path, directory: &Path) -> std::process::ExitStatus {
    Command::new(engine)
        .args([
            "rc",
            "-cfg-",
            "-@",
            "-idq",
            "-p-",
            "-o-",
            "--",
            "archive.part1.rev",
        ])
        .current_dir(directory)
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
}

#[test]
fn rar_thread_and_recovery_volume_options_have_bounded_ranges() {
    let valid = CreateOptions {
        format: Format::Rar,
        volume: Some(65536),
        threads: Some(1),
        recovery_volumes: Some(1),
        ..Default::default()
    };
    valid.validate(Path::new("archive.rar")).unwrap();

    for invalid in [
        CreateOptions {
            threads: Some(0),
            ..valid.clone()
        },
        CreateOptions {
            threads: Some(33),
            ..valid.clone()
        },
        CreateOptions {
            recovery_volumes: Some(0),
            ..valid.clone()
        },
        CreateOptions {
            recovery_volumes: Some(4096),
            ..valid.clone()
        },
        CreateOptions {
            volume: None,
            recovery_volumes: Some(1),
            ..valid.clone()
        },
    ] {
        assert!(invalid.validate(Path::new("archive.rar")).is_err());
    }

    CreateOptions {
        threads: Some(32),
        recovery_volumes: Some(4095),
        ..valid
    }
    .validate(Path::new("archive.rar"))
    .unwrap();
}

#[test]
fn rar_probe_reports_dictionary_threads_and_sfx_reason() {
    let c = control();
    let probe = rar::probe_info(&c, true);
    if probe.value["state"] != "available" {
        assert_eq!(probe.value["create"], false);
        assert!(probe.error.is_some());
        let matrix = compression_matrix(&probe.value);
        let rar = matrix
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["format"] == serde_json::json!(Format::Rar))
            .unwrap();
        assert_eq!(rar["create"], false);
        assert_eq!(rar["parameters"]["sfx"], false);
        return;
    }

    assert!(probe.value["dictionary"].is_boolean());
    assert!(probe.value["threads"].is_boolean());
    if probe.value["version"] == "7.23" {
        assert_eq!(
            probe.value["threads"], true,
            "mt<threads> must be exercised on RAR 7.23"
        );
    }
    assert_eq!(
        probe.value["threads"],
        compression_matrix(&probe.value)
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["format"] == serde_json::json!(Format::Rar))
            .unwrap()["parameters"]["threads"]
    );
    assert!(probe.value["volumes"].is_boolean());
    assert!(probe.value["recovery_record"].is_boolean());
    assert!(probe.value["solid"].is_boolean());
    assert!(probe.value["recovery_volumes"].is_boolean());
    assert!(probe.value["sfx"].is_boolean());
    if probe.value["sfx"] == false {
        assert!(
            probe.value["sfx_reason"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
    } else {
        assert!(probe.value["sfx_reason"].is_null());
    }
}

#[test]
fn rar_creation_publishes_recovery_volumes_after_data_volumes() {
    let c = control();
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("payload.bin");
    fs::write(&source, synthetic_payload(300_000)).unwrap();
    let output = directory.path().join("archive.rar");

    let probe = rar::probe_info(&c, true);
    let result = create(
        &output,
        std::slice::from_ref(&source),
        &rar_options(true),
        &c,
    );
    if probe.value["available"] != true
        || probe.value["recovery_volumes"] != true
        || probe.value["threads"] != true
    {
        let e = result.unwrap_err();
        assert_eq!(e.code, probe.error.map_or(Code::Unsupported, |e| e.code));
        assert_eq!(fs::read(&source).unwrap(), synthetic_payload(300_000));
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        return;
    }
    let report = result.unwrap();
    let completed = report
        .completed
        .iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let data = completed
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rar"))
        .cloned()
        .collect::<Vec<_>>();
    let recovery = completed
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rev"))
        .cloned()
        .collect::<Vec<_>>();

    assert!(data.len() >= 3);
    assert_eq!(recovery.len(), 2);
    assert!(
        completed[..data.len()]
            .iter()
            .all(|path| path.extension().is_some_and(|ext| ext == "rar"))
    );
    assert!(
        completed[data.len()..]
            .iter()
            .all(|path| path.extension().is_some_and(|ext| ext == "rev"))
    );
    let verified = rar::verify(&data[0], None, &c).unwrap();
    assert_eq!(verified.volumes, data.len());
}

#[cfg(target_os = "linux")]
#[test]
fn rar_recovery_reports_insufficient_material_by_readback() {
    let c = control();
    let probe = rar::probe_info(&c, true);
    if probe.value["state"] != "available"
        || probe.value["recovery_volumes"] != true
        || probe.value["threads"] != true
        || probe.value["reconstruct_one"] != true
    {
        assert!(
            probe.error.is_some()
                || ["recovery_volumes", "threads", "reconstruct_one"]
                    .into_iter()
                    .any(|name| probe.value[name] == false)
        );
        return;
    }
    let engine = PathBuf::from(probe.value["path"].as_str().unwrap());
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("payload.bin");
    fs::write(&source, synthetic_payload(300_000)).unwrap();
    let output = directory.path().join("archive.rar");
    let report = create(&output, &[source], &rar_options(true), &c).unwrap();
    let completed = report
        .completed
        .iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let data = completed
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rar"))
        .cloned()
        .collect::<Vec<_>>();
    let recovery = completed
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rev"))
        .cloned()
        .collect::<Vec<_>>();
    assert!(data.len() >= 4);
    assert_eq!(recovery.len(), 2);

    let sufficient = copy_group(&completed, &directory.path().join("sufficient"));
    let sufficient_data = sufficient
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rar"))
        .cloned()
        .collect::<Vec<_>>();
    let expected = fs::read(&sufficient_data[1]).unwrap();
    fs::remove_file(&sufficient_data[1]).unwrap();
    assert!(reconstruct(&engine, sufficient_data[0].parent().unwrap()).success());
    assert_eq!(fs::read(&sufficient_data[1]).unwrap(), expected);

    let insufficient = copy_group(&completed, &directory.path().join("insufficient"));
    let insufficient_data = insufficient
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rar"))
        .cloned()
        .collect::<Vec<_>>();
    for path in &insufficient_data[..3] {
        fs::remove_file(path).unwrap();
    }
    reconstruct(&engine, insufficient_data[0].parent().unwrap());
    assert!(insufficient_data[..3].iter().all(|path| !path.exists()));
}

#[test]
fn rar_filename_collision_includes_recovery_sidecars() {
    let c = control();
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("payload.bin");
    fs::write(&source, b"synthetic collision source").unwrap();
    let output = directory.path().join("archive.rar");
    let recovery = directory.path().join("archive.part1.rev");
    fs::write(&recovery, b"existing synthetic file").unwrap();

    let error = create(&output, &[source], &rar_options(true), &c).unwrap_err();
    assert_eq!(error.code, Code::Conflict);
    assert_eq!(fs::read(recovery).unwrap(), b"existing synthetic file");
}

#[test]
fn rar_wrong_password_and_corrupt_volume_are_reported() {
    let c = control();
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("payload.bin");
    fs::write(&source, synthetic_payload(300_000)).unwrap();

    let protected = directory.path().join("protected.rar");
    let probe = rar::probe_info(&c, true);
    let result = create(
        &protected,
        std::slice::from_ref(&source),
        &CreateOptions {
            format: Format::Rar,
            password: Some(Secret::new("synthetic-correct".to_owned())),
            ..Default::default()
        },
        &c,
    );
    if probe.value["password"] != true {
        assert_eq!(
            result.unwrap_err().code,
            probe.error.map_or(Code::Unsupported, |e| e.code)
        );
        assert!(!protected.exists());
        assert_eq!(fs::read(&source).unwrap(), synthetic_payload(300_000));
        return;
    }
    result.unwrap();
    let wrong = rar::verify(&protected, Some("synthetic-wrong"), &c).unwrap_err();
    assert_eq!(wrong.code, Code::WrongPassword);

    let split = directory.path().join("split.rar");
    let result = create(&split, &[source], &rar_options(true), &c);
    if probe.value["recovery_volumes"] != true || probe.value["threads"] != true {
        assert_eq!(result.unwrap_err().code, Code::Unsupported);
        return;
    }
    let report = result.unwrap();
    let data = report
        .completed
        .iter()
        .map(PathBuf::from)
        .filter(|path| path.extension().is_some_and(|ext| ext == "rar"))
        .collect::<Vec<_>>();
    let corrupt = copy_group(&data, &directory.path().join("corrupt"));
    let last = corrupt.last().unwrap();
    let mut bytes = fs::read(last).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x80;
    fs::write(last, bytes).unwrap();
    let error = rar::verify(&corrupt[0], None, &c).unwrap_err();
    assert_eq!(error.code, Code::Corrupt);
}
