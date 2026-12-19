use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=src/android/guard.c");
    println!("cargo::rerun-if-changed=src/android/sret_aarch64.S");
    println!("cargo::rerun-if-changed=runtime/stubs/stub.c");
    println!("cargo::rerun-if-changed=runtime/stubs/libdl.map");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_os != "linux" || !matches!(target_arch.as_str(), "x86_64" | "aarch64") {
        return;
    }

    let mut build = cc::Build::new();
    build
        .file("src/android/guard.c")
        .warnings(true)
        .extra_warnings(true);
    if target_arch == "aarch64" {
        build.file("src/android/sret_aarch64.S");
    }
    build.compile("sonora_fairplay_guard");

    // Build the 3 minimal Android stub shared libraries embedded into the executable
    // so the FairPlay runtime can self-provision without needing a C compiler at runtime.
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let stubs_dir = out_dir.join("stubs");
    fs::create_dir_all(&stubs_dir).expect("create OUT_DIR/stubs");

    let compiler = cc::Build::new().get_compiler();
    let cc_path = compiler.path();
    let base_flags = ["-shared", "-fPIC", "-nostdlib", "-O2", "-Wl,--hash-style=both"];

    for lib in ["libandroid.so", "libOpenSLES.so"] {
        let out = stubs_dir.join(lib);
        let status = Command::new(cc_path)
            .args(base_flags)
            .arg(format!("-Wl,-soname,{lib}"))
            .arg("-o")
            .arg(&out)
            .arg("runtime/stubs/stub.c")
            .status()
            .expect("compile Android stub");
        assert!(status.success(), "failed to build stub {lib}");
    }

    let status = Command::new(cc_path)
        .args(base_flags)
        .arg("-Wl,-soname,libdl.so")
        .arg("-Wl,--version-script=runtime/stubs/libdl.map")
        .arg("-o")
        .arg(stubs_dir.join("libdl.so"))
        .arg("runtime/stubs/stub.c")
        .status()
        .expect("compile libdl.so stub");
    assert!(status.success(), "failed to build stub libdl.so");
}
