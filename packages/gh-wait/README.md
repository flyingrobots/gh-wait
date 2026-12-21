# @flyingrobots/gh-wait

Event-driven CLI that waits for GitHub pull request checks or reviews on one pinned commit SHA without polling while idle.

## Prerequisites

- **Node.js `>=22`** (native ESM; Bun is **not** required)
- **GitHub CLI (`gh`)** authenticated (`gh auth status`) with `gh event listen` support

## Install

```sh
npm install -g @flyingrobots/gh-wait
```

Verify the installed CLI from any empty directory:

```sh
gh-wait --help
```

## Usage

Wait for all checks (and specific named checks that may register late) on a pinned commit:

```sh
gh-wait checks https://github.com/OWNER/REPO/pull/123 \
  --head 0123456789abcdef0123456789abcdef01234567 \
  --expect "CI gate" \
  --timeout 1800
```

Wait for a submitted review from one account on that commit:

```sh
gh-wait review https://github.com/OWNER/REPO/pull/123 \
  --head 0123456789abcdef0123456789abcdef01234567 \
  --by "reviewer-login" \
  --timeout 1800
```

Output is schema-validated NDJSON (`gh-wait.snapshot@1.1.0`) by default; add `--human` for compact terminal summaries with ETA.

## Documentation

- [Waiter command reference & exit codes](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/waiter/README.md)
- [Source checkout & standalone `install.sh`](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/install/README.md)
