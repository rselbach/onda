#!/usr/bin/env python3
"""Restore git-tracked file mtimes to their latest committer timestamp."""

from __future__ import annotations

import os
import subprocess
import sys


def git_root() -> bytes:
    """Return the repository root path as bytes."""
    try:
        return subprocess.check_output(
            ["git", "rev-parse", "--show-toplevel"]
        ).rstrip(b"\n")
    except subprocess.CalledProcessError:
        return os.fsencode(
            os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        )


def tracked_files(root: bytes) -> set[bytes]:
    """Return existing, non-symlink git-tracked paths relative to root."""
    out = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    files: set[bytes] = set()
    for rel in out.split(b"\x00"):
        if not rel:
            continue
        full = os.path.join(root, rel)
        if not os.path.islink(full) and os.path.exists(full):
            files.add(rel)
    return files


def restore_mtimes(root: bytes) -> None:
    """Walk git log newest-first and stamp each tracked file once."""
    remaining = tracked_files(root)
    if not remaining:
        return

    proc = subprocess.Popen(
        [
            "git",
            "log",
            "--format=%x00%ct",
            "--name-only",
            "-z",
            "--no-renames",
        ],
        cwd=root,
        stdout=subprocess.PIPE,
    )
    assert proc.stdout is not None

    buf = b""
    ts = 0
    expect_ts = False
    first_file = False
    stopped_early = False

    try:
        while remaining:
            chunk = proc.stdout.read(65536)
            if not chunk:
                break
            buf += chunk
            parts = buf.split(b"\x00")
            buf = parts.pop()
            for part in parts:
                if part == b"":
                    expect_ts = True
                    continue
                if expect_ts:
                    ts = int(part)
                    expect_ts = False
                    first_file = True
                    continue
                if first_file:
                    if part.startswith(b"\n"):
                        part = part[1:]
                    first_file = False
                if part in remaining:
                    remaining.remove(part)
                    os.utime(os.path.join(root, part), (ts, ts))
                    if not remaining:
                        stopped_early = True
                        break
    finally:
        proc.stdout.close()
        if stopped_early:
            if proc.poll() is None:
                proc.terminate()
            proc.wait()
        else:
            rc = proc.wait()
            if rc != 0:
                raise subprocess.CalledProcessError(rc, proc.args)


def main() -> int:
    restore_mtimes(git_root())
    return 0


if __name__ == "__main__":
    sys.exit(main())
