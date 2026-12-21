import { z } from "zod";
import type { HistoryRecord } from "@flyingrobots/gh-wait-schema";
import {
  dagSlice,
  sanitizeTerminalText,
  type DagNode,
} from "@flyingrobots/bijou";
const id = z.string().regex(/^[a-z\d_.-]+\/[a-z\d_.-]+#\d+$/i);
const schema = z.object({
  nodes: z
    .array(
      z.object({
        id,
        title: z.string().nullable().optional(),
        state: z.string().regex(/^[a-z_-]+$/),
        status: z.string().nullable().optional(),
        untrusted: z.boolean().nullable().optional(),
      }),
    )
    .min(1)
    .max(10000),
  edges: z.object({
    declared: z.array(z.object({ from: id, to: id })).max(50000),
  }),
});
export type Graph = ReturnType<typeof parseGraph>;
export function parseGraph(input: unknown) {
  const data = schema.parse(input);
  const nodes = new Map(data.nodes.map((n) => [n.id, n]));
  if (nodes.size !== data.nodes.length || data.nodes.some((n) => n.untrusted))
    throw Error("ambiguous nodes");
  const parents = new Map<string, Set<string>>(),
    children = new Map<string, Set<string>>();
  for (const n of data.nodes) {
    parents.set(n.id, new Set());
    children.set(n.id, new Set());
  }
  for (const { from, to } of data.edges.declared) {
    if (!nodes.has(from) || !nodes.has(to)) throw Error("incomplete edge");
    children.get(from)?.add(to);
    parents.get(to)?.add(from);
  }
  const degree = new Map([...parents].map(([k, v]) => [k, v.size]));
  const queue = [...degree].filter(([, n]) => n === 0).map(([key]) => key);
  for (const key of queue)
    for (const child of children.get(key) ?? []) {
      const left = (degree.get(child) ?? 0) - 1;
      degree.set(child, left);
      if (!left) queue.push(child);
    }
  if (queue.length !== nodes.size) throw Error("cycle");
  return {
    nodes,
    parents,
    children,
    first: data.nodes.find((n) => n.state === "wip")?.id ?? queue[0] ?? "",
  };
}
export function moveFocus(g: Graph, selected: string, home: string) {
  const lost = !g.nodes.has(selected);
  return {
    focus: lost ? (g.nodes.has(home) ? home : g.first) : selected,
    lost,
  };
}
export function slice(g: Graph, focus: string, depth: number) {
  const source: DagNode[] = [];
  const prefix = focus.split("#")[0] + "#";
  for (const n of g.nodes.values()) {
    let badge = n.state;
    const parents = g.parents.get(n.id);
    if (parents?.has(focus) && n.state === "blocked") {
      const left = [...parents].filter(
        (p) => p !== focus && g.nodes.get(p)?.state !== "done",
      ).length;
      badge =
        n.status === "parked" || n.status === "blocked"
          ? n.status
          : left
            ? left + " more"
            : "unlocks";
    }
    source.push({
      id: n.id,
      label: n.id.startsWith(prefix) ? "#" + n.id.slice(prefix.length) : n.id,
      badge,
      edges: [...(g.children.get(n.id) ?? [])],
    });
  }
  return dagSlice(source, focus, { direction: "both", depth });
}
const entry = z.object({
  event: z.string().regex(/^[\w.-]{1,64}$/),
  run: z.string().regex(/^[A-Z0-9]{26}$/),
  t: z.number().int().min(0).max(8640000000000000),
  seq: z.number().int().nonnegative(),
  tool: z.string().optional(),
  status: z.number().int().optional(),
  outcome: z.string().optional(),
  pr: z.string().optional(),
  head: z.string().optional(),
});
export function history(text: string) {
  const tools = new Map<string, string>();
  const seen = new Set<string>();
  const rows: string[] = [];
  let invalid = 0;
  for (const line of text.split("\n").slice(0, -1)) {
    if (!line) continue;
    try {
      const r: HistoryRecord = entry.parse(JSON.parse(line));
      const key = r.run + "/" + r.seq;
      if (seen.has(key)) continue;
      seen.add(key);
      if (r.event === "receipt.head" && r.tool && /^[\w.-]{1,48}$/.test(r.tool))
        tools.set(r.run, r.tool);
      const time = new Date(r.t).toISOString().slice(11, 19);
      const pr = r.pr?.match(
        /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)$/,
      );
      const who = tools.get(r.run) ?? "—";
      const event =
        r.event === "end"
          ? "exit " + String(r.status)
          : r.event === "result" &&
              r.outcome &&
              /^[a-z_]{1,32}$/.test(r.outcome)
            ? r.outcome
            : r.event;
      const context = pr ? " " + pr[1] + "#" + pr[2] : "";
      rows.push([time, r.run.slice(-6), who, event + context].join("  "));
    } catch {
      invalid++;
    }
  }
  return { rows: rows.slice(-100), invalid };
}
export function title(g: Graph, key: string) {
  return sanitizeTerminalText(g.nodes.get(key)?.title ?? key).replace(
    /[\r\n\t]/g,
    " ",
  );
}
