// A separate process can read the two histories. It cannot dispatch a job.
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { z } from "zod";
const root = resolve(z.string().min(1).parse(process.argv[2]));
const sha = "a".repeat(40);
const url = "https://github.com/example/recovery/pull/1";
const read = (...path: string[]): unknown =>
  JSON.parse(readFileSync(join(root, ...path), "utf8"));
const injection = z
  .object({ start: z.number(), completed: z.number(), resumed: z.number() })
  .parse(read("injection.json"));

const repoRoot = resolve(import.meta.dir, "..");
const SNAPSHOT_SCHEMA_REF = { id: "gh-wait.snapshot", version: "1.1.0" } as const;
const snapshotSchema = JSON.parse(
  readFileSync(
    join(repoRoot, "crates/gh-wait-schema/schemas/gh-wait.snapshot.schema.json"),
    "utf8",
  ),
) as JsonSchemaNode;
const parleySchemaDir = join(
  repoRoot,
  "crates/gh-wait-adapters/tests/fixtures/parley-vous-schemas",
);
const receiptHeadJsonSchema = JSON.parse(
  readFileSync(
    join(parleySchemaDir, "parley-vous.receipt.head.schema.json"),
    "utf8",
  ),
) as JsonSchemaNode;
const endJsonSchema = JSON.parse(
  readFileSync(
    join(parleySchemaDir, "parley-vous.end.schema.json"),
    "utf8",
  ),
) as JsonSchemaNode;

interface JsonSchemaNode {
  type?: string;
  const?: unknown;
  enum?: readonly unknown[];
  required?: readonly string[];
  additionalProperties?: boolean;
  properties?: Record<string, JsonSchemaNode>;
  items?: JsonSchemaNode;
  minimum?: number;
  maximum?: number;
  minLength?: number;
  minItems?: number;
  minProperties?: number;
  not?: JsonSchemaNode;
  anyOf?: readonly JsonSchemaNode[];
  format?: string;
}

function assertFormat(format: string, value: string, path: string): void {
  switch (format) {
    case "parley-vous-absolute-path":
      if (!value.startsWith("/")) {
        throw Error(
          `Schema violation at ${path}: expected absolute path, got ${JSON.stringify(value)}`,
        );
      }
      return;
    case "parley-vous-sha256":
      if (!/^[0-9a-f]{64}$/.test(value)) {
        throw Error(`Schema violation at ${path}: expected 64-hex sha256`);
      }
      return;
    case "parley-vous-code":
      if (!/^[a-z0-9][a-z0-9._-]*$/.test(value)) {
        throw Error(`Schema violation at ${path}: invalid parley-vous code`);
      }
      return;
    case "json-pointer":
      if (value !== "" && !value.startsWith("/")) {
        throw Error(`Schema violation at ${path}: invalid json-pointer`);
      }
      return;
    default:
      return;
  }
}

function matchesJsonSchema(schema: JsonSchemaNode, value: unknown): boolean {
  try {
    assertMatchesJsonSchema(schema, value, "$");
    return true;
  } catch {
    return false;
  }
}

