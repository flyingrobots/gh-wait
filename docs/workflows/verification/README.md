---
title: Verify a gh-wait change
summary: Run focused Rust, TypeScript, installer, schema, and release-readiness checks before committing a change.
type: how-to
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Verify a gh-wait change

Start from a local checkout with the pinned Rust toolchain (`rust-toolchain.toml`), Bun (`1.4.3`), and ShellCheck installed. The Rust workspace is the sole runtime and distribution source for the `gh-wait` and `gh-wait-view` binaries; Bun runs local installer, recovery, schema-generation, and release-readiness verification scripts.

## Choose a focused check

Use Table 1 to locate the owner of the behavior and run the narrowest applicable suite first.

| Change | Edit path | Focused check |
| --- | --- | --- |
| Generated schemas & CLI parser | `spec/gh-wait.graphql`, `spec/gh-wait-cli.graphql`, `crates/gh-wait-schema/` | `bun run generate:check -- --offline && cargo test -p gh-wait-schema --locked` |
| Pure wait rules, ETA & view model | `crates/gh-wait-domain/` | `cargo test -p gh-wait-domain --locked` (includes `dependency_boundary`) |
| GitHub CLI, OS clock/signal, Parley-vous writer | `crates/gh-wait-adapters/` | `cargo test -p gh-wait-adapters --locked` |
| `gh-wait` CLI binary & E2E fixtures | `crates/gh-wait-cli/` | `cargo test -p gh-wait --locked` |
| `gh-wait-view` TUI binary | `crates/gh-wait-view/` | `cargo test -p gh-wait-view --locked` |
| Installer & agent skill copy | `install.sh`, `tests/install*.test.ts` | `bash -n install.sh && shellcheck install.sh && bun test tests/install.test.ts tests/install_recovery.test.ts tests/install_skill.test.ts` |
| Lock-step versions & release workflows | `scripts/versions.ts`, `.github/workflows/` | `bun run versions:check && bun test tests/monorepo.test.ts tests/release_readiness.test.ts` |

_Table 1. Focused verification commands by subsystem. Keep `crates/gh-wait-domain` free of IO dependencies (`dependency_boundary`) and regenerate schema artifacts via `bun run generate` rather than hand-editing generated files._

Once the focused suite for your subsystem passes, run the full repository check below before committing.

## Run the full checks

Run the runnable commands in Listing 1 from the repository root to match `.github/workflows/ci.yml`:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo package --workspace --locked

bun run versions:check
bun run check
bun run lint
bash -n install.sh && shellcheck install.sh
bun run generate:check -- --offline
bun test
```

_Listing 1. Runnable full Rust, dev tooling, installer, packaging, and schema verification._

For hermetic Wesley codegen parity against Docker (run by the `Verify generated schemas` CI job), run the runnable command in Listing 2:

```sh
bun run generate:check
```

_Listing 2. Runnable hermetic Docker regeneration check._

The [CI workflow](../../../.github/workflows/ci.yml) executes these checks across three jobs (`Type check, format and tests`, `Verify generated schemas`, and `Rust format, lint and tests`) on every pull request and push to `main`. Verify every command exits `0` before committing.
