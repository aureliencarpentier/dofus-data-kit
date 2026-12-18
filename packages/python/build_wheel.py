"""Build a PEP 427 wheel with a precompiled executable in the scripts scheme."""
import base64
import csv
import hashlib
import io
import zipfile


def build_wheel(binary, platform_tag, version, destination, license_path, readme_path, notices):
    distribution = f"dofus_data_kit-{version}"
    metadata = f"{distribution}.dist-info"
    tag = f"py3-none-{platform_tag}"
    license_file = license_path.read_bytes()
    readme = readme_path.read_text(encoding="utf-8")
    fields = (
        "Metadata-Version: 2.4\n"
        "Name: dofus-data-kit\n"
        f"Version: {version}\n"
        "Summary: Download, verify and compare lossless DofusDB JSON exports\n"
        "Project-URL: Repository, https://github.com/aureliencarpentier/dofus-data-kit\n"
        "Requires-Python: >=3.8\n"
        "License-Expression: MIT\n"
        "License-File: LICENSE\n"
        "License-File: THIRD-PARTY-NOTICES.txt\n"
        "Description-Content-Type: text/markdown\n"
    )
    files = {
        f"{distribution}.data/scripts/{binary.name}": (binary.read_bytes(), 0o755),
        f"{metadata}/METADATA": (f"{fields}\n{readme}".encode(), 0o644),
        f"{metadata}/WHEEL": (
            (
                "Wheel-Version: 1.0\n"
                "Generator: dofus-data-kit\n"
                "Root-Is-Purelib: false\n"
                f"Tag: {tag}\n"
            ).encode(),
            0o644,
        ),
        f"{metadata}/licenses/LICENSE": (license_file, 0o644),
        f"{metadata}/licenses/THIRD-PARTY-NOTICES.txt": (notices, 0o644),
    }
    record_path = f"{metadata}/RECORD"
    index = io.StringIO(newline="")
    writer = csv.writer(index, lineterminator="\n")
    for path, (content, _) in files.items():
        digest = base64.urlsafe_b64encode(hashlib.sha256(content).digest()).rstrip(b"=")
        writer.writerow((path, f"sha256={digest.decode()}", len(content)))
    writer.writerow((record_path, "", ""))
    files[record_path] = (index.getvalue().encode(), 0o644)

    filename = destination / f"{distribution}-{tag}.whl"
    with zipfile.ZipFile(filename, "w") as archive:
        for path, (content, mode) in files.items():
            entry = zipfile.ZipInfo(path)
            entry.create_system = 3
            entry.external_attr = (0o100000 | mode) << 16
            archive.writestr(entry, content, compress_type=zipfile.ZIP_DEFLATED)
    return filename
