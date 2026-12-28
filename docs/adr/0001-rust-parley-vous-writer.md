---
title: ADR-0001 — Rust Parley-vous writer strategy
summary: Record Option B (minimal schema-validated Parley-vous writer adapter behind ParleySinkPort) to unblock crates.io publication while preserving wire-format parity.
type: decision
status: draft
created: 2026-12-28T07:35:00Z
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# ADR-0001: Rust Parley-vous writer strategy

**Decision:** Implement **Option B** — a minimal, schema-validated Parley-vous writer adapter in `crates/gh-wait-adapters` (`crates/gh-wait-adapters/src/parley.rs`) behind the `ParleySinkPort` trait in `crates/gh-wait-domain` (`crates/gh-wait-domain/src/ports.rs`). Validate every emitted record in tests using `jsonschema` (Draft 2020-12) against the Wesley-generated `gh-wait.snapshot@1.1.0` schema and pinned Parley-vous `1.0.0` envelope schemas, plus cross-runtime replay in [replay.ts](../../experiments/replay.ts). Revisit and migrate to **Option A** (an upstream `parley-vous` crate) once a `crates.io`-published release provides the required writer surface.

- **Status:** Proposed (pending human editorial and maintainer review)
- **Issue:** `flyingrobots/gh-wait#35` (T01)
- **Unblocks:** `#45` (T11 — hexagonal port traits and pure wait orchestrators), `#46` (T12 — Parley-vous writer, receipt retention, and `--human` formatter adapter), `#55` (T21 — pure `crates.io` publication)

## Context

The TypeScript CLI ([main.ts](../../packages/gh-wait/src/main.ts)) imports `defineTool` and `main` from `parley-vous/write`, pinned in [package.json](../../package.json) to `github:flyingrobots/parley-vous#e540b3217ae5bfba3bd0b7ad5826879e1b471ee4`, alongside `@flyingrobots/secret-shapes` `0.1.0`. The Rust port must produce byte-compatible Parley-vous NDJSON streams, per-run receipts with 100-run retention, daily `YYYY-MM-DD.jsonl` history files, `--human` / `--humanize` output, `--dry-run`, `--schema`, and exit codes `3` (startup failure) and `4` (sink/protocol failure), while publishing pure Rust crates to `crates.io` with zero git dependencies (`#55`).

Inspection of the upstream `flyingrobots/parley-vous` Rust workspace shows why an upstream crate dependency cannot satisfy that requirement today:

- Both `crates/parley-vous/Cargo.toml` and `crates/parley-vous-core/Cargo.toml` declare `version = "0.0.0"` and `publish = false`.
- Neither crate is published on `crates.io`.
- The upstream workspace `Cargo.toml` pins `edition = "2024"` and `rust-version = "1.100"`.
- `crates.io` rejects packages with git dependencies or unpublished path dependencies, so depending on `flyingrobots/parley-vous` via git would block `#55` (T21).

## Considered options

Table 1 compares the two viable implementation paths for Parley-vous wire emission in Rust.

| Option                | Summary                                                                                                               | Pros                                                                                                                                                      | Cons                                                                                                                                                                                                 |
| --------------------- | --------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Option A**          | Depend on an upstream Rust `parley-vous` crate (`crates.io` or git-pinned)                                            | Zero protocol duplication once published and stable                                                                                                       | Blocked today (`version = "0.0.0"`, `publish = false`, not on `crates.io`); git dependency blocks `crates.io` publication (`#55`); couples MSRV to upstream `rust-version = "1.100"`                 |
| **Option B (Chosen)** | Implement a minimal, schema-validated Parley-vous writer adapter in `crates/gh-wait-adapters` behind `ParleySinkPort` | Unblocks `#45`, `#46`, and `crates.io` publication immediately with zero non-`crates.io` dependencies; full control over wire parity and native redaction | Maintains ~300–500 LOC of Parley-vous framing, receipt/history retention, and redaction in Rust; wire-format drift risk mitigated by `jsonschema` tests and [replay.ts](../../experiments/replay.ts) |

_Table 1. Comparison of Option A (upstream crate) and Option B (adapter-owned writer). Option B unblocks `crates.io` publication immediately while isolating replacement behind `ParleySinkPort`._

Option B is chosen because `crates.io` prohibits unpublished git dependencies and `ParleySinkPort` makes later migration to Option A a localized swap.

