//! A fresh Cargo test executable must work before any per-fixture setup.
//! In particular, the first Windows probe is cached for the entire process.
#[test]
#[cfg(all(debug_assertions, any(windows, target_os = "linux")))]
fn first_probe_in_a_fresh_test_executable_finds_the_deployed_engine() {
    let path = taba_core::backend_path();
    assert!(path.is_absolute() && path.is_file(), "{}", path.display());
    let engine = taba_core::engine_support();
    assert_eq!(path, engine.path);
    assert!(engine.installed && engine.read.zip && engine.create.zip && engine.read.seven);
    #[cfg(windows)]
    assert_eq!(
        std::fs::read(path).unwrap(),
        std::fs::read("../../engine/7z.dll").unwrap()
    );
}
