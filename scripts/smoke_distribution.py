#!/usr/bin/env python3
"""Install the built packages in temporary environments and test their launchers."""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path


def smoke(command, version, cwd):
    assert subprocess.check_output([*command, "--version"], cwd=cwd, text=True).strip() == f"dofusdb {version}"
    result = subprocess.run([*command, "list", "--json"], cwd=cwd, capture_output=True, check=True, text=True)
    assert any(entry["name"] == "items" for entry in json.loads(result.stdout))
    assert not result.stderr, result.stderr
    result = subprocess.run(
        [*command, "validate", "./missing data", "--json"], cwd=cwd, capture_output=True, text=True
    )
    assert result.returncode == 1, result
    assert json.loads(result.stdout)["exit_code"] == 1


def native_artifact(files, folder, executable):
    checksum, = files.glob("*.sha256")
    expected, filename = checksum.read_text(encoding="ascii").strip().split("  ")
    path = files / filename
    assert hashlib.sha256(path.read_bytes()).hexdigest() == expected
    dest = folder / executable
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            member, = [name for name in archive.namelist() if name.endswith("/" + executable)]
            dest.write_bytes(archive.read(member))
    else:
        with tarfile.open(path) as archive:
            member, = [item for item in archive.getmembers() if item.name.endswith("/" + executable)]
            with archive.extractfile(member) as content:
                dest.write_bytes(content.read())
    dest.chmod(0o755)
    return dest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dist", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    files = args.dist.resolve()
    platform_package, = files.glob("dofusdb-fetcher-*-*-*.tgz")
    launcher_package, = files.glob(f"dofusdb-fetcher-{args.version}.tgz")
    wheel, = files.glob("*.whl")
    windows = os.name == "nt"
    npm = shutil.which("npm.cmd" if windows else "npm")
    with tempfile.TemporaryDirectory(prefix="dofusdb packages ") as work:
        folder = Path(work)
        executable = "dofusdb.exe" if windows else "dofusdb"
        smoke([native_artifact(files, folder, executable)], args.version, folder)
        (folder / "package.json").write_text('{"name":"smoke","version":"0.0.0","private":true}', encoding="utf-8")
        subprocess.run(
            [npm, "install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", platform_package, launcher_package],
            cwd=folder, check=True,
        )
        launcher = folder / "node_modules" / ".bin" / ("dofusdb.cmd" if windows else "dofusdb")
        smoke([launcher], args.version, folder)

        venv = folder / "python"
        subprocess.run([sys.executable, "-m", "venv", venv], check=True)
        scripts = venv / ("Scripts" if windows else "bin")
        python = scripts / ("python.exe" if windows else "python")
        subprocess.run([python, "-m", "pip", "install", "--no-deps", "--no-index", wheel], check=True)
        smoke([scripts / executable], args.version, folder)


if __name__ == "__main__":
    main()
