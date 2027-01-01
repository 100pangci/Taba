use super::*;
use std::fs;

#[test]
fn launch_batch_preserves_each_source_directory() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Path::new("../taba-core/tests/data/打印机驱动.zip");
    let first_dir = root.path().join("first");
    let second_dir = root.path().join("second");
    fs::create_dir_all(&first_dir).unwrap();
    fs::create_dir_all(&second_dir).unwrap();
    let first = first_dir.join("archive:\n%.zip");
    let second = second_dir.join("second:archive.zip");
    fs::copy(fixture, &first).unwrap();
    fs::copy(fixture, &second).unwrap();
    let control = Control::default();
    let key = BatchKey {
        paths: vec![first.clone(), second.clone()],
        dest: None,
        layout: "here".into(),
        scan: false,
        recursive: false,
        conflict: Conflict::Fail,
    };

    let here = preview_plans(&key, None, &control).unwrap();
    assert!(
        here.plans
            .iter()
            .all(|p| serde_json::to_value(p).unwrap()["op"]["Extract"].is_object())
    );
    assert_eq!(here.plans[0].dest.as_deref(), first.parent());
    assert_eq!(here.plans[1].dest.as_deref(), second.parent());
    assert_eq!(here.infos[0].source, first);
    assert_eq!(here.infos[1].source, second);

    let key = BatchKey {
        layout: "beside".into(),
        ..key
    };
    let named = preview_plans(&key, None, &control).unwrap();
    assert_eq!(
        named.plans[0].dest.as_deref(),
        Some(first.with_extension("").as_path())
    );
    assert_eq!(
        named.plans[1].dest.as_deref(),
        Some(second.with_extension("").as_path())
    );
    assert!(
        named
            .plans
            .iter()
            .all(|p| serde_json::to_value(p).unwrap()["op"]["Extract"].is_object())
    );

    let reversed = BatchKey {
        paths: vec![second.clone(), first.clone()],
        ..key
    };
    let named = preview_plans(&reversed, None, &control).unwrap();
    assert_eq!(named.infos[0].source, second);
    assert_eq!(named.infos[1].source, first);
}
