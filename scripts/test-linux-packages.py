#!/usr/bin/env python3
"""Check real release package payloads, relocation, and per-user upgrades."""

import hashlib
import io
import os
import platform
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, **kwargs).stdout


def verify(prefix, version, kind="tar.gz"):
    binary = prefix / "bin/onda"
    assert (prefix / "lib/onda/package-kind").read_text().strip() == kind
    env = os.environ.copy()
    env.pop("LD_LIBRARY_PATH", None)
    env.pop("LD_PRELOAD", None)
    assert run(str(binary), "--version", env=env).decode().strip() == f"Onda {version}"
    linked = run("ldd", str(binary), env=env).decode()
    assert "not found" not in linked, linked
    assert "$ORIGIN/../lib/onda" in run("readelf", "-d", str(binary)).decode()
    desktop = prefix / "lib/onda/libOndaDesktop.so"
    linked = run("ldd", str(desktop), env=env).decode()
    assert "not found" not in linked, linked
    assert str(prefix / "lib/onda/libwgpu_native.so") in linked, linked
    desktop_syms = run("nm", "-D", str(desktop), env=env).decode()
    assert "wgpuAdapterGetInfo" in desktop_syms, (
        "libOndaDesktop.so is missing the wgpuCreateInstance noncompliant-adapter wrapper"
    )
    helper = prefix / "lib/onda/onda-cleanup-helper"
    assert helper.is_file() and os.access(helper, os.X_OK), helper
    linked = run("ldd", str(helper), env=env).decode()
    assert "not found" not in linked, linked
    for path in (
        "share/doc/onda/licenses/Blood.txt",
        "share/doc/onda/licenses/wgpu-native.txt",
        "share/applications/com.rselbach.onda.desktop",
        "share/icons/hicolor/256x256/apps/com.rselbach.onda.png",
        "share/doc/onda/copyright",
        "share/doc/onda/THIRD-PARTY.txt",
        "share/doc/onda/build.json",
    ):
        assert (prefix / path).is_file(), path
    run(
        "desktop-file-validate",
        str(prefix / "share/applications/com.rselbach.onda.desktop"),
    )


def main():
    version = sys.argv[1].removeprefix("v")
    arch = "arm64" if platform.machine() == "aarch64" else "x86_64"
    name = f"Onda-{version}-linux-{arch}"
    directory = ROOT / "build/linux"
    run("sha256sum", "--check", name + ".sha256", cwd=directory)
    with tempfile.TemporaryDirectory(prefix="onda-package-test-") as temporary:
        work = Path(temporary)
        with tarfile.open(directory / f"{name}.tar.gz") as tar:
            tar.extractall(work, filter="data")
        archive = work / name
        verify(archive, version)
        run(
            "xvfb-run",
            "-a",
            "dbus-run-session",
            "--config-file=" + str(ROOT / "shell/linux/tests/dbus-session.conf"),
            "--",
            sys.executable,
            str(ROOT / "scripts/test-linux-package-launch.py"),
            str(archive / "bin/onda"),
        )
        run(
            "xvfb-run",
            "-a",
            "dbus-run-session",
            "--config-file=" + str(ROOT / "shell/linux/tests/dbus-session.conf"),
            "--",
            sys.executable,
            str(ROOT / "scripts/test-linux-package-launch.py"),
            "--noncompliant-vulkan",
            str(archive / "bin/onda"),
        )
        installed = work / "install with spaces"
        for _ in range(2):
            run(str(archive / "install.sh"), str(installed))
            verify(installed, version)

        deb = directory / f"{name}.deb"
        members = run("ar", "t", str(deb)).decode().splitlines()
        data = next(member for member in members if member.startswith("data.tar"))
        with tarfile.open(fileobj=io.BytesIO(run("ar", "p", str(deb), data))) as tar:
            tar.extractall(work / "deb", filter="data")
        control = next(member for member in members if member.startswith("control.tar"))
        with tarfile.open(fileobj=io.BytesIO(run("ar", "p", str(deb), control))) as tar:
            member = next(m for m in tar if m.name.removeprefix("./") == "control")
            metadata = tar.extractfile(member).read().decode()
            assert "Package: onda\n" in metadata, metadata
            assert (
                f"Architecture: {'arm64' if arch == 'arm64' else 'amd64'}\n" in metadata
            ), metadata
            assert "Depends:" in metadata, metadata
            for dependency in ("libfontconfig1", "libharfbuzz0b", "libfreetype6"):
                assert dependency in metadata, metadata
        verify(work / "deb/usr", version, "deb")

        rpm = directory / f"{name}.rpm"
        rpm_arch = "aarch64" if arch == "arm64" else "x86_64"
        assert (
            run("rpm", "-qp", "--queryformat", "%{NAME} %{ARCH}", str(rpm)).decode()
            == f"onda {rpm_arch}"
        )
        assert b"libglib-2.0.so.0()(64bit)" in run("rpm", "-qp", "--requires", str(rpm))
        rpm_root = work / "rpm"
        rpm_root.mkdir()
        payload = run("rpm2cpio", str(rpm))
        run(
            "cpio",
            "--extract",
            "--make-directories",
            "--no-absolute-filenames",
            input=payload,
            cwd=rpm_root,
        )
        verify(rpm_root / "usr", version, "rpm")
        arch_package = directory / f"{name}.pkg.tar.zst"
        with tarfile.open(
            fileobj=io.BytesIO(run("zstd", "--decompress", "--stdout", str(arch_package)))
        ) as tar:
            metadata = tar.extractfile(".PKGINFO").read().decode()
            assert "pkgname = onda\n" in metadata, metadata
            assert f"arch = {rpm_arch}\n" in metadata, metadata
            pkgver = version.replace("-", "", 1).replace("-", "_")
            assert f"pkgver = {pkgver}-1\n" in metadata, metadata
            for dependency in (
                "glibc>=",
                "gcc-libs>=",
                "glib2>=",
                "alsa-lib>=",
                "fontconfig",
                "harfbuzz",
                "freetype2",
                "vulkan-icd-loader",
                "vulkan-driver",
            ):
                assert f"depend = {dependency}" in metadata, metadata
            assert "optdepend = gnome-keyring\n" in metadata, metadata
            tar.extractall(work / "archlinux", filter="data")
        verify(work / "archlinux/usr", version, "pkg.tar.zst")
        assert (work / "archlinux/usr/share/licenses/onda/LICENSE").read_bytes() == (
            ROOT / "LICENSE"
        ).read_bytes()
        binaries = [
            archive / "bin/onda",
            work / "deb/usr/bin/onda",
            rpm_root / "usr/bin/onda",
            work / "archlinux/usr/bin/onda",
        ]
        assert (
            len({hashlib.sha256(path.read_bytes()).hexdigest() for path in binaries})
            == 1
        )
    print("All package payloads, private library loading, and archive upgrades passed.")


if __name__ == "__main__":
    main()
