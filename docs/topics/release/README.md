---
title: Release and distribution contract
summary: Distribution channels, lock-step Cargo workspace versioning, GitHub Release binaries, gh CLI extension assets, hermetic Wesley regeneration, and forward-release recovery.
type: reference
created: 2026-12-28T21:15:00-08:00
updated: 2026-12-28T22:50:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Release and distribution contract

`gh-wait` and `gh-wait-view` are distributed as prebuilt GitHub Release binaries (including `gh extension install flyingrobots/gh-wait` executable assets), standalone source installs via `install.sh`, and `cargo install --git`. No releases or tags are published automatically on `main`; live GitHub Releases run only on an explicit `refs/tags/v*` tag gated by the `release` GitHub Environment using only the built-in `GITHUB_TOKEN`, while manual `workflow_dispatch` runs default to read-only dry-runs (`dry_run: true`).

## Release identity and lock-step contract

Table 1 records the lock-step version invariants enforced before any release artifact is built or uploaded.

| Invariant | Enforcement mechanism |
| --- | --- |
| Lock-step workspace version (`0.2.1`) | Verified across `Cargo.toml` (`[workspace.package]` and `[workspace.dependencies]`), `Cargo.lock`, `spec/gh-wait-cli.graphql` (`@cliTool.version`), and the private dev `package.json` by `bun run versions:check`. |
| Tag verification gate | `.github/workflows/publish.yml` runs `bun run versions:check` and `bun run scripts/versions.ts --check-tag "${RELEASE_TAG}"` inside `verify-version` before any build or publish job starts, failing fast with zero side effects on any mismatch. |
| Hermetic Wesley schema parity | `.github/workflows/ci.yml` (`Verify generated schemas`) executes `bun run generate:check` inside Docker (`--network=none`) to prove `crates/gh-wait-schema/schemas/gh-wait.snapshot.schema.json`, `crates/gh-wait-schema/src/generated/**`, and `crates/gh-wait-schema/schemas/manifest.json` match the GraphQL SDLs byte-for-byte. |

_Table 1. Lock-step release identity and schema-parity gates enforced prior to publication. Drift in any workspace manifest or generated file stops CI before touching GitHub Releases._

Every release archive and extension binary embeds the exact validated version tag.

## Release stages and artifacts

`.github/workflows/publish.yml` builds and verifies all target binaries before creating a GitHub Release, as detailed in Table 2.

| Stage | Job | Artifacts or targets | Execution condition |
| --- | --- | --- | --- |
| 1 | `verify-version` | Validates `Cargo.toml`, `Cargo.lock`, `spec/gh-wait-cli.graphql`, `package.json`, and `refs/tags/v*` match | Runs on every `v*` tag push and `workflow_dispatch`. |
| 2 | `build-binaries` | `x86_64-unknown-linux-gnu` (`ubuntu-latest`), `aarch64-apple-darwin` (`macos-15`), `x86_64-apple-darwin` (`macos-15`) built with `cargo build --release --locked`, `--remap-path-prefix`, symbol stripping, `*.tar.gz` archives, raw `gh` CLI extension binaries (`gh-wait-linux-amd64`, `gh-wait-darwin-arm64`, `gh-wait-darwin-amd64`), and per-target SHA-256 digests | Always runs in both dry-run and live tag runs. |
| 3 | `verify-release` | Downloads all platform artifacts, concatenates `SHA256SUMS.txt`, and runs `sha256sum -c SHA256SUMS.txt` | Runs read-only when `dry_run == true`. |
| 4 | `publish-release` | Verifies `SHA256SUMS.txt` and runs `gh release create` with all three `*.tar.gz` archives, all three `gh-wait-<os>-<arch>` extension binaries, and `SHA256SUMS.txt` | Runs only when `dry_run == false`, `github.ref_type == 'tag'`, `startsWith(github.ref, 'refs/tags/v')`, and `environment: release` approves. |

_Table 2. GitHub Release workflow stages and published assets. Zero external registry tokens or third-party credentials are required._

Run a `workflow_dispatch` dry run (`dry_run: true`) before pushing any release tag to confirm every binary target and SHA-256 checksum passes end to end.

## Cutting a release and forward recovery

Recover from any post-tag defect by shipping a new lock-step patch tag rather than mutating an already-published tag or release archive.

1. Fix the root cause on `main` and confirm all CI checks pass.
2. Bump every manifest in lock-step and regenerate Wesley CLI artifacts using the runnable commands in Listing 1.

```sh
NEXT_VERSION="${NEXT_VERSION:?set NEXT_VERSION to the successor semver, e.g. 0.2.1}"

bun run versions:set "$NEXT_VERSION"
bun run generate
bun run versions:check
```

_Listing 1. Runnable lock-step version bump, CLI schema regeneration, and verification. `versions:check` exits non-zero if any manifest drifts._

3. Merge the version bump pull request to `main`, run `workflow_dispatch` with `dry_run: true`, and confirm `verify-release` succeeds.
4. Create and push the annotated tag `v${NEXT_VERSION}` on `main` using the illustrative commands in Listing 2, then approve the `release` GitHub Environment gate if required reviewers are configured.

```sh
NEXT_VERSION="${NEXT_VERSION:?set NEXT_VERSION to the release semver, e.g. 0.2.1}"

git tag -a "v${NEXT_VERSION}" -m "Release v${NEXT_VERSION}"
git push origin "v${NEXT_VERSION}"
```

_Listing 2. Illustrative annotated tag creation and push to trigger live GitHub Release publication. Never force-push or overwrite a published release tag._

Once `publish-release` finishes, verify both `gh extension upgrade gh-wait` and the published `SHA256SUMS.txt` on the GitHub Releases page.
