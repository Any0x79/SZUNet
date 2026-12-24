fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=src/tray.ico");
        println!("cargo:rerun-if-changed=src/tray.rc");
        println!("cargo:rerun-if-changed=src/app.manifest");
        for n in ["online", "retry", "failed", "offline"] {
            println!("cargo:rerun-if-changed=src/{n}.ico");
        }
        if cfg!(target_env = "gnu") {
            let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("tray.o");
            assert!(std::process::Command::new("windres")
                .current_dir("src")
                .args(["tray.rc", "-O", "coff", "-o"])
                .arg(&out)
                .status()
                .unwrap()
                .success());
            println!("cargo:rustc-link-arg={}", out.display());
        } else {
            winres::WindowsResource::new()
                .set_manifest(include_str!("src/app.manifest"))
                .set_icon_with_id("src/tray.ico", "101")
                .set_icon_with_id("src/online.ico", "102")
                .set_icon_with_id("src/retry.ico", "103")
                .set_icon_with_id("src/failed.ico", "104")
                .set_icon_with_id("src/offline.ico", "105")
                .compile()
                .expect("icon resource");
        }
    }
}
