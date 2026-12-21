// A delayed timer indicates a gap in observation, regardless of its cause.
export function clockAction(
  previous: number,
  now: number,
  deadline: number,
): "wait" | "reattach" | "timeout" {
  if (now >= deadline) return "timeout";
  return now - previous >= 5000 ? "reattach" : "wait";
}
