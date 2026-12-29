#!/usr/bin/env python3
"""Launch a packaged Onda in an isolated X11/D-Bus session and verify control."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def build_noncompliant_vulkan_layer(layer_dir):
    """Compile the test Vulkan layer that zeroes driver conformanceVersion."""
    layer_dir.mkdir(parents=True, exist_ok=True)
    source = ROOT / "shell/linux/tests/noncompliant-vk-layer.c"
    library = layer_dir / "libVkLayer_ONDA_noncompliant.so"
    compiler = os.environ.get("CLANG") or shutil.which("clang") or shutil.which("cc")
    if not compiler:
        raise RuntimeError("missing C compiler to build noncompliant Vulkan test layer")
    subprocess.run(
        [
            compiler,
            "-shared",
            "-fPIC",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            str(source),
            "-o",
            str(library),
        ],
        check=True,
    )
    manifest = {
        "file_format_version": "1.0.0",
        "layer": {
            "name": "VK_LAYER_ONDA_noncompliant",
            "type": "GLOBAL",
            "library_path": str(library),
            "api_version": "1.3.0",
            "implementation_version": "1",
            "description": "Forces Vulkan conformanceVersion 0.0.0.0 for Onda launch tests",
        },
    }
    (layer_dir / "VkLayer_ONDA_noncompliant.json").write_text(
        json.dumps(manifest, indent=2) + "\n"
    )
    return layer_dir


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", help="path to packaged onda binary")
    parser.add_argument(
        "--noncompliant-vulkan",
        action="store_true",
        help="inject a Vulkan layer reporting conformanceVersion 0.0.0.0",
    )
    args = parser.parse_args()
    binary = str(Path(args.binary).resolve())
    with tempfile.TemporaryDirectory(prefix="onda-launch-") as temporary:
        scratch = Path(temporary)
        runtime = scratch / "runtime"
        runtime.mkdir(mode=0o700)
        env = os.environ.copy()
        env.update(
            {
                "ONDA_DATA_DIR": str(scratch / "onda"),
                "XDG_RUNTIME_DIR": str(runtime),
                "XDG_CONFIG_HOME": str(scratch / "config"),
                "XDG_DATA_HOME": str(scratch / "data"),
            }
        )
        env.pop("WAYLAND_DISPLAY", None)
        marker = None
        if args.noncompliant_vulkan:
            layer_dir = build_noncompliant_vulkan_layer(scratch / "vk-layer")
            marker = scratch / "vk-layer.hit"
            env["VK_LAYER_PATH"] = str(layer_dir)
            env["VK_INSTANCE_LAYERS"] = "VK_LAYER_ONDA_noncompliant"
            env["ONDA_VK_LAYER_MARKER"] = str(marker)
        with tempfile.TemporaryFile(mode="w+") as log:
            app = subprocess.Popen([binary], env=env, stdout=log, stderr=log)
            try:
                for _ in range(60):
                    if app.poll() is not None:
                        raise RuntimeError(
                            f"Onda exited during startup: {app.returncode}"
                        )
                    status = subprocess.run(
                        [binary, "--status"],
                        check=False,
                        env=env,
                        capture_output=True,
                        text=True,
                        timeout=5,
                    )
                    if status.returncode == 0 and status.stdout.strip():
                        break
                    time.sleep(0.25)
                else:
                    raise RuntimeError("Onda did not accept status commands")
                subprocess.run([binary, "--quit"], env=env, check=True, timeout=10)
                assert app.wait(timeout=10) == 0
                log.seek(0)
                output = log.read()
                assert "sound cue will stay silent" not in output, (
                    "the packaged app did not find its sound files"
                )
                if marker is not None:
                    assert marker.is_file(), (
                        "the noncompliant Vulkan test layer did not intercept driver queries"
                    )
                mode = " (non-compliant Vulkan)" if args.noncompliant_vulkan else ""
                print(f"Packaged app started{mode}, answered status, and quit cleanly.")
            finally:
                if app.poll() is None:
                    app.kill()
                    app.wait()
                log.seek(0)
                print(log.read(), end="")


if __name__ == "__main__":
    main()
