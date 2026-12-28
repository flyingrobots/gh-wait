import snapshotSchemaJson from "@flyingrobots/gh-wait-schema/snapshot.schema.json" with { type: "json" };
import {
  resultSchemas as cliResults,
  type ResultSchemaEntry,
} from "./generated/cli/cli.schemas.ts";
import type { GhWaitSnapshot, SchemaRef } from "./generated/messages.ts";

export type {
  EtaEstimate,
  GhWaitSnapshot,
  Line,
  PendingItem,
  SchemaRef,
} from "./generated/messages.ts";

export { parseCli, renderUsage } from "./generated/cli/cli.parser.ts";
export {
  commandArgSchemas,
  invocationSchema,
} from "./generated/cli/cli.schemas.ts";
export type { ResultSchemaEntry } from "./generated/cli/cli.schemas.ts";
export type {
  ChecksArgs,
  CliAction,
  CliArgs,
  CliDiagnostic,
  CliError,
  CommitArgs,
  ParseResult,
  ReviewArgs,
  RunArgs,
  TagArgs,
  ViewArgs,
} from "./generated/cli/cli.types.ts";

export const SNAPSHOT_SCHEMA_REF = {
  id: "gh-wait.snapshot",
  version: "1.1.0",
} as const satisfies SchemaRef;

export const snapshotSchema: Record<string, unknown> =
  snapshotSchemaJson as Record<string, unknown>;

// The CLI generator describes GraphQL payloads. The public result registry
// validates emitted Parley-vous records, including their envelope and wire enums.
export const resultSchemas: readonly ResultSchemaEntry[] = cliResults.map(
  (entry) =>
    entry.id === SNAPSHOT_SCHEMA_REF.id &&
    entry.version === SNAPSHOT_SCHEMA_REF.version
      ? { ...entry, schema: snapshotSchema }
      : entry,
);

/** Shared shape of a Parley-vous JSONL history record observed by gh-wait-view. */
export type HistoryRecord = {
  event: string;
  run: string;
  t: number;
  seq: number;
  tool?: string | undefined;
  status?: number | undefined;
  outcome?: GhWaitSnapshot["outcome"] | string | undefined;
  pr?: GhWaitSnapshot["pr"] | undefined;
  head?: GhWaitSnapshot["head"] | undefined;
};
