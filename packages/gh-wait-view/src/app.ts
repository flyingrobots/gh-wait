import type { BijouContext } from "@flyingrobots/bijou";
import {
  dagPaneSelectChild,
  dagPaneSelectParent,
  dagPaneSelectLeft,
  dagPaneSelectRight,
  quit,
  tick,
  type App,
} from "@flyingrobots/bijou-tui";
import { position, display, type Model } from "./surface.ts";
import type { Files } from "./source.ts";
type Update = { type: "refresh" };
const pulse = () => tick<Update>(1500, { type: "refresh" });
export function app(
  files: Files,
  ctx: BijouContext,
  home: string,
): App<Model, Update> {
  return {
    init() {
      const model: Model = {
        cols: ctx.runtime.columns,
        rows: ctx.runtime.rows,
        feed: files.read(),
        depth: 1,
        focus: home,
        lost: false,
        pane: null,
        note: "",
        offset: 0,
      };
      return [position(model, ctx, home), [pulse()]];
    },
    update(msg, m) {
      const selected = m.pane?.selectedId;
      if (msg.type === "refresh") {
        const feed = files.read(m.feed);
        const updated = { ...m, feed };
        return [
          feed.graph === m.feed.graph
            ? updated
            : position(updated, ctx, home, selected),
          [pulse()],
        ];
      }
      if (msg.type === "resize")
        return [
          position(
            { ...m, cols: msg.columns, rows: msg.rows },
            ctx,
            home,
            selected,
          ),
          [],
        ];
      if (msg.type !== "key") return [m, []];
      if (msg.key === "q" || (msg.ctrl && msg.key === "c"))
        return [m, [quit()]];
      if (msg.key === "[" || msg.key === "]")
        return [
          {
            ...m,
            offset: Math.max(
              0,
              Math.min(
                m.feed.rows.length - 1,
                m.offset + (msg.key === "[" ? 1 : -1),
              ),
            ),
          },
          [],
        ];
      if (!m.pane) return [m, []];
      if (msg.key === "enter" && selected && m.feed.graph?.nodes.has(selected))
        return [position({ ...m, focus: selected }, ctx, home), []];
      if (msg.key === "+" || msg.key === "=" || msg.key === "-")
        return [
          position(
            {
              ...m,
              depth: Math.min(
                3,
                Math.max(1, m.depth + (msg.key === "-" ? -1 : 1)),
              ),
            },
            ctx,
            home,
            selected,
          ),
          [],
        ];
      const nav = new Map([
        ["up", dagPaneSelectParent],
        ["down", dagPaneSelectChild],
        ["left", dagPaneSelectLeft],
        ["right", dagPaneSelectRight],
      ]);
      const move = nav.get(msg.key);
      return move ? [{ ...m, pane: move(m.pane, ctx) }, []] : [m, []];
    },
    view: (m) => display(m, ctx),
  };
}
