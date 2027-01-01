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
    let source = root.join("../../assets/AppIcon.appiconset/icon_512x512.png");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let generator = r#"
import collections, math, struct, sys, zlib

src, out_dir = sys.argv[1], sys.argv[2]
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
if (width, height) != (512, 512) or bit_depth != 8 or color_type != 6 or interlace != 0:
    raise SystemExit(f"{src}: expected 512x512 8-bit non-interlaced RGBA PNG")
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

def px(x, y):
    i = (y * width + x) * 4
    return rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]

# Bilinear model of the rounded-square gradient background from four corner samples.
tl = px(80, 80)[:3]
tr = px(430, 80)[:3]
bl = px(80, 430)[:3]
br = px(430, 430)[:3]

def bg_at(x, y):
    tx = (x - 80.0) / 350.0
    ty = (y - 80.0) / 350.0
    return (
        (tl[0] * (1.0 - tx) + tr[0] * tx) * (1.0 - ty) + (bl[0] * (1.0 - tx) + br[0] * tx) * ty,
        (tl[1] * (1.0 - tx) + tr[1] * tx) * (1.0 - ty) + (bl[1] * (1.0 - tx) + br[1] * tx) * ty,
        (tl[2] * (1.0 - tx) + tr[2] * tx) * (1.0 - ty) + (bl[2] * (1.0 - tx) + br[2] * tx) * ty,
    )

def bg_dist(x, y):
    r, g, b, a = px(x, y)
    if a < 10:
        return 0.0
    br_, bg_, bb_ = bg_at(x, y)
    return math.sqrt((r - br_) ** 2 + (g - bg_) ** 2 + (b - bb_) ** 2)

# Remove only exterior background via border-connected flood fill so interior artwork stays intact.
bg_mask = bytearray(width * height)
queue = collections.deque()
thresh = 14.0
for x in range(width):
    for y in (0, height - 1):
        if bg_dist(x, y) <= thresh:
            bg_mask[y * width + x] = 1
            queue.append((x, y))
for y in range(1, height - 1):
    for x in (0, width - 1):
        if bg_dist(x, y) <= thresh:
            bg_mask[y * width + x] = 1
            queue.append((x, y))

while queue:
    x, y = queue.popleft()
    for nx, ny in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)):
        if 0 <= nx < width and 0 <= ny < height:
            idx = ny * width + nx
            if not bg_mask[idx] and bg_dist(nx, ny) <= thresh:
                bg_mask[idx] = 1
                queue.append((nx, ny))

cut = bytearray(rgba)
min_x, min_y, max_x, max_y = width, height, 0, 0
for y in range(height):
    for x in range(width):
        idx = y * width + x
        off = idx * 4
        if bg_mask[idx]:
            cut[off:off + 4] = b"\x00\x00\x00\x00"
            continue
        touches_bg = False
        for nx, ny in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)):
            if 0 <= nx < width and 0 <= ny < height and bg_mask[ny * width + nx]:
                touches_bg = True
                break
        if touches_bg:
            alpha = max(0.0, min(1.0, (bg_dist(x, y) - thresh) / 20.0))
            if alpha < 0.05:
                cut[off:off + 4] = b"\x00\x00\x00\x00"
                continue
            if alpha < 1.0:
                br_, bg_, bb_ = bg_at(x, y)
                for c, bc in enumerate((br_, bg_, bb_)):
                    fg = (cut[off + c] - bc * (1.0 - alpha)) / alpha
                    cut[off + c] = max(0, min(255, round(fg)))
                cut[off + 3] = round(cut[off + 3] * alpha)
        if cut[off + 3] > 0:
            if x < min_x: min_x = x
            if y < min_y: min_y = y
            if x > max_x: max_x = x
            if y > max_y: max_y = y

bw = max_x - min_x + 1
bh = max_y - min_y + 1
if bw <= 0 or bh <= 0:
    raise SystemExit(f"{src}: empty subject cutout")
side = max(bw, bh)
pad = round(side * 0.04)
canvas = side + 2 * pad
ox = pad + (side - bw) // 2
oy = pad + (side - bh) // 2

for target in (32, 64, 128):
    argb = bytearray(target * target * 4)
    scale = canvas / target
    for ty in range(target):
        sy0 = ty * scale
        sy1 = (ty + 1) * scale
        iy0 = int(math.floor(sy0))
        iy1 = int(math.ceil(sy1))
        for tx in range(target):
            sx0 = tx * scale
            sx1 = (tx + 1) * scale
            ix0 = int(math.floor(sx0))
            ix1 = int(math.ceil(sx1))
            acc_r = acc_g = acc_b = acc_a = total_w = 0.0
            for cy in range(iy0, iy1):
                wy = min(cy + 1.0, sy1) - max(float(cy), sy0)
                src_y = cy - oy + min_y
                for cx in range(ix0, ix1):
                    wx = min(cx + 1.0, sx1) - max(float(cx), sx0)
                    wt = wx * wy
                    total_w += wt
                    src_x = cx - ox + min_x
                    if min_x <= src_x <= max_x and min_y <= src_y <= max_y:
                        o = (src_y * width + src_x) * 4
                        a = cut[o + 3] / 255.0
                        acc_a += a * wt
                        acc_r += (cut[o] / 255.0) * a * wt
                        acc_g += (cut[o + 1] / 255.0) * a * wt
                        acc_b += (cut[o + 2] / 255.0) * a * wt
            out_a = acc_a / total_w if total_w > 0.0 else 0.0
            if out_a > 1e-4:
                i = (ty * target + tx) * 4
                argb[i] = max(0, min(255, round(out_a * 255.0)))
                argb[i + 1] = max(0, min(255, round((acc_r / acc_a) * 255.0)))
                argb[i + 2] = max(0, min(255, round((acc_g / acc_a) * 255.0)))
                argb[i + 3] = max(0, min(255, round((acc_b / acc_a) * 255.0)))
    open(f"{out_dir}/tray-icon-{target}.argb32", "wb").write(argb)
"#;

    println!("cargo:rerun-if-changed={}", source.display());
    let status = Command::new("python3")
        .args(["-c", generator])
        .arg(&source)
        .arg(&out)
        .status()
        .expect("run python3 to generate Linux tray icon pixmaps");
    assert!(
        status.success(),
        "generating Linux tray icon pixmaps from {} failed",
        source.display()
    );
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
    let deco_wrap_src = root.join("wayland-deco-wrap.c");
    let deco_wrap_obj = out.join("wayland-deco-wrap.o");
    for name in ["BLOOD", "CLANG"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    println!("cargo:rerun-if-changed={}", wrapper.display());
    println!("cargo:rerun-if-changed={}", wrap_src.display());
    println!("cargo:rerun-if-changed={}", deco_wrap_src.display());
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
    let deco_wrap_status = Command::new(&clang)
        .args(["-c", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror"])
        .arg(&deco_wrap_src)
        .arg("-o")
        .arg(&deco_wrap_obj)
        .status()
        .expect("compile Wayland decoration wrapper");
    assert!(
        deco_wrap_status.success(),
        "compiling {} failed. Install libwayland-dev and libxcb1-dev first",
        deco_wrap_src.display()
    );
    let blood = env::var_os("BLOOD").unwrap_or_else(|| "blood".into());
    let mut command = Command::new(&blood);
    command
        .current_dir(&desktop)
        .env("BLOOD_CC", &wrapper)
        .env("ONDA_WGPU_WRAP_OBJ", &wrap_obj)
        .env("ONDA_WAYLAND_DECO_WRAP_OBJ", &deco_wrap_obj);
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
