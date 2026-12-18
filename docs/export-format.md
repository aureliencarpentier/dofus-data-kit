# Export format

A dataset contains `manifest.json` and one UTF-8 array per selected
collection, named `<collection>.json`. A record retains the API's JSON fields,
nested structures, number lexemes and array order. Collection metadata is
stored in the manifest. Producers request ascending identifier order, subject
to the API honoring sort. Validation checks each identifier for uniqueness
within its collection. The recipe identifier is `resultId`; the remaining
collection identifiers use `id`.

## Manifest schema 1

This synthetic example describes an empty `effects.json` file whose contents
are `[]` followed by a newline. Dates are UTC in RFC 3339 format. Sizes and
SHA-256 checksums cover the file's exact bytes, including whitespace. Filter
values are arrays of literal query strings; an empty object means full
collection coverage.

```json
{
  "schema_version": 1,
  "generator": {"name": "dofusdb-fetcher", "version": "0.1.0"},
  "source": {"name": "dofusdb", "base_url": "https://api.dofusdb.fr"},
  "game_version": null,
  "fetched_at": "2026-12-14T12:00:00Z",
  "pretty": false,
  "collections": {
    "effects": {
      "file": "effects.json",
      "endpoint": "/effects",
      "count": 0,
      "size_bytes": 3,
      "sha256": "37517e5f3dc66819f61f5a7bb8ace1921282415f10551d2defa5c3eb0985b570",
      "filters": {}
    }
  }
}
```

The repository publishes a [JSON Schema](../schemas/manifest.schema.json).
Run `dofusdk validate` for cross-file checks that need the filesystem,
including integrity, record counts and identifiers. Rust also enforces URL
host presence and excludes credentials, query strings and fragments. It
rejects whitespace-only versions, checks integer ranges for the platform,
and restricts scalar filter keys to one value per key. To carry an export
between machines, copy the manifest and collection files.

Schema 1 uses the historical `dofusdb-fetcher` generator identifier for
compatibility with existing consumers. The producer writes its Cargo package
version as the generator version. The game version is an API string, or
null if the fetcher could not establish it. The independently versioned
`schema_version` describes the export contract. Schema 1 readers can ignore
additional metadata fields and reject unsupported schema versions. Unknown
collection definitions require a fetcher release with an updated registry.
There is currently no migration from an older schema. Future incompatible
changes must increment the schema version and document their migration
procedure. Keep the original export when converting externally.

A game version label identifies what the service reported at fetch time.
Recovery of identical historical content requires retaining that export.
`diff` ignores JSON object key order and equivalent decimal spellings.
Array order is significant. For collections present in both exports,
comparison is by identifier and reports row changes plus differences in
filter coverage. A collection present on one side appears under coverage
changes.
