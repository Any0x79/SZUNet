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
    let text = invoke("1\n1\n30\n\nshared-id\nfixture-pass\ny\nq\n");
    assert!(text.contains("共用账号（") && !text.contains("教学区账号"));
    assert_eq!(text.matches("共用密码（").count(), 1);

    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(invoke("1\n\n45\n\n\n\ny\nq\n").contains("每 45 秒"));
    let saved = fs::read_to_string(&path).unwrap();
    assert_eq!(saved.matches("username=shared-id").count(), 2);
    assert_eq!(saved.matches("password=fixture-pass").count(), 2);
    invoke("1\n\n60\n\n\n\nn\nq\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    let text = invoke("1\n\n\nn\n\n\nteaching-id\nfixture-pass-new\ny\nq\n");
    assert!(text.contains("宿舍区密码（") && text.contains("教学区密码（"));
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("username=teaching-id") && saved.contains("password=fixture-pass-new"));
    assert!(saved.contains("username=shared-id") && saved.contains("password=fixture-pass\n"));
    assert!(invoke("1\n\n\n\n\n\n\n\ny\nq\n").contains("教学区账号（"));
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
