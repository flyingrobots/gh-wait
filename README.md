---
title: Wait for a GitHub pull request with gh-wait
summary: Try a check run locally and follow its history in a terminal.
type: how-to
created: 2026-12-14T02:40:00Z
visibility: public
---

# Wait for a GitHub pull request with gh-wait

Use `gh-wait` to wait for checks or a submitted review on one commit. If someone pushes another commit, the wait ends with `superseded`. You can try the waiter and its history viewer without a GitHub account.

## Install the tools

Start in an empty directory with Git and Bun on your path. The lockfile pins the [Parley-vous](https://github.com/flyingrobots/parley-vous) writer to one commit of its repository, and `bun install` fetches it, so you clone only gh-wait.

```sh
git clone --depth=1 https://github.com/flyingrobots/gh-wait.git
cd gh-wait
bun install --frozen-lockfile
```

_Listing 1. One clone and one install supply the waiter and its writer without a global installation._

Run the remaining examples from `gh-wait` in the same terminal. To put standalone commands on your PATH instead, see [install, upgrade and uninstall](docs/topics/install/README.md).

## Try a check locally

Listing 2 runs the bundled GitHub CLI fixture in a temporary directory. It simulates one pending check that succeeds. The subshell keeps the fixture off your usual command path.

```sh
root=$PWD
demo=$(mktemp -d)
(
  cd "${demo:?}" || exit 1
  test -x "$root/tests/fixtures/gh" || { echo "Run from the gh-wait root" >&2; exit 1; }
  PATH="$root/tests/fixtures:$PATH" SCENARIO=change PARLEY_VOUS_HISTORY="$demo/history" \
    bun "$root/packages/gh-wait/src/main.ts" checks https://github.com/example/widgets/pull/7 \
    --head aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --timeout 5 --human
)
```

_Listing 2. The fixture records a complete wait under the temporary directory so you can inspect it afterward._

Compare the last line with Listing 3. The first eight characters of the commit stay the same while the pending count drops to zero.

```text
https://github.com/example/widgets/pull/7  aaaaaaaa  waiting  (observed 1, pending 1)
https://github.com/example/widgets/pull/7  aaaaaaaa  passed  (observed 1, pending 0)
```

_Listing 3. Captured output shows the single check passing on the requested revision._

For a live repository, follow the [checks and review instructions](docs/topics/waiter/README.md). A successful review wait can still mean the reviewer requested changes.

## Inspect the result

Open the terminal viewer with Listing 4. It reads the saved history and a fictional two-task graph from the checkout.

```sh
bun packages/gh-wait-view/src/main.ts --history "${demo:?run Listing 2 first}/history" \
  --dag docs/examples/tasks.json --focus 'example/widgets#1'
```

_Listing 4. The viewer places the two local tasks above the check history._

Look for **Write guide** above **PARLEY-VOUS** and `exit 0` below it. Press `↓` and then `Enter` to focus **Publish guide**. Press `q` to quit. The [documentation index](docs/README.md) covers other controls, wait outcomes and verification.
