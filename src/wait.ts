export type Target = {
  url: string;
  repo: string;
  number: number;
  head: string;
  timeout: number;
  by?: string;
};
export type Snapshot = {
  head: string;
  state: "OPEN" | "CLOSED" | "MERGED";
  checks: string[];
  reviews: { head: string; login: string; state: string }[];
};
export const exits = {
  passed: 0,
  reviewed: 0,
  failed: 1,
  no_success: 1,
  superseded: 5,
  closed: 6,
  timeout: 8,
  disconnected: 9,
  unavailable: 2,
  interrupted: 130,
};
export type Outcome = keyof typeof exits;
export function parse(command: string, args: string[]): Target {
  const [url, ...rest] = args;
  const match = url?.match(
    /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/([1-9]\d*)$/,
  );
  const repo = match?.[1];
  const number = Number(match?.[2]);
  if (!url || !repo || !Number.isSafeInteger(number) || number > 2147483647)
    throw Error("Expected https://github.com/OWNER/REPO/pull/NUMBER");
  const options = new Map<string, string>();
  for (let i = 0; i < rest.length; i += 2) {
    const key = rest[i],
      value = rest[i + 1];
    if (
      !key ||
      !value ||
      !["--head", "--by", "--timeout"].includes(key) ||
      options.has(key)
    )
      throw Error("Invalid or duplicate option");
    options.set(key, value);
  }
  const head = options.get("--head");
  if (!head || !/^[0-9a-f]{40}$/i.test(head))
    throw Error("Give --head with the full commit SHA");
  const seconds = options.get("--timeout") ?? "1800";
  if (!/^[1-9]\d*$/.test(seconds) || Number(seconds) > 86400)
    throw Error("Timeout must be 1 to 86400 seconds");
  const base = {
    url,
    repo,
    number,
    head: head.toLowerCase(),
    timeout: Number(seconds),
  };
  const by = options.get("--by");
  if (command === "checks" && !by) return base;
  if (command === "review" && by && /^[a-z\d][a-z\d-]*(?:\[bot\])?$/i.test(by))
    return { ...base, by: by.toLowerCase() };
  throw Error("Only review requires --by LOGIN");
}
export function decide(target: Target, s: Snapshot): Outcome | "waiting" {
  if (s.head !== target.head) return "superseded";
  if (s.state !== "OPEN") return "closed";
  if (target.by)
    return s.reviews.some(
      (r) =>
        r.login.toLowerCase() === target.by &&
        r.head === s.head &&
        ["APPROVED", "COMMENTED", "CHANGES_REQUESTED"].includes(r.state),
    )
      ? "reviewed"
      : "waiting";
  if (!s.checks.length || s.checks.some((c) => c === "PENDING"))
    return "waiting";
  if (s.checks.some((c) => !["SUCCESS", "SKIPPED", "NEUTRAL"].includes(c)))
    return "failed";
  return s.checks.includes("SUCCESS") ? "passed" : "no_success";
}
