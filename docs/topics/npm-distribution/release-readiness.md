---
title: Multi-registry release readiness report (v0.1.0 candidate)
summary: Verified lock-step release identity, multi-registry dependency order, dry-run gates, provenance, and partial-release forward recovery across crates.io, npm, JSR, and GitHub Releases.
type: reference
created: 2026-12-21T21:49:00Z
visibility: public
---

# Multi-registry release readiness (`0.1.0` candidate)

**No packages, crates, or tags are published automatically on `main`.** Live publication remains gated on an explicit `vX.Y.Z` release tag (or an explicit `workflow_dispatch` with `dry_run: false`).

## Release identity & lock-step contract

- **Lock-step version**: `0.1.0` enforced across `package.json`, all three `packages/*/package.json`, all three `packages/*/jsr.json`, `Cargo.toml` (`[workspace.package]` and `[workspace.dependencies]`), and `Cargo.lock` by `bun run versions:check`.
- **Tag verification gate**: `.github/workflows/publish.yml` runs `bun run versions:check` and `bun run scripts/versions.ts --check-tag "${RELEASE_TAG}"` inside `verify-version` before any build or publish job starts. Any tag or manifest mismatch fails fast with zero side effects.
- **Workspace root (`gh-wait-monorepo`)**: `"private": true`, never packed or published.

### Ordered release cohorts

1. **GitHub Release binary matrix (`build-binaries`)**:
   - `x86_64-unknown-linux-gnu` (`ubuntu-latest`)
   - `aarch64-apple-darwin` (`macos-14`)
   - `x86_64-apple-darwin` (`macos-14`)
   - Built with `cargo build --release --locked`, `--remap-path-prefix`, and symbol stripping; packaged with `SHA256SUMS.txt`.
2. **`crates.io` (`publish-crates`, strict dependency order)**:
   1. `gh-wait-schema`
   2. `gh-wait-domain`
   3. `gh-wait-adapters`
   4. `gh-wait`
   5. `gh-wait-view`
3. **`npm` (`publish-npm`, strict dependency order with `--provenance --access public`)**:
   1. `@flyingrobots/gh-wait-schema`
   2. `@flyingrobots/gh-wait`
   3. `@flyingrobots/gh-wait-view`
4. **`JSR` (`publish-jsr`, strict dependency order via OIDC `id-token: write`)**:
   1. `@flyingrobots/gh-wait-schema`
   2. `@flyingrobots/gh-wait`
   3. `@flyingrobots/gh-wait-view`
5. **GitHub Release (`publish-release`)**:
   - Verifies `SHA256SUMS.txt` and attaches the platform archives only when `dry_run == false` on a `refs/tags/v*` event.

## Verification gates

- **Unified CI (`.github/workflows/ci.yml`)**:
  - `verify`: installs pinned Bun, Node 22, and pinned Rust (`rust-toolchain.toml`), runs `bun run versions:check`, `bun run check`, `bun run lint`, `bun run build`, `npx --yes jsr publish --dry-run` for all three scoped packages, `bash -n install.sh` + `shellcheck install.sh`, and `bun test`.
  - `generate`: runs hermetic Wesley codegen parity via `bun run generate:check`.
  - `rust-verify`: runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, `cargo test --workspace --all-features --locked`, and `cargo package --workspace --locked`.
- **Release readiness suite (`tests/release_readiness.test.ts`)**:
  - Asserts CI and publish workflow invariants (`dry_run` default `true`, `id-token: write`, lock-step tag verification, binary matrix, and exact dependency order across `crates.io`, `npm`, and `JSR`).
  - Verifies `npm publish --dry-run --ignore-scripts`, `npx --yes jsr publish --dry-run`, and `cargo package --workspace --locked`.
  - Models a partial npm publish failure, proves same-version retry collision (`EPUBLISHCONFLICT`), exercises forward recovery via `setLockstep` + `checkLockstep` + `checkTagMatch` across the full successor cohort, and records offline orphan advisories without contacting any registry.

## Partial-release recovery & rollback

`crates.io`, `npm`, and `JSR` treat published `(package, version)` tuples as immutable — re-running a failed release at the same version collides with the already-published artifact (`EPUBLISHCONFLICT` on npm, version-already-exists on `crates.io` and `JSR`).

1. **Partial publish** (for example, `@flyingrobots/gh-wait-schema@0.1.0` succeeded on npm, or `gh-wait-schema@0.1.0` succeeded on `crates.io`, and a downstream package failed):
   - Do **not** retry the same version or attempt to overwrite published artifacts.
   - Fix the root cause on `main`.
   - Bump every manifest across Cargo, npm, and JSR in lock-step:
     ```sh
     bun run versions:set 0.1.1
     bun run versions:check
     ```
   - Verify CI is green, run `workflow_dispatch` with `dry_run: true`, then tag and push `v0.1.1` to publish the complete ordered successor cohort.
   - Issue orphan advisories for only the packages that landed in the incomplete `0.1.0` cohort:
     - **npm**: `npm deprecate @flyingrobots/<pkg>@0.1.0 "Incomplete lock-step release; use 0.1.1"`
     - **crates.io**: `cargo yank --version 0.1.0 <crate>`
     - **JSR**: record the superseded version in the release notes / JSR advisory.
2. **Post-publish defect / rollback**:
   - Prefer a forward patch release (`bun run versions:set 0.1.1` + `v0.1.1`) and deprecate/yank the defective `0.1.0` artifacts with a clear advisory pointing to `0.1.1`.
