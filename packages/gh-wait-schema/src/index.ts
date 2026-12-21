import { readFileSync } from "node:fs";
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
  resultSchemas,
} from "./generated/cli/cli.schemas.ts";
export type {
  ChecksArgs,
  CliAction,
  CliArgs,
  CliDiagnostic,
  CliError,
  ParseResult,
  ReviewArgs,
  ViewArgs,
} from "./generated/cli/cli.types.ts";

export const SNAPSHOT_SCHEMA_REF = {
  id: "gh-wait.snapshot",
  version: "1.1.0",
} as const satisfies SchemaRef;

export const snapshotSchema: Record<string, unknown> = JSON.parse(
  readFileSync(
    new URL("../schemas/gh-wait.snapshot.schema.json", import.meta.url),
    "utf8",
  ),
) as Record<string, unknown>;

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
