use super::*;

fn packet(paths: &[&[u8]]) -> Vec<u8> {
    let mut frame = b"TABAPTH1".to_vec();
    frame.extend((paths.len() as u32).to_le_bytes());
    for path in paths {
        frame.extend((path.len() as u32).to_le_bytes());
        frame.extend(*path);
    }
    frame
}

#[test]
fn framing_preserves_order_and_rejects_every_truncated_prefix() {
    let root = tempfile::tempdir().unwrap();
    let paths =
        ["-dash.zip", "a b", "中文 日本", "comma, %U #", "a b"].map(|s| root.path().join(s));
    let bytes = packet(&paths.each_ref().map(|p| p.to_str().unwrap().as_bytes()));
    assert_eq!(read_paths(&bytes[..]).unwrap(), paths);
    for i in 0..bytes.len() {
        assert!(read_paths(&bytes[..i]).is_err(), "prefix {i}");
    }
    let mut invalid = bytes.clone();
    invalid[7] = b'2';
    assert!(read_paths(&invalid[..]).is_err());
    invalid = bytes.clone();
    invalid.push(0);
    assert!(read_paths(&invalid[..]).is_err());
    invalid = bytes;
    invalid[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(read_paths(&invalid[..]).unwrap_err().code, Code::Limit);
}

#[test]
fn no_implicit_selection_or_partial_conversion() {
    for bad in [
        packet(&[]),
        packet(&[b""]),
        packet(&[b"./relative"]),
        packet(&[b"/one", b"/\xff"]),
        packet(&[b"/two\0"]),
    ] {
        assert!(read_paths(&bad[..]).is_err());
    }
    let mut launch = Launch {
        action: Action::Open,
        new_window: false,
        paths: vec![],
    };
    launch.validate().unwrap();
    launch.action = Action::Quick;
    assert!(launch.validate().is_err());
    let root = tempfile::tempdir().unwrap();
    launch.paths = vec![root.path().into(), root.path().join("absent")];
    assert_eq!(launch.verify().unwrap_err().code, Code::NotFound);
    assert!(root.path().read_dir().unwrap().next().is_none());
}

#[test]
fn long_selection_keeps_last_item_and_enforces_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("z");
    let encoded = path.to_str().unwrap().as_bytes();
    let mut large = vec![encoded; 100_000];
    let frame = packet(&large);
    if frame.len() <= MAX_BYTES {
        let read = read_paths(frame.as_slice()).unwrap();
        assert_eq!(read.len(), large.len());
        assert_eq!(read.last().unwrap(), &path);
    } else {
        assert_eq!(read_paths(frame.as_slice()).unwrap_err().code, Code::Limit);
    }
    large.push(encoded);
    assert_eq!(
        read_paths(packet(&large).as_slice()).unwrap_err().code,
        Code::Limit
    );
}

#[cfg(target_os = "linux")]
#[test]
fn nautilus_checks_both_complete_env_values_without_splitting_paths() {
    let uris = b"file:///tmp/-100%25.zip\nfile:///tmp/a%0A%27b\n";
    let paths = b"/tmp/-100%.zip\n/tmp/a\n'b\n";
    assert_eq!(
        nautilus(uris, paths).unwrap(),
        [PathBuf::from("/tmp/-100%.zip"), PathBuf::from("/tmp/a\n'b")]
    );
    for n in 0..uris.len() {
        assert!(nautilus(&uris[..n], paths).is_err());
    }
    for n in 0..paths.len() {
        assert!(nautilus(uris, &paths[..n]).is_err());
    }
    assert!(nautilus(b"file:///tmp/a\nsmb://remote/share\n", b"/tmp/a\n").is_err());
    assert!(nautilus(b"#skip\nfile:///tmp/a\n", b"/tmp/a\n").is_err());
}
