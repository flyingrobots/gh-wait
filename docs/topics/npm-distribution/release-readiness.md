---
title: Multi-registry release readiness report (v0.2.0 candidate)
summary: Verified lock-step release identity, multi-registry dependency order, dry-run gates, provenance, and partial-release forward recovery across crates.io, npm, JSR, and GitHub Releases.
type: reference
created: 2026-12-21T21:49:00Z
updated: 2026-12-28T18:45:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Multi-registry release readiness (`0.2.0` candidate)

No packages, crates, or tags are published automatically on `main`. Live publication remains gated on an explicit `refs/tags/v*` release tag and the `release` GitHub Environment approval gate, while branch `workflow_dispatch` runs remain credentialless and dry-run-only.

## Release identity and lock-step contract

Table 1 records the lock-step version invariants enforced before any release artifact is built or uploaded.

| Invariant | Enforcement mechanism |
| --- | --- |
| Lock-step version (`0.2.0`) | Verified across `package.json`, all three `packages/*/package.json`, all three `packages/*/jsr.json`, `Cargo.toml` (`[workspace.package]` and `[workspace.dependencies]`), and `Cargo.lock` by `bun run versions:check`. |
| Tag verification gate | `.github/workflows/publish.yml` runs `bun run versions:check` and `bun run scripts/versions.ts --check-tag "${RELEASE_TAG}"` inside `verify-version` before any build or publish job starts, failing fast with zero side effects on any mismatch. |
| Private workspace root | `gh-wait-monorepo` declares `"private": true` and is never packed or published. |

_Table 1. Lock-step release identity gates enforced prior to multi-registry publication. Drift in any manifest stops the workflow before touching any registry._

All four release channels consume the exact same validated version tag.

### Ordered release cohorts

Publish artifacts in the strict dependency order shown in Table 2 so every downstream crate or package resolves its freshly published upstream dependency.

| Stage | Target channel | Ordered artifacts or targets | Publication condition |
| --- | --- | --- | --- |
| 1 | GitHub Release binaries (`build-binaries`) | `x86_64-unknown-linux-gnu` (`ubuntu-latest`), `aarch64-apple-darwin` (`macos-15`), `x86_64-apple-darwin` (`macos-15`) built with `cargo build --release --locked`, `--remap-path-prefix`, symbol stripping, and `SHA256SUMS.txt` | Always built in dry-run and live tag runs. |
| 2 | `crates.io` (`verify-crates` / `publish-crates`) | `gh-wait-schema`, `gh-wait-domain`, `gh-wait-adapters`, `gh-wait`, `gh-wait-view` | Credentialless `verify-crates` runs when `dry_run == true`; live `publish-crates` requires `dry_run == false`, `refs/tags/v*`, and `environment: release`. |
| 3 | `npm` (`verify-npm` / `publish-npm`) | `@flyingrobots/gh-wait-schema`, `@flyingrobots/gh-wait`, `@flyingrobots/gh-wait-view` (Node 24 / `npm >= 11.5.1` OIDC trusted publishing, `id-token: write`, `--provenance --access public`, no static `NPM_TOKEN`) | Credentialless `verify-npm` builds and inspects tarballs when `dry_run == true`; live `publish-npm` requires `dry_run == false`, `refs/tags/v*`, `environment: release`, and a configured npm Trusted Publisher per package. |
| 4 | `JSR` (`verify-jsr` / `publish-jsr`) | `@flyingrobots/gh-wait-schema`, `@flyingrobots/gh-wait`, `@flyingrobots/gh-wait-view` (OIDC `id-token: write`) | Credentialless `verify-jsr` runs `--dry-run` when `dry_run == true`; live `publish-jsr` requires `dry_run == false`, `refs/tags/v*`, and `environment: release`. |
| 5 | GitHub Release (`verify-release` / `publish-release`) | Verified platform archives and `SHA256SUMS.txt` | Credentialless `verify-release` checks checksums when `dry_run == true`; live `publish-release` requires `dry_run == false`, `refs/tags/v*`, and `environment: release`. |

_Table 2. Multi-registry release cohorts and strict intra-channel publish order. Every live upload remains blocked while `dry_run` is `true`._

