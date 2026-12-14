# CLI reference

`dofusdb --help` and `dofusdb fetch --help` describe the options available in
the executable. The software version comes from `--version`; the game version
comes from `version`.

## Options

| Option | Scope and default |
| --- | --- |
| `--config FILE` | Optional `./dofusdb.toml`; explicit paths must exist |
| `--out DIR` | Destination for `fetch`, `check`, `update`; fallback input for `validate`. Defaults to `./dofusdb-data` |
| `--base-url URL` | HTTP(S) base URL, defaults to production |
| `--timeout SECONDS` | Per-request timeout across response reading, defaults to 30 |
| `--retries COUNT` | Additional attempts per request, defaults to 5 |
| `--concurrency COUNT` | Maximum in-flight requests and active collection downloads, defaults to 2 |
| `--delay MS` | Minimum time between request starts across one client, defaults to 150 milliseconds |
| `--json` | Structured result or diagnostic on stdout |
| `--quiet` / `--verbose` | Suppress progress and warnings, or report every page on stderr |
| `--no-color` | Plain diagnostics, also enabled by `NO_COLOR` |
| `--filter KEY=VALUE` | Repeatable predicate on a single collection in `fetch` or `update` |
| `--pretty` / `--compact` | Format collection files, compact by default when creating an export |
| `--all` | Select all registered collections in `fetch` or `update` |
| `--force` | Refresh even if the labels match, `update` only |
| `--replace` | Allow collection removal or potentially narrower coverage in `fetch` and `update` |
| `--require-version` / `--no-require-version` | Select strict or permissive version lookup in `fetch` and `update` |
| `--detailed` | Include changed identifiers, `diff` only |

Progress, retry messages and warnings go to stderr. A non-interactive run
shows collection completion and elapsed time. The JSON mode emits a single
result, help, software-version or error object, except where the command's
result is inherently an array. An error object contains `error`, `exit_code` and
`error_kind`. Examples of categories include `timeout`, `connection`, `tls`,
`http`, `invalid_json`, `api_contract`, `configuration`, `replacement_required`
and `interrupted`. Request errors include the endpoint and attempt count.
Collection requests also report the collection and offset.

## Filtering

Use `field=value` for equality, `field[$eq]=value`, `field[$ne]=value`,
`field[$gt]=value`, `field[$gte]=value`, `field[$lt]=value` and
`field[$lte]=value` for scalar operators. Repeat `field[$in][]=value` or
`field[$nin][]=value` for an array membership test. Filters are URL-encoded and
the values are passed as literal strings for server-side coercion. Quote the
whole expression in Bash or PowerShell. Command-line filters replace the
effective filter set for the selected collection. Use TOML for filters on
several collections. The allowed key syntax excludes pagination, ordering and
field projection parameters.

## Coverage and game version

Fetch and update check coverage under the destination's writer lock before
starting requests. Adding collections, retaining the exact same filters,
and clearing all filters for a retained collection are allowed. Removing
a collection or applying any different nonempty filter map to a retained
collection requires `--replace`. Equality compares the keys and each key's
ordered list of values. Every acquisition stages a full export of the selected
coverage. `update --force` bypasses the version-based skip. Coverage protection
applies to forced updates.

Set `--require-version` or `dataset.require_version = true` to require a valid
version before downloading any collection. When the initial version is known,
publication requires an identical final version in both modes. In permissive
mode an unavailable initial version yields a warning and `game_version: null`
even if the final lookup succeeds. An unchanged update can stop after its
first version lookup. Two identical values report agreement at two points
in time. DofusDB supplies no transactional snapshot through this mechanism.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success or local and remote game versions match |
| 1 | Operational error, including integrity failures |
| 2 | Invalid argument or configuration |
| 10 | `check` found a different remote game version |
| 11 | `check` found no local manifest |
| 12 | `check` could not compare a local and remote version |
| 130 | Interrupted before publication completed |

`check` performs only a version lookup. The JSON result has `status`, local
and remote version strings or nulls, and `remote_error` if applicable. It
does not order Dofus version strings. `diff` exits successfully when
comparison finishes, even when differences exist. `update` verifies local
content and reports why it refreshed or skipped an export. If the manifest
exists but is unreadable or incompatible, preserve it for inspection and use a
new destination or restore a valid manifest. Publication uses a valid prior
manifest to identify which files it owns.
