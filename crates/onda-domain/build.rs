//! Link the same Blood dictation implementation into every Onda host.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=BLOOD");
    // New exports can live in a newly added Blood file. Watch the bindings
    // too, without recursively watching Blood's mutable .blood cache.
    println!("cargo:rerun-if-changed=src/blood");
    println!("cargo:rerun-if-changed=../onda-app/src/session/blood.rs");
    println!("cargo:rerun-if-changed=../onda-app/src/views");
    println!("cargo:rerun-if-changed=../onda-update/src/blood.rs");
    println!("cargo:rerun-if-changed=../onda-audio/src/blood.rs");
    println!("cargo:rerun-if-changed=../onda-cleanup-local/src/blood.rs");
    for file in std::fs::read_dir("blood").unwrap().flatten() {
        let path = file.path();
        if path.extension().is_some_and(|ext| ext == "blood") {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut build = Command::new(env::var_os("BLOOD").unwrap_or_else(|| "blood".into()));
    build.current_dir("blood").args([
        "build",
        "dictation",
        "--emit",
        "staticlib",
        "--rt-prefix",
        "onda_rt",
    ]);
    if env::var("PROFILE").unwrap() == "debug" {
        build.arg("--dev");
    }
    let status = build
        .arg("-o")
        .arg(out.join("libdictation.a"))
        .status()
        .expect("Install Blood 0.0.26 and put blood on PATH or set BLOOD");
    assert!(
        status.success(),
        "could not compile the Blood dictation engine"
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=dictation");
}