## Pinned versions and schemas

The Rust writer targets exact wire-format parity with the pinned toolchain and schema artifacts in Tables 2 and 3.

### Toolchain and protocol reference pins

Table 2 pins the exact upstream references used to verify wire parity.

| Artifact                                | Pin                                                                                                          | Source                                                                                                   |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------- |
| Parley-vous TS writer reference         | `flyingrobots/parley-vous@e540b3217ae5bfba3bd0b7ad5826879e1b471ee4`                                          | [package.json](../../package.json)                                                                       |
| Parley-vous schema source commit        | `2356690eefadc73d3f612d2a864c4bb750173024`                                                                   | `packages/parley-vous/src/schemas.ts` at reference commit                                                |
| `@flyingrobots/secret-shapes`           | `0.1.0`                                                                                                      | [package.json](../../package.json), `shared/secret-shapes/src/patterns.json`                             |
| Wesley compiler / Parley-vous plugin    | `wesley@0.3.0-alpha.4`, `wesleyParleyVous@0.1.0-alpha.3`, CLI rev `d64d694da7705982029a820ee00281ed28ab339c` | [package.json](../../package.json), [manifest.json](../../packages/gh-wait-schema/schemas/manifest.json) |
| Snapshot GraphQL SDL                    | `spec/gh-wait.graphql` (SHA-256 `be31c2a68c2c7db7327ce82055edbf2518bd3295c9d1ddb0dcc86ab694c7459d`)          | [manifest.json](../../packages/gh-wait-schema/schemas/manifest.json)                                     |
| Rust JSON Schema validator (tests only) | `jsonschema` (Draft 2020-12, `crates.io` release in `[dev-dependencies]` of `crates/gh-wait-adapters`)       | Test-time validation only; no runtime schema engine required                                             |

_Table 2. Pinned upstream protocol, secret-shape, and codegen references. Every test fixture in `crates/gh-wait-adapters` traces back to these digests._

Pinning these commits prevents silent drift while the upstream Rust crate matures.

### Emitted schema pins

All emitted records validate against JSON Schema Draft 2020-12 using the pinned SHA-256 digests in Table 3.

