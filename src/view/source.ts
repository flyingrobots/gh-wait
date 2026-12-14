import {
  openSync,
  closeSync,
  readSync,
  fstatSync,
  readdirSync,
  statSync,
  readFileSync,
} from "node:fs";
import { join } from "node:path";
import { history, parseGraph, type Graph } from "./model.ts";
function tail(path: string) {
  const fd = openSync(path, "r");
  try {
    const size = fstatSync(fd).size;
    const data = Buffer.alloc(Math.min(size, 512 * 1024));
    const bytes = readSync(fd, data, 0, data.length, size - data.length);
    const text = data.toString("utf8", 0, bytes);
    return data.length < size ? text.slice(text.indexOf("\n") + 1) : text;
  } finally {
    closeSync(fd);
  }
}
export interface Feed {
  graph?: Graph;
  stamp: string;
  rows: string[];
  warnings: string[];
}
export class Files {
  private signature = "";
  private historyKey = "";
  private recent = { rows: Array<string>(), invalid: 0 };
  constructor(
    private readonly directory: string,
    private readonly dag?: string,
  ) {}
  read(previous?: Feed): Feed {
    const feed: Feed = { stamp: "", rows: [], ...previous, warnings: [] };
    if (this.dag)
      try {
        const info = statSync(this.dag);
        if (!info.isFile() || info.size > 8 * 1024 * 1024) throw Error();
        const signature = [info.ino, info.size, info.mtimeMs].join("/");
        if (signature !== this.signature) {
          feed.graph = parseGraph(JSON.parse(readFileSync(this.dag, "utf8")));
          feed.stamp = info.mtime.toISOString().slice(11, 19);
          this.signature = signature;
        }
      } catch {
        feed.warnings.push("DAG stale");
      }
    try {
      const segments = readdirSync(this.directory, { withFileTypes: true })
        .filter((f) => f.isFile() && /^\d{4}-\d{2}-\d{2}\.jsonl$/.test(f.name))
        .map((f) => join(this.directory, f.name))
        .sort()
        .slice(-2);
      const key = segments
        .map((p) => {
          const stat = statSync(p);
          return [p, stat.ino, stat.size, stat.mtimeMs].join("/");
        })
        .join("|");
      if (key !== this.historyKey) {
        this.recent = history(
          segments
            .map(tail)
            .map((s) => s.slice(0, s.lastIndexOf("\n") + 1))
            .join(""),
        );
        this.historyKey = key;
      }
      feed.rows = this.recent.rows;
      if (this.recent.invalid)
        feed.warnings.push(this.recent.invalid + " invalid lines");
    } catch {
      feed.warnings.push("History stale");
    }
    return feed;
  }
}
