# Architecture

One Cargo package contains the public `dofusdb_fetcher` library and the thin
`dofusdb` binary. `client` owns the async HTTP session, pagination and events.
`collections` owns the registry and filter rules. `export` owns the dataset
contract, integrity checks, comparison and filesystem transaction. The binary
handles argument parsing, configuration, progress, exit codes and console signals.

`Client::pages` hands raw JSON records to a callback after verifying each page.
The client holds the current page and a set of encountered IDs per active
collection. Downloads write records progressively into buffered files. Collection
validation streams each file and retains its identifier set. A diff indexes one
old collection in memory and streams the matching newer file. The maximum
number of concurrent collections matches the HTTP concurrency setting.

`Client::with_events` accepts a caller-provided observer. Its synchronous
callback should return promptly. The library uses the filesystem and network
only through the operations the caller invokes. It has no console output or
process termination.

The CLI and cooperating library processes share a destination lock. Publication
stages and verifies a complete export on the destination filesystem. Before
any managed file changes, it copies the previous managed files to a backup and
activates a journal by renaming the staging directory. Files are replaced
individually using same-directory temporary files, with the manifest replaced
last. A failed replacement restores the backups. After an abrupt termination
during replacement, the next writer replays the journal while holding the
lock. Publication refuses to claim a conflicting file absent from the previous
manifest. Coverage is checked under the writer lock before acquisition.
Library callers can opt into replacement and strict version lookup with
`AcquisitionOptions` and `fetch_with_options` or `update_with_options`.

Cooperating readers hold a shared lock where the lock file exists. Copied
exports can be read on read-only media. A reader that starts without a lock
checks for the permanent lock file again before returning and rejects the
result if a writer could have started in the meantime. Third-party readers that open files directly can observe
intermediate state during publication. Coordinate their reads with your
pipeline if they need a consistent view across files. File synchronization
and Unix directory synchronization reduce the chance of losing a transaction
on failure. Power-loss guarantees depend on the filesystem and platform.
A killed process may leave a temporary staging or cleanup directory behind.
Ctrl+C cancels the HTTP operation and removes its staging directory. During
the synchronous publication step, the operation finishes publication or
restoration before the process exits.

The two version reads detect a reported game version transition. The service
can change within one version, and offset pagination cannot provide a
transactional snapshot. Changes that preserve the total and all observed IDs
can evade detection.

The runtime dependencies use reqwest and Rustls for HTTPS, Tokio for async
execution, serde for typed metadata, ring for SHA-256, tempfile for replacement,
chrono for timestamps, and Clap for arguments. Cargo.lock freezes the tested
dependency graph.

For library consumers, HTTP and transport error variants now expose
`RequestContext`, with a typed `TransportKind` on transport failures.
Exhaustive error matches from 0.1.0 require updating. The existing
`fetch`, `update` and `update_with` signatures use the new coverage
protection by default.
