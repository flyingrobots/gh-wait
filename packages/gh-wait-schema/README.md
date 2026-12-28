---
title: "@flyingrobots/gh-wait-schema package"
summary: Reference for the Wesley-generated TypeScript types, CLI argument parser, and Draft 2020-12 JSON Schema exported by @flyingrobots/gh-wait-schema.
type: reference
created: 2026-12-21T21:35:00Z
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `@flyingrobots/gh-wait-schema`

`@flyingrobots/gh-wait-schema` provides the shared Wesley-generated TypeScript types, CLI argument parser, and `gh-wait.snapshot@1.1.0` Draft 2020-12 JSON Schema for `@flyingrobots/gh-wait` and `@flyingrobots/gh-wait-view` with zero runtime dependencies.

## Prerequisites

Table 1 lists the runtime requirement for consuming this package directly.

| Component | Requirement | Notes                                                             |
| --------- | ----------- | ----------------------------------------------------------------- |
| Node.js   | `>= 22`     | Native ESM with JSON import attributes (`with { type: "json" }`). |

_Table 1. Runtime prerequisite for `@flyingrobots/gh-wait-schema`. No bundler or third-party runtime dependencies are required._

Deno and Bun also consume the package natively through JSR.

## Install

Install the package from npm using the runnable command in Listing 1.

```sh
npm install @flyingrobots/gh-wait-schema
```

_Listing 1. Runnable npm installation of `@flyingrobots/gh-wait-schema`. Use exact lock-step versions alongside `@flyingrobots/gh-wait` and `@flyingrobots/gh-wait-view`._

Install the package from JSR using the runnable command matching your package manager in Listing 2.

```sh
npx jsr add @flyingrobots/gh-wait-schema
bunx jsr add @flyingrobots/gh-wait-schema
deno add jsr:@flyingrobots/gh-wait-schema
```

_Listing 2. Runnable JSR installation commands for npm, Bun, and Deno. Choose the line matching your runtime._

Both registries ship identical schema files and generated TypeScript exports.

## Usage

Import the schema reference, Draft 2020-12 JSON Schema, and CLI parser as shown in the illustrative snippet in Listing 3.

```js
import {
  SNAPSHOT_SCHEMA_REF,
  snapshotSchema,
  parseCli,
} from "@flyingrobots/gh-wait-schema";

console.log(SNAPSHOT_SCHEMA_REF);
console.log(snapshotSchema.$id);
console.log(parseCli(["checks", "--help"]));
```

_Listing 3. Illustrative ESM usage of `@flyingrobots/gh-wait-schema`. `SNAPSHOT_SCHEMA_REF` evaluates to `{ id: "gh-wait.snapshot", version: "1.1.0" }`._

The raw JSON Schema is also exported at `@flyingrobots/gh-wait-schema/snapshot.schema.json`. The `gh-wait.snapshot` entry for version `1.1.0` in `resultSchemas` validates the same complete JSONL record as `snapshotSchema`; keep the envelope fields (including `_schema`) and lowercase wire values such as `passed` and `stop`. Earlier versions of the registry exposed an internal GraphQL payload description that rejected these records, while the CLI output and wire version remain unchanged.

See [the npm and JSR distribution contract](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/npm-distribution/README.md) and [the repository README](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/README.md) for regeneration and release details.
