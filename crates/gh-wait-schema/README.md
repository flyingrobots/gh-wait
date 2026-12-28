---
title: gh-wait-schema crate
summary: Reference for the pure Rust contract crate exposing Wesley-generated Parley-vous types, standalone CLI parser, and embedded Draft 2020-12 JSON Schema.
type: reference
created: 2026-12-28T04:00:00-08:00
updated: 2026-12-28T06:52:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `gh-wait-schema`

`gh-wait-schema` is the pure Rust contract crate for `gh-wait`, exposing the Wesley-generated Parley-vous message types, standalone CLI parser for all six commands (`checks`, `commit`, `review`, `run`, `tag`, `view`), and the embedded Draft 2020-12 JSON Schema for `gh-wait.snapshot` v1.1.0.

## Exports

Table 1 lists the public modules and constants exported by `gh-wait-schema`.

| Export | Source | Description |
| --- | --- | --- |
| `messages` (`src/generated/messages.rs`) | `wesley-parley-vous rust` from `spec/gh-wait.graphql` | Generated `GhWaitSnapshot`, `GhWaitSnapshotOutcome`, `GhWaitSnapshotTrigger`, `PendingItem`, `EtaEstimate`, and `SchemaRef`. |
| `cli` (`src/generated/cli/cli.rs`) | `wesley-cli generate --target rust` from `spec/gh-wait-cli.graphql` | Generated `parse_cli`, `parse_cli_os`, `render_usage`, command argument structs, `CliAction`, `CliDiagnostic`, `CliError`, `INVOCATION_SCHEMA_JSON`, and `COMMAND_ARG_SCHEMAS`. |
| `SNAPSHOT_SCHEMA_REF` | Hand-maintained wrapper in `src/lib.rs` | Constant tuple `("gh-wait.snapshot", "1.1.0")`. |
| `SNAPSHOT_SCHEMA_JSON` | Embedded `schemas/gh-wait.snapshot.schema.json` | Authoritative Draft 2020-12 JSON Schema mirrored from `packages/gh-wait-schema/schemas/gh-wait.snapshot.schema.json`. |
| `snapshot_schema_ref()` | Hand-maintained wrapper in `src/lib.rs` | Helper constructing a `SchemaRef` for `gh-wait.snapshot` v1.1.0. |

_Table 1. Public API surface of `crates/gh-wait-schema`. Generated modules stay strictly separated from hand-maintained wrappers._

All downstream Rust crates consume these types as the single contract source of truth.

## Regeneration

Never hand-edit files under `src/generated/` or `schemas/`. Regenerate and verify all JSON Schema (including the `crates/gh-wait-schema/schemas/` mirror), TypeScript, and Rust outputs hermetically from the repository root with the runnable commands in Listing 1.

```sh
bun run generate
bun run generate:check
```

_Listing 1. Runnable hermetic Wesley regeneration and parity check commands. `generate:check` verifies every SHA-256 digest recorded in `packages/gh-wait-schema/schemas/manifest.json`._

Regeneration runs offline inside Docker (`--network=none`) after fetching pinned generator versions.

## Verification

Run the runnable Cargo commands in Listing 2 from the workspace root to verify schema round-trip validation and lint rules.

```sh
cargo test -p gh-wait-schema --locked
cargo clippy -p gh-wait-schema --all-targets --all-features --locked -- -D warnings
```

_Listing 2. Runnable test and lint commands for `gh-wait-schema`. Tests validate serialized snapshots against Draft 2020-12 JSON Schema and enforce parity between embedded and workspace schema files._

Both commands run offline with zero external dependencies.
