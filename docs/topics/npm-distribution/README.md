---
title: npm and JSR distribution contract, dependencies, and regeneration proof
summary: Recorded decisions for the three scoped npm/JSR compatibility packages, native Rust binary delegation, runtime dependency classification, and hermetic Wesley regeneration verification.
type: reference
created: 2026-12-21T21:35:00Z
updated: 2026-12-28T06:46:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# npm and JSR distribution contract

This reference records the distribution contract (`#16`, `#53`, `#54`), runtime dependency classification (`#17`, `#54`), and hermetic Wesley regeneration evidence (`#18`, `#39`) for the lock-step `gh-wait` monorepo.

## Package identities and consumer contract (`#16`, `#53`, `#54`)

The workspace root (`package.json`) remains `"private": true` and is never published. Exactly three scoped TypeScript packages under `@flyingrobots` are published in lock-step version order (`0.1.0`) alongside the five Rust workspace crates, as listed in Table 1.

| Publish order | Package | Directory | Binary | Runtime |
| --- | --- | --- | --- | --- |
| 1 | `@flyingrobots/gh-wait-schema` | `packages/gh-wait-schema` | — | Node `>=22` (ESM + `with { type: "json" }`) and JSR |
| 2 | `@flyingrobots/gh-wait` | `packages/gh-wait` | `gh-wait` | Node `>=22` thin shim delegating to native Rust `gh-wait`, plus JSR |
| 3 | `@flyingrobots/gh-wait-view` | `packages/gh-wait-view` | `gh-wait-view` | Node `>=22` thin shim delegating to native Rust `gh-wait-view`, plus JSR |

_Table 1. Lock-step npm and JSR package cohort under `@flyingrobots`. Publishing in dependency order keeps internal version edges resolvable._

Table 2 summarizes the operational distribution policy enforced across these packages and the companion Rust crates.

| Policy area | Contract |
| --- | --- |
| Owner and access | `@flyingrobots` organization on npm and JSR, `publishConfig.access = "public"`, published with `--provenance`. |
| Consumer runtime | Node.js `>= 22` (native ESM and JSON import attributes); consumers do not require Bun or Docker. Both CLI packages resolve and spawn the native Rust binaries (`GH_WAIT_BIN` / `GH_WAIT_VIEW_BIN`, optional platform packages `@flyingrobots/gh-wait-<platform>-<arch>` / `@flyingrobots/gh-wait-view-<platform>-<arch>`, or a native executable on `PATH` installed via `cargo install`) while forwarding `SIGINT`, `SIGTERM`, and `SIGCONT`. |
| Build runtime | `tsc` compiles all three publishable packages via `bun run build` (`scripts/build.ts`). |
| Platforms | macOS and Linux. |
| Rust crate isolation | `cargo package --list` for all five Rust crates (`gh-wait-schema`, `gh-wait-domain`, `gh-wait-adapters`, `gh-wait`, `gh-wait-view`) excludes `packages/` and contains zero TypeScript or JavaScript files (enforced by `tests/npm_consumer_isolation.test.ts`). |
| CLI prerequisite | GitHub CLI (`gh`) installed and authenticated with `gh event listen` support for live `gh-wait` runs (`gh-wait-view` runs offline against local history and DAG files). |
| JSR disposition | Enabled for all three scoped packages (`packages/gh-wait-schema/jsr.json`, `packages/gh-wait/jsr.json`, `packages/gh-wait-view/jsr.json`); all three pass lockfile-pinned `node_modules/.bin/jsr publish --dry-run` with explicit JSR-clean TypeScript exports and zero third-party npm runtime dependencies beyond `@flyingrobots/gh-wait-schema`. |
| Publication gate | `.github/workflows/publish.yml` defaults `dry_run` to `true` on `workflow_dispatch`; live publication stays disabled until an explicit `vX.Y.Z` release tag is approved and pushed. |

_Table 2. Distribution and isolation invariants for npm, JSR, and `crates.io`. Automated tests fail CI if any package violates these boundaries._

See [the v0.1.0 release readiness report](release-readiness.md) (`#22`, `#56`) for candidate digests, dry-run evidence, and partial-release recovery.

## Runtime dependency classification (`#17`, `#54`)

Every external `import` or `export ... from` across each package's built `dist/*.js` files matches its `package.json` `dependencies` 1-to-1, as enforced by `tests/monorepo.test.ts` and detailed in Table 3.

| Package | Runtime `dependencies` | External npm/git dependencies | Excluded (dev/test only) |
| --- | --- | --- | --- |
| `@flyingrobots/gh-wait-schema` | *(none)* | *(none)* | TypeScript compiler (`tsc`) |
| `@flyingrobots/gh-wait` | `@flyingrobots/gh-wait-schema` (re-exported types, CLI parser, snapshot schema) | *(none)* — launcher uses only `node:*` built-ins | `parley-vous`, `@flyingrobots/secret-shapes`, `zod`, `ajv`, `ajv-formats` |
| `@flyingrobots/gh-wait-view` | `@flyingrobots/gh-wait-schema` (re-exported types, CLI parser, snapshot schema) | *(none)* — launcher uses only `node:*` built-ins | `@flyingrobots/bijou*`, `zod`, `parley-vous`, `ajv`, `ajv-formats` |

_Table 3. Runtime versus development dependency classification for all three publishable packages. Zero publishable packages declare `github:` runtime dependencies._

Keeping third-party parsers and UI libraries out of runtime dependencies ensures clean npm and JSR installation under Node.js `>= 22`.

## Hermetic Wesley regeneration proof (`#18`, `#39`)

Both GraphQL SDLs (`spec/gh-wait.graphql` and `spec/gh-wait-cli.graphql`) regenerate deterministically inside `spec/generate/Dockerfile` using pinned `wesley@0.3.0-alpha.4`, `wesley-parley-vous@0.1.0-alpha.3`, and `wesley-cli@d64d694d`, emitting Draft 2020-12 JSON Schemas, TypeScript bindings and CLI parser (`packages/gh-wait-schema/`), and Rust message types and standalone CLI parser (`crates/gh-wait-schema/src/generated/`). Table 4 records the three verification checks proving hermeticity and tamper detection.

| Verification property | Evidence |
| --- | --- |
| CI parity check | The `Verify generated schemas` job in `.github/workflows/ci.yml` executes `bun run generate:check` on every pull request and push to `main`. |
| Tamper and stale-output detection | `tests/generate.test.ts` mutates one byte in each generated artifact (JSON Schema, TypeScript, CLI parser, and Rust `.rs` / provenance outputs) and injects unrecorded files in an isolated copy, verifying named failures without mutating the source tree. |
| Byte-for-byte repeatability | Two consecutive `bun run generate` invocations produce identical inventories and SHA-256 digests in `packages/gh-wait-schema/schemas/manifest.json`, `packages/gh-wait-schema/src/generated/cli/cli.provenance.json`, and `crates/gh-wait-schema/src/generated/cli/cli.provenance.json`. |

_Table 4. Hermetic Wesley regeneration proofs across JSON Schema, TypeScript, and Rust targets. Any hand edit or stale artifact fails CI automatically._

Whenever either SDL changes, run `bun run generate` and commit all updated generated files and manifests together.
