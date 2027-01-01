use super::*;
use std::process::Command;

#[test]
fn interrupted_move_then_repair_or_uninstall_respects_ownership() {
    const CHILD: &str = "TABA_TEST_REGISTRATION_ROOT";
    if std::env::var_os(CHILD).is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, tmp.path())
            .env("HOME", tmp.path())
            .env("XDG_DATA_HOME", tmp.path().join("data"))
            .env("XDG_STATE_HOME", tmp.path().join("state"))
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{out:?}"
        );
        return;
    }
    let home = PathBuf::from(std::env::var_os(CHILD).unwrap());
    assert_eq!(std::env::var_os("HOME").unwrap(), home);
    assert_eq!(
        std::env::var_os("XDG_DATA_HOME").unwrap(),
        home.join("data")
    );
    assert_eq!(
        std::env::var_os("XDG_STATE_HOME").unwrap(),
        home.join("state")
    );
    let c = Control::default();
    let request = |op| manage(op, Choices::default(), &c);
    let platform = Platform::new().unwrap();
    let exe = std::env::current_exe().unwrap();
    let root = crate::queue::integration_root(true).unwrap();
    let stale = request(Operation::Status).unwrap();
    assert_eq!(stale.removal_scope(), Selection::default());
    let initial = request(Operation::Install).unwrap();
    assert!(initial.installed);
    assert_eq!(initial.removal_scope(), initial.selection);
    assert_eq!(
        manage_if(
            Operation::Uninstall,
            Choices::default(),
            Some(&stale.revision),
            &c
        )
        .unwrap_err()
        .code,
        Code::Changed
    );
    let mut record = Record::read(&platform, &root, &exe).unwrap();
    let before = platform.render(&exe, &initial.selection).unwrap();
    let moved = home.join("new location/taba");
    let next = platform.render(&moved, &initial.selection).unwrap();
    let mut intent = record.ledger().clone();
    intent.pending = Some(Registration::new(
        &moved,
        initial.selection.clone(),
        &next,
        intent.parents(),
    ));
    record.save(intent).unwrap();
    let id = "applications/taba.desktop";
    platform.replace(id, before.get(id), next.get(id)).unwrap();
    drop(record);
    let interrupted = request(Operation::Status).unwrap();
    assert!(interrupted.interrupted && interrupted.moved && !interrupted.installed);
    assert_eq!(request(Operation::Install).unwrap_err().code, Code::Changed);
    assert_eq!(platform.read(id).unwrap().as_ref(), next.get(id));
    let repair = request(Operation::Repair).unwrap();
    assert!(repair.installed && !repair.interrupted);
    assert_eq!(repair.changed, 1);
    verify(&platform, &next, &before).unwrap();
    let mut record = Record::read(&platform, &root, &exe).unwrap();
    let mut intent = record.ledger().clone();
    intent.pending = Some(Registration::default());
    record.save(intent).unwrap();
    platform.replace(id, before.get(id), None).unwrap();
    drop(record);
    let service = home.join("data/kio/servicemenus/taba.desktop");
    fs::write(&service, b"taken over").unwrap();
    let deleting = request(Operation::Status).unwrap();
    assert_eq!(deleting.message(), "integration.removing");
    assert_eq!(deleting.selection, Selection::default());
    assert_eq!(deleting.removal_scope(), initial.selection);
    assert_eq!(deleting.foreign, ["kio/servicemenus/taba.desktop"]);
    let undo = request(Operation::Repair).unwrap();
    assert_eq!(undo.removal_scope(), Selection::default());
    assert!(undo.partial() && !undo.installed && !undo.registered && !undo.interrupted);
    assert_eq!(undo.foreign, ["kio/servicemenus/taba.desktop"]);
    assert_eq!(fs::read(&service).unwrap(), b"taken over");
    assert!(!home.join("data/applications/taba.desktop").exists());
    assert_eq!(request(Operation::Uninstall).unwrap().changed, 0);
    assert_eq!(fs::read(&service).unwrap(), b"taken over");
}

#[test]
fn cancellation_precedes_registration_and_invalid_choices_fail_closed() {
    let c = Control::default();
    c.cancel();
    assert_eq!(
        manage(Operation::Install, Choices::default(), &c)
            .unwrap_err()
            .code,
        Code::Cancelled
    );
    assert!(Choices::parse(Some(".zip,.ZIP"), None).is_err());
    assert!(Choices::parse(None, Some("open,")).is_err());
    assert!(
        Choices::parse(None, Some("none"))
            .unwrap()
            .resolve(Operation::Uninstall, Selection::all())
            .is_err()
    );
}
