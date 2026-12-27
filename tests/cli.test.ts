import { it, expect } from "bun:test";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { SCHEMAS, checkRecord } from "parley-vous/write";
import {
  resultSchemas,
  snapshotSchema as schema,
} from "@flyingrobots/gh-wait-schema";
import Ajv2020 from "ajv/dist/2020";
import { z } from "zod";
const sha = "a".repeat(40);
const url = "https://github.com/flyingrobots/bijou/pull/1238";
const exe = resolve("packages/gh-wait/src/main.ts");
function fixture() {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-"));
  const history = join(dir, "history");
  return {
    dir,
    history,
    run: (args: string[], scenario: string) =>
      Bun.spawnSync([process.execPath, exe, ...args], {
        cwd: dir,
        timeout: 6000,
        env: {
          PATH: resolve("tests/fixtures") + ":" + process.env.PATH,
          HOME: dir,
          PARLEY_VOUS_HISTORY: history,
          SCENARIO: scenario,
        },
      }),
  };
}
function lines(text: string) {
  return text
    .trim()
    .split("\n")
    .filter(Boolean)
    .map((line) => {
      const r = z
        .object({ _schema: z.object({ id: z.string(), version: z.string() }) })
        .passthrough()
        .parse(JSON.parse(line));
      const def =
        r._schema.id === "gh-wait.snapshot"
          ? schema
          : SCHEMAS.find((s) => s.id === r._schema.id)?.schema;
      expect(def).toBeDefined();
      expect(checkRecord(r, def)).toMatchObject({ ok: true });
      return r;
    });
}
it("observes a pending check and wakes on a suite event, leaving a real stream and receipt", () => {
  const f = fixture();
  try {
    const p = f.run(["checks", url, "--head", sha, "--timeout", "4"], "change");
    expect(p.exitCode).toBe(0);
    const records = lines(p.stdout.toString());
    expect(records.map((r) => r.outcome).filter(Boolean)).toEqual([
      "waiting",
      "passed",
    ]);
    expect(records.at(-1)?.status).toBe(0);
    const receipt = lines(
      readFileSync(z.string().parse(records.at(-1)?.receipt), "utf8"),
    );
    const history = readdirSync(f.history)
      .sort()
      .flatMap((file) => lines(readFileSync(join(f.history, file), "utf8")));
    expect(history.map((r) => r.seq)).toEqual(receipt.map((r) => r.seq));
  } finally {
    rmSync(f.dir, { recursive: true });
  }
}, 10000);
it("validates CLI 1.1.0 envelopes through both public snapshot schemas", () => {
  const f = fixture();
  try {
    const p = f.run(["checks", url, "--head", sha, "--timeout", "4"], "change");
    expect(p.exitCode).toBe(0);
    const snapshots = lines(p.stdout.toString()).filter(
      (r) => r.event === "result",
    );
    expect(snapshots.map((r) => [r.outcome, r.trigger])).toEqual([
      ["waiting", "attach"],
      ["passed", "stop"],
    ]);
    const entries = resultSchemas.filter(
      (entry) => entry.id === "gh-wait.snapshot" && entry.version === "1.1.0",
    );
    expect(entries).toHaveLength(1);
    for (const definition of [
      schema,
      ...entries.map((entry) => entry.schema),
    ]) {
      const validate = new Ajv2020().compile(definition);
      for (const record of snapshots) {
        expect(validate(record), JSON.stringify(validate.errors)).toBe(true);
        expect(validate({ ...record, outcome: "PASSED" })).toBe(false);
        expect(validate({ ...record, trigger: "ATTACH" })).toBe(false);
        expect(
          validate({
            ...record,
            _schema: { ...record._schema, version: "1.0.0" },
          }),
        ).toBe(false);
        expect(validate({ ...record, pending: -1 })).toBe(false);
      }
    }
  } finally {
    rmSync(f.dir, { recursive: true });
  }
}, 10000);
it("times out without polling while idle", () => {
  const f = fixture();
  try {
    const p = f.run(["checks", url, "--head", sha, "--timeout", "1"], "idle");
    expect(p.exitCode).toBe(8);
    expect(
      lines(p.stdout.toString())
        .map((r) => r.outcome)
        .filter(Boolean),
    ).toEqual(["waiting", "timeout"]);
  } finally {
    rmSync(f.dir, { recursive: true });
  }
}, 10000);
it("waits for an expected check that registers after a bot already skipped", () => {
  const f = fixture();
  try {
    const p = f.run(
      ["checks", url, "--head", sha, "--expect", "ci", "--timeout", "4"],
      "late",
    );
    const records = lines(p.stdout.toString()).filter(
      (r) => r.event === "result",
    );
    expect(records.map((r) => [r.outcome, r.count, r.pending])).toEqual([
      ["waiting", 1, 1],
      ["passed", 2, 0],
    ]);
    expect(p.exitCode).toBe(0);
  } finally {
    rmSync(f.dir, { recursive: true });
  }
}, 10000);
it("answers on the reported set when no check is expected, even before CI registers", () => {
  const f = fixture();
  try {
    const p = f.run(["checks", url, "--head", sha, "--timeout", "4"], "late");
    expect(
      lines(p.stdout.toString())
        .filter((r) => r.event === "result")
        .map((r) => r.outcome),
    ).toEqual(["no_success"]);
    expect(p.exitCode).toBe(1);
  } finally {
    rmSync(f.dir, { recursive: true });
  }
}, 10000);
it("reports invalid arguments using the protocol", () => {
  const f = fixture();
  try {
    const p = f.run(["checks", "bad"], "invalid");
    expect(p.exitCode).toBe(3);
    expect(lines(p.stderr.toString())[0]?.event).toBe("startup.failed");
  } finally {
    rmSync(f.dir, { recursive: true });
  }
});

