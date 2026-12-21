import { expect, it } from "bun:test";
import {
  parseGraph,
  slice,
  moveFocus,
  history,
} from "../packages/gh-wait-view/src/model.ts";
const id = (n: number) => "owner/repo#" + n;
const graph = {
  nodes: [1, 2, 3, 4, 5, 6].map((n) => ({
    id: id(n),
    title: "Issue " + n,
    state: n === 1 ? "done" : n === 2 ? "wip" : "blocked",
    status: "open",
  })),
  edges: {
    declared: [
      [1, 2],
      [2, 3],
      [2, 4],
      [5, 4],
      [3, 6],
    ].map((pair) => ({ from: id(Number(pair[0])), to: id(Number(pair[1])) })),
  },
};
it("labels one hop without granting readiness from a partial graph", () => {
  const data = parseGraph(graph);
  const f = slice(data, id(2), 1);
  expect(f.find((n) => n.id === id(3))?.badge).toBe("unlocks");
  expect(f.find((n) => n.id === id(4))?.badge).toBe("1 more");
  expect(f.some((n) => n.id === id(6))).toBe(false);
  expect(f.some((n) => n._ghost)).toBe(true);
  expect(slice(data, id(2), 2).some((n) => n.id === id(6))).toBe(true);
});
it("preserves selected identity across reordered snapshots and falls back visibly when removed", () => {
  const data = parseGraph({ ...graph, nodes: [...graph.nodes].reverse() });
  expect(moveFocus(data, id(4), id(2))).toEqual({ focus: id(4), lost: false });
  expect(moveFocus(data, id(7), id(2))).toEqual({ focus: id(2), lost: true });
});
it("refuses invalid endpoints and duplicate IDs", () => {
  expect(() =>
    parseGraph({ ...graph, nodes: graph.nodes.slice(0, 2) }),
  ).toThrow();
  expect(() =>
    parseGraph({ ...graph, nodes: graph.nodes.concat(graph.nodes) }),
  ).toThrow();
});
it("ignores incomplete tail records and never displays arbitrary payloads", () => {
  const line = JSON.stringify({
    event: "result",
    run: "01M9S68YTC4YXMS24V4ME7RRFD",
    seq: 2,
    t: 1234,
    outcome: "passed",
    pr: "https://github.com/org/demo/pull/42",
    secret: "not-for-output",
  });
  const result = history(line + "\n" + line + '\n{bad}\n{"event":');
  expect(result.rows).toHaveLength(1);
  expect(result.invalid).toBe(1);
  expect(result.rows[0]).toContain("passed");
  expect(JSON.stringify(result)).not.toContain("not-for-output");
});
