#!/usr/bin/env python3
"""Build distribution artifacts from a Rust binary. Runs with Python 3.11+."""
import argparse
import hashlib
import json
import os
import re
import runpy
import shutil
import stat
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]
NAME = PACKAGE["name"]
VERSION = PACKAGE["version"]
TARGETS = {
    "aarch64-apple-darwin": ("darwin", "arm64", "macosx_11_0_arm64"),
    "x86_64-apple-darwin": ("darwin", "x64", "macosx_11_0_x86_64"),
    "x86_64-pc-windows-msvc": ("win32", "x64", "win_amd64"),
    "x86_64-unknown-linux-gnu": ("linux", "x64", "linux_x86_64"),
    "aarch64-unknown-linux-gnu": ("linux", "arm64", "linux_aarch64"),
}


def npm_package(folder, metadata, destination):
    (folder / "package.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    shutil.copyfile(ROOT / "LICENSE", folder / "LICENSE")
    npm = shutil.which("npm.cmd" if os.name == "nt" else "npm")
    if npm is None:
        raise SystemExit("npm was not found on PATH")
    subprocess.run([npm, "pack", "--ignore-scripts", "--pack-destination", str(destination)], cwd=folder, check=True)


def npm_launcher(destination):
    source = ROOT / "packages" / "npm"
    metadata = json.loads((source / "package.json").read_text(encoding="utf-8"))
    metadata["version"] = VERSION
    metadata["optionalDependencies"] = {
        f"{NAME}-{system}-{cpu}": VERSION for system, cpu, _ in TARGETS.values()
    }
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        for file in ("dofusdk.cjs", "README.md"):
            shutil.copyfile(source / file, folder / file)
        (folder / "dofusdk.cjs").chmod(0o755)
        npm_package(folder, metadata, destination)


def npm_binary(destination, binary, target, notices):
    system, cpu, _ = TARGETS[target]
    metadata = {
        "name": f"{NAME}-{system}-{cpu}",
        "version": VERSION,
        "description": f"Native dofusdk binary for {system}/{cpu}",
        "repository": {"type": "git", "url": f"git+{PACKAGE['repository']}.git"},
        "license": "MIT",
        "files": ["bin", "LICENSE", "THIRD-PARTY-NOTICES.txt"],
        "os": [system],
        "cpu": [cpu],
        "publishConfig": {"access": "public"},
    }
    if system == "linux":
        metadata["libc"] = ["glibc"]
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        (folder / "bin").mkdir()
        staged = folder / "bin" / binary.name
        shutil.copyfile(binary, staged)
        staged.chmod(0o755)
        (folder / "THIRD-PARTY-NOTICES.txt").write_bytes(notices)
        npm_package(folder, metadata, destination)


def release_archive(destination, binary, target, notice_file):
    prefix = f"{NAME}-v{VERSION}-{target}"
    files = [(binary, 0o755), (ROOT / "README.md", 0o644), (ROOT / "LICENSE", 0o644), (notice_file, 0o644)]
    if target.endswith("windows-msvc"):
        path = destination / f"{prefix}.zip"
        with zipfile.ZipFile(path, "w") as archive:
            for file, mode in files:
                entry = zipfile.ZipInfo(f"{prefix}/{file.name}")
                entry.create_system = 3
                entry.external_attr = (stat.S_IFREG | mode) << 16
                archive.writestr(entry, file.read_bytes(), compress_type=zipfile.ZIP_DEFLATED)
    else:
        path = destination / f"{prefix}.tar.gz"
        with tarfile.open(path, "w:gz") as archive:
            for file, mode in files:
                entry = archive.gettarinfo(str(file), f"{prefix}/{file.name}")
                entry.mode = mode
                entry.uid = entry.gid = entry.mtime = 0
                entry.uname = entry.gname = ""
                with file.open("rb") as source:
                    archive.addfile(entry, source)
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    (destination / f"{path.name}.sha256").write_text(f"{digest}  {path.name}\n", encoding="ascii")
    print(path)


def dependency_notices(target):
    command = [
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--filter-platform", target, "--manifest-path", str(ROOT / "Cargo.toml"),
    ]
    metadata = json.loads(subprocess.check_output(command))
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    pending = [metadata["resolve"]["root"]]
    dependencies = set()
    while pending:
        package_id = pending.pop()
        if package_id in dependencies:
            continue
        dependencies.add(package_id)
        pending.extend(
            dep["pkg"] for dep in nodes[package_id]["deps"]
            if any(kind["kind"] != "dev" for kind in dep["dep_kinds"])
        )
    parts = ["The following notices accompany the dependencies of dofusdk."]
    names = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)", re.IGNORECASE)
    for package in sorted(metadata["packages"], key=lambda item: (item["name"], item["version"])):
        if package["source"] is None or package["id"] not in dependencies:
            continue
        description = f'{package["name"]} {package["version"]} — {package["license"] or "see license file"}'
        root = Path(package["manifest_path"]).parent
        files = {path for path in root.iterdir() if path.is_file() and names.match(path.name)}
        if package["license_file"]:
            files.add(root / package["license_file"])
        if not files:
            raise SystemExit(f"No license notices found for {description}")
        parts.extend(("\n" + "=" * 72, description))
        for path in sorted(files):
            parts.extend((f"--- {path.name} ---", path.read_text(encoding="utf-8-sig").rstrip()))
    return ("\n".join(parts) + "\n").encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    commands = parser.add_subparsers(dest="command", required=True)
    platform = commands.add_parser("platform")
    platform.add_argument("--target", choices=TARGETS, required=True)
    platform.add_argument("--binary", type=Path, required=True)
    commands.add_parser("npm-launcher")
    tag = commands.add_parser("check-tag")
    tag.add_argument("tag")
    args = parser.parse_args()
    # Numeric software versions map directly to SemVer and PEP 440 for all channels.
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", VERSION):
        parser.error("distribution currently requires an X.Y.Z Cargo version")
    if args.command == "check-tag":
        if args.tag != f"v{VERSION}":
            parser.error(f"release tag must match Cargo.toml (expected v{VERSION})")
        return
    destination = args.out.resolve()
    destination.mkdir(parents=True, exist_ok=True)
    if args.command == "npm-launcher":
        npm_launcher(destination)
        return
    binary = args.binary.resolve(strict=True)
    executable = "dofusdk.exe" if args.target.endswith("windows-msvc") else "dofusdk"
    if binary.name != executable:
        parser.error(f"expected a binary named {executable}")
    reported = subprocess.check_output([binary, "--version"], text=True).strip()
    if reported != f"dofusdk {VERSION}":
        parser.error(f"binary version differs from Cargo.toml: {reported}")
    notices = dependency_notices(args.target)
    with tempfile.TemporaryDirectory() as work:
        notice_file = Path(work) / "THIRD-PARTY-NOTICES.txt"
        notice_file.write_bytes(notices)
        release_archive(destination, binary, args.target, notice_file)
    npm_binary(destination, binary, args.target, notices)
    python = ROOT / "packages" / "python"
    build_wheel = runpy.run_path(str(python / "build_wheel.py"))["build_wheel"]
    print(build_wheel(binary, TARGETS[args.target][2], VERSION, destination, ROOT / "LICENSE", python / "README.md", notices))


if __name__ == "__main__":
    main()
