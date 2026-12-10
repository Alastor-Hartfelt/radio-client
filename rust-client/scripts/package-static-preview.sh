#!/usr/bin/env bash
# Copy the locked Rust package's offline entry point into a fresh static-only directory.
# Usage: bash scripts/package-static-preview.sh INPUT_SITE OUTPUT_DIR MANIFEST_JSON
set -euo pipefail
exec python3 - "$@" <<'PY'
import hashlib
import json
import os
import stat
import sys

FILES = (
    ("index.html", 512 * 1024),
    ("webgpu.js", 2 * 1024 * 1024),
    ("pkg/radio_rust_web.js", 4 * 1024 * 1024),
    ("pkg/radio_rust_web_bg.wasm", 32 * 1024 * 1024),
)
DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
OPEN_INPUT = os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW
CREATE = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
WASM_HEADER = b"\x00asm\x01\x00\x00\x00"


def path(text):
    if (not text or ".." in text.split("/") or
            any(ord(c) < 32 or ord(c) == 127 for c in text)):
        raise ValueError("paths must be nonempty, without parent traversal or control characters")
    full = os.path.abspath(text)
    # Exclude POSIX's implementation-defined // prefix.
    if full.startswith("//"):
        raise ValueError("noncanonical absolute path")
    return full


def directory(name):
    fd = os.open("/", DIRECTORY)
    try:
        for part in name.split("/")[1:]:
            if part:
                new = os.open(part, DIRECTORY, dir_fd=fd)
                os.close(fd)
                fd = new
        return fd
    except BaseException:
        os.close(fd)
        raise


def overlaps(a, b):
    return os.path.commonpath((a, b)) in (a, b)


def exclusive_leaf(parent, name):
    try:
        os.stat(name, dir_fd=parent, follow_symlinks=False)
    except FileNotFoundError:
        return
    raise ValueError("output and manifest destinations must not already exist")


def copy_static(src, out, name, limit, created):
    srcfd = os.open(name, OPEN_INPUT, dir_fd=src)
    try:
        before = os.fstat(srcfd)
        if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= limit:
            raise ValueError("input asset must be a bounded, nonempty regular file")
        sha = hashlib.sha256()
        size = 0
        fd = os.open(name, CREATE, 0o600, dir_fd=out)
        created.append(name)
        with os.fdopen(fd, "wb") as dst:
            first = True
            while True:
                chunk = os.read(srcfd, 65536)
                if not chunk:
                    break
                if first and name.endswith(".wasm") and not chunk.startswith(WASM_HEADER):
                    raise ValueError("input Wasm is not a version-1 Wasm binary")
                first = False
                size += len(chunk)
                if size > limit:
                    raise ValueError("input asset exceeds its static package bound")
                sha.update(chunk)
                dst.write(chunk)
            after = os.fstat(srcfd)
            if not size or size != before.st_size or size != after.st_size or (
                    before.st_mtime_ns, before.st_ctime_ns) != (after.st_mtime_ns, after.st_ctime_ns):
                raise ValueError("input asset changed during packaging")
            os.fchmod(dst.fileno(), 0o644)
        return {"bytes": size, "sha256": sha.hexdigest()}
    finally:
        os.close(srcfd)


def main(argv):
    if len(argv) != 3:
        raise ValueError("usage: package-static-preview.sh INPUT_SITE OUTPUT_DIR MANIFEST_JSON")
    source, output, manifest = map(path, argv)
    if any(overlaps(a, b) for a, b in ((source, output), (source, manifest), (output, manifest))):
        raise ValueError("input, static output and private manifest must be separate trees")
    out_base, man_base = os.path.basename(output), os.path.basename(manifest)
    src_fd = src_pkg = out_parent = man_parent = out_fd = out_pkg = None
    out_made = pkg_made = man_made = False
    root_files, pkg_files = [], []
    try:
        src_fd = directory(source)
        src_pkg = os.open("pkg", DIRECTORY, dir_fd=src_fd)
        out_parent = directory(os.path.dirname(output))
        man_parent = directory(os.path.dirname(manifest))
        exclusive_leaf(out_parent, out_base)
        exclusive_leaf(man_parent, man_base)

        os.mkdir(out_base, 0o700, dir_fd=out_parent)
        out_made = True
        out_fd = os.open(out_base, DIRECTORY, dir_fd=out_parent)
        os.mkdir("pkg", 0o700, dir_fd=out_fd)
        pkg_made = True
        out_pkg = os.open("pkg", DIRECTORY, dir_fd=out_fd)
        entries = {}
        for rel, limit in FILES:
            leaf = rel.split("/")[-1]
            if "/" in rel:
                asset = copy_static(src_pkg, out_pkg, leaf, limit, pkg_files)
            else:
                asset = copy_static(src_fd, out_fd, leaf, limit, root_files)
            entries[rel] = asset

        fd = os.open(man_base, CREATE, 0o600, dir_fd=man_parent)
        man_made = True
        with os.fdopen(fd, "w", encoding="ascii", newline="\n") as handle:
            json.dump({"schema": 1, "files": entries}, handle, indent=2)
            handle.write("\n")
            os.fchmod(handle.fileno(), 0o644)
        os.fchmod(out_pkg, 0o755)
        os.fchmod(out_fd, 0o755)
    except BaseException:
        if man_made:
            os.unlink(man_base, dir_fd=man_parent)
        if out_pkg is not None:
            for name in pkg_files:
                os.unlink(name, dir_fd=out_pkg)
        if out_fd is not None:
            for name in root_files:
                os.unlink(name, dir_fd=out_fd)
        if pkg_made:
            os.rmdir("pkg", dir_fd=out_fd)
        if out_made:
            os.rmdir(out_base, dir_fd=out_parent)
        raise
    finally:
        for fd in (out_pkg, out_fd, man_parent, out_parent, src_pkg, src_fd):
            if fd is not None:
                os.close(fd)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as exc:
        # Diagnostics never include input content, only local error metadata.
        sys.exit(f"static preview package: {exc}")
PY
