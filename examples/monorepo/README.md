# Monorepo with nested configs

This example shows how packages keep their own checks. It uses Git for the
checks, so there are no project dependencies to install. It needs Latch
v0.1.12 or later. Open `examples/monorepo` in a Git checkout of this
repository.

## Try it in your agent

Start a new session in this directory with the [Latch plugin enabled](https://barakchamo.github.io/latch/docs/quickstart/#install-a-plugin).
Try one row at a time and restore your edits between turns.

| Ask the agent to edit | Checks at turn end |
| --- | --- |
| `packages/api/src/server.ts` | Git status, then the api check, inside `packages/api` |
| `packages/web/page.ts` | Git status, then the web check, inside `packages/web` |
| Both files in one turn | Git status, then api, then web. Each package runs once. |
| `packages/api/README.md` | Git status only. The api check is limited to `src/`. |
| `vendor/lib/lib.ts` | Git status only. `vendor/lib` has a `latch.json`, but the root does not list it. |
| `README.md` | Git status only |

To see a failure, ask the agent to add a line ending in two spaces to
`packages/web/page.ts`. The report names the package:
`latch: command 3 ("git") in packages/web failed`. Restore the file afterward.

## Read the configs

The root [`latch.json`](latch.json) lists `packages/*` under `nested`. That
list is the only way a folder's own `latch.json` can add checks.
[`packages/api/latch.json`](packages/api/latch.json) and
[`packages/web/latch.json`](packages/web/latch.json) each define their own
check. Their commands run inside their package, and the `paths` filter in
the api file is relative to `packages/api`.

Latch finds the package by looking upward from each changed file. It does
not search the repository, so a large monorepo costs no more than a small
one. If the agent edits a nested `latch.json` during a turn, that file
applies from the next prompt.

A manual `latch run turn_end` uses the config of the folder you run it in.
Run it inside `packages/api` to run the api check by hand.

[Nested config rules](https://barakchamo.github.io/latch/docs/configuration/#nested-configs)
