# `gh-wait`

Event-driven, commit-pinned waiter for GitHub pull request checks and reviews,
plus polling waiters for Actions runs, commit statuses, and git tags.

## Install

```sh
cargo install gh-wait
```

Requires the GitHub CLI (`gh`) authenticated with read access; PR waiters also
require `gh event listen`.

## Usage

Wait for CI checks on a pinned commit:

```sh
gh-wait checks https://github.com/OWNER/REPO/pull/123 \
  --head <40-hex-sha> \
  --expect "CI gate"
```

Wait for a reviewer on a pinned commit:

```sh
gh-wait review https://github.com/OWNER/REPO/pull/123 \
  --head <40-hex-sha> \
  --by "coderabbitai[bot]"
```

Wait on a workflow run, commit status, or git tag:

```sh
gh-wait run https://github.com/OWNER/REPO/actions/runs/123456
gh-wait commit OWNER/REPO --sha <40-hex-sha>
gh-wait tag OWNER/REPO v1.0.0
```

Output is schema-validated Parley-vous NDJSON by default (`--human` for
single-line terminal summaries). See the [repository](https://github.com/flyingrobots/gh-wait)
for exit codes, receipts, and the companion `gh-wait-view` TUI.
