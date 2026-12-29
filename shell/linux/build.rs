//! Embed the release version and locate private Linux runtime libraries.

fn main() {
    println!("cargo:rerun-if-env-changed=ONDA_VERSION");
    let version = std::env::var("ONDA_VERSION")
        .unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=ONDA_VERSION={version}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        build_desktop();
        println!("cargo:rustc-link-lib=xkbcommon");
        println!("cargo:rustc-link-arg-bin=onda=-Wl,-rpath,$ORIGIN/../lib/onda");
    }
}

fn build_desktop() {
    use std::{env, fs, path::PathBuf, process::Command};

    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let desktop = root.join("../../desktop");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let profile = out
        .ancestors()
        .find(|path| path.ends_with("build"))
        .and_then(std::path::Path::parent)
        .expect("Cargo profile directory");
    let wrapper = root.join("blood-cc.sh");
    let wrap_src = root.join("wgpu-instance-wrap.c");
    let wrap_obj = out.join("wgpu-instance-wrap.o");
    for name in ["BLOOD", "CLANG"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    println!("cargo:rerun-if-changed={}", wrapper.display());
    println!("cargo:rerun-if-changed={}", wrap_src.display());
    for file in fs::read_dir(&desktop).unwrap().flatten() {
        if file.path().is_file() {
            println!("cargo:rerun-if-changed={}", file.path().display());
        }
    }
    let clang = env::var_os("CLANG").unwrap_or_else(|| "clang".into());
    let wrap_status = Command::new(&clang)
        .args([
            "-c",
            "-fPIC",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I/usr/local/include",
        ])
        .arg(&wrap_src)
        .arg("-o")
        .arg(&wrap_obj)
        .status()
        .expect("compile wgpu instance wrapper");
    assert!(
        wrap_status.success(),
        "compiling {} failed. Run scripts/setup-linux-renderer.sh first",
        wrap_src.display()
    );
    let blood = env::var_os("BLOOD").unwrap_or_else(|| "blood".into());
    let mut command = Command::new(&blood);
    command
        .current_dir(&desktop)
        .env("BLOOD_CC", &wrapper)
        .env("ONDA_WGPU_WRAP_OBJ", &wrap_obj);
    command.args(["build", "onda", "--emit", "cdylib"]);
    if env::var("PROFILE").unwrap() == "debug" {
        command.arg("--dev");
    }
    let library = "libOndaDesktop.so";
    let status = command
        .arg("-o")
        .arg(out.join(library))
        .status()
        .expect("run Blood");
    assert!(
        status.success(),
        "building the Blood desktop failed. Run blood pkg fetch in desktop first"
    );
    let renderer = PathBuf::from("/usr/local/lib/libwgpu_native.so");
    println!("cargo:rerun-if-changed={}", renderer.display());
    // Stage beside the development executable. Rename so an upgrade never
    // truncates a library still mapped by a running instance.
    for source in [out.join(library), renderer] {
        let dest = profile.join(source.file_name().unwrap());
        let tmp = dest.with_extension("so.next");
        fs::copy(&source, &tmp).unwrap_or_else(|e| panic!("copy {}: {e}", source.display()));
        fs::rename(tmp, dest).unwrap();
    }
}
