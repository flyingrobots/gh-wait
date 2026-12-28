// A separate process can read the two histories. It cannot dispatch a job.
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { z } from "zod";
import { SNAPSHOT_SCHEMA_REF } from "@flyingrobots/gh-wait-schema";
const root = resolve(z.string().min(1).parse(process.argv[2]));
const sha = "a".repeat(40);
const url = "https://github.com/example/recovery/pull/1";
const read = (...path: string[]): unknown =>
  JSON.parse(readFileSync(join(root, ...path), "utf8"));
const injection = z
  .object({ start: z.number(), completed: z.number(), resumed: z.number() })
  .parse(read("injection.json"));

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
  resolved: z.record(z.string(), z.unknown()),
  _schema: z.object({
    id: z.literal("parley-vous.receipt.head"),
    version: z.literal("1.0.0"),
  }),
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
  _schema: z.object({
    id: z.literal(SNAPSHOT_SCHEMA_REF.id),
    version: z.enum(["1.0.0", SNAPSHOT_SCHEMA_REF.version]),
  }),
});

const endRecordSchema = baseRecordSchema.extend({
  event: z.literal("end"),
  status: z.number().int().nonnegative(),
  _schema: z.object({
    id: z.literal("parley-vous.end"),
    version: z.literal("1.0.0"),
  }),
});

function validateEvidenceRecord(raw: unknown) {
  const base = baseRecordSchema.parse(raw);
  switch (base.event) {
    case "receipt.head":
      return receiptHeadSchema.parse(raw);
    case "result":
      return snapshotRecordSchema.parse(raw);
    case "end":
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
