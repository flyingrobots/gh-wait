import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { z } from "zod";
import type { Target, Snapshot } from "./wait.ts";
const common = {
  headRefOid: z.string().regex(/^[0-9a-f]{40}$/),
  state: z.enum(["OPEN", "MERGED", "CLOSED"]),
};
const check = z.discriminatedUnion("__typename", [
  z.object({
    __typename: z.literal("CheckRun"),
    name: z.string(),
    status: z.string(),
    conclusion: z.string().nullable(),
    checkSuite: z
      .object({
        app: z.object({ slug: z.string().nullable() }).nullish(),
        workflowRun: z
          .object({
            event: z.string().min(1),
            runNumber: z.number().int().positive(),
            workflow: z.object({ id: z.string().min(1) }).nullish(),
          })
          .nullish(),
      })
      .nullish(),
  }),
  z.object({
    __typename: z.literal("StatusContext"),
    context: z.string(),
    state: z.string(),
  }),
]);
type Check = z.infer<typeof check>;

// Only compare run numbers within one Actions workflow and event. Repeated
// names within a run could be distinct jobs, so retain the entire group.
function effectiveChecks(nodes: Check[]) {
  const keep: Check[] = [];
  const groups = new Map<string, Map<number, Check[]>>();
  for (const node of nodes) {
    if (
      node.__typename !== "CheckRun" ||
      node.checkSuite?.app?.slug !== "github-actions"
    ) {
      keep.push(node);
      continue;
    }
    const run = node.checkSuite.workflowRun;
    if (!run?.workflow) {
      keep.push(node);
      continue;
    }
    const key = JSON.stringify([run.workflow.id, run.event, node.name]);
    const runs = groups.get(key) ?? new Map<number, Check[]>();
    const jobs = runs.get(run.runNumber) ?? [];
    jobs.push(node);
    runs.set(run.runNumber, jobs);
    groups.set(key, runs);
  }
  for (const runs of groups.values()) {
    const latest = Math.max(...runs.keys());
    const ambiguous = [...runs.values()].some((jobs) => jobs.length > 1);
    for (const [number, jobs] of runs)
      if (ambiguous || number === latest) keep.push(...jobs);
  }
  return keep;
}
const roll = z.object({
  contexts: z.object({ totalCount: z.number().int(), nodes: z.array(check) }),
});
const checks = z.object({
  commits: z.object({
    nodes: z.tuple([
      z.object({
        commit: z.object({
          oid: z.string(),
          statusCheckRollup: roll.nullable(),
        }),
      }),
    ]),
  }),
});
const reviews = z.object({
  reviews: z.object({
    totalCount: z.number().int(),
    nodes: z.array(
      z.object({
        author: z.object({ login: z.string() }).nullable(),
        commit: z.object({ oid: z.string() }).nullable(),
        state: z.string(),
      }),
    ),
  }),
});
const pages = z
  .array(
    z.object({
      errors: z.never().optional(),
      data: z.object({
        repository: z.object({ pullRequest: z.object(common).passthrough() }),
      }),
    }),
  )
  .nonempty();
export function decode(t: Target, input: unknown): Snapshot {
  const rows = pages.parse(input).map((p) => p.data.repository.pullRequest);
  const first = rows[0];
  if (!first) throw Error("Missing PR");
  const result: Snapshot = {
    head: first.headRefOid,
    state: first.state,
    checks: [],
    reviews: [],
  };
  if (result.head !== t.head || result.state !== "OPEN") return result;
  const nodes: Check[] = [];
  let total: number | undefined;
  for (const row of rows) {
    if (row.headRefOid !== t.head) return { ...result, head: row.headRefOid };
    if (row.state !== "OPEN") return { ...result, state: row.state };
    if (t.by) {
      const data = reviews.parse(row).reviews;
      if (total !== undefined && total !== data.totalCount)
        throw Error("Page count changed");
      total = data.totalCount;
      for (const r of data.nodes)
        result.reviews.push({
          head: r.commit?.oid ?? "",
          login: r.author?.login ?? "",
          state: r.state,
        });
    } else {
      const { commit } = checks.parse(row).commits.nodes[0];
      if (commit.oid !== t.head) throw Error("Mismatched commit");
      const data = commit.statusCheckRollup?.contexts;
      if (!data) {
        if (rows.length !== 1) throw Error("Missing page");
        continue;
      }
      if (total !== undefined && total !== data.totalCount)
        throw Error("Page count changed");
      total = data.totalCount;
      nodes.push(...data.nodes);
    }
  }
  if (total !== undefined && total !== result.reviews.length + nodes.length)
    throw Error("Incomplete pages");
  for (const c of effectiveChecks(nodes))
    result.checks.push(
      c.__typename === "CheckRun"
        ? {
            name: c.name,
            state:
              c.status === "COMPLETED" && c.conclusion
                ? c.conclusion
                : "PENDING",
          }
        : {
            name: c.context,
            state: c.state === "EXPECTED" ? "PENDING" : c.state,
          },
    );
  return result;
}
export async function inspect(t: Target, signal: AbortSignal) {
  const fields = t.by
    ? "reviews(first:100,after:$endCursor){totalCount pageInfo{hasNextPage endCursor} nodes{state author{login} commit{oid}}}"
    : "commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100,after:$endCursor){totalCount pageInfo{hasNextPage endCursor} nodes{__typename ... on CheckRun{name status conclusion checkSuite{app{slug} workflowRun{workflow{id} event runNumber}}} ... on StatusContext{context state}}}}}}}";
  const query =
    "query($owner:String!,$repo:String!,$pr:Int!,$endCursor:String){repository(owner:$owner,name:$repo){pullRequest(number:$pr){headRefOid state " +
    fields +
    "}}}";
  const [owner, repo] = t.repo.split("/");
  const { stdout } = await promisify(execFile)(
    "gh",
    [
      "api",
      "graphql",
      "--hostname",
      "github.com",
      "--paginate",
      "--slurp",
      "-f",
      "query=" + query,
      "-f",
      "owner=" + owner,
      "-f",
      "repo=" + repo,
      "-F",
      "pr=" + t.number,
    ],
    { signal, timeout: 30000, maxBuffer: 8388608, encoding: "utf8" },
  );
  return decode(t, JSON.parse(stdout));
}
