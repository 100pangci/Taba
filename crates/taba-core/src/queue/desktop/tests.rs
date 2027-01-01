use super::*;
use std::process::Command;

fn sample(dir: &std::path::Path) -> Launch {
    let mut paths = vec![];
    for file in ["-a.zip", "日本 100%.zip", "%1.zip"] {
        let path = dir.join(file);
        std::fs::write(&path, b"test").unwrap();
        paths.push(path);
    }
    Launch {
        action: Action::Add,
        new_window: false,
        paths,
    }
}

#[test]
fn version_count_and_complete_payload_are_required() {
    let temp = tempfile::tempdir().unwrap();
    let request = sample(temp.path());
    let mut bytes = encode(&request).unwrap();
    for end in 0..bytes.len() {
        assert!(decode(&bytes[..end]).is_err(), "accepted {end}");
    }
    assert_eq!(decode(&bytes).unwrap(), request);
    bytes[7] = b'2';
    assert!(decode(&bytes).is_err());
    bytes[7] = b'1';
    bytes.push(0);
    assert!(decode(&bytes).is_err());
    for action in Action::ALL {
        let launch = Launch {
            action,
            new_window: true,
            ..request.clone()
        };
        assert_eq!(decode(&encode(&launch).unwrap()).unwrap(), launch);
    }
}

#[test]
fn delivery_requires_a_live_ack_and_shutdown_releases_the_endpoint() {
    const ISOLATED: &str = "TABA_TEST_GUI_ISOLATED";
    if std::env::var_os(ISOLATED).is_none() {
        #[cfg(target_os = "linux")]
        let home = tempfile::tempdir().unwrap();
        #[cfg(target_os = "linux")]
        let runtime = {
            use std::os::unix::fs::DirBuilderExt;
            let path = home.path().join("long-".repeat(25));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            path
        };
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", std::thread::current().name().unwrap()]);
        for name in [
            "SSH_CONNECTION",
            "SSH_CLIENT",
            "SSH_TTY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
        ] {
            child.env_remove(name);
        }
        #[cfg(target_os = "linux")]
        child.env("XDG_RUNTIME_DIR", &runtime).env("DISPLAY", ":47");
        let result = child.env(ISOLATED, "1").output().unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{result:?}"
        );
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let launch = sample(temp.path());
    let (tx, rx) = mpsc::channel();
    let callback = move |request: Launch| {
        if request.action == Action::Quick {
            return Err(busy());
        }
        if request.action == Action::Open {
            return Err(invalid());
        }
        tx.send(request).unwrap();
        Ok(())
    };
    let key = format!(
        "test-{}",
        crate::sha256_hex(temp.path().as_os_str().as_encoded_bytes())
    );
    let Instance::Primary(server) = start(key.clone(), &launch, callback).unwrap() else {
        panic!("no server");
    };
    let mut broken = transport::desktop_connect(&key).unwrap();
    broken.write_all(&500u32.to_be_bytes()).unwrap();
    broken.write_all(b"short").unwrap();
    drop(broken);
    let send = |launch: &Launch| {
        start(key.clone(), launch, |_| {
            panic!("secondary became the server")
        })
    };
    assert!(matches!(send(&launch), Ok(Instance::Forwarded)));
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), launch);
    let rejected = Launch {
        action: Action::Quick,
        ..launch.clone()
    };
    assert!(matches!(
        send(&rejected),
        Err(Error {
            code: Code::Conflict,
            ..
        })
    ));
    assert!(matches!(
        send(&Launch {
            action: Action::Open,
            ..launch.clone()
        }),
        Err(Error {
            code: Code::InvalidOption,
            ..
        })
    ));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| assert!(matches!(send(&launch), Ok(Instance::Forwarded))));
        }
    });
    for _ in 0..4 {
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), launch);
    }
    assert!(rx.try_recv().is_err());
    drop(server);
    // Shutdown wakes the listener asynchronously. Its callback is owned by
    // the thread and dropped only once the endpoint has been released.
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(matches!(
        start(key, &launch, |_| Ok(())),
        Ok(Instance::Primary(_))
    ));
}
