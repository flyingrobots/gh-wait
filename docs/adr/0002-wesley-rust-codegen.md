---
title: "ADR 0002: Wesley Rust codegen target strategy"
summary: Generate Rust message types and the standalone Rust CLI parser inside the hermetic Wesley Docker pipeline, commit them under crates/gh-wait-schema/src/generated/, and verify SHA-256 digests in manifest.json.
type: decision
status: draft
created: 2026-12-28T07:35:00Z
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# ADR 0002: Wesley Rust codegen target strategy

- **Status**: Proposed (pending human review and merge)
- **Date**: 2026-12-28
- **Decision owner**: Repository maintainer
- **Issue**: `flyingrobots/gh-wait#36` (T02)
- **Unblocks**: `flyingrobots/gh-wait#39` (T05), `flyingrobots/gh-wait#40` (T06)

## Decision

We adopt **Option A**: invoke `wesley-parley-vous rust` and `wesley-cli generate --target rust` (without `--parley-vous`) inside the existing hermetic `--network=none` `generate` stage of [spec/generate/Dockerfile](../../spec/generate/Dockerfile), commit the generated Rust artifacts into `crates/gh-wait-schema/src/generated/`, and verify them byte-for-byte with SHA-256 digests recorded in [packages/gh-wait-schema/schemas/manifest.json](../../packages/gh-wait-schema/schemas/manifest.json) via `bun run generate` and `bun run generate:check`.

No version bumps in [package.json](../../package.json) `config` are required. The currently pinned toolchain versions already support both Rust targets.

We reject **Option B** (running Wesley from a Cargo `build.rs` script) because it breaks offline `crates.io` builds unless every Wesley generator crate is published to `crates.io` and executed at downstream compile time.

## Context

`gh-wait` treats two GraphQL SDL files as its single source of truth:

- [spec/gh-wait.graphql](../../spec/gh-wait.graphql) defines the `gh-wait.snapshot` v1.1.0 Parley-vous output message and its payload types (`SchemaRef`, `PendingItem`, `EtaEstimate`, `GhWaitSnapshot`).
- [spec/gh-wait-cli.graphql](../../spec/gh-wait-cli.graphql) defines the CLI contract (`checks`, `review`, `view`, and after `flyingrobots/gh-wait#38` / T04 also `run`, `commit`, and `tag`).

Today [spec/generate/Dockerfile](../../spec/generate/Dockerfile) installs the pinned Wesley generators in a `fetch` stage, copies the binaries into a `generate` stage, proves only loopback (`lo`) is present under `--network=none`, and emits Draft 2020-12 JSON Schemas, TypeScript message types, and the TypeScript CLI parser/types. [scripts/generate.ts](../../scripts/generate.ts) writes those artifacts into `packages/gh-wait-schema/` and records input and output SHA-256 digests in [packages/gh-wait-schema/schemas/manifest.json](../../packages/gh-wait-schema/schemas/manifest.json).

The Rust port needs native Rust message types and a Rust CLI parser generated from the same SDLs, without weakening hermeticity or blocking `crates.io` publication of `gh-wait-schema`, `gh-wait-domain`, `gh-wait-adapters`, `gh-wait-cli`, and `gh-wait-view`.

## Pinned generator versions

All three generator pins in [package.json](../../package.json) `config` remain unchanged for Rust codegen, as recorded in Table 1.

| `package.json` key        | Pinned value                               | Install source in `spec/generate/Dockerfile`                                                                       | Installed binary               | Rust support status                                                                                                                                                                                      |
| ------------------------- | ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------ | ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `config.wesley`           | `0.3.0-alpha.4`                            | `cargo install wesley-cli --locked --version "=${WESLEY}"`                                                         | `wesley`                       | Unchanged; lowers `spec/gh-wait.graphql` to L1 IR JSON once for all targets.                                                                                                                             |
| `config.wesleyParleyVous` | `0.1.0-alpha.3`                            | `cargo install wesley-parley-vous --locked --version "=${WESLEY_PARLEY_VOUS}"`                                     | `wesley-parley-vous`           | Verified in `v0.1.0-alpha.3` (`crates/wesley-parley-vous/src/main.rs` and `src/rust.rs`): supports `wesley-parley-vous rust --out <file> [--ir <file>]`.                                                 |
| `config.wesleyCliRev`     | `d64d694da7705982029a820ee00281ed28ab339c` | `cargo install --git https://github.com/flyingrobots/wesley-cli --rev "${WESLEY_CLI_REV}" --locked wesley-cli-bin` | `wesley-cli` (`0.1.0-alpha.1`) | Verified at commit `d64d694d` (`crates/wesley-cli-bin/src/cli.rs`, `src/runner.rs`, `crates/wesley-cli-rust/src/lib.rs`): supports `wesley-cli generate <SCHEMA.graphql> --target rust --out-dir <DIR>`. |

