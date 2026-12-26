import type { PullRequestPort } from "./pull_request_port.ts";
import { inspect, inspectHistory } from "./github.ts";
import { stream } from "./github_events.ts";
/** The production adapter: reads with `gh api graphql`, listens with `gh event listen`. */
export const ghCli: PullRequestPort = {
  read: inspect,
  events: stream,
  history: inspectHistory,
};
