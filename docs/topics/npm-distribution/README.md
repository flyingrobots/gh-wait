---
title: npm distribution contract, dependencies, and regeneration proof
summary: Recorded decisions for the three scoped npm packages, runtime dependency classification, and hermetic Wesley regeneration verification.
type: reference
created: 2026-12-21T21:35:00Z
visibility: public
---

# npm distribution contract

This page records the distribution contract (`#16`), runtime dependency classification (`#17`), and hermetic Wesley regeneration evidence (`#18`) for the lock-step `gh-wait` monorepo.

## Package identities and consumer contract (`#16`)

The workspace root (`package.json`) remains `"private": true` and is never published. Exactly three scoped packages under `@flyingrobots` are published in lock-step version order (`0.1.0`):

| Publish order | Package | Directory | Binary | Runtime |
| --- | --- | --- | --- | --- |
| 1 | `@flyingrobots/gh-wait-schema` | `packages/gh-wait-schema` | — | Node `>=22` (ESM + `with { type: "json" }`) |
| 2 | `@flyingrobots/gh-wait` | `packages/gh-wait` | `gh-wait` | Node `>=22` |
| 3 | `@flyingrobots/gh-wait-view` | `packages/gh-wait-view` | `gh-wait-view` | Node `>=22` |

- **Owner & access**: `@flyingrobots` org on npm, `publishConfig.access = "public"`, published with `--provenance`.
- **Consumer runtime**: Node `>=22` (native ESM and JSON import attributes). npm consumers do **not** require Bun, Docker, or Cargo.
- **Build runtime**: Bun `1.4.3` (pinned in `.github/workflows/ci.yml` and `Dockerfile.npm`) builds `dist/` bundles and runs workspace tests.
- **Platforms**: macOS and Linux.
- **CLI prerequisite**: GitHub CLI (`gh`) installed and authenticated with `gh event listen` support for live `gh-wait` runs (`gh-wait-view` runs offline against local history/DAG files).
- **Separate role of `install.sh`**: `install.sh` compiles standalone single-file executables via `bun build --compile` and installs the `gh-wait` agent skill. It is an independent checkout-based installer and is not packaged into or invoked by the npm tarballs.
- **JSR disposition**: Excluded. `gh-wait` and `gh-wait-view` target Node 22+ CLI users via npm/npx and depend on npm-distributed packages (`@flyingrobots/bijou*`, `zod`); JSR adds no Node CLI consumer value while duplicating manifest and release-gate surfaces.
- **Publication gate**: `.github/workflows/publish.yml` defaults `dry_run` to `true` on `workflow_dispatch`; live npm publication remains disabled until an explicit `vX.Y.Z` release tag is approved and pushed. See the [v0.1.0 release readiness report](release-readiness.md) (`#22`) for candidate digests, dry-run evidence, and partial-release recovery.

## Runtime dependency classification (`#17`)

Every external `import` in the built `dist/main.js` bundles matches its package's `dependencies` 1-to-1 (enforced by `tests/monorepo.test.ts`):

| Package | Runtime `dependencies` | Bundled into `dist/main.js` | Excluded (dev/test only) |
| --- | --- | --- | --- |
| `@flyingrobots/gh-wait-schema` | *(none)* | — | TypeScript compiler (`tsc`) |
| `@flyingrobots/gh-wait` | `@flyingrobots/gh-wait-schema` (types, CLI parser, snapshot schema), `zod` (GraphQL response validation in `github.ts`) | `parley-vous/write` (protocol writer, Git-pinned in root `devDependencies`), `@flyingrobots/secret-shapes` (used internally by `parley-vous/write` for secret redaction) | `ajv`, `ajv-formats` (used only in workspace tests such as `tests/eta.test.ts` and `tests/cli.test.ts` schema validation, never imported at runtime) |
| `@flyingrobots/gh-wait-view` | `@flyingrobots/gh-wait-schema`, `@flyingrobots/bijou`, `@flyingrobots/bijou-node`, `@flyingrobots/bijou-tui`, `zod` | — | `parley-vous`, `ajv`, `ajv-formats` |

Zero publishable packages declare `github:` runtime dependencies.

## Hermetic Wesley regeneration proof (`#18`)

Both GraphQL SDLs (`spec/gh-wait.graphql` and `spec/gh-wait-cli.graphql`) regenerate deterministically inside `spec/generate/Dockerfile` using pinned `wesley@0.3.0-alpha.4`, `wesley-parley-vous@0.1.0-alpha.3`, and `wesley-cli@d64d694d`, emitting Draft 2020-12 JSON Schemas, TypeScript bindings and CLI parser (`packages/gh-wait-schema/`), and Rust message types and standalone CLI parser (`crates/gh-wait-schema/src/generated/`):

- **CI proof**: The `Verify generated schemas` job in `.github/workflows/ci.yml` executes `bun run generate:check` on every pull request and push to `main` (green on PR #15 head `7a08a37`).
- **Tamper & stale-output proof**: `tests/generate.test.ts` mutates one byte in each generated artifact (JSON Schema, TypeScript, CLI parser, and Rust `.rs` / provenance outputs) and injects unrecorded files in an isolated copy, verifying named failures without mutating the source tree.
- **Repeatability**: Two consecutive `bun run generate` invocations produce byte-identical inventories and SHA-256 digests in `packages/gh-wait-schema/schemas/manifest.json`, `packages/gh-wait-schema/src/generated/cli/cli.provenance.json`, and `crates/gh-wait-schema/src/generated/cli/cli.provenance.json`.