_Table 1. Pinned Wesley generator toolchain versions in `package.json`. Every binary already supports both TypeScript and Rust code generation._

No generator upgrades are required to emit the Rust message and CLI targets.

### Why no pin bumps are needed

We inspected upstream commits after both pins to verify whether any fix is required before `T05`:

- **`flyingrobots/wesley-parley-vous` (`v0.1.0-alpha.3` to `05a87ba`)**: the only source change after `v0.1.0-alpha.3` (`1f966cb`, PR #49) updates `vocab.rs` to ignore foreign generator directives in a single shared SDL. Because [spec/gh-wait.graphql](../../spec/gh-wait.graphql) contains only `@parley_vous_*` directives, `v0.1.0-alpha.3` handles it cleanly and remains the latest `crates.io` release.
- **`flyingrobots/wesley-cli` (`d64d694d` to `b1a487f`)**: the only change after `d64d694d` (`7a92550`, PR #83) lets `emits` reference `@parley_vous_message` types in a single shared SDL. Because [spec/gh-wait-cli.graphql](../../spec/gh-wait-cli.graphql) declares `type GhWaitSnapshot @cliResult(id: "gh-wait.snapshot", version: "1.1.0")` directly, `d64d694d` lowers and emits it cleanly.

If `gh-wait` later merges `spec/gh-wait.graphql` and `spec/gh-wait-cli.graphql` into one SDL file, bumping `wesleyParleyVous` past `1f966cb` (once released) and `wesleyCliRev` to `b1a487f` or newer will enable cross-generator directives in one file.

## Verified CLI invocations

The `generate` stage in [spec/generate/Dockerfile](../../spec/generate/Dockerfile) lowers `spec/gh-wait.graphql` once and runs all five target emitters offline (`--network=none`). The following `RUN` command shows the planned `T05` invocation sequence (illustrative of the target `Dockerfile` change; `spec/generate/Dockerfile` is not modified by this ADR):

```dockerfile
RUN --network=none test "$(ls /sys/class/net)" = lo \
 && mkdir -p out/schemas out/generated/cli out/rust/cli \
 && wesley schema lower --schema spec/gh-wait.graphql --json > ir.json \
 && wesley-parley-vous json-schema --ir ir.json --out out/schemas \
 && wesley-parley-vous typescript --ir ir.json --out out/generated/messages.ts \
 && wesley-parley-vous rust --ir ir.json --out out/rust/messages.rs \
 && wesley-cli generate spec/gh-wait-cli.graphql --target typescript --out-dir out/generated/cli \
 && wesley-cli generate spec/gh-wait-cli.graphql --target rust --out-dir out/rust/cli
```

_Listing 1. Illustrative `--network=none` Docker `generate` stage emitting all five JSON Schema, TypeScript, and Rust targets from one lowered IR._

Command-level notes verified against the pinned sources:

- `wesley-parley-vous rust --ir ir.json --out out/rust/messages.rs` writes directly with `std::fs::write` and does not create parent directories; `mkdir -p out/rust/cli` creates both `out/rust` and `out/rust/cli` beforehand.
- `wesley-cli generate spec/gh-wait-cli.graphql --target rust --out-dir out/rust/cli` lowers the SDL to `wesley.cli.canon/v1` and atomically writes two files into `--out-dir`: `cli.rs` and `cli.provenance.json` (`manifestVersion: "wesley.cli.rust.provenance/v1"`, `modes.parleyVous: false`).
- `wesley-cli check spec/gh-wait-cli.graphql --target rust --out-dir <dir>` supports offline verification of the `--out-dir` contents against fresh generation without mutating disk.

### Why `--parley-vous` is omitted on `wesley-cli generate --target rust`

`wesley-cli generate --target rust` selects `Target::Standalone` by default and `Target::ParleyVous` when `--parley-vous` is passed. We omit `--parley-vous` for three reasons:

1. **Zero non-`crates.io` dependencies**: `Target::Standalone` generates a `std`-only `cli.rs` with zero third-party crate dependencies (`::std::*` paths only). `Target::ParleyVous` appends `native.rs.in`, which references `::parley_vous::bridge::*`, `::parley_vous::messages::StartupFailed`, and `::serde_json::*` under `#[cfg(unix)]`. Because the Rust `parley-vous` crate is currently git-pinned rather than published on `crates.io`, enabling `--parley-vous` would block publishing `gh-wait-schema` to `crates.io`.
2. **Hexagonal crate boundary**: `crates/gh-wait-schema` is the pure contract crate shared by `gh-wait-domain`, `gh-wait-adapters`, `gh-wait-cli`, and `gh-wait-view`. Parley-vous writer framing and writer flags (`--human`, `--dry-run`, `--schema`) belong in the adapter and binary layers (`T01`, `T12`), not in the schema crate.
3. **Parity with TypeScript**: [spec/generate/Dockerfile](../../spec/generate/Dockerfile) already invokes `wesley-cli generate spec/gh-wait-cli.graphql --target typescript --out-dir out/generated/cli` without `--parley-vous` or `--zod`.

## Output paths and manifest contract

Every artifact emitted by `out` maps 1-to-1 to a committed repository path and a SHA-256 entry in [packages/gh-wait-schema/schemas/manifest.json](../../packages/gh-wait-schema/schemas/manifest.json):

| Generator command                                                                              | Docker `out/` path                                                       | Committed repository path                                                                                       | Manifest section                  |
| ---------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------- | --------------------------------- |
| `wesley-parley-vous json-schema --ir ir.json --out out/schemas`                                | `out/schemas/gh-wait.snapshot.schema.json`                               | `packages/gh-wait-schema/schemas/gh-wait.snapshot.schema.json`                                                  | `schemas` (map)                   |
| `wesley-parley-vous typescript --ir ir.json --out out/generated/messages.ts`                   | `out/generated/messages.ts`                                              | `packages/gh-wait-schema/src/generated/messages.ts`                                                             | `typescript` (`{ path, sha256 }`) |
| `wesley-cli generate spec/gh-wait-cli.graphql --target typescript --out-dir out/generated/cli` | `out/generated/cli/cli.{parser,schemas,types}.ts`, `cli.provenance.json` | `packages/gh-wait-schema/src/generated/cli/*`                                                                   | `cli` (map)                       |
| `wesley-parley-vous rust --ir ir.json --out out/rust/messages.rs`                              | `out/rust/messages.rs`                                                   | `crates/gh-wait-schema/src/generated/messages.rs`                                                               | `rust` (map)                      |
| `wesley-cli generate spec/gh-wait-cli.graphql --target rust --out-dir out/rust/cli`            | `out/rust/cli/cli.rs`, `out/rust/cli/cli.provenance.json`                | `crates/gh-wait-schema/src/generated/cli/cli.rs`, `crates/gh-wait-schema/src/generated/cli/cli.provenance.json` | `rust` (map)                      |

_Table 2. Mapping from Docker `out/` generator paths to committed repository files and `manifest.json` sections. Every emitted file is digest-pinned._

All five target commands run inside the same offline stage so TypeScript, JSON Schema, and Rust outputs stay locked together.

### Manifest additions for `T05`

`T05` extends `Manifest` and `GeneratedOutput` in [scripts/generate.ts](../../scripts/generate.ts) with a `rust: Record<string, string>` digest map covering every file under `crates/gh-wait-schema/src/generated/`, as illustrated in Listing 2.

```json
{
  "rust": {
    "crates/gh-wait-schema/src/generated/cli/cli.provenance.json": "<sha256>",
    "crates/gh-wait-schema/src/generated/cli/cli.rs": "<sha256>",
    "crates/gh-wait-schema/src/generated/messages.rs": "<sha256>"
  }
}
```

_Listing 2. Illustrative `rust` digest map added to `packages/gh-wait-schema/schemas/manifest.json`. Actual runs record lowercase 64-hex SHA-256 digests._

Verification rules in [scripts/generate.ts](../../scripts/generate.ts):

- `checkFresh` verifies that `crates/gh-wait-schema/src/generated/` and all subdirectories/files beneath it are not symlinks (`rust.symlink`), every recorded file exists (`rust.missing`), its SHA-256 matches the manifest (`rust.stale`), and no extra unrecorded files exist anywhere under `crates/gh-wait-schema/src/generated/` (`rust.unrecorded`). Note that existing `filesIn`/`checkDirectoryFiles` in `scripts/generate.ts` are single-level helpers, so `T05` must walk `crates/gh-wait-schema/src/generated/` recursively and reject symlinks at intermediate subdirectories (such as `cli/`) as well.
- `compareGenerated` compares committed Rust files byte-for-byte against fresh Docker `out/rust/` outputs (`rust.diff` and `rust.extra`).
- `writeGenerated` removes stale files under `crates/gh-wait-schema/src/generated/` that are no longer emitted before writing fresh bytes and updating `manifest.json`.
- Placing `wesley-cli` outputs in `crates/gh-wait-schema/src/generated/cli/` keeps `wesley-cli`'s atomic `--out-dir` directory isolated from `messages.rs` and mirrors `packages/gh-wait-schema/src/generated/`.

## Generated Rust characteristics and crate integration (`T06`)

Inspected directly in `wesley-parley-vous@v0.1.0-alpha.3` and `wesley-cli@d64d694d`, the two generated Rust modules have the following integration requirements for `crates/gh-wait-schema`:

1. **`messages.rs` (`wesley-parley-vous rust`)**:
   - Emits `GhWaitSnapshot` (with `SCHEMA_ID = "gh-wait.snapshot"` and `SCHEMA_VERSION = "1.1.0"`), `SchemaRef` (`#[serde(deny_unknown_fields)]`), `PendingItem`, `EtaEstimate`, and inline `@parley_vous_enum` enums (`GhWaitSnapshotOutcome`, `GhWaitSnapshotTrigger`).
   - Open objects (`@parley_vous_open`) include a flattened `pub extra: ::serde_json::Map<::alloc::string::String, ::serde_json::Value>` field so unknown wire properties survive round trips.
   - Optional fields emit `#[serde(default, deserialize_with = "deserialize_<type>_<field>", skip_serializing_if = "::core::option::Option::is_none")]` backed by a `refuse_null_field` helper that omits `None` on serialize and rejects explicit JSON `null` on deserialize.
   - All standard and serde paths are fully qualified as `::core::`, `::alloc::`, `::serde::`, and `::serde_json::` (never `::std::`). Therefore `crates/gh-wait-schema/src/lib.rs` must declare `extern crate alloc;` at the crate root, and `crates/gh-wait-schema/Cargo.toml` must depend on `serde` (with `derive`) and `serde_json`.
   - Begins with inner doc comments (`//! ...`), so it must be loaded as a module file rather than spliced after items via `include!`.
2. **`cli/cli.rs` (`wesley-cli generate --target rust`)**:
   - Emits `std`-only command tables (`TOOL`, `VERSION`, `FINGERPRINT`, `COMMANDS`, `lookup`), argument structs (`ChecksArgs`, `ReviewArgs`, `ViewArgs`, plus `RunArgs`, `CommitArgs`, `TagArgs` after `T04`), `CliArgs`, `CliAction`, `CliDiagnostic`, `CliError`, `ParseResult`, Draft 2020-12 JSON Schema constants (`INVOCATION_SCHEMA_JSON`, `COMMAND_ARG_SCHEMAS`, `RESULT_SCHEMAS`), and `parse` / `parse_cli` / `render_usage`.
   - **Important (`T06` public schema & re-export warning):** Do **not** re-export `cli::RESULT_SCHEMAS` verbatim as the public wire-envelope result schema registry (and avoid colliding `cli::GhWaitSnapshot` with `messages::GhWaitSnapshot`). `cli::RESULT_SCHEMAS` holds the non-envelope GraphQL payload schema (uppercase enums, required `actual`, `additionalProperties: false`, no Parley-vous envelope). Mirror [packages/gh-wait-schema/src/index.ts](../../packages/gh-wait-schema/src/index.ts) by exposing the embedded `gh-wait.snapshot.schema.json` (`SNAPSHOT_SCHEMA_JSON` / `SNAPSHOT_SCHEMA_REF`) as the authoritative wire result schema and re-exporting `messages::GhWaitSnapshot` as the snapshot struct.
   - Begins with the inner attribute `#![allow(dead_code, non_camel_case_types)]`, so it must be loaded as a module file rather than spliced mid-file via `include!`.
3. **Keeping `src/generated/` strictly generator-owned**:
   - Do not place hand-edited `mod.rs` files inside `crates/gh-wait-schema/src/generated/`. Instead, `crates/gh-wait-schema/src/lib.rs` (hand-maintained in `T06`) declares both modules with `#[path = "..."]`, `#[rustfmt::skip]`, and targeted single-lint `#[allow(..., reason = "...")]` attributes on the outer `mod` declarations — specifically including `clippy::allow_attributes_without_reason` and `missing_docs` (because workspace `Cargo.toml` denies `allow_attributes_without_reason` and `cli.rs` begins with `#![allow(dead_code, non_camel_case_types)]` without a reason), alongside `clippy::struct_excessive_bools` and `clippy::doc_markdown` if needed.
   - `#[rustfmt::skip]` ensures `cargo fmt --all -- --check` never conflicts with `prettyplease` or `wesley-cli-rust` formatting, preserving exact SHA-256 digests against `manifest.json`.

## Options considered

### Option A: Hermetic Docker codegen with committed `.rs` files and manifest SHA-256 checks (chosen)

- **Pros**:
  - Preserves the proven `--network=none` hermetic generation pipeline documented in [npm distribution](../topics/npm-distribution/README.md#hermetic-wesley-regeneration-proof-18).
  - Downstream `crates.io` consumers build `gh-wait` and `gh-wait-schema` with standard `cargo build` and zero dependency on Docker, Bun, or Wesley toolchains.
  - Matches the existing tamper-detection model (`bun run generate:check` in CI and `checkFresh` unit tests in [tests/generate.test.ts](../../tests/generate.test.ts)).
  - Emits all message outputs (JSON Schema, TypeScript, and Rust) from one shared lowered `ir.json` (`spec/gh-wait.graphql`) and both CLI outputs (TypeScript and Rust) via `wesley-cli generate` (`spec/gh-wait-cli.graphql`) inside the same pinned hermetic Docker stage. Because the two SDLs lower separately, cross-contract agreement (such as lowercase message outcome strings versus uppercase CLI enum variants) remains verified by contract tests in `T06` and `T16`.
- **Cons**:
  - Generated `.rs` files live in Git and must be regenerated via `bun run generate` whenever `spec/gh-wait.graphql` or `spec/gh-wait-cli.graphql` changes.
  - Contributors modifying SDLs need Docker installed locally (or CI to flag drift), which is already true for the TypeScript pipeline.

### Option B: Cargo `build.rs` invoking Wesley at compile time (rejected)

- **Pros**:
  - Avoids committing generated `.rs` files to Git.
- **Cons**:
  - Breaks `crates.io` builds: `wesley-cli` is currently git-pinned (`wesleyCliRev`) and not published on `crates.io`, and `crates.io` prohibits git dependencies in published crates.
  - Even if published, invoking codegen inside `build.rs` couples every downstream `cargo build` to Wesley crate compile times, breaks offline builds if binaries are fetched, and duplicates the hermetic Docker lowering and manifest verification pipeline already owned by `spec/generate/Dockerfile`.

## Consequences and verification gaps

- **Immediate effect**: Documentation-only change. [spec/generate/Dockerfile](../../spec/generate/Dockerfile), [scripts/generate.ts](../../scripts/generate.ts), and all existing TypeScript packages remain untouched.
- **Downstream follow-up**:
  - `T05` (`flyingrobots/gh-wait#39`) applies the `Dockerfile`, `scripts/generate.ts`, `manifest.json`, and `tests/generate.test.ts` changes, then proves two consecutive `bun run generate` runs produce identical digests and `tests/generate.test.ts` catches 1-byte mutations and unrecorded files under `crates/gh-wait-schema/src/generated/`.
  - `T06` (`flyingrobots/gh-wait#40`) wires `crates/gh-wait-schema/src/lib.rs` with `extern crate alloc;`, `#[rustfmt::skip]`, module re-exports, embedded `gh-wait.snapshot.schema.json`, and Draft 2020-12 round-trip validation tests.
- **Verification scope for this ADR**: All CLI flags, output filenames, provenance manifest schemas, and generated Rust attributes were verified directly against pinned upstream sources (`wesley-parley-vous@v0.1.0-alpha.3` and `wesley-cli@d64d694da7705982029a820ee00281ed28ab339c`). End-to-end Docker execution of the two new commands is deferred to `T05` once `crates/gh-wait-schema/` exists (`T03`) and all six CLI commands are in `spec/gh-wait-cli.graphql` (`T04`).
- **Reversibility**: High before `T05` merges; moderate afterward (would require removing `rust` entries from `manifest.json` and switching crate build wiring).
