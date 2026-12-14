# Contributing

Use stable Rust 1.89 or later and run these commands from the repository root.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --release
```

The standard suite uses a local loopback fixture server and needs permission to
bind to 127.0.0.1. It can run with Cargo's `--offline` option after dependencies
are cached. Use small synthetic fixtures for tests. The production probes run
only when explicitly selected. See the [API notes](docs/dofusdb-api.md).

Before adding a collection, verify its endpoint, identifier, sort and pagination
behavior. Update the registry, schema, documentation and tests in the same change.
Treat additions to the export contract and record interpretation as separate
decisions. Use English for project source, comments and primary documentation.

For packaging checks, follow the [distribution guide](docs/distribution.md).
