# @flyingrobots/gh-wait-schema

Shared Wesley-generated TypeScript types, CLI argument parser, and `gh-wait.snapshot@1.1.0` JSON Schema for `@flyingrobots/gh-wait` and `@flyingrobots/gh-wait-view`. Zero runtime dependencies.

## Prerequisites

- **Node.js `>=22`** (native ESM with JSON import attributes)

## Install

```sh
npm install @flyingrobots/gh-wait-schema
```

## Usage

```js
import {
  SNAPSHOT_SCHEMA_REF,
  snapshotSchema,
  parseCli,
} from "@flyingrobots/gh-wait-schema";

console.log(SNAPSHOT_SCHEMA_REF); // { id: "gh-wait.snapshot", version: "1.1.0" }
console.log(snapshotSchema.$id);
console.log(parseCli(["checks", "--help"]));
```

The raw JSON Schema is also exported at `@flyingrobots/gh-wait-schema/snapshot.schema.json`.

## Documentation

- [npm distribution contract](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/npm-distribution/README.md)
- [Repository README](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/README.md)
