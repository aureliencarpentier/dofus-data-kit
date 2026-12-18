# Changelog

## 1.0.0 — 2026-12-18

- Added exports for spells, spell ranks and class spell variants.
- Renamed the project and distribution packages to `dofus-data-kit`. Renamed the CLI command to `dofusdk` and retained the schema 1 generator identifier.
- Added typed request diagnostics and stable JSON error categories.
- Replaced the custom configuration parser with Serde-backed TOML.
- Added explicit coverage replacement and optional strict game-version checks.
- Hardened reads of copied exports and tested rollback, schema 1 and raw JSON fidelity.
- Restricted the Cargo package to source, tests, schemas and documentation.
- Validated the eight collections against DofusDB. See the [production report](reports/api-validation/2026-12-14.md).

## 0.1.0 — Unreleased

- Added the Rust library and the `dofusdb` CLI, including eight collection definitions.
- Added lossless JSON download, SHA-256 manifests, offline validation and semantic diffs.
- Added version checks, conditional updates, explicit filters and TOML configuration.
- Added native archive, Cargo, npm and Python packaging and GitHub Actions workflows.
