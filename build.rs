fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=src/tray.ico");
        println!("cargo:rerun-if-changed=src/tray.rc");
        println!("cargo:rerun-if-changed=src/app.manifest");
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
                .compile()
                .expect("icon resource");
        }
    }
}
