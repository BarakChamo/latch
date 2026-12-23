# Latch

## Install Latch

Keep this extracted directory in a stable location. From that directory,
add the executable to your shell’s path:

```sh
export LATCH_PLUGIN_DIR="$(pwd -P)"
export PATH="$LATCH_PLUGIN_DIR/bin:$PATH"
latch --version
```

On macOS and Linux, install the bundled plugin for your agent from the same
directory. For example:

```sh
./install claude
```

Run `./install` with no name to list the supported agents. To install from
GitHub instead and set up your project, see the
[Latch guide on GitHub](https://github.com/BarakChamo/latch#install-a-plugin).

## Configuration

Run `latch config init` in your project to create a `latch.json` with checks for
the linters and tests it already uses. Add `--time` to `latch run turn_end` to
see how long they take.

You can also define `hook:afteredit` or `hook:turnend` in `package.json`, or
`hook-afteredit` or `hook-turnend` under `[project.scripts]` in
`pyproject.toml`.

Use `latch explain after_edit` or `latch explain turn_end` in your project
to inspect the resolved checks.

Copy the included `latch.schema.json` next to your project config and set
`"$schema": "./latch.schema.json"` for editor completion and validation.
