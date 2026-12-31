use std::{fs, sync::Arc};
use taba_core::{Code, Control, CreateOptions, create, list, viewer::Viewer};

#[test]
fn checksums_stream_from_one_version_and_compare_without_guessing() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("test.inf");
    fs::write(&file, b"abc").unwrap();
    let c = Control::default();
    let view = Viewer::disk(&file, &c).unwrap();
    assert!(!view.staged());
    let sums = view.checksums(&c).unwrap();
    assert_eq!(sums.crc32, "352441c2");
    assert_eq!(sums.md5, "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        sums.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(sums.matches(" 352441C2 ").unwrap());
    assert!(sums.matches(&sums.md5).unwrap());
    assert!(sums.matches(&sums.sha256).unwrap());
    assert!(!sums.matches("00000000").unwrap());
    for bad in ["0", "0000000_", "MD5:1234", ""] {
        assert_eq!(sums.matches(bad).unwrap_err().code, Code::InvalidOption);
    }
    let other = root.path().join("other");
    fs::write(&other, b"abc").unwrap();
    fs::remove_file(&file).unwrap();
    fs::rename(other, &file).unwrap();
    assert_eq!(view.checksums(&c).unwrap_err().code, Code::Changed);
}

#[test]
fn archive_preview_is_bound_to_its_original_and_not_an_edit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("large.inf");
    let bundle = dir.path().join("bundle.zip");
    fs::write(&file, b"abc").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(9 << 20)
        .unwrap();
    create(
        &bundle,
        std::slice::from_ref(&file),
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    let c = Control::default();
    let archive = Arc::new(list(&bundle, None, &c).unwrap());
    let view = Viewer::entry(archive.clone(), "large.inf", None, &c).unwrap();
    assert!(view.staged());
    assert_eq!(view.size(), 9 << 20);
    assert_eq!(
        view.checksums(&c).unwrap(),
        Viewer::disk(&file, &c).unwrap().checksums(&c).unwrap()
    );
    assert!(Viewer::entry(archive, "other.inf", None, &c).is_err());
    fs::write(bundle, b"external replacement").unwrap();
    assert_eq!(view.checksums(&c).unwrap_err().code, Code::Changed);
}

#[test]
fn cancelled_hash_returns_no_partial_digest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("payload");
    fs::File::create(&path).unwrap().set_len(8 << 20).unwrap();
    let c = Control::default();
    let view = Viewer::disk(&path, &c).unwrap();
    c.cancel();
    assert_eq!(view.checksums(&c).unwrap_err().code, Code::Cancelled);
}

#[test]
fn cancelling_a_paused_checksum_or_replacing_its_input_rejects_the_result() {
    use std::time::{Duration, Instant};
    use taba_core::{Language, Phase};
    for cancel in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checksum");
        fs::File::create(&path).unwrap().set_len(2 << 20).unwrap();
        let c = Control::default();
        let view = Viewer::disk(&path, &c).unwrap();
        c.pause_at_bytes(Language::Chinese.text("stage.checksums"), 1);
        let task = c.clone();
        let handle = std::thread::spawn(move || view.checksums(&task));
        let deadline = Instant::now() + Duration::from_secs(10);
        while c.snapshot().phase != Phase::Paused && !handle.is_finished() {
            if Instant::now() > deadline {
                c.cancel();
                panic!("checksum did not pause");
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(c.snapshot().bytes, 256 * 1024);
        if cancel {
            c.cancel();
        } else {
            fs::write(&path, b"saved while reading").unwrap();
            c.resume();
        }
        let err = handle.join().unwrap().unwrap_err();
        assert_eq!(
            err.code,
            if cancel {
                Code::Cancelled
            } else {
                Code::Changed
            }
        );
    }
}
