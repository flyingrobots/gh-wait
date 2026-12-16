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

Start in an empty directory with Git and Bun on your path. The lockfile points to the Parley-vous writer in a sibling checkout. Listing 1 puts both repositories where Bun expects them.

```sh
git clone --depth=1 https://github.com/flyingrobots/parley-vous.git
git clone --depth=1 https://github.com/flyingrobots/gh-wait.git
(cd parley-vous && bun install --frozen-lockfile)
cd gh-wait
bun install --frozen-lockfile
```

_Listing 1. The sibling checkouts supply the writer and the waiter without a global installation._

The writer has its own dependencies, so install them in `parley-vous` too. Without them the test suite cannot load the writer's secret-pattern module.

Run the remaining examples from `gh-wait` in the same terminal. If Bun cannot find `parley-vous`, check that `../parley-vous/packages/parley-vous/package.json` exists.

## Try a check locally

Listing 2 runs the bundled GitHub CLI fixture in a temporary directory. It simulates one pending check that succeeds. The subshell keeps the fixture off your usual command path.

```sh
root=$PWD
demo=$(mktemp -d)
(
  cd "${demo:?}" || exit 1
  test -x "$root/tests/fixtures/gh" || { echo "Run from the gh-wait root" >&2; exit 1; }
  PATH="$root/tests/fixtures:$PATH" SCENARIO=change PARLEY_VOUS_HISTORY="$demo/history" \
    bun "$root/src/main.ts" checks https://github.com/example/widgets/pull/7 \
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
bun src/view/main.ts --history "${demo:?run Listing 2 first}/history" \
  --dag docs/examples/tasks.json --focus 'example/widgets#1'
```

_Listing 4. The viewer places the two local tasks above the check history._

Look for **Write guide** above **PARLEY-VOUS** and `exit 0` below it. Press `↓` and then `Enter` to focus **Publish guide**. Press `q` to quit. The [documentation index](docs/README.md) covers other controls, wait outcomes and verification.
