import { expect, it } from "bun:test";
import {
  appendFileSync,
  mkdtempSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Files } from "../packages/gh-wait-view/src/source.ts";

it("keeps the last valid graph through bad writes while history rotates independently", () => {
  const dir = mkdtempSync(join(tmpdir(), "gh-view-"));
  try {
    const path = join(dir, "dag.json");
    const source = new Files(dir, path);
    const graph = (id: string) =>
      JSON.stringify({
        nodes: [{ id, state: "wip" }],
        edges: { declared: [] },
      });
    const row = (seq: number) =>
      JSON.stringify({
        run: "01M9S68YTC4YXMS24V4ME7RRFD",
        event: "result",
        seq,
        t: 1,
      });
    writeFileSync(path, graph("o/r#1"));
    writeFileSync(join(dir, "2026-12-12.jsonl"), row(1) + "\n");
    const a = source.read();
    expect(a.graph?.first).toBe("o/r#1");
    writeFileSync(path, "{");
    const next = join(dir, "2026-12-13.jsonl");
    writeFileSync(next, row(2) + "\n" + row(3));
    const b = source.read(a);
    expect(b.graph).toBe(a.graph);
    expect(b.warnings).toEqual(["DAG stale"]);
    expect(b.rows).toHaveLength(2);
    appendFileSync(next, "\n");
    writeFileSync(path + ".next", graph("o/r#2"));
    renameSync(path + ".next", path);
    const c = source.read(b);
    expect(c.graph?.first).toBe("o/r#2");
    expect(c.warnings).toEqual([]);
    expect(c.rows).toHaveLength(3);
  } finally {
    rmSync(dir, { recursive: true });
  }
});