| `_schema.id`                 | `_schema.version` | `event`          | Stream routing                                      | Pinned SHA-256                                                                                                                                                          |
| ---------------------------- | ----------------- | ---------------- | --------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gh-wait.snapshot`           | `1.1.0`           | `result`         | stdout, receipt (+ history)                         | `289f4f60d7722b0b48afce9cd6606dab65f547e2d9cac7071f6cfe5d9d276653` ([gh-wait.snapshot.schema.json](../../packages/gh-wait-schema/schemas/gh-wait.snapshot.schema.json)) |
| `parley-vous.run.bootstrap`  | `1.0.0`           | `run`            | stdout only (`seq: 0`)                              | `ad610db305f096c1440a7a3ad2dcf74b5554311f0697f5cd1058d94768b007d0`                                                                                                      |
| `parley-vous.receipt.head`   | `1.0.0`           | `receipt.head`   | receipt (+ history) (`seq: 1`)                      | `54da2fba6e35628f1e764bc5c9d3b714f0d387502f269d30a8e0eb6a9fa21b0d`                                                                                                      |
| `parley-vous.error`          | `1.0.0`           | `error`          | stderr, receipt (+ history)                         | `7a1eec7b7b22aaafe6eb1e2ba36f4ab6630f989f677947b23a562482d9d40eaa`                                                                                                      |
| `parley-vous.warning`        | `1.0.0`           | `warning`        | stderr, receipt (+ history)                         | `1662165c58a761545de38f7e7bd6f690a9c16b9453263c166e51372e0ba6e3d9`                                                                                                      |
| `parley-vous.end`            | `1.0.0`           | `end`            | stdout, receipt (+ history)                         | `9bbab6fd15f620a1bac6ad63d7fcb9b220ac6f2acc326c6b06ad6cb57ae0831e`                                                                                                      |
| `parley-vous.startup.failed` | `1.0.0`           | `startup.failed` | stderr only (`seq: 0`, exit `3`)                    | `eed2ee9640f9f2c7a301d12d9abf80e96ae2b377a81e13c7fa334dcdd47dad49`                                                                                                      |
| `parley-vous.redaction`      | `1.0.0`           | `redaction`      | receipt (+ history)                                 | `912df7a773a73b71f17fba727140ae255ecc28d3af7e8958a6c70ca322d184f8`                                                                                                      |
| `parley-vous.receipt.step`   | `1.0.0`           | `receipt.step`   | receipt (+ history)                                 | `3dbb6b593e5102eab2df4113943e93e350eea77c8193694066d7d1578d3f5015`                                                                                                      |
| `parley-vous.command`        | `1.0.0`           | `command`        | stdout, receipt (+ history) (`--schema` / `--help`) | `8fcec4dc2a098f23fa2e8318669499472dd02668cbc3eb1ca11c97cfeb9b856d`                                                                                                      |
| `parley-vous.schema`         | `1.0.0`           | `schema`         | stdout, receipt (+ history) (`--schema` / `--help`) | `ed25461adb50a407ea7179d087f7821e55537f41e18460aeef74fb5834befc7f`                                                                                                      |

_Table 3. Pinned Draft 2020-12 JSON Schemas validated in `gh-wait-adapters` integration tests. Every emitted line matches its exact schema ID, version, and stream routing._

> [!NOTE]
> Legacy `gh-wait.snapshot` `1.0.0` ([wait.json](../../schemas/wait.json)) remains readable by [replay.ts](../../experiments/replay.ts) for historical fixtures. The Rust writer emits `gh-wait.snapshot` `1.1.0` exclusively.

## `ParleySinkPort` contract surface

In the TypeScript implementation, every wait orchestrator ([waiter.ts](../../packages/gh-wait/src/waiter.ts), [run_waiter.ts](../../packages/gh-wait/src/run_waiter.ts), [commit_waiter.ts](../../packages/gh-wait/src/commit_waiter.ts), and [tag_waiter.ts](../../packages/gh-wait/src/tag_waiter.ts)) depends only on `Sink = Pick<Run, "result" | "error" | "end">`. The Rust domain crate (`crates/gh-wait-domain`) MUST preserve that same narrow port so domain orchestrators remain pure and IO-free.

Illustrative Rust trait surface for `crates/gh-wait-domain/src/ports.rs` (T11 `#45`) and `crates/gh-wait-adapters/src/parley.rs` (T12 `#46`):

```rust
/// Structured error payload matching `parley-vous.error@1.0.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParleyDiagnostic {
    /// Two or more dot-separated lowercase segments (`^[a-z0-9_]+(\.[a-z0-9_]+)+$`).
    pub code: String,
    pub problem: String,
    pub remedy: Option<String>,
    pub remedy_target: Option<String>,
    pub retryable: Option<bool>,
}

/// Envelope-less domain payload emitted by pure wait orchestrators (`wait_pr`,
/// `wait_run`, `wait_commit`, `wait_tag`). The adapter stamps `event`, `t`,
/// `seq`, `run`, and `_schema` when assembling `gh_wait_schema::GhWaitSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPayload {
    pub pr: String,
    pub head: String,
    pub actual: Option<String>,
    pub outcome: gh_wait_schema::GhWaitSnapshotOutcome,
    pub trigger: gh_wait_schema::GhWaitSnapshotTrigger,
    pub count: i64,
    pub pending: i64,
    pub waiting_for: Option<Vec<gh_wait_schema::PendingItem>>,
    pub eta: Option<gh_wait_schema::EtaEstimate>,
}

/// Narrow sink port consumed by pure wait orchestrators (`wait_pr`, `wait_run`,
/// `wait_commit`, `wait_tag`). Zero IO or JSON framing enters `gh-wait-domain`.
pub trait ParleySinkPort {
    /// Emit one `gh-wait.snapshot@1.1.0` result record (`event: "result"`).
    /// The adapter stamps envelope fields (`event`, `t`, `seq`, `run`, `_schema`)
    /// onto a `gh_wait_schema::GhWaitSnapshot` before serializing.
    fn result(&mut self, payload: &SnapshotPayload);

    /// Emit one `parley-vous.error@1.0.0` diagnostic record (`event: "error"`).
    fn error(&mut self, diagnostic: &ParleyDiagnostic);

