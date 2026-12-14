# Configuration

The CLI reads `dofusdb.toml` from the working directory when it exists. An
explicit `--config FILE` overrides that path. Relative output paths are
resolved from the working directory. Unknown settings are errors.

Use the [complete example](../examples/dofusdb.toml) as a starting point.
The CLI parses TOML using the Rust `toml` crate. Syntax and type errors
include the file path and source location where available. Numeric range
errors report the setting, its value and the accepted range. For a Windows
path, a TOML literal string such as `'C:\Game Data\Exports'` preserves backslashes.

| Key | Value |
| --- | --- |
| `api.base_url` | HTTP(S) URL with optional path prefix |
| `api.timeout_seconds` | Integer, 1–86,400 |
| `api.max_retries` | Integer, 0–20 |
| `api.concurrency` | Integer, 1–64 |
| `api.delay_ms` | Integer, 0–86,400,000 |
| `dataset.require_version` | Boolean, defaults to false. Require a known, unchanged game version |
| `dataset.collections` | Nonempty array of unique registry names |
| `dataset.filters.<collection>` | Table of query keys to nonempty arrays of strings |
| `output.directory` | Output path |
| `output.pretty` | Boolean |

```toml
[dataset]
collections = ["items", "recipes"]

[dataset.filters.items]
"typeId[$in][]" = ["78", "79"]
"level[$gte]" = ["190"]
```

Command-line values take priority over TOML values. `check` and `update`
fall back to the manifest's base URL before the built-in default. `update`
takes selection and formatting from the previous manifest unless the CLI
or TOML supplies an override. A new selection explicitly supplied by the
CLI or TOML starts with the filters in that configuration; omitted filters
then mean full coverage. If neither source supplies a new selection or filter
table, an update reuses the saved filters. An explicit TOML filter table sets
the full filter mapping for the chosen dataset, and CLI filters replace the
mapping for their one selected collection. Changing formatting or API settings
alone preserves saved coverage. See the [replacement rules](cli.md#coverage-and-game-version)
for changes that need explicit approval. `--require-version` and
`--no-require-version` override the TOML setting for the current command.

The [CLI reference](cli.md) lists the defaults, units and filter operators.
