# dofus-data-kit

![Dofus Data Kit banner with the Dofus Ocre](assets/dofus-data-kit-banner.png)

A library and command-line tool that downloads complete JSON records from the community DofusDB API. Each export includes one file per collection and a versioned manifest with SHA-256 checksums. Use the same `dofusdk` executable in a shell, a data pipeline, or a project written in another language.

[Guide de démarrage en français](README.fr.md)

## Install and try it

Build from this checkout with stable Rust 1.89 or later.

```sh
cargo install --path . --locked
dofusdk --version
dofusdk list
```

When a release is published, download the matching binary archive and add its executable directory to your PATH. The release workflow targets Apple Silicon and Intel macOS, x86-64 Windows, and x86-64 and ARM64 Linux. The native executable runs without a language runtime. See the [distribution guide](docs/distribution.md) for system requirements and planned registry installation commands.

This checkout contains packaging for GitHub Releases, Cargo, npm and Python. Registry commands documented below apply once the respective packages have been published.

## Download and verify data

Use of the production service is subject to the [DofusDB terms](https://api.dofusdb.fr/). The following Bash and PowerShell commands use the default API. Quote filter expressions with single quotes so the shell preserves the dollar sign.

```sh
dofusdk version
dofusdk fetch items --filter 'typeId=78' --out './example export'
dofusdk validate './example export'
dofusdk check --out './example export'
dofusdk update --out './example export'
```

```powershell
dofusdk fetch items --filter 'level[$gte]=190' --out '.\example export'
dofusdk validate '.\example export'
```

Use `dofusdk fetch items item-sets effects` for several collections, or `dofusdk fetch --all` for the registry returned by `dofusdk list`. `items` includes equipment, resources and other item types. Use the current `item-types` collection to find an applicable rune type ID and pass it in `typeId=ID`. Multiple rune type IDs can be specified by repeating `--filter 'typeId[$in][]=ID'`. The number `78` above illustrates the filter syntax.

Use `dofusdk fetch breeds spells spell-levels spell-variants --out ./spells`
for class spell data. See the [class spell relationships](docs/dofusdb-api.md#class-spells)
for the fields that link classes, spells, ranks and variants.

## Commands

| Command | Purpose |
| --- | --- |
| `dofusdk --version` | Software version |
| `dofusdk version [--json]` | Game version reported by DofusDB |
| `dofusdk list [--json]` | Supported collection definitions |
| `dofusdk fetch COLLECTION… [--out DIR]` | Create or replace an export |
| `dofusdk fetch --all` | Fetch every registered collection |
| `dofusdk check [--out DIR]` | Compare local and remote game versions |
| `dofusdk update [--out DIR] [--force]` | Refresh when the version, configuration or local integrity changes |
| `dofusdk validate [DIR]` | Verify an export offline |
| `dofusdk diff OLD NEW [--detailed] [--json]` | Compare two validated exports offline |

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

Run `dofusdk fetch` to use that selection. The resulting directory contains `items.json`, `effects.json` and `manifest.json`. A collection file is a JSON array, for example `[{"id":123,"name":{"fr":"Exemple","en":"Example"},"effects":[],"legacy":null}]`. See the [manifest example and schema](docs/export-format.md) and the [configuration reference](docs/configuration.md).

A matching game version means the API version label stayed the same. Use `update --force` when you need to re-fetch content under the current version label. Use `--require-version` in automated pipelines. For a coverage change that
removes collections or changes to a different nonempty filter set, use
`--replace`. See the [API validation notes](docs/dofusdb-api.md).

## Consume from another project

Once the registry packages are published, JavaScript and TypeScript projects can install the binary with npm.

```sh
npm install --save-dev dofus-data-kit
npx dofusdk fetch items effects --out ./data
```

```json
{
  "scripts": {
    "data:check": "dofusdk check --out ./data",
    "data:update": "dofusdk update --out ./data",
    "data:validate": "dofusdk validate ./data"
  }
}
```

Python projects can use a platform wheel through uv or pipx.

```sh
uv add --dev dofus-data-kit
uv run dofusdk fetch items effects --out ./data
pipx install dofus-data-kit
```

Rust projects can depend on the checkout with `cargo add --path /path/to/dofus-data-kit`. The library exposes `Client`, a collection registry, and `export::{fetch, check, update, validate, compare}`. See the [runnable Rust example](examples/export.rs) and [architecture notes](docs/architecture.md).

## Community and data rights

This independent community project has no affiliation with Ankama or DofusDB. The [MIT license](LICENSE) covers the fetcher source code. DofusDB's API terms govern its service and data, and Dofus content remains subject to rights held by Ankama and other applicable rightsholders. Consult those terms and obtain any permissions required for your use before redistributing exports.

Data sourced from DofusDB. Use subject to NCPUL-AI 1.0.

See [CONTRIBUTING.md](CONTRIBUTING.md) to run tests or propose a change.
