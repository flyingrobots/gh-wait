import {
  clipToWidth,
  parseAnsiToSurface,
  type BijouContext,
} from "@flyingrobots/bijou";
import {
  createDagPaneState,
  dagPane,
  type DagPaneState,
} from "@flyingrobots/bijou-tui";
import { moveFocus, slice, title } from "./model.ts";
import type { Feed } from "./source.ts";
export type Model = {
  cols: number;
  rows: number;
  feed: Feed;
  depth: number;
  focus: string;
  lost: boolean;
  pane: DagPaneState | null;
  note: string;
  offset: number;
};
export function position(
  m: Model,
  ctx: BijouContext,
  home: string,
  selected?: string,
): Model {
  const g = m.feed.graph;
  if (!g) return m;
  const { focus, lost } = moveFocus(g, m.focus || home || g.first, home);
  const nodes = slice(g, focus, m.depth);
  const visible = nodes.length <= 80;
  const source = (visible ? nodes : nodes.filter((n) => n.id === focus)).map(
    (n) => {
      const role =
        n.badge === "done"
          ? "success"
          : n.badge === "wip"
            ? "info"
            : n.badge === "unlocks"
              ? "success"
              : "warning";
      const token = ctx.semantic(role);
      return {
        ...n,
        edges: visible ? (n.edges ?? []) : [],
        token,
        badgeToken: token,
      };
    },
  );
  const width = Math.max(1, m.cols);
  const height = Math.max(
    3,
    Math.min(18, 3 + 6 * m.depth, Math.floor(m.rows * 0.52)),
  );
  const pane = createDagPaneState({
    source,
    width,
    height,
    selectedId:
      selected && source.some((n) => n.id === selected) ? selected : focus,
    dagOptions: { nodeWidth: Math.min(Math.max(14, width - 4), 32) },
    ctx,
  });
  const following = g.children.get(focus)?.size ?? 0;
  return {
    ...m,
    pane,
    focus,
    lost: lost || (!!selected && !g.nodes.has(selected)),
    note: visible
      ? following === 0
        ? "No successors in snapshot"
        : following + " direct successor" + (following === 1 ? "" : "s")
      : "Large slice • " + nodes.length + " nodes • focus only",
  };
}
export function display(m: Model, ctx: BijouContext) {
  const width = Math.max(1, m.cols),
    height = Math.max(1, m.rows);
  const lines: string[] = [];
  const status =
    m.feed.warnings.join(" • ") + (m.lost ? "  Selection removed" : "");
  if (status) lines.push(status);
  if (m.pane && m.feed.graph) {
    const selected = m.pane.selectedId ?? m.focus;
    lines.push(
      "TASKALISK   " +
        m.focus +
        "   ±" +
        m.depth +
        "   " +
        m.feed.stamp +
        " UTC",
    );
    lines.push(...dagPane(m.pane, { ctx, focused: true }).split("\n"));
    lines.push(clipToWidth(title(m.feed.graph, selected), width), m.note);
  }
  lines.push(
    "PARLEY-VOUS   /   UTC   " + (m.offset ? "↑ " + m.offset : "• following"),
  );
  const room = Math.max(1, height - lines.length - 1);
  const end = Math.max(1, m.feed.rows.length - m.offset);
  const stream = m.feed.rows.slice(Math.max(0, end - room), end);
  lines.push(
    ...(stream.length ? stream : ["Waiting for history…"]).map((row) =>
      clipToWidth(row, width),
    ),
  );
  const help = m.pane
    ? "↑↓←→ move   Enter focus   +/- hops   [ ] history   q quit"
    : "[ ] history   q quit";
  const body = lines.slice(0, height - 1);
  while (body.length < height - 1) body.push("");
  body.push(clipToWidth(help, width));
  return parseAnsiToSurface(body.join("\n"), width, height);
}