function assertMatchesJsonSchema(
  schema: JsonSchemaNode,
  value: unknown,
  path: string,
): void {
  if ("const" in schema && value !== schema.const) {
    throw Error(
      `Schema violation at ${path}: expected ${JSON.stringify(schema.const)}, got ${JSON.stringify(value)}`,
    );
  }
  if (schema.enum && !schema.enum.includes(value)) {
    throw Error(
      `Schema violation at ${path}: value ${JSON.stringify(value)} not in enum`,
    );
  }
  if (schema.not && matchesJsonSchema(schema.not, value)) {
    throw Error(`Schema violation at ${path}: value matched forbidden schema`);
  }
  if (
    schema.anyOf &&
    !schema.anyOf.some((branch) => matchesJsonSchema(branch, value))
  ) {
    throw Error(
      `Schema violation at ${path}: value did not satisfy anyOf constraint`,
    );
  }
  if (schema.type === "boolean") {
    if (typeof value !== "boolean") {
      throw Error(`Schema violation at ${path}: expected boolean`);
    }
    return;
  }
  if (schema.type === "object") {
    if (typeof value !== "object" || value === null || Array.isArray(value)) {
      throw Error(`Schema violation at ${path}: expected object`);
    }
    const obj = value as Record<string, unknown>;
    const entries = Object.entries(obj);
    if (
      schema.minProperties !== undefined &&
      entries.length < schema.minProperties
    ) {
      throw Error(
        `Schema violation at ${path}: expected at least ${schema.minProperties} properties`,
      );
    }
    for (const key of schema.required ?? []) {
      if (!(key in obj)) {
        throw Error(
          `Schema violation at ${path}: missing required property ${key}`,
        );
      }
    }
    const props = schema.properties ?? {};
    for (const [key, propVal] of entries) {
      const propSchema = props[key];
      if (propSchema) {
        assertMatchesJsonSchema(propSchema, propVal, `${path}.${key}`);
      } else if (schema.additionalProperties === false) {
        throw Error(
          `Schema violation at ${path}: unexpected property ${key}`,
        );
      }
    }
    return;
  }
  if (schema.type === "array") {
    if (!Array.isArray(value)) {
      throw Error(`Schema violation at ${path}: expected array`);
    }
    if (schema.minItems !== undefined && value.length < schema.minItems) {
      throw Error(
        `Schema violation at ${path}: expected at least ${schema.minItems} items`,
      );
    }
    if (schema.items) {
      for (let i = 0; i < value.length; i += 1) {
        assertMatchesJsonSchema(schema.items, value[i], `${path}[${i}]`);
      }
    }
    return;
  }
  if (schema.type === "integer") {
    if (typeof value !== "number" || !Number.isInteger(value)) {
      throw Error(`Schema violation at ${path}: expected integer`);
    }
    if (schema.minimum !== undefined && value < schema.minimum) {
      throw Error(
        `Schema violation at ${path}: expected integer >= ${schema.minimum}`,
      );
    }
    if (schema.maximum !== undefined && value > schema.maximum) {
      throw Error(
        `Schema violation at ${path}: expected integer <= ${schema.maximum}`,
      );
    }
    return;
  }
  if (schema.type === "string") {
    if (typeof value !== "string") {
      throw Error(`Schema violation at ${path}: expected string`);
    }
    if (schema.minLength !== undefined && value.length < schema.minLength) {
      throw Error(
        `Schema violation at ${path}: expected string length >= ${schema.minLength}`,
      );
    }
    if (schema.format) {
      assertFormat(schema.format, value, path);
    }
  }
}

const baseRecordSchema = z
  .object({
    event: z.string(),
    run: z.string().min(1),
    seq: z.number().int().nonnegative(),
    t: z.number().int().nonnegative(),
    _schema: z.object({ id: z.string(), version: z.string() }),
  })
  .passthrough();

const receiptHeadSchema = baseRecordSchema.extend({
  event: z.literal("receipt.head"),
  tool: z.string().min(1),
  v: z.string().min(1),
  argv: z.array(z.string()),
  resolved: z.record(z.string(), z.unknown()),
  inputs: z.array(z.record(z.string(), z.unknown())),
  _schema: z
    .object({
      id: z.literal("parley-vous.receipt.head"),
      version: z.literal("1.0.0"),
    })
    .strict(),
});

const snapshotRecordSchema = baseRecordSchema.extend({
  event: z.literal("result"),
  pr: z.string().url(),
  head: z.string().regex(/^[0-9a-f]{40}$/),
  actual: z.string().optional(),
  outcome: z.string().min(1),
  trigger: z.enum(["attach", "event", "stop"]),
  count: z.number().int().nonnegative(),
  pending: z.number().int().nonnegative(),
  _schema: z
    .object({
      id: z.literal(SNAPSHOT_SCHEMA_REF.id),
      version: z.literal(SNAPSHOT_SCHEMA_REF.version),
    })
    .strict(),
});

const endRecordSchema = baseRecordSchema.extend({
  event: z.literal("end"),
  status: z.number().int().nonnegative(),
  receipt: z.string().min(2),
  redacted: z.boolean(),
  _schema: z
    .object({
      id: z.literal("parley-vous.end"),
      version: z.literal("1.0.0"),
    })
    .strict(),
});

function validateEvidenceRecord(raw: unknown) {
  const base = baseRecordSchema.parse(raw);
  switch (base.event) {
    case "receipt.head":
      assertMatchesJsonSchema(receiptHeadJsonSchema, raw, "$");
      return receiptHeadSchema.parse(raw);
    case "result":
      assertMatchesJsonSchema(snapshotSchema as JsonSchemaNode, raw, "$");
      return snapshotRecordSchema.parse(raw);
    case "end":
      assertMatchesJsonSchema(endJsonSchema, raw, "$");
      return endRecordSchema.parse(raw);
    default:
      throw Error(`Invalid evidence event: ${base.event}`);
  }
}

