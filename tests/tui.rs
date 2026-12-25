#![cfg(target_os = "linux")]
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn headless_settings_round_trip() {
    let dir = std::env::temp_dir().join(format!("szu-tui-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("config.ini");
    let invoke = |input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_szu-net"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .args(["--tui", "--config"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("fixture-pass"));
        text
    };
    invoke("1\n1\n30\n1\ntest\nfixture-pass\ny\nq\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(invoke("1\n\n45\n\n\n\ny\nq\n").contains("每 45 秒"));
    let saved = fs::read_to_string(&path).unwrap();
    assert_eq!(saved.matches("password=fixture-pass").count(), 2);
    invoke("1\n\n60\n\n\n\nn\nq\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