    /// Emit the terminal `parley-vous.end@1.0.0` record and close all sinks.
    /// Returns the effective process exit status (overridden to `4` if any
    /// required sink write or redaction check failed during the run).
    fn end(&mut self, exit_code: u8) -> u8;
}
```

_Listing 1. Illustrative `ParleySinkPort` contract surface in `crates/gh-wait-domain/src/ports.rs`. Keeping envelope fields and IO inside the adapter preserves a pure domain core._

All wait orchestrators emit domain payloads exclusively through this three-method port.

### Responsibilities owned by the adapter (outside `ParleySinkPort`)

`crates/gh-wait-adapters/src/parley.rs` and the binary entrypoint own the surrounding protocol lifecycle:

1. **Writer flags and discovery:** Recognize `--human`, `--humanize`, `--dry-run`, `--schema`, `--help`, and `-h` before the first `--` separator. Emit `parley-vous.command@1.0.0` and `parley-vous.schema@1.0.0` for `--schema` / `--help`.
2. **Run ID and envelope:** Generate a 26-character uppercase Crockford Base32 ULID (`[0-9A-HJKMNP-TV-Z]{26}`, compatible with `gh-wait-view`'s `/^[A-Z0-9]{26}$/` validation). Assign monotonic `seq` starting at `0`, POSIX millisecond `t` in `[0, 2^48 - 1]`, `run`, and `_schema: { id, version }` to every record.
3. **Bootstrap and head:** Emit `run` (`seq: 0`, stdout only, with `inv`, optional `session` from `PARLEY_VOUS_SESSION`, `paths.receipt`, and optional `paths.history`) followed by `receipt.head` (`seq: 1`, receipt and mirrored history, carrying `tool: "gh-wait"`, `v`, `inv`, `dry_run`, optional `session`, redacted `argv`, `resolved`, `inputs: []`, `effects` including `bookkeeping`, and optional `redacted` including `redacted.env`).
4. **Startup failure:** Emit a single `startup.failed` line (`seq: 0`) to stderr and exit with status `3` when arguments fail validation, no writable receipt location exists (`startup.receipt_unwritable`), `PARLEY_VOUS_SESSION` or another identity value carries a declared secret (`startup.secret_in_identity`), or a chosen receipt path/run ID carries a declared secret (`startup.secret_in_path`). Fall back to placeholder run ID `00000000000000000000000000` only when 17 consecutive ULID generation attempts fail the secret-free (`unfree`) check (not for path-only collisions).
5. **Sink failure latching:** Mirror `Run` in `parley-vous/write`: a failed stdout, stderr, or receipt write latches `sink_failed` and forces `end.status = 4` (never `3`, which is reserved for `startup.failed`).
6. **`--human` / `--humanize` rendering:** Suppress `run` and `status == 0` `end` lines, format `result` lines identically to [main.ts](../../packages/gh-wait/src/main.ts) (including local ETA formatting), and format `error`/`warning` diagnostics as single-line prose while keeping receipt and history files in full JSONL.

## Receipt storage, daily history, and retention

The Rust adapter MUST match the storage and retention rules of `location.ts`, `history.ts`, and `tool.ts` from `flyingrobots/parley-vous@e540b3217ae5bfba3bd0b7ad5826879e1b471ee4` and `retention: { count: 100 }` in [main.ts](../../packages/gh-wait/src/main.ts):

### Per-run receipt location

1. **Primary (repository-local):** `<cwd>/.parley-vous/receipts/<run>.jsonl`, only after verifying `.parley-vous/.gitignore` excludes `*` with no negation rule reaching `receipts`.
2. **Fallback (XDG state):** `$XDG_STATE_HOME/parley-vous/<key>/receipts/<run>.jsonl`, where `<key>` is the first 16 lowercase hex characters of `SHA-256(realpath(repo_root(cwd)))` and `XDG_STATE_HOME` defaults to `$HOME/.local/state` when unset or non-absolute. Emit a `warning` on stderr and receipt when falling back.
3. **Failure:** If neither location is writable or both paths contain a declared secret value, emit `startup.failed` on stderr and exit `3`.

### 100-run receipt retention

- Scope retention strictly to `.jsonl` files in the active receipt directory whose `receipt.head` records `tool == "gh-wait"` (never count or delete other tools' receipts).
- Count all matching `gh-wait` receipt bundles (both completed and in-flight) toward the 100-run retention window: compute `excess = files.length - 100` (matching `tool.ts`), and when `excess > 0` delete up to `excess` oldest eligible bundles (each `<run>.jsonl` and any matching `<run>/` sidecar directory) and record a `receipt.step` listing deleted files.
- Protect young in-flight receipts (incomplete receipts lacking an `end` record that were modified within the 24-hour grace period) by skipping them as non-eligible while still counting them in `files.length`; once an incomplete receipt has gone unmodified for more than 24 hours, treat it as stale and eligible for retention cleanup so repeated interrupted runs cannot accumulate unboundedly.
- Under `--dry-run`, perform zero deletions and emit a `receipt.step` stating what would have been deleted.

### Daily history stream (`PARLEY_VOUS_HISTORY`)

- **Resolution:**
  1. If `PARLEY_VOUS_HISTORY` is set: trimmed empty string or case-insensitive `0`, `off`, `false`, `no`, `none` disables the stream; otherwise the value MUST be an absolute directory path (created with mode `0o700` if absent).
  2. If `PARLEY_VOUS_HISTORY` is unset: use `$XDG_STATE_HOME/parley-vous/history` (default `$HOME/.local/state/parley-vous/history`) only if that directory already exists (opt-in; never auto-created).
- **Daily segment format:** Append receipt bytes (`receipt.head` through `end`, excluding stdout-only `run`) to UTC-dated `YYYY-MM-DD.jsonl` (mode `0o600`, opened `O_APPEND`). Write each record as a single whole-line `write()` terminated by `\n` so concurrent writers do not interleave and `gh-wait-view` reads the tail record.
- **History retention:** Honor `PARLEY_VOUS_HISTORY_DAYS` (default `14`, valid integer range `1..=36500`), deleting whole expired `YYYY-MM-DD.jsonl` segments older than the window (never deleting the currently open segment; skipped on `--dry-run`).
- **Failure isolation:** Because the shared history stream is informative, a non-absolute, unwritable, or secret-bearing `PARLEY_VOUS_HISTORY` path (checked via `carriesSecret("history", secrets)` including JSON-escaped forms) or a segment append failure emits a single `warning` (`history.unavailable` or `history.write_failed`), disables further history writes for the run, and does **not** alter `end.status`. When `PARLEY_VOUS_HISTORY` is unset and the default XDG history directory does not exist, history stays silently disabled with no warning.

## Secret-redaction strategy (`@flyingrobots/secret-shapes` equivalent)

The Rust adapter implements two-layer native redaction in `crates/gh-wait-adapters` with zero external git dependencies:

### Layer 1: Declared-secret value scrubbing (Parley-vous §5.3 parity)

- Every `gh-wait` subcommand (`checks`, `review`, `run`, `commit`, `tag`) declares `secrets: ["GH_TOKEN", "GITHUB_TOKEN"]`, matching [main.ts](../../packages/gh-wait/src/main.ts).
- At startup, collect non-empty values of `GH_TOKEN` and `GITHUB_TOKEN` from the process environment, along with their JSON-escaped spellings whenever a value contains characters JSON escapes (quotes, backslashes, or control characters).
- Refuse to choose any run ID or receipt path containing a declared secret value (startup failure exit `3`); refuse any history path containing a declared secret value (`history.unavailable` warning).
- Before any record is written to stdout, stderr, receipt, or history, scrub every occurrence of a declared secret value (ordered longest-first) inside payload strings, scalar values, and object keys of tool payloads (matching `redact.ts`), replacing matched spans with the literal `[redacted]`.
- Never emit a record that declared-secret redaction has rendered schema-invalid (for example, if `GH_TOKEN=waiting` causes a snapshot's `outcome` enum field to become `[redacted]`): refuse the write with a protocol error (exit `4`) rather than emitting an invalid record or restoring the secret value.
- Never scrub envelope keys (`event`, `t`, `seq`, `run`, `_schema`) or writer-owned `DIGEST_KEYS` (`sha256`, `inv`, `tool`, `v`, `name`, `id`, `version`, `code`, `op`, `error`) on writer-built records so redaction cannot corrupt digests or protocol metadata.
- Record `argv`, `resolved`, and declared `env` variable names in `receipt.head.redacted` (`redacted.env` lists every declared secret variable present in the environment, matching `tool.ts`), emit `parley-vous.redaction@1.0.0` (`in` seq, RFC 6901 `at` JSON Pointer) for subsequent payload redactions, and latch sticky `end.redacted = true` whenever any declared secret variable is defined in the environment (even if absent from emitted payloads) or any redaction occurs.

### Layer 2: Credential-shape defense-in-depth (`@flyingrobots/secret-shapes@0.1.0` parity)

Even when a credential originates from a `gh` subprocess error or stderr payload rather than `GH_TOKEN` / `GITHUB_TOKEN`, the Rust adapter checks strings against the 10 conservative credential shapes pinned in `@flyingrobots/secret-shapes@0.1.0` (`shared/secret-shapes/src/patterns.json`). Note that in-place rewriting of Layer 2 matches extends the current TypeScript `gh-wait` binary (and differs from `parley-vous`'s refusal-only `transforms/secrets.ts` helper); apply Layer 2 across payload strings, error diagnostics, `argv`, and `resolved`, exempting envelope keys and `DIGEST_KEYS` identically to Layer 1, and enforce the same post-redaction schema-validity refusal (exit `4`) so Layer 2 rewriting can never emit a schema-invalid record:

| Pattern name              | Reference regex (`@flyingrobots/secret-shapes@0.1.0`)                              | Rust matching note (ASCII boundaries & overlap-safe scanning)                                                        |
| ------------------------- | ---------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `aws.access_key_id`       | `\bAKIA[0-9A-Z]{16}\b`                                                             | ASCII word boundaries `(?-u:\b)AKIA[0-9A-Z]{16}(?-u:\b)`                                                             |
| `github.token`            | `\bgh[opsur]_[A-Za-z0-9]{36}\b`                                                    | ASCII word boundaries `(?-u:\b)gh[opsur]_[A-Za-z0-9]{36}(?-u:\b)`                                                    |
| `github.fine_grained_pat` | `\bgithub_pat_[A-Za-z0-9]{22}_[A-Za-z0-9]{59}\b`                                   | ASCII word boundaries `(?-u:\b)github_pat_[A-Za-z0-9]{22}_[A-Za-z0-9]{59}(?-u:\b)`                                   |
| `slack.token`             | `\bxox[abpr]-[0-9A-Za-z]{8,}(?:-[0-9A-Za-z]{8,}){0,3}\b`                           | ASCII word boundaries `(?-u:\b)xox[abpr]-[0-9A-Za-z]{8,}(?:-[0-9A-Za-z]{8,}){0,3}(?-u:\b)` (compute maximal JS span) |
| `google.api_key`          | `\bAIza[0-9A-Za-z_-]{35}(?![0-9A-Za-z_-])`                                         | Overlap-safe `AIza` prefix scan (`match_indices`) + ASCII leading `\b` + trailing byte `![0-9A-Za-z_-]`              |
| `pem.private_key`         | `-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----`                                       | Direct `regex` match (no `\b` or `\s`)                                                                               |
| `jwt`                     | `\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}(?![A-Za-z0-9_-])` | Overlap-safe `eyJ` prefix scan (`match_indices`) + ASCII leading `\b` + 3-part base64url scan + `![0-9A-Za-z_-]`     |
| `http.bearer_token`       | `\bBearer\s+[A-Za-z0-9._~+/=-]{20,}`                                               | ASCII `(?-u:\b)` + ECMAScript whitespace `(c.is_whitespace() && c != '\u{85}') \|\| c == '\u{feff}'` + maximal token |
| `npm.token`               | `\bnpm_[A-Za-z0-9]{36}\b`                                                          | ASCII word boundaries `(?-u:\b)npm_[A-Za-z0-9]{36}(?-u:\b)`                                                          |
| `stripe.live_key`         | `\b(?:sk\|rk)_live_[0-9A-Za-z]{10,}\b`                                             | ASCII word boundaries `(?-u:\b)(?:sk\|rk)_live_[0-9A-Za-z]{10,}(?-u:\b)` (compute maximal JS span)                   |

_Table 4. Pinned `@flyingrobots/secret-shapes@0.1.0` credential shapes and linear-time Rust scanning rules. Overlap-safe prefix scanning matches JS regex spans without backtracking._

Do **not** implement `google.api_key` or `jwt` with non-overlapping `regex::find_iter` plus a post-match trailing-byte filter: on overlapping strings such as `"AIza" + "0".repeat(25) + "-" + "AIza" + "1".repeat(35)`, a rejected match from `0..39` skips past the valid key starting at byte `30`. Scanning every candidate prefix occurrence (matching `parley-vous-core`'s `shapes.rs` approach, with exact ECMAScript whitespace `(c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'` for `http.bearer_token` and maximal JS-regex spans for variable-length patterns `jwt`, `http.bearer_token`, `slack.token`, and `stripe.live_key`) avoids backtracking engines (`fancy-regex`), stays linear-time, and preserves exact parity with `@flyingrobots/secret-shapes@0.1.0`. Matched spans are replaced with `[redacted]`, emit a corresponding `parley-vous.redaction@1.0.0` receipt event, and set `end.redacted = true`.

## Validation and drift mitigation

To prevent wire-format drift between the TypeScript reference and the Rust adapter:

1. **Compile-time payload safety:** Assemble `GhWaitSnapshot` values from Wesley-generated Rust types (`gh-wait-schema`, `#40` T06) inside `crates/gh-wait-adapters/src/parley.rs`.
2. **Schema-validated Rust integration tests (self-contained fixtures):** In `T12` (`#46`), commit copies of the 10 pinned Parley-vous `1.0.0` JSON Schemas into a crate-owned test fixture directory (`crates/gh-wait-adapters/tests/fixtures/parley-vous-schemas/`) with a SHA-256 self-check against the table above. Do **not** read from gitignored `node_modules/` (absent in the CI `rust-verify` job) and do **not** place them in `packages/gh-wait-schema/schemas/` (which would fail `bun run generate:check` as `schema.unrecorded`). Validate every emitted NDJSON line (`run`, `receipt.head`, `result`, `error`, `warning`, `end`, `startup.failed`, `redaction`, `receipt.step`, `command`, `schema`) using `jsonschema` (Draft 2020-12) against `gh_wait_schema::SNAPSHOT_SCHEMA_JSON` and the pinned fixture schemas, including custom format checks for `parley-vous-code`, `parley-vous-startup-code`, `parley-vous-semver`, `parley-vous-sha256`, `parley-vous-absolute-path`, and `json-pointer`.
3. **Cross-runtime replay parity:** For standalone Rust history fixtures produced in `T12` (`#46`), validate records through a shared JSONL record validator (using `parley-vous/write`'s checker and `@flyingrobots/gh-wait-schema`, extracted or invoked alongside [replay.ts](../../experiments/replay.ts)), and for end-to-end recovery parity in `T16` (`#50`), run [replay.ts](../../experiments/replay.ts) over the complete experiment fixture layout (`injection.json`, `checks/history`, `review/history`, and `review/review.json`) produced by `experiments/recovery.test.ts` against the compiled Rust binary, alongside porting the CLI contract assertions from [cli.test.ts](../../tests/cli.test.ts).

## Consequences and migration path

### Consequences

- `#45` (T11) and `#46` (T12) can proceed immediately with a locked `ParleySinkPort` contract.
- `#55` (T21) can publish all Rust crates to `crates.io` with zero git dependencies.
- Maintainers own ~300–500 LOC of Parley-vous adapter code in `crates/gh-wait-adapters` until upstream publication.

### Reversibility and future migration to Option A

Reversing this decision is low-cost because all wait orchestrators in `crates/gh-wait-domain` interact exclusively with `ParleySinkPort`.

Migrate from Option B to Option A (superseding this ADR) once all three conditions hold:

1. `parley-vous` and `parley-vous-core` are published on `crates.io` at a non-`0.0.0` semver release with `publish = true`.
2. The published crate exposes a native Rust writer API covering `gh-wait`'s required surface (NDJSON emission, 100-run receipt retention, daily `PARLEY_VOUS_HISTORY` segments, `--human`, `--dry-run`, `--schema`, exit codes `3`/`4`, and secret redaction).
3. Its MSRV (`rust-version`) is compatible with `gh-wait`'s toolchain policy.

When those conditions hold, replace the implementation behind `ParleySinkPort` in `crates/gh-wait-adapters/src/parley.rs` with zero changes to `crates/gh-wait-domain`, verify parity against the `jsonschema` suite and [replay.ts](../../experiments/replay.ts), and supersede this document with a follow-up ADR.
