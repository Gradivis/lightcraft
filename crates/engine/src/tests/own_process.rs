//! Tests share one process, so also what belongs to the whole process, such as the loaded lens database
//! ([`crate::lens_profiles`]): changing it changes the render keys and stops the smart preview scans of whatever other
//! tests run at that moment. A test that changes it runs in a process of its own.

/// `true` in the process made for the test `name` (its full path): go on with the test. Elsewhere this makes that
/// process, with an empty settings folder and no lens database, checks that the test passed there and returns
/// `false`: return at once.
pub(crate) fn own_process(name: &str) -> bool {
    const CHILD: &str = "LIGHTCRAFT_TEST_OWN_PROCESS";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let dir = super::xmp::temp_dir(&name.replace("::", "-"));
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .env("LIGHTCRAFT_CONFIG_DIR", &dir)
        .env_remove(crate::lens_profiles::ENV)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let (out, err) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    // (a name that matches no test succeeds too, with none passed)
    assert!(output.status.success() && out.contains("1 passed"), "{name} in its own process:\n{out}\n{err}");
    false
}
