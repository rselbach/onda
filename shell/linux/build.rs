//! Embed the release version and locate private Linux runtime libraries.

fn main() {
    println!("cargo:rerun-if-env-changed=ONDA_VERSION");
    let version = std::env::var("ONDA_VERSION")
        .unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=ONDA_VERSION={version}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        build_desktop();
        build_tray_icons();
        println!("cargo:rustc-link-lib=xkbcommon");
        println!("cargo:rustc-link-arg-bin=onda=-Wl,-rpath,$ORIGIN/../lib/onda");
    }
}

fn build_tray_icons() {
    use std::{env, path::PathBuf, process::Command};

    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let icons = root.join("../../assets/AppIcon.appiconset");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let decoder = r#"
import struct, sys, zlib

src, dst, want = sys.argv[1], sys.argv[2], int(sys.argv[3])
data = open(src, "rb").read()
if data[:8] != b"\x89PNG\r\n\x1a\n":
    raise SystemExit(f"{src}: not a PNG")
pos = 8
idat = bytearray()
width = height = bit_depth = color_type = interlace = 0
while pos < len(data):
    length, kind = struct.unpack(">I4s", data[pos:pos + 8])
    chunk = data[pos + 8:pos + 8 + length]
    pos += 12 + length
    if kind == b"IHDR":
        width, height, bit_depth, color_type, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
    elif kind == b"IDAT":
        idat.extend(chunk)
    elif kind == b"IEND":
        break
if (width, height) != (want, want) or bit_depth != 8 or color_type != 6 or interlace != 0:
    raise SystemExit(f"{src}: expected {want}x{want} 8-bit non-interlaced RGBA PNG")
raw = zlib.decompress(idat)
stride = width * 4
if len(raw) != height * (stride + 1):
    raise SystemExit(f"{src}: unexpected decoded PNG length")
rgba = bytearray(height * stride)
for y in range(height):
    filt = raw[y * (stride + 1)]
    row = raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)]
    dst_row = y * stride
    for x in range(stride):
        a = rgba[dst_row + x - 4] if x >= 4 else 0
        b = rgba[dst_row - stride + x] if y > 0 else 0
        c = rgba[dst_row - stride + x - 4] if (x >= 4 and y > 0) else 0
        val = row[x]
        if filt == 0:
            pixel = val
        elif filt == 1:
            pixel = (val + a) & 0xFF
        elif filt == 2:
            pixel = (val + b) & 0xFF
        elif filt == 3:
            pixel = (val + ((a + b) >> 1)) & 0xFF
        elif filt == 4:
            pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
            pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
            pixel = (val + pr) & 0xFF
        else:
            raise SystemExit(f"{src}: unsupported PNG filter {filt}")
        rgba[dst_row + x] = pixel
argb = bytearray(len(rgba))
argb[0::4] = rgba[3::4]
argb[1::4] = rgba[0::4]
argb[2::4] = rgba[1::4]
argb[3::4] = rgba[2::4]
open(dst, "wb").write(argb)
"#;

    for (file, size) in [
        ("icon_32x32.png", 32u32),
        ("icon_32x32@2x.png", 64u32),
        ("icon_128x128.png", 128u32),
    ] {
        let source = icons.join(file);
        let target = out.join(format!("tray-icon-{size}.argb32"));
        println!("cargo:rerun-if-changed={}", source.display());
        let status = Command::new("python3")
            .args(["-c", decoder])
            .arg(&source)
            .arg(&target)
            .arg(size.to_string())
            .status()
            .expect("run python3 to decode app icon PNG");
        assert!(
            status.success(),
            "decoding {} for Linux tray icon failed",
            source.display()
        );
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