Run a `workflow_dispatch` dry run before pushing any release tag to confirm all four channels pass end to end.

## Verification gates

Table 3 maps each automated CI job and local readiness test to the release contract it proves.

| Gate | Location | Checks executed |
| --- | --- | --- |
| Unified TypeScript and installer CI | `.github/workflows/ci.yml` (`verify`) | Installs pinned Bun, Node.js 22, and pinned Rust (`rust-toolchain.toml`), then runs `bun run versions:check`, `bun run build`, `bun run check`, `bun run lint`, lockfile-pinned `node_modules/.bin/jsr publish --dry-run` for all three scoped packages, `bash -n install.sh`, `shellcheck install.sh`, and `bun test`. |
| Hermetic schema generation CI | `.github/workflows/ci.yml` (`generate`) | Executes `bun run generate:check` inside Docker (`--network=none`) to prove zero schema, TS, or Rust drift. |
| Unified Rust CI | `.github/workflows/ci.yml` (`rust-verify`) | Runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, `cargo test --workspace --all-features --locked`, and `cargo package --workspace --locked`. |
| Release readiness test suite | `tests/release_readiness.test.ts` | Verifies CI and publish workflow invariants (`dry_run` default `true`, `id-token: write`, lock-step tag gate, binary matrix, ordered cohorts, exact pinned `jsr` binary), runs real `npm publish --dry-run`, lockfile-pinned `jsr publish --dry-run`, and `cargo package --workspace --locked`, and models partial-release forward recovery offline. |

_Table 3. Automated CI and release-readiness gates. All four gates must pass on `main` before tagging a release._

Keep local checks green before pushing so CI confirms parity on the first pass.

## Partial-release recovery and rollback

`crates.io`, `npm`, and `JSR` treat published `(package, version)` tuples as immutable; re-running a failed release at the same version collides with the already-published artifact (`EPUBLISHCONFLICT` on npm, version-already-exists on `crates.io` and `JSR`). Recover by publishing a complete lock-step successor version rather than retrying the broken version.

1. Fix the root cause on `main` without attempting to overwrite already-published artifacts.
2. Bump every manifest across Cargo, npm, and JSR in lock-step using the runnable commands in Listing 1.

```sh
NEXT_VERSION="${NEXT_VERSION:?set NEXT_VERSION to the successor semver, e.g. 0.2.1}"

bun run versions:set "$NEXT_VERSION"
bun run versions:check
```

_Listing 1. Runnable lock-step version bump and verification for forward recovery. `versions:check` exits non-zero if any Cargo, npm, or JSR manifest drifts._

3. Verify CI is green, run `workflow_dispatch` with `dry_run: true`, then tag and push `v${NEXT_VERSION}` to publish the complete ordered successor cohort.

> [!WARNING]
> Deprecating on npm or yanking on `crates.io` mutates public registry metadata for the specified version and cannot unpublish already-downloaded packages. Requires publish permissions for `@flyingrobots` on npm and crate owner permissions on `crates.io`. Run these commands only for packages that actually landed in the incomplete cohort, verify target names first, and confirm the successor version is live before issuing advisories.

4. Issue orphan advisories for only the packages that landed in the incomplete `0.2.0` cohort using the illustrative commands in Listing 2, and record the superseded version in the GitHub Release notes and JSR advisory.

```sh
BAD_VERSION="0.2.0"
GOOD_VERSION="0.2.1"
NPM_PKG="${NPM_PKG:?set NPM_PKG to the published package name, e.g. @flyingrobots/gh-wait-schema}"
CRATE_NAME="${CRATE_NAME:?set CRATE_NAME to the published crate name, e.g. gh-wait-schema}"

npm deprecate "${NPM_PKG}@${BAD_VERSION}" "Incomplete lock-step release; use ${GOOD_VERSION}"
cargo yank --version "$BAD_VERSION" "$CRATE_NAME"
```

_Listing 2. Illustrative orphan-advisory commands for a partial release. Substitute only the packages and crates that succeeded in the incomplete run._

For a post-publish defect, apply the same forward-patch procedure: ship `v0.2.1` across all channels and deprecate or yank the defective `0.2.0` artifacts with a clear pointer to `0.2.1`.
