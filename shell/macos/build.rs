//! Compiles the two tiny Swift bridges (`Speech` and `FoundationModels`) and
//! configures Apple framework and runtime library search paths on macOS.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    build_swift_bridges();
}

fn build_swift_bridges() {
    use std::env;
    use std::path::PathBuf;
    use std::process::Command;

    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let plist = manifest.join("Info.plist");
    let speech = manifest.join("native/system_speech.swift");
    let cleanup = manifest.join("native/on_device_cleanup.swift");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    println!("cargo:rerun-if-changed={}", plist.display());
    println!("cargo:rerun-if-changed={}", speech.display());
    println!("cargo:rerun-if-changed={}", cleanup.display());

    let minimum = String::from_utf8(
        Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :LSMinimumSystemVersion"])
            .arg(&plist)
            .output()
            .expect("run PlistBuddy")
            .stdout,
    )
    .expect("UTF-8 LSMinimumSystemVersion")
    .trim()
    .to_owned();

    let sdk = String::from_utf8(
        Command::new("xcrun")
            .args(["--sdk", "macosx", "--show-sdk-path"])
            .output()
            .expect("run xcrun --show-sdk-path")
            .stdout,
    )
    .expect("UTF-8 SDK path")
    .trim()
    .to_owned();

    let target = format!("arm64-apple-macos{minimum}");
    let archive = out_dir.join("libonda_swift_bridges.a");
    let status = Command::new("xcrun")
        .args([
            "swiftc",
            "-emit-library",
            "-static",
            "-parse-as-library",
            "-O",
            "-module-name",
            "OndaSwiftBridges",
            "-target",
            &target,
            "-sdk",
            &sdk,
        ])
        .arg(&speech)
        .arg(&cleanup)
        .arg("-o")
        .arg(&archive)
        .status()
        .expect("run xcrun swiftc");
    assert!(status.success(), "compiling Swift bridges failed");

    let target_info = Command::new("xcrun")
        .args(["swiftc", "-target", &target, "-print-target-info"])
        .output()
        .expect("run swiftc -print-target-info");
    assert!(
        target_info.status.success(),
        "swiftc -print-target-info failed"
    );
    let info = String::from_utf8(target_info.stdout).expect("UTF-8 target info");
    for path in extract_runtime_library_paths(&info) {
        println!("cargo:rustc-link-search=native={path}");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=onda_swift_bridges");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");

    for framework in [
        "AppKit",
        "ApplicationServices",
        "AVFAudio",
        "AVFoundation",
        "Carbon",
        "CoreAudio",
        "CoreFoundation",
        "CoreGraphics",
        "CoreML",
        "CoreVideo",
        "Foundation",
        "FoundationModels",
        "ImageIO",
        "Metal",
        "Security",
        "ServiceManagement",
        "Speech",
        "SystemConfiguration",
        "UserNotifications",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-lib=iconv");
    println!("cargo:rustc-link-lib=objc");
}

fn extract_runtime_library_paths(json: &str) -> Vec<String> {
    let Some(start) = json.find("\"runtimeLibraryPaths\"") else {
        return Vec::new();
    };
    let rest = &json[start..];
    let Some(open) = rest.find('[') else {
        return Vec::new();
    };
    let Some(close) = rest[open..].find(']') else {
        return Vec::new();
    };
    rest[open + 1..open + close]
        .split(',')
        .filter_map(|item| {
            let trimmed = item.trim();
            trimmed
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .map(|s| s.replace("\\/", "/"))
        })
        .collect()
}
