//! Build script สำหรับฝังไอคอน (.ico), VersionInfo และ Per-Monitor DPI Manifest ลงใน Windows .exe

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=resources/windows_app.rc");
    println!("cargo:rerun-if-changed=resources/windows_app.manifest");
    println!("cargo:rerun-if-changed=icons/icon.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_obj = out_dir.join("windows_app.o");

    let windres_candidates = [
        "x86_64-w64-mingw32-windres",
        "/opt/homebrew/bin/x86_64-w64-mingw32-windres",
        "windres",
    ];

    let mut compiled = false;
    for tool in windres_candidates {
        if let Ok(status) = Command::new(tool)
            .args([
                "-I",
                "resources",
                "-i",
                "resources/windows_app.rc",
                "-o",
                res_obj.to_str().unwrap(),
                "-O",
                "coff",
            ])
            .status()
        {
            if status.success() {
                compiled = true;
                break;
            }
        }
    }

    if compiled {
        println!("cargo:rustc-link-arg={}", res_obj.display());
    } else {
        println!("cargo:warning=windres not found; building Windows .exe without embedded icon resource");
    }
}
