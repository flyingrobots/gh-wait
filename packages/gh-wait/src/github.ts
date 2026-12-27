import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { z } from "zod";
import type { DurationHistory } from "./eta.ts";
import type { Target, Snapshot } from "./wait.ts";
const common = {
  headRefOid: z.string().regex(/^[0-9a-f]{40}$/),
  state: z.enum(["OPEN", "MERGED", "CLOSED"]),
  mergeStateStatus: z.string().nullable().optional(),
  mergeable: z.string().nullable().optional(),
  baseRefName: z.string().nullable().optional(),
};
const check = z.discriminatedUnion("__typename", [
  z.object({
    __typename: z.literal("CheckRun"),
    name: z.string(),
    status: z.string(),
    conclusion: z.string().nullable(),
    startedAt: z.string().nullable().optional(),
    checkSuite: z
      .object({
        app: z.object({ slug: z.string() }).nullable().optional(),
        workflowRun: z
          .object({
            runNumber: z.number().int(),
            event: z.string(),
            workflow: z.object({ id: z.string().nullish() }).nullish(),
          })
          .nullable()
          .optional(),
      })
      .nullable()
      .optional(),
  }),
  z.object({
    __typename: z.literal("StatusContext"),
    context: z.string(),
    state: z.string(),
  }),
]);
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
    ...(first.mergeStateStatus
      ? { mergeStateStatus: first.mergeStateStatus }
      : {}),
    ...(first.mergeable ? { mergeable: first.mergeable } : {}),
    ...(first.baseRefName ? { baseRefName: first.baseRefName } : {}),
    checks: [],
    reviews: [],
  };
  if (result.head !== t.head || result.state !== "OPEN") return result;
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
      for (const c of data.nodes) {
        if (c.__typename === "CheckRun") {
          const app = c.checkSuite?.app?.slug;
          const wr = c.checkSuite?.workflowRun;
          const workflowId = wr?.workflow?.id;
          const suite =
            app === "github-actions" &&
            workflowId &&
            wr &&
            wr.event &&
            wr.runNumber > 0
              ? {
                  app,
                  workflowId,
                  event: wr.event,
                  runNumber: wr.runNumber,
                }
              : undefined;
          result.checks.push({
            name: c.name,
            state:
              c.status === "COMPLETED" && c.conclusion
                ? c.conclusion
                : "PENDING",
            ...(c.startedAt ? { startedAt: c.startedAt } : {}),
            ...(suite ? { suite } : {}),
          });
        } else {
          result.checks.push({
            name: c.context,
            state: c.state === "EXPECTED" ? "PENDING" : c.state,
          });
        }
      }
    }
  }
  if (
    total !== undefined &&
    total !== result.reviews.length + result.checks.length
  )
    throw Error("Incomplete pages");
  return result;
}
export async function inspect(t: Target, signal: AbortSignal) {
  const fields = t.by
    ? "reviews(first:100,after:$endCursor){totalCount pageInfo{hasNextPage endCursor} nodes{state author{login} commit{oid}}}"
    : "commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100,after:$endCursor){totalCount pageInfo{hasNextPage endCursor} nodes{__typename ... on CheckRun{name status conclusion startedAt checkSuite{app{slug} workflowRun{runNumber event workflow{id}}}} ... on StatusContext{context state}}}}}}}";
  const query =
    "query($owner:String!,$repo:String!,$pr:Int!,$endCursor:String){repository(owner:$owner,name:$repo){pullRequest(number:$pr){headRefOid state mergeStateStatus mergeable baseRefName " +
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
const workflowRuns = z.object({
  workflow_runs: z.array(
    z.object({
      id: z.number().int().optional(),
      name: z.string().nullable().optional(),
      conclusion: z.string().nullable().optional(),
      run_started_at: z.string().nullable().optional(),
      updated_at: z.string().nullable().optional(),
    }),
  ),
});
const workflowJobs = z.object({
  jobs: z.array(
    z.object({
      name: z.string().nullable().optional(),
      conclusion: z.string().nullable().optional(),
      started_at: z.string().nullable().optional(),
      completed_at: z.string().nullable().optional(),
    }),
  ),
});
const WORKFLOW_BASIS = "recent successful GitHub Actions workflow runs";
const JOB_BASIS = "recent successful GitHub Actions jobs";
const MIXED_BASIS = "recent successful GitHub Actions jobs and workflow runs";
const HISTORY_BUDGET_MS = 5000;

export async function inspectHistory(
  t: Target,
  signal: AbortSignal,
): Promise<DurationHistory> {
  if (t.by)
    return { durations: {}, basis: "no review latency history queried" };
  const budgetSignal = AbortSignal.any([
    signal,
    AbortSignal.timeout(HISTORY_BUDGET_MS),
  ]);
  const ghApi = (path: string) =>
    promisify(execFile)("gh", ["api", "--hostname", "github.com", path], {
      signal: budgetSignal,
      timeout: HISTORY_BUDGET_MS,
      maxBuffer: 4194304,
      encoding: "utf8",
    });
  const { stdout } = await ghApi(
    `repos/${t.repo}/actions/runs?status=completed&per_page=30`,
  );
  const parsed = workflowRuns.parse(JSON.parse(stdout));
  const durations: Record<string, number[]> = {};
  const basisByName: Record<string, string> = {};
  const successfulRuns = parsed.workflow_runs.filter(
    (run) => run.conclusion === "success",
  );
  for (const run of successfulRuns) {
    if (!run.name || !run.run_started_at || !run.updated_at) continue;
    const start = Date.parse(run.run_started_at);
    const end = Date.parse(run.updated_at);
    if (!Number.isFinite(start) || !Number.isFinite(end) || end < start)
      continue;
    const sec = Math.round((end - start) / 1000);
    (durations[run.name] ??= []).push(sec);
    basisByName[run.name] = WORKFLOW_BASIS;
  }
  const jobDurations: Record<string, number[]> = {};
  const runsWithIds = successfulRuns.slice(0, 10).filter((run) => !!run.id);
  const settled = await Promise.allSettled(
    runsWithIds.map((run) =>
      ghApi(`repos/${t.repo}/actions/runs/${run.id}/jobs?per_page=50`),
    ),
  );
  for (const outcome of settled) {
    if (outcome.status !== "fulfilled") continue;
    try {
      const jobs = workflowJobs.parse(JSON.parse(outcome.value.stdout)).jobs;
      for (const job of jobs) {
        if (!job.name || job.conclusion !== "success") continue;
        if (!job.started_at || !job.completed_at) continue;
        const start = Date.parse(job.started_at);
        const end = Date.parse(job.completed_at);
        if (!Number.isFinite(start) || !Number.isFinite(end) || end < start)
          continue;
        (jobDurations[job.name] ??= []).push(Math.round((end - start) / 1000));
      }
    } catch {
      // Ignore individual job payload failures; workflow durations remain available.
    }
  }
  for (const [jobName, samples] of Object.entries(jobDurations)) {
    durations[jobName] = samples;
    basisByName[jobName] = JOB_BASIS;
  }
  const basisValues = new Set(Object.values(basisByName));
  const basis =
    basisValues.size === 1
      ? [...basisValues][0]!
      : basisValues.size > 1
        ? MIXED_BASIS
        : WORKFLOW_BASIS;
  return {
    durations,
    basis,
    basisByName,
  };
}
