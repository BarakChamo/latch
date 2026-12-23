# Latch

Install with Node.js 18 or later.

```sh
npm install -g latch-hooks
latch --version
```

Latch runs project checks after coding-agent edits or turns. Use the CLI
directly from a terminal or CI. [Quickstart and plugin setup](https://barakchamo.github.io/latch/docs/quickstart/)

## Configuration

Run `latch config init` in your project to create a `latch.json` with checks for
the linters and tests it already uses. Add `--time` to `latch run turn_end` to
see how long they take.

You can also define `hook:afteredit` or `hook:turnend` in `package.json`, or
`hook-afteredit` or `hook-turnend` under `[project.scripts]` in
`pyproject.toml`.

Copy the included `latch.schema.json` next to your project config and set
`"$schema": "./latch.schema.json"` for editor completion and validation.