function evidence(job: "review" | "checks") {
  const dir = join(root, job, "history");
  const records = readdirSync(dir)
    .sort()
    .flatMap((name) => readFileSync(join(dir, name), "utf8").trim().split("\n"))
    .map((line) => validateEvidenceRecord(JSON.parse(line)));
  const first = records[0],
    end = records.at(-1);
  if (
    !first ||
    first.event !== "receipt.head" ||
    first.tool !== "gh-wait" ||
    end?.event !== "end" ||
    end.status !== 0 ||
    records.some((r, i) => r.run !== first.run || r.seq !== i + 1)
  )
    throw Error("Incomplete or mixed history");
  z.object({
    command: z.literal(job),
    head: z.literal(sha),
    url: z.literal(url),
    ...(job === "review" ? { by: z.literal("reviewer") } : {}),
  }).parse(first.resolved);
  const events = records.filter((r) => r.event === "result");
  const final = events.at(-1);
  if (
    events[0]?.outcome !== "waiting" ||
    final?.outcome !== (job === "review" ? "reviewed" : "passed") ||
    final.actual !== sha ||
    final.head !== sha ||
    final.pr !== url
  )
    throw Error("Unexpected observation");
  return { run: first.run, start: first.t, finish: final.t };
}
const ci = evidence("checks"),
  review = evidence("review");
const { start, completed, resumed } = injection;
if (!(
  review.start <= start &&
  start <= ci.start &&
  ci.finish <= completed &&
  completed < resumed &&
  resumed <= review.finish
))
  throw Error("Concurrent progress not demonstrated");
const snapshot = z
  .object({
    headRefOid: z.literal(sha),
    reviews: z.object({
      nodes: z.array(
        z.object({
          author: z.object({ login: z.string() }),
          commit: z.object({ oid: z.string() }),
          state: z.string(),
        }),
      ),
    }),
  })
  .parse(read("review", "review.json"));
if (
  !snapshot.reviews.nodes.some(
    (r) =>
      r.author.login === "reviewer" &&
      r.commit.oid === sha &&
      r.state === "CHANGES_REQUESTED",
  )
)
  throw Error("Missing finding");
const graph = (edges: string, caption: string) =>
  ["```mermaid", "flowchart LR", edges, "```", "", caption].join("\n");
const report =
  [
    "# Recovery experiment",
    "**Await judgment.** The simulated reviewer requested changes. The checks passed during the suspension. No merge was attempted.",
    "## Plan DAG",
    graph(
      "A[Observe independently] --> B[Recover evidence] --> C[Decide next action]",
      "_Figure 1. The plan separates collection from the decision._",
    ),
    "## Task DAG",
    graph(
      [
        "R[Review watcher] --> J[Join evidence]",
        "C[CI watcher] --> J",
        "J --> D[Inspect decision]",
      ].join("\n"),
      "_Figure 2. Neither watcher depends on the other._",
    ),
    "## Execution DAG",
    graph(
      [
        "R[Review pending] --> P[Suspend watcher] --> W[Resume] --> F[Review found]",
        "P --> I[Start CI] --> S[CI passed] --> W",
        "F --> H[Replay both histories]",
        "S --> H",
        "H --> A[CHANGES_REQUESTED] --> B[Await judgment]",
      ].join("\n"),
      "_Figure 3. The harness suspended one local process. A fresh reader reconstructed both outcomes._",
    ),
    "## Evidence",
    "Review run `" +
      review.run +
      "` took " +
      (review.finish - review.start) +
      " ms. The injected pause lasted " +
      (resumed - start) +
      " ms. CI run `" +
      ci.run +
      "` finished " +
      (completed - start) +
      " ms into the pause.",
    "The fixture withheld the review notification. The review receipt records submission. The fixture snapshot establishes the decision. Replay performs no delivery actions.",
  ].join("\n\n") + "\n";
const path = join(root, "Recovery.md");
if (existsSync(path)) {
  if (readFileSync(path, "utf8") !== report) throw Error("Replay diverged");
} else writeFileSync(path, report, { flag: "wx" });
