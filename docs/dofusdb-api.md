# DofusDB API compatibility

DofusDB identifies `https://api.dofusdb.fr` as its production API endpoint.
The root displays the service terms, including attribution, non-commercial,
share-alike and AI-use conditions. A project-specific agreement may provide
additional permissions. [DofusDB organization](https://github.com/DofusDB) ·
[Published API terms](https://api.dofusdb.fr/)

## Working contract

The original eight collections were checked against production for game
version 3.8.4.8. The spell endpoints were checked separately with sample
requests.

| Endpoint | Expected response | Sort/identifier |
| --- | --- | --- |
| `/version/` | JSON string or object containing a game version string | — |
| `/items` | Feathers-style collection response | `id` |
| `/item-sets` | Feathers-style collection response | `id` |
| `/item-types` | Feathers-style collection response | `id` |
| `/item-super-types` | Feathers-style collection response | `id` |
| `/characteristics` | Feathers-style collection response | `id` |
| `/effects` | Feathers-style collection response | `id` |
| `/breeds` | Feathers-style collection response | `id` |
| `/spells` | Feathers-style collection response | `id` |
| `/spell-levels` | Feathers-style collection response | `id` |
| `/spell-variants` | Feathers-style collection response | `id` |
| `/recipes` | Feathers-style collection response | `resultId` |

Production probes observed a Feathers envelope with `total`, `limit`, `skip` and `data`, a page ceiling of 50, and bracket
filters like `typeId[$in][]`. The client requests 50 records and uses the actual
record count to choose the next offset. It asks for ascending ID order using
`$sort[field]=1`. The version parser accepts a top-level string, `version`,
`gameVersion`, or `data.version`, each as a nonempty string.

## Production probes

The [2026-12-14 validation report](../reports/api-validation/2026-12-14.md)
records the full eight-collection export, counts, file sizes, query checks
and relationships. The observed contract includes a page ceiling of 50,
stable ascending identifiers during the acquisition and unique integer
`resultId` values for recipes. Translations, criteria, item and set effects,
and recipe ingredient references are present. Some source references were
absent from their target collections. The fetcher retains those values for
consumers to interpret.

### Class spells

`breeds.breedSpellsId` references `spells.id`. A spell's `spellLevels`
references `spell-levels.id`, and each rank points back to its spell with
`spellId`. Rank records include AP cost, range, minimum character level,
effects and casting rules. Variant records link `breedId` to `breeds.id`
and `spellIds` to `spells.id`. The `spells` and `spell-levels` collections
cover the API's general spell catalog. Use the class and variant references
to select the spells for a given class.

The opt-in smoke test reads a version, one page from each collection and a
few consecutive filtered pages. It checks returned values against equality,
membership and minimum-level filters. Use `DOFUSDB_LIVE_BASE_URL` to point the
test at another authorized compatible deployment.

```sh
cargo test --locked --test live -- --ignored --nocapture
```

## Request handling

Every request uses an explicit User-Agent. A single client shares a limit on
in-flight requests and the interval between request starts. HTTP 429, 500,
502, 503 and 504 and transient transport errors are retried with bounded
exponential backoff and jitter. A server-provided `Retry-After` can lengthen the
pause for all requests on that client. Invalid JSON, incompatible envelopes,
invalid query parameters and unavailable endpoints fail with context. Increase
`--delay` or reduce `--concurrency` when the service signals rate limits.

The network diagnostic distinguishes timeouts before headers from timeouts
during body reads. It categorizes underlying TLS errors when Rustls exposes
the cause. Reqwest can report resolver failures under its connection category.
The Rust error retains the dependency error chain with the request URL removed.
