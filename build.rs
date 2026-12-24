fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=src/tray.ico");
        println!("cargo:rerun-if-changed=src/tray.rc");
        println!("cargo:rerun-if-changed=src/app.manifest");
        for n in ["online", "retry", "failed", "offline"] {
            println!("cargo:rerun-if-changed=src/{n}.ico");
        }
        if std::env::var("CARGO_CFG_TARGET_ENV").unwrap() == "gnu" {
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
            // Keep the VC runtime in the x64 GUI binary; Windows supplies the UCRT.
            if std::env::var("TARGET").unwrap() == "x86_64-pc-windows-msvc"
                && !std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default()
                    .split(',').any(|feature| feature == "crt-static")
            {
                println!("cargo:rustc-link-arg-bin=szu-net-tray=libvcruntime.lib");
                println!("cargo:rustc-link-arg-bin=szu-net-tray=/NODEFAULTLIB:vcruntime.lib");
            }
            println!("cargo:rerun-if-env-changed=SZU_RC_DIR");
            let mut resource = winres::WindowsResource::new();
            if let Ok(dir) = std::env::var("SZU_RC_DIR") {
                resource.set_toolkit_path(&dir);
            }
            // Make CI binaries traceable from Explorer's Details tab.
            println!("cargo:rerun-if-env-changed=SZU_BUILD_URL");
            println!("cargo:rerun-if-env-changed=SZU_SOURCE_URL");
            if let (Ok(run), Ok(source)) = (
                std::env::var("SZU_BUILD_URL"),
                std::env::var("SZU_SOURCE_URL"),
            ) {
                resource
                    .set("ProductName", "SZU Net")
                    .set("FileDescription", "SZU Net - Shenzhen University Campus Network Client")
                    .set("Comments", &format!("Source: {source} | GitHub Actions: {run}"))
                    .set("PrivateBuild", "Windows x64 / Rust MSVC / GitHub Actions");
            }
            resource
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
