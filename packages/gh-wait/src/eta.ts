import type { EtaEstimate, PendingItem } from "@flyingrobots/gh-wait-schema";
import { missingNames, type Snapshot, type Target } from "./wait.ts";

/** Historical completed durations (in seconds), keyed by check/workflow name. */
export type DurationHistory = {
  /** Check or workflow name -> completed run durations in seconds. */
  durations: Record<string, number[]>;
  /** Plain-language label describing where the samples came from. */
  basis: string;
  /** Optional per-name provenance label when sources are mixed (e.g. jobs vs workflow runs). */
  basisByName?: Record<string, string>;
};

export function median(values: number[]): number {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 1) return sorted[mid]!;
  return Math.round((sorted[mid - 1]! + sorted[mid]!) / 2);
}

export function percentile(values: number[], p: number): number {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  const idx = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil((p / 100) * sorted.length) - 1),
  );
  return Math.round(sorted[idx]!);
}

export function formatDuration(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return `${s}s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  const rem = m % 60;
  return rem ? `${h}h${rem}m` : `${h}h`;
}

export function formatLocalEta(iso: string): string {
  const d = new Date(iso);
  if (!Number.isFinite(d.getTime())) return iso;
  return new Intl.DateTimeFormat(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
    timeZoneName: "short",
  }).format(d);
}

function lookupEntry(
  name: string,
  history?: DurationHistory,
): { samples: number[]; basis?: string } | undefined {
  if (!history) return undefined;
  const exact = history.durations[name];
  if (exact && exact.length) {
    return {
      samples: exact,
      basis: history.basisByName?.[name] ?? history.basis,
    };
  }
  const lower = name.toLowerCase();
  for (const [key, samples] of Object.entries(history.durations)) {
    if (key.toLowerCase() === lower && samples.length) {
      return {
        samples,
        basis: history.basisByName?.[key] ?? history.basis,
      };
    }
  }
  return undefined;
}

export function buildWaitingFor(
  target: Target,
  snapshot: Snapshot | undefined,
  history: DurationHistory | undefined,
  nowMs: number,
  minSamples = 2,
): PendingItem[] {
  if (target.by) {
    return [{ name: target.by, state: "AWAITING_REVIEW" }];
  }
  if (!snapshot) return [];
  const items: PendingItem[] = [];
  for (const check of snapshot.checks) {
    if (check.state !== "PENDING") continue;
    const item: PendingItem = { name: check.name, state: "PENDING" };
    if (check.startedAt) {
      const started = Date.parse(check.startedAt);
      if (Number.isFinite(started) && started <= nowMs) {
        item.elapsed_seconds = Math.floor((nowMs - started) / 1000);
      }
    }
    const entry = lookupEntry(check.name, history);
    if (entry && entry.samples.length >= minSamples) {
      item.estimated_seconds = median(entry.samples);
      item.p90_seconds = percentile(entry.samples, 90);
      item.sample_count = entry.samples.length;
      if (entry.basis) item.basis = entry.basis;
    }
    items.push(item);
  }
  for (const name of missingNames(target, snapshot)) {
    const item: PendingItem = { name, state: "MISSING" };
    const entry = lookupEntry(name, history);
    if (entry && entry.samples.length >= minSamples) {
      item.estimated_seconds = median(entry.samples);
      item.p90_seconds = percentile(entry.samples, 90);
      item.sample_count = entry.samples.length;
      if (entry.basis) item.basis = entry.basis;
    }
    items.push(item);
  }
  return items;
}

export function computeEta(
  items: PendingItem[],
  nowMs?: number,
  waitStartedAtMs?: number,
): EtaEstimate | undefined {
  const estimated = items.filter(
    (
      item,
    ): item is PendingItem & {
      estimated_seconds: number | bigint;
      sample_count: number | bigint;
    } =>
      (typeof item.estimated_seconds === "number" ||
        typeof item.estimated_seconds === "bigint") &&
      (typeof item.sample_count === "number" ||
        typeof item.sample_count === "bigint"),
  );
  if (!estimated.length) return undefined;
  let remaining = 0;
  let p90Remaining = 0;
  let totalRemaining = 0;
  let bottleneckName = estimated[0]!.name;
  let bottleneckRemaining = -1;
  let minSampleCount = Infinity;
  let basis = estimated[0]!.basis ?? "recent completed runs";
  for (const item of estimated) {
    const elapsed = Number(item.elapsed_seconds ?? 0);
    const estSeconds = Number(item.estimated_seconds);
    const p90Seconds = Number(item.p90_seconds ?? item.estimated_seconds);
    const sampleCount = Number(item.sample_count);
    const itemRem = Math.max(0, estSeconds - elapsed);
    const itemP90Rem = Math.max(itemRem, p90Seconds - elapsed);
    totalRemaining += itemRem;
    if (
      itemRem > bottleneckRemaining ||
      (itemRem === bottleneckRemaining &&
        item.name.localeCompare(bottleneckName) < 0)
    ) {
      bottleneckRemaining = itemRem;
      bottleneckName = item.name;
    }
    if (itemRem > remaining) remaining = itemRem;
    if (itemP90Rem > p90Remaining) p90Remaining = itemP90Rem;
    if (sampleCount < minSampleCount) minSampleCount = sampleCount;
    if (item.basis) basis = item.basis;
  }
  const share =
    totalRemaining > 0
      ? Math.round((bottleneckRemaining / totalRemaining) * 100)
      : undefined;
  const remainingJobCount = items.length;
  const shareSuffix =
    typeof share === "number"
      ? estimated.length < remainingJobCount
        ? ` (${share}% of estimated work)`
        : ` (${share}% of remaining work)`
      : "";
  const summary =
    remainingJobCount === 1
      ? `1 job remains; ${bottleneckName} (~${formatDuration(bottleneckRemaining)})`
      : estimated.length < remainingJobCount
        ? `${remainingJobCount} jobs remain (${estimated.length} estimated); ${bottleneckName} takes ~${formatDuration(bottleneckRemaining)}${shareSuffix}`
        : `${remainingJobCount} jobs remain; ${bottleneckName} takes ~${formatDuration(bottleneckRemaining)}${shareSuffix}`;
  const basisText =
    estimated.length < items.length
      ? `${basis} (partial: ${estimated.length}/${items.length} pending items estimated)`
      : basis;
  const result: EtaEstimate = {
    remaining_seconds: remaining,
    p90_remaining_seconds: p90Remaining,
    remaining_job_count: remainingJobCount,
    bottleneck_name: bottleneckName,
    bottleneck_remaining_seconds: bottleneckRemaining,
    ...(typeof share === "number" ? { bottleneck_share: share } : {}),
    summary,
    sample_count: minSampleCount,
    basis: basisText,
  };
  if (typeof waitStartedAtMs === "number") {
    result.wait_started_at = new Date(waitStartedAtMs).toISOString();
    if (typeof nowMs === "number") {
      result.wait_elapsed_seconds = Math.max(
        0,
        Math.floor((nowMs - waitStartedAtMs) / 1000),
      );
    }
  }
  if (typeof nowMs === "number") {
    result.estimated_arrival_at = new Date(
      nowMs + remaining * 1000,
    ).toISOString();
  }
  return result;
}
