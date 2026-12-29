---
title: Release and distribution contract
summary: Distribution channels, lock-step Cargo workspace versioning, crates.io OIDC Trusted Publishing, GitHub Release binaries, hermetic Wesley regeneration, and partial-release recovery.
type: reference
created: 2026-12-28T21:15:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Release and distribution contract

`gh-wait` and `gh-wait-view` are distributed exclusively as native Rust crates on `crates.io`, prebuilt platform archives on GitHub Releases, and standalone source installs via `install.sh`. No crates or release archives are published automatically on `main`; live publication runs only on an explicit `refs/tags/v*` release tag gated by the `release` GitHub Environment, while manual `workflow_dispatch` runs default to credentialless dry-runs (`dry_run: true`).

## Release identity and lock-step contract

Table 1 records the lock-step version invariants enforced before any release artifact is built or uploaded.

| Invariant | Enforcement mechanism |
| --- | --- |
| Lock-step workspace version (`0.2.0`) | Verified across `Cargo.toml` (`[workspace.package]` and `[workspace.dependencies]`), `Cargo.lock`, `spec/gh-wait-cli.graphql` (`@cliTool.version`), and the private dev `package.json` by `bun run versions:check`. |
| Tag verification gate | `.github/workflows/publish.yml` runs `bun run versions:check` and `bun run scripts/versions.ts --check-tag "${RELEASE_TAG}"` inside `verify-version` before any build or publish job starts, failing fast with zero side effects on any mismatch. |
| Hermetic Wesley schema parity | `.github/workflows/ci.yml` (`Verify generated schemas`) executes `bun run generate:check` inside Docker (`--network=none`) to prove `crates/gh-wait-schema/schemas/gh-wait.snapshot.schema.json`, `crates/gh-wait-schema/src/generated/**`, and `crates/gh-wait-schema/schemas/manifest.json` match the GraphQL SDLs byte-for-byte. |

_Table 1. Lock-step release identity and schema-parity gates enforced prior to publication. Drift in any workspace manifest or generated file stops CI before touching any release channel._

All release channels consume the exact same validated version tag.

## Ordered release cohorts and crates.io OIDC

Publish crates in strict dependency order so each downstream crate resolves its freshly published upstream workspace dependency, as detailed in Table 2.

| Stage | Target channel | Ordered artifacts or targets | Publication condition |
| --- | --- | --- | --- |
| 1 | GitHub Release binaries (`build-binaries`) | `x86_64-unknown-linux-gnu` (`ubuntu-latest`), `aarch64-apple-darwin` (`macos-15`), `x86_64-apple-darwin` (`macos-15`) built with `cargo build --release --locked`, `--remap-path-prefix`, symbol stripping, `*.tar.gz` archives, raw `gh` CLI extension binaries (`gh-wait-linux-amd64`, `gh-wait-darwin-arm64`, `gh-wait-darwin-amd64`), and `SHA256SUMS.txt` | Always built in dry-run and live tag runs. |
| 2 | `crates.io` (`verify-crates` / `publish-crates`) | `gh-wait-schema`, `gh-wait-domain`, `gh-wait-adapters`, `gh-wait`, `gh-wait-view` | Credentialless `verify-crates` runs when `dry_run == true`; live `publish-crates` requires `dry_run == false`, `refs/tags/v*`, `environment: release`, and authenticates via `rust-lang/crates-io-auth-action` OIDC Trusted Publishing (`id-token: write`), falling back to `secrets.CARGO_REGISTRY_TOKEN` only when set for initial crate creation. |
| 3 | GitHub Release (`verify-release` / `publish-release`) | Verified platform archives (`*.tar.gz`), `gh extension install flyingrobots/gh-wait` binaries (`gh-wait-{linux-amd64,darwin-arm64,darwin-amd64}`), and `SHA256SUMS.txt` | Credentialless `verify-release` checks checksums when `dry_run == true`; live `publish-release` requires `dry_run == false`, `refs/tags/v*`, `environment: release`, and runs after `publish-crates` succeeds. |

_Table 2. Release cohorts, authentication mode, and strict intra-channel publish order. Every live upload remains blocked while `dry_run` is `true`._

Run a `workflow_dispatch` dry run before pushing any release tag to confirm all binary targets, crate packaging, and archive checksums pass end to end.

### Initial crates.io Trusted Publishing bootstrap

`crates.io` requires each crate name to exist in the registry before a Trusted Publisher rule can be attached in crate settings. Complete this one-time sequence for a brand-new workspace:

1. Publish the initial cohort once with `cargo publish` (either locally or using a temporary `CARGO_REGISTRY_TOKEN` secret in the `release` GitHub Environment).
2. On `crates.io`, open **Settings -> Trusted Publishing** for each of the five crates (`gh-wait-schema`, `gh-wait-domain`, `gh-wait-adapters`, `gh-wait`, `gh-wait-view`) and add GitHub Actions with owner `flyingrobots`, repository `gh-wait`, workflow `publish.yml`, and environment `release`.
3. Remove the temporary `CARGO_REGISTRY_TOKEN` secret so every subsequent tag release mints a short-lived OIDC token automatically and revokes it at job exit.

Once configured, no long-lived `crates.io` credentials are stored in GitHub Actions.

## Partial-release recovery and rollback

`crates.io` treats published `(crate, version)` tuples as immutable; re-running a failed release at the same version collides with already-published crates. Recover by publishing a complete lock-step successor version rather than retrying the broken version.

1. Fix the root cause on `main` without attempting to overwrite already-published artifacts.
2. Bump every manifest in lock-step and regenerate Wesley CLI artifacts using the runnable commands in Listing 1.

```sh
NEXT_VERSION="${NEXT_VERSION:?set NEXT_VERSION to the successor semver, e.g. 0.2.1}"

bun run versions:set "$NEXT_VERSION"
bun run generate
bun run versions:check
```

_Listing 1. Runnable lock-step version bump, CLI schema regeneration, and verification for forward recovery. `versions:check` exits non-zero if any manifest drifts._

3. Verify CI is green, run `workflow_dispatch` with `dry_run: true`, then tag and push `v${NEXT_VERSION}` to publish the complete ordered successor cohort.

> [!WARNING]
> Yanking on `crates.io` mutates public registry metadata for the specified crate version and cannot delete already-downloaded archives. Requires crate owner permissions on `crates.io`. Run `cargo yank` only for crates that actually landed in the incomplete cohort, verify target crate names first, and confirm the successor version is live before yanking.

4. Yank only the crates that landed in the incomplete cohort using the illustrative command in Listing 2, and note the superseded version in the GitHub Release notes.

```sh
BAD_VERSION="0.2.0"
CRATE_NAME="${CRATE_NAME:?set CRATE_NAME to the published crate name, e.g. gh-wait-schema}"

cargo yank --version "$BAD_VERSION" "$CRATE_NAME"
```

_Listing 2. Illustrative yank command for a partial release. Substitute only the crates that succeeded in the incomplete run._

For a post-publish defect, apply the same forward-patch procedure: ship `v0.2.1` across all five crates and GitHub Releases, then yank the defective `0.2.0` crates.