for (const [scenario, expected, status] of [
  ["missed", "reviewed", 0],
  ["checks", "passed", 0],
  ["moved", "superseded", 5],
  ["offline", "unavailable", 2],
  ["idle", "timeout", 8],
] as const) {
  it(
    "reconciles once on timeout after " + scenario,
    () => {
      const f = fixture();
      try {
        const args =
          scenario === "missed"
            ? ["review", url, "--by", "reviewer"]
            : ["checks", url];
        const p = f.run([...args, "--head", sha, "--timeout", "1"], scenario);
        const records = lines(p.stdout.toString());
        expect(
          records.filter((r) => r.event === "result").map((r) => r.outcome),
        ).toEqual(["waiting", expected]);
        expect(p.exitCode).toBe(status);
        expect(readFileSync(join(f.dir, "reads"), "utf8")).toBe("read\nread\n");
      } finally {
        rmSync(f.dir, { recursive: true });
      }
    },
    10000,
  );
}

it("reconciles on process resume before a replacement listener can attach", async () => {
  const f = fixture();
  const child = Bun.spawn(
    [process.execPath, exe, "checks", url, "--head", sha, "--timeout", "60"],
    {
      cwd: f.dir,
      stdout: "pipe",
      env: {
        PATH: resolve("tests/fixtures") + ":" + process.env.PATH,
        HOME: f.dir,
        PARLEY_VOUS_HISTORY: f.history,
        SCENARIO: "resume",
      },
    },
  );
  const guard = setTimeout(() => child.kill("SIGTERM"), 3000);
  try {
    let output = "";
    let resumed = false;
    for await (const chunk of child.stdout) {
      output += Buffer.from(chunk).toString();
      if (!resumed && output.includes('"waiting"')) {
        resumed = true;
        process.kill(child.pid, "SIGCONT");
      }
    }
    expect(await child.exited).toBe(0);
    expect(
      lines(output)
        .map((r) => r.outcome)
        .filter(Boolean),
    ).toEqual(["waiting", "passed"]);
    expect(readFileSync(join(f.dir, "reads"), "utf8")).toBe("read\nread\n");
  } finally {
    clearTimeout(guard);
    if (child.exitCode === null) child.kill();
    await child.exited;
    rmSync(f.dir, { recursive: true, force: true });
  }
});
