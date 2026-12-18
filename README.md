# dofus-data-kit

![Dofus Data Kit banner with the Dofus Ocre](assets/dofus-data-kit-banner.png)

A library and command-line tool that downloads complete JSON records from the community DofusDB API. Each export includes one file per collection and a versioned manifest with SHA-256 checksums. Use the same `dofusdb` executable in a shell, a data pipeline, or a project written in another language.

[Guide de démarrage en français](README.fr.md)

## Install and try it

Build from this checkout with stable Rust 1.89 or later.

```sh
cargo install --path . --locked
dofusdb --version
dofusdb list
```

When a release is published, download the matching binary archive and add its executable directory to your PATH. The release workflow targets Apple Silicon and Intel macOS, x86-64 Windows, and x86-64 and ARM64 Linux. The native executable runs without a language runtime. See the [distribution guide](docs/distribution.md) for system requirements and planned registry installation commands.

This checkout contains packaging for GitHub Releases, Cargo, npm and Python. Registry commands documented below apply once the respective packages have been published.

## Download and verify data

Use of the production service is subject to the [DofusDB terms](https://api.dofusdb.fr/). The following Bash and PowerShell commands use the default API. Quote filter expressions with single quotes so the shell preserves the dollar sign.

```sh
dofusdb version
dofusdb fetch items --filter 'typeId=78' --out './example export'
dofusdb validate './example export'
dofusdb check --out './example export'
dofusdb update --out './example export'
```

```powershell
dofusdb fetch items --filter 'level[$gte]=190' --out '.\example export'
dofusdb validate '.\example export'
```

Use `dofusdb fetch items item-sets effects` for several collections, or `dofusdb fetch --all` for the registry returned by `dofusdb list`. `items` includes equipment, resources and other item types. Use the current `item-types` collection to find an applicable rune type ID and pass it in `typeId=ID`. Multiple rune type IDs can be specified by repeating `--filter 'typeId[$in][]=ID'`. The number `78` above illustrates the filter syntax.

## Commands

| Command | Purpose |
| --- | --- |
| `dofusdb --version` | Software version |
| `dofusdb version [--json]` | Game version reported by DofusDB |
| `dofusdb list [--json]` | Supported collection definitions |
| `dofusdb fetch COLLECTION… [--out DIR]` | Create or replace an export |
| `dofusdb fetch --all` | Fetch every registered collection |
| `dofusdb check [--out DIR]` | Compare local and remote game versions |
| `dofusdb update [--out DIR] [--force]` | Refresh when the version, configuration or local integrity changes |
| `dofusdb validate [DIR]` | Verify an export offline |
| `dofusdb diff OLD NEW [--detailed] [--json]` | Compare two validated exports offline |

Use `--json` for script output, `--quiet` to suppress progress, and `--verbose` to see page counts. `--pretty` indents collection files. `--delay`, `--concurrency`, `--timeout` and `--retries` configure HTTP behavior. See the [CLI reference](docs/cli.md) for defaults, error handling and CI exit codes.

## Export and configuration

The default destination is `./dofusdb-data`. Configuration comes from an optional `./dofusdb.toml`, with command-line options taking priority. For a minimal setup:

```toml
[dataset]
collections = ["items", "effects"]

[output]
directory = "./data"
pretty = false
```

Run `dofusdb fetch` to use that selection. The resulting directory contains `items.json`, `effects.json` and `manifest.json`. A collection file is a JSON array, for example `[{"id":123,"name":{"fr":"Exemple","en":"Example"},"effects":[],"legacy":null}]`. See the [manifest example and schema](docs/export-format.md) and the [configuration reference](docs/configuration.md).

A matching game version means the API version label stayed the same. Use `update --force` when you need to re-fetch content under the current version label. Use `--require-version` in automated pipelines. For a coverage change that
removes collections or changes to a different nonempty filter set, use
`--replace`. See the [API validation notes](docs/dofusdb-api.md).

## Consume from another project

Once the registry packages are published, JavaScript and TypeScript projects can install the binary with npm.

```sh
npm install --save-dev dofusdb-fetcher
npx dofusdb fetch items effects --out ./data
```

```json
{
  "scripts": {
    "data:check": "dofusdb check --out ./data",
    "data:update": "dofusdb update --out ./data",
    "data:validate": "dofusdb validate ./data"
  }
}
```

Python projects can use a platform wheel through uv or pipx.

```sh
uv add --dev dofusdb-fetcher
uv run dofusdb fetch items effects --out ./data
pipx install dofusdb-fetcher
```

Rust projects can depend on the checkout with `cargo add --path /path/to/dofusdb-fetcher`. The library exposes `Client`, a collection registry, and `export::{fetch, check, update, validate, compare}`. See the [runnable Rust example](examples/export.rs) and [architecture notes](docs/architecture.md).

## Community and data rights

This independent community project has no affiliation with Ankama or DofusDB. The [MIT license](LICENSE) covers the fetcher source code. DofusDB's API terms govern its service and data, and Dofus content remains subject to rights held by Ankama and other applicable rightsholders. Consult those terms and obtain any permissions required for your use before redistributing exports.

Data sourced from DofusDB. Use subject to NCPUL-AI 1.0.

See [CONTRIBUTING.md](CONTRIBUTING.md) to run tests or propose a change.
