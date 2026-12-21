---
title: npm release readiness report (v0.1.0 candidate)
summary: Verified release identity, tarball digests, dry-run publication, provenance, and partial-release recovery for the 0.1.0 release candidate.
type: reference
created: 2026-12-21T21:49:00Z
visibility: public
---

# npm release readiness report (`0.1.0` candidate)

Evaluated on `main` revision `2b0e8e8` (`2026-12-21`). **No packages were published as part of this report.** Live publication remains gated on an explicit `v0.1.0` release tag.

## Release identity & workspace boundary

- **Lock-step version**: `0.1.0` (`bun run versions:check` passed).
- **Workspace root (`gh-wait-monorepo`)**: `"private": true`, never packed or published by `.github/workflows/publish.yml`.
- **Publishable packages** (published in exact dependency order with `--provenance --access public`):
  1. `@flyingrobots/gh-wait-schema@0.1.0`
  2. `@flyingrobots/gh-wait@0.1.0`
  3. `@flyingrobots/gh-wait-view@0.1.0`
- **JSR disposition**: Excluded (see [npm consumer contract](README.md#package-identities-and-consumer-contract-16)).

## Candidate tarball digests (`2b0e8e8`)

| Package | Files | Size | Unpacked | SHA-1 (`shasum`) | Integrity (`sha512`) |
| --- | ---: | ---: | ---: | --- | --- |
| `@flyingrobots/gh-wait-schema@0.1.0` | 15 | 13.5 kB | 65.8 kB | `4e7d27431b083f59f0cb78cf167a75940d1e3592` | `sha512-d3624zntTodJ+CnQ9PZa4WFd96DSZcEsH1s3tbxbLKd7cpa1qd6hUfZTbgWMgOEdpn5xgpvaxspQZsKhY9FCAw==` |
| `@flyingrobots/gh-wait@0.1.0` | 4 | 52.3 kB | 223.1 kB | `eb60ebc9697a4d08401d98408435d9c8d4143751` | `sha512-zezE1kiJ99VXafyghDgbp9UZOFyBf2PYydkVzcdqNJvQK6ki4/yTxkYUKJ1GkZwIBx8namyCXLKmoAmaz1cI5w==` |
| `@flyingrobots/gh-wait-view@0.1.0` | 4 | 9.4 kB | 26.2 kB | `884ce99701a0efb39b7262673d1d4c240fe39b5e` | `sha512-vGkUUzuZLt8o/b1Y6s804XsSDpUkNAk6ZZmi6f7cLVGvU2bgSEUoAelWvUO2tFtBNuAgSmaLjGYMaGrg2Q/pEQ==` |

## Verification evidence at `2b0e8e8`

- **CI (`PR #25`, `338a9f5` -> merged `2b0e8e8`)**: `Type check, format and tests` and `Verify generated schemas` both green.
- **Exact tarball inventories (`#20`)**: `tests/npm_pack_inventory.test.ts` passed (4/4).
- **Isolated Node 22+ consumer (`#21`)**: `tests/npm_consumer_isolation.test.ts` passed (`npm install --omit=dev`, both CLIs, controlled wait, history write, schema-removal negative check).
- **Dry-run publish**: `npm publish --dry-run --ignore-scripts` exited 0 with `public access (dry-run)` for all three packages.
- **Provenance & publish workflow**: `.github/workflows/publish.yml` grants `id-token: write`, verifies the `vX.Y.Z` tag matches root `package.json`, defaults `workflow_dispatch` `dry_run` to `true`, builds inside `Dockerfile.npm`, and publishes in dependency order (`gh-wait-schema` → `gh-wait` → `gh-wait-view`) with `--provenance --access public`.

## Partial-release recovery & rollback

npm does not allow overwriting an already-published `(package, version)` pair.

1. **Partial publish** (for example, `@flyingrobots/gh-wait-schema@0.1.0` succeeded but `@flyingrobots/gh-wait@0.1.0` failed):
   - Do **not** unpublish unless within npm's 72-hour window and zero dependents exist.
   - Fix the cause on `main`, bump all packages in lock-step via `bun run versions:set 0.1.1`, verify CI green, and tag `v0.1.1` to publish the complete set.
   - Deprecate any orphaned `0.1.0` package with `npm deprecate @flyingrobots/<pkg>@0.1.0 "Incomplete lock-step release; use 0.1.1"`.
2. **Post-publish defect / rollback**:
   - Prefer a forward patch release (`bun run versions:set 0.1.1` + `v0.1.1`) and deprecate `0.1.0` with a clear advisory message.
