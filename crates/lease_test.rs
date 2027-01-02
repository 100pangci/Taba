pub(crate) fn lease_test_in_child() -> bool {
    // Parallel tests spawning children can inherit every open descriptor
    // between fork and exec, including those marked CLOEXEC. Isolate the
    // assertion that the last close permits immediate exclusive locking or leasing.
    const CHILD: &str = "TABA_ISOLATED_LEASE_TEST";
    if std::env::var_os(CHILD).is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{result:?}"
        );
        return true;
    }
    false
}
