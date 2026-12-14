# Distribution

The same Rust executable ships in every channel. Public artifacts and registry
packages require an explicit release action. Use `cargo install --path . --locked`
to install directly from the checkout.

| Platform | Release target | Baseline |
| --- | --- | --- |
| macOS Apple Silicon | `aarch64-apple-darwin` | macOS 11 or later |
| macOS Intel | `x86_64-apple-darwin` | macOS 11 or later |
| Windows x86-64 | `x86_64-pc-windows-msvc` | Windows 10/11 with normal Microsoft runtime support |
| Linux x86-64 | `x86_64-unknown-linux-gnu` | glibc 2.35 or later |
| Linux ARM64 | `aarch64-unknown-linux-gnu` | glibc 2.35 or later |

These are deployment targets configured in release builds. The Linux minima
come from the Ubuntu 22.04 build runners and the manylinux wheel audit. The
native archives are unsigned. On macOS, local Gatekeeper policy may require
approval of an unsigned executable. The binaries use Rustls and a compiled-in
CA store.

## After publication

- **Native**. Download the corresponding archive and its `.sha256` file.
  On Linux use `sha256sum -c FILE.sha256`. On macOS use
  `shasum -a 256 -c FILE.sha256`. On Windows use
  `Get-FileHash FILE.zip -Algorithm SHA256` and compare it with the published
  digest. Extract and add the executable directory to PATH.
- **Cargo**. Run `cargo install dofusdb-fetcher --locked`. The crate exports
  the `dofusdb_fetcher` library and installs the `dofusdb` executable.
- **npm**. On Node.js 18 or later, run `npm install --save-dev dofusdb-fetcher`
  and `npx dofusdb --help`. Keep optional dependencies enabled. The main
  package resolves the platform dependency installed by npm. Installation
  involves no custom downloads or Rust compilation.
- **Python**. Run `uv add --dev dofusdb-fetcher` and `uv run dofusdb --help`,
  or `pipx install dofusdb-fetcher`. Wheels install the native executable
  using the wheel scripts scheme and have no dependency on a Python ABI.
  The project distributes wheels for the supported targets.

## Build and smoke-test locally

Use stable Rust, Python 3.11 or later, and npm. Set `TARGET` to the host Rust
target above. In the following Bash commands, use `dofusdb.exe` on Windows
and set `MACOSX_DEPLOYMENT_TARGET=11.0` for a macOS release build.

```sh
cargo build --locked --release
python3 scripts/distribution.py platform --target "$TARGET" --binary target/release/dofusdb
python3 scripts/distribution.py npm-launcher
python3 scripts/smoke_distribution.py dist 0.1.1
```

The packaging script reads the release version from `Cargo.toml`. It
produces a native archive, an archive checksum, and npm and Python
artifacts for the supplied binary. The local Linux wheel uses a native
`linux_*` tag. The release workflow runs `auditwheel repair` to prepare
a manylinux wheel and smoke-tests the result. Use a fresh output directory
for each host and version when running smoke tests.

## First release

1. Confirm the repository URL, ownership and permission scope for the DofusDB
   integration. Add the repository URL to Cargo and registry metadata once
   the final GitHub location is available.
2. Check the names `dofusdb-fetcher` on crates.io, npm and PyPI, and
   the npm platform names listed by `scripts/distribution.py`. Use the
   registry APIs or `cargo search`, `npm view` and the PyPI project page.
   Registry availability could not be established from the development
   environment. Reserve or rename packages as needed before announcing the
   installation commands.
3. Configure the GitHub environments `github-release`, `npm`, `pypi` and
   `crates-io`, with owner approval rules as appropriate. For npm set
   `NPM_TOKEN` to a granular publishing token authorized for the six npm
   packages. For PyPI configure a Trusted Publisher for `release.yml` and
   the `pypi` environment. For Cargo set `CRATES_IO_TOKEN` with publishing
   rights for this crate. CI uses no publishing secrets.
4. Commit the release version and lockfile, then create and push its
   `vX.Y.Z` tag. Dispatch the Release workflow with that exact tag and all
   publication toggles disabled. Inspect the archives, checksums and workflow
   test results. Confirm the production API probes under your agreement.
5. Dispatch with the desired publication channels enabled. The npm job
   publishes platform packages before the main package. Verify each channel
   with a fresh installation. If a registry publish only partially succeeds,
   publish the remaining packages from the same artifacts after checking that
   the previously uploaded versions match.
