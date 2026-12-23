# Latch usage guide

Use Latch to run the checks your project already uses as your coding agent
works. Keep quick checks such as lint close to edits, and run tests at
turn end when several edits should be checked together. Start with the
[README quickstart](../README.md#install-a-plugin) or try the runnable
[TypeScript and Python examples](../examples/).

[Hooks and feedback](#hooks-and-feedback) · [Hosted sessions](#hosted-sessions) · [Package scripts](#package-script-discovery) · [Configuration](#configuration) · [CLI and saved logs](#commands-and-saved-logs) · [Troubleshooting](#troubleshooting) · [Gemini CLI and Antigravity](#gemini-cli-and-google-antigravity)

## Gemini CLI and Google Antigravity

Gemini CLI and Antigravity have native integrations. Use Latch v0.1.11 or
later in Antigravity IDE. They share the same project configuration, run checks
on changes, and expose `latch_status`, `run_turn_end`, `search_output`, and `setup_checks`.
Both CLIs deliver edit failures in the same turn. Turn-end failures reach
the agent on your next prompt by default. Set `turn_end_feedback` to
`"continue_once"` to let the agent respond automatically once. The next stop
rechecks the turn and reports the result without continuing again.

See the [Google harness setup guide](https://barakchamo.github.io/latch/docs/plugins/#gemini-cli-and-antigravity).
Antigravity managed Remote Agents do not load locally installed plugins.
[Google Remote Agents documentation](https://antigravity.google/docs/remote-agents/#features-not-available-in-remote-agent-sessions)

## Install the plugin from a terminal

Use the [README install commands](../README.md#install-a-plugin) for local
harnesses. The plugin fetches and verifies the matching Latch binary when it
first runs. If your agent cannot access GitHub, see [offline setup](https://barakchamo.github.io/latch/docs/plugins/#offline-setup).

For OpenHands CLI, [install the standalone CLI](#install-the-cli), then run
`latch install openhands` in your Git project to register the hooks and tools.

## Hooks and feedback

Each plugin turns its agent’s own hook events into Latch events, so the same project commands and settings apply whichever plugin you use.

Top-level `turn_end_feedback` controls what happens when a turn-end check
fails. The default `"report"` lets the turn end normally. Set
`"continue_once"` to give a supported agent one automatic response to
the failure, without a new message from you. The follow-up's stop rechecks
the turn once and reports the result.
[Enable automatic continuation](#act-on-a-turn-end-failure)

| Event | Comparison | Use |
| --- | --- | --- |
| `after_edit` | Before and after a supported native file edit. In Claude Code, Codex, Copilot, OpenCode, Pi, and Antigravity, also around a shell command, which runs checks only when it changed the workspace. | Fast lint, formatting, or type checks. |
| `turn_end` | At the start and end of a turn. Includes changes made with shell commands. | Test suites and checks that only need to run once per changed turn. |

Latch compares Git-visible paths and contents. An existing uncommitted change only triggers a check if it changes during that event. Linked Git worktrees have their own baselines. If Latch can’t reliably compare the workspace, it runs configured checks without applying change-based filters. In Claude Code, Codex, Copilot, OpenCode, and Pi, a second stop without a new prompt only checks what changed since the last one.

Passing checks are quiet by default. Filter by path or extension to run
only relevant checks, and use compact failure output to make diagnostics
easier to find in long logs. See [configuration](#configuration) and
[failure output modes](#commands-and-saved-logs).

The table covers shipped integrations running in local sessions. “Next
prompt” means the next message in the same session and project.

| Agent | Edit trigger and feedback | Turn-end feedback |
| --- | --- | --- |
| Codex | Same-turn context after `apply_patch`. | App-server warning. The tested `codex exec --json` output omits that warning. Failed checks reach the next prompt. |
| Claude Code | Same-turn context after `Edit`, `Write`, `MultiEdit`, or `NotebookEdit`. | Informational hook event. Failed checks reach the next prompt. |
| GitHub Copilot CLI | Same-turn context after `create`, `edit`, `str_replace_editor`, or `apply_patch`. | Hook warning. Failed checks reach the next prompt through `userPromptTransformed`. |
| Cursor CLI | Same-turn context after a native file edit. | Hook stderr. With workspace hooks, `continue_once` sends the report as one follow-up. |
| OpenCode v1 | Same-turn context after `edit`, `write`, or `apply_patch`. | TUI toast or headless stderr. Failed checks also reach the next prompt. |
| OpenCode v2 | Same-turn context after `edit`, `write`, or `patch`. | Server stderr. Failed checks also reach the next prompt. |
| Pi | Same-turn context after `edit` or `write`. | Session history, visible to the next model request. |
| OpenHands CLI and SDK | Next prompt after writes from `file_editor`. | Next prompt. |
| Kimi Code CLI | Use `turn_end` for automatic checks. | Next prompt. |
| Grok Build 1.0.92 | Same-turn context after a native `search_replace` edit. | Hook stderr. The tested session delivered no turn-end report to the model. |
| Gemini CLI | Same-turn context after `write_file` or `replace`. | Next prompt. |
| Antigravity CLI, App, and IDE | Same turn, at the next model request after a file edit. | Next prompt. |

By default, a failed check lets the turn finish. For Codex, Claude Code, and
Copilot, the warning at turn end is for the user or event stream. The model
sees the report when you send the next prompt in the same project. The
terminal output of a headless run may omit the UI warning. See the
[integration guides](../plugins/) for agent-specific hooks and setup.

## Act on a turn-end failure

With [Latch v0.1.3 or later](https://github.com/BarakChamo/latch/releases/tag/v0.1.3),
add this top-level option to `latch.json`.

```json
{
  "turn_end_feedback": "continue_once"
}
```

Keep your existing check definitions or package scripts. A supported agent
automatically receives the failure and gets one chance to act on it,
without another message from you. When the agent stops again, Latch reruns
the turn-end checks against the start of the turn and reports the result as
in `report` mode, so a passing repair is silent and a remaining failure
reaches the next prompt. OpenCode and Pi end the turn after continuing and
skip this recheck. The default `report` mode lets the turn finish as usual.

| Harness | How the model sees the failure |
| --- | --- |
| Claude Code | Native Stop hook context keeps the current turn open without a separate user prompt. Claude makes another model request to act on the report. |
| OpenCode v2 and Pi | The extension adds its report to session context and resumes the current execution. |
| Codex and Copilot CLI | The host creates a continuation prompt from the stop-hook response. |
| Cursor CLI with workspace hooks | With Latch v0.1.9 or later, interactive sessions receive the report as one automatic follow-up. |
| Gemini CLI and Antigravity | The harness's continuation hook passes the failure to the agent, which continues once. |
| Grok Build | With Latch v0.1.4 or later, the Stop hook supplies the failure and Grok continues once in the same turn. |
| Kimi Code CLI | In 2.7.2, the interactive CLI and persistent ACP sessions delivered the failure and continued once. `kimi -p` finished without continuing. Use `report` for next-prompt feedback in that mode. |
| OpenHands CLI and local Agent Canvas | The Stop hook denies completion once and supplies the failure as feedback. |

Verified in live Codex, Claude Code, and Copilot CLI sessions, and in real
OpenCode v2, Pi, OpenHands CLI, local Agent Canvas, Grok Build, and Kimi
Code CLI sessions with scripted models.

A model needs another request to act on a report produced after its final
response. Use `after_edit` to attach feedback to an existing tool result
while the agent is still working. OpenCode v1 uses its default delivery. For sessions without automatic continuation, the agent
can call `run_turn_end` before responding.

[Claude Code Stop hooks](https://code.claude.com/docs/en/hooks#stop-decision-control) ·
[Codex Stop hooks](https://learn.chatgpt.com/docs/hooks#stop) ·
[Copilot stop hooks](https://docs.github.com/en/copilot/reference/hooks-reference#agentstop--subagentstop-decision-control)

## Hosted sessions

Start with the [Cloud sessions guide](https://barakchamo.github.io/latch/docs/cloud/)
to choose a setup for your provider. With Latch 0.1.6 or later, run the
setup command in your checkout. It adds hooks alongside existing settings.

| Harness | Automatic hook setup and evidence |
| --- | --- |
| Codex Cloud | Managed orchestration accepts admin-configured Global MCP hooks. Latch ships command hooks, so use `latch run turn_end` directly in the checkout or in CI. Running Codex CLI in a VM you control uses the local setup. |
| Claude Code cloud | Run `latch install cloud claude` and commit `.claude/settings.json`. Verified in single-repository sessions outside Claude Projects. Edit failures reach the agent immediately. Turn-end failures reach it on the next prompt or automatically with `continue_once`. |
| GitHub Copilot cloud agent | Run `latch install cloud copilot` and commit `.github/hooks/latch.json` to the default branch. Linux fixture passed. GitHub denied cloud agent access for the test account or repository, so hosted feedback is unverified. |
| OpenHands Cloud and Canvas | Run `latch install cloud openhands` and commit `.openhands/hooks.json` for a hosted workspace. The native plugin works in local Canvas. Hosted feedback is unverified. |

For OpenCode, Pi, Kimi Code, and Grok Build, install the shipped integration
where the agent process and checkout run. Managed-service reports remain
unverified. Kimi’s remote-tool mode runs hooks beside the local CLI, so it
does not validate a remote checkout from your local hooks.

[Codex Cloud hook limits](https://learn.chatgpt.com/docs/hooks#hooks-with-cloud-orchestration) ·
[Claude cloud settings](https://code.claude.com/docs/en/settings#settings-in-cloud-sessions) ·
[Copilot Cloud hooks](https://docs.github.com/en/copilot/reference/hooks-reference) ·
[OpenHands repository hooks](https://docs.openhands.dev/openhands/usage/customization/hooks) ·
[Kimi hook location](https://moonshotai.github.io/kimi-code/en/customization/hooks)

## Package script discovery

You can skip `latch.json` when Latch discovers the checks you want under the
names below. `latch run` looks in the command working directory. Hooks use the
nearest directory, up to the Git worktree root, that contains `latch.json`, or
else `package.json` or `pyproject.toml`, so a session started in a subdirectory
still checks the project. The project is chosen when you send a prompt. An
agent that changes directory during a turn does not switch to another config.
If it ends the turn in a different checkout, Latch says that checkout's checks
did not run.
For a command in any language, add it to [`latch.json`](#configuration).

| Event | JavaScript and TypeScript in `package.json` | Python in `pyproject.toml` |
| --- | --- | --- |
| `after_edit` | `scripts["hook:afteredit"]` | `[project.scripts]` entry named `hook-afteredit` |
| `turn_end` | `scripts["hook:turnend"]` | `[project.scripts]` entry named `hook-turnend` |

For JavaScript, Latch chooses npm, pnpm, Yarn, or Bun using `packageManager`, then the local lockfile. A package with neither uses the nearest one above it in the Git worktree, such as a workspace root's. The default is npm. For Python, define the names as console entry points in a packaged uv project. Latch calls them with `uv run`. See the runnable [TypeScript](../examples/typescript/) and [Python](../examples/python/) projects. If you already run a command such as `uv run pytest`, you can put that command directly in `latch.json`.

## Configuration

Run this from the project directory with [Latch v0.1.2 or later](#install-the-cli).

```sh
latch config init
```

Without the CLI, use `npx latch-hooks config init`. The command writes checks
for the linters and tests the project already uses, prints them, and offers to
run them once to show how long each takes. An agent asked to "set up Latch" also
times them, keeps the fast ones, and looks for any the command missed. If `latch.json` already exists, the command leaves it in place.
[What it looks for](https://barakchamo.github.io/latch/docs/configuration/#create-a-config).
For offline validation, copy [`latch.schema.json`](../latch.schema.json) next to the
config and set `"$schema": "./latch.schema.json"`.

```json
{
  "defaults": { "failure_output": "tail", "tail_lines": 12 },
  "hooks": {
    "after_edit": [
      { "commands": [["npm", "run", "lint"]] },
      { "extensions": ["md", "mdx"], "commands": [["npm", "run", "lint:md"]] }
    ],
    "turn_end": { "commands": [["npm", "test"]] }
  }
}
```

- An event accepts one object or an array. Matching objects run in order.
- `paths` matches Git-worktree-relative globs. `extensions` matches filename suffixes. When both are set, one changed file must satisfy both filters for the object to run.
- Global `defaults` apply unless an object overrides them. Discovered scripts run after explicit objects, with JavaScript before Python, and inherit the global defaults.
- By default, `when` is `workspace_changed`, `on_success` is `silent`, and `on_failure` is `collect`. Use `always` to run unfiltered checks without changes, `output` to show passing output, or `stop` to stop the current command list on its first failure.
- `timeout` limits each command to a number of seconds. Hooks and plugin tools default to 100. `latch run` has no default, so slow suites can finish in CI. The commands of one hook also share 100 seconds, because harnesses stop the whole hook after 120. The report names any command that did not run. To allow more, raise the harness hook limit and set `timeout` to the total you need, since the longest `timeout` in the hook becomes the shared limit. At the deadline Latch stops the command, including processes it started on macOS and Linux, and reports it as failed. Latch also stops the running command when the harness stops Latch.
- `parallel: true` starts one hook's commands together (since v0.4.0). Reports keep the configured order, and `on_failure` does not apply.
- `failures` shows only failures that are new since the last run, turn, session, or saved baseline (since v0.5.0). The default is `all`. [How it works](https://barakchamo.github.io/latch/docs/configuration/#report-only-new-failures)
- The argument `{changed_files}` becomes the changed files that match the hook, such as `["npx", "eslint", "{changed_files}"]` (since v0.4.0). When the changes are unknown, as in `latch run`, it becomes `.`. [Details](https://barakchamo.github.io/latch/docs/configuration/#check-only-the-changed-files)
- Set an event to `[]` to disable it, including discovery. Set `"hooks": {}` to disable both events.
- Top-level `"agent_hint": true` tells the agent once per session which commands Latch runs and when, that silence means none failed, and whether to leave them to Latch. The hint is built from the resolved config and arrives with the first prompt on harnesses that deliver prompt context, all shipped integrations except Cursor and Grok Build. It is off by default.
- Top-level `"nested": ["packages/*"]` lets directories that match those project-relative globs add checks from their own `latch.json`. See [Nested configs](#nested-configs). It is off by default.
- Hooks apply config changes made during a turn from the next prompt. Until then, they run nothing and report that the config changed. This covers `latch.json`, `scripts` and `packageManager` in `package.json`, and `[project.scripts]` in `pyproject.toml`. Other manifest changes, such as a new dependency, do not hold checks.
- Hook commands run with `AGENT=1`, unless `AGENT` is already set, so tools such as Bun print shorter diagnostics. `latch run` does not set it.

### Nested configs

In a monorepo, a package can keep its checks in its own `latch.json`. The
root file must allow the directory first:

```json
{
  "nested": ["packages/*", "apps/*"],
  "hooks": { "turn_end": { "commands": "npm run lint" } }
}
```

- When a changed file is inside an allowed directory that has a `latch.json`, hooks also run that file's checks, after the root's. A file belongs to its nearest such directory only.
- Nested commands run in their directory, and nested `paths` globs are relative to it. Each directory runs once per event, in path order, however many of its files changed.
- A `latch.json` outside the `nested` list never runs. Latch does not search the repository: it looks upward from each changed file, so ignored folders and submodules are never read.
- The root file owns `turn_end_feedback`, `agent_hint`, and `nested`. A nested file's values for them are ignored.
- A nested config changed during a turn is held back until the next prompt, by the same rule as the root's.
- An invalid nested config is reported by its folder. The root's and other folders' checks still run.
- Nested checks need a known list of changed files. When Latch cannot compare the workspace, only the root checks run. `latch run` and the MCP `run_turn_end` tool use the config of the directory they run in, so run them inside a package for its checks.
- Failure reports name the directory, such as `command 2 ("npm") in packages/api failed`.

[Runnable monorepo example](../examples/monorepo/)

### Command syntax

| Use | Example value for `commands` |
| --- | --- |
| One command as text (v0.1.5+) | `"bun run lint"` |
| Several commands in order | `[["make", "lint"], ["make", "test"]]` |

Strings use POSIX shell-style quotes and escapes to split arguments. For
example, `"node check.js 'file with spaces.ts'"` passes the filename as one
argument. Latch launches the executable directly. For pipes, redirects, or
expansion, invoke a shell explicitly, such as
`[["sh", "-c", "make lint && make test"]]`.

Nested arrays can contain one or more commands. Flat arrays are invalid. `commands: []` adds no explicit commands and keeps
discovery enabled.

## Install the CLI

Follow the [CLI installation guide](https://barakchamo.github.io/latch/docs/cli/#install-the-cli)
for standalone downloads, npm tarballs, and Cargo. Run `latch --version`
to confirm your install.

## Commands and saved logs

| Command | What it does |
| --- | --- |
| `latch run after_edit` | Run edit checks immediately. |
| `latch run turn_end` | Run turn-end checks immediately. Add `--time` to see how long each took (since v0.6.0). |
| `latch status` | Show the resolved checks and recent hook activity without running anything. |
| `latch explain after_edit` or `latch explain turn_end` | Show the commands, settings, and filters Latch resolved. |
| `latch output <log-or-id> [--grep <text>]` | Replay or search a saved failure from its project or a folder inside it. |
| `latch output --prune` | Remove expired saved output across projects. |
| `latch baseline` | Run every check once and save its failures as known, for the `failures` setting (since v0.5.0). |
| `latch config init` | Create a `latch.json` in the current directory with checks for the linters and tests the project already uses. |
| `latch install <harness>` or `latch install cloud <harness>` | Add [workspace hooks](https://barakchamo.github.io/latch/docs/plugins/) or [cloud hooks](#hosted-sessions). |
| `latch --help` | List the available commands. |

Manual runs bypass the Git change gate and file filters. Successful runs exit `0`, check or configuration failures exit `1`, and invalid CLI arguments exit `2`.

Hooks and plugin tools can shorten failure output. Set `failure_output` to `compact` (default, diagnostic lines), `excerpt` (the start of each stream), `tail` (last lines of each stream), or `rtk` (uses an independently installed [RTK](https://github.com/rtk-ai/rtk)). If the report includes a `Saved log` path, open the file directly or use `latch output` from that project or a folder inside it.

Where the plugin exposes Latch tools, ask your agent to call `latch_status` to see what ran, `setup_checks` to create `latch.json` (since v0.5.0), `run_turn_end` to run checks now, or `search_output` with the saved log path and a literal query to recover omitted lines.

## Troubleshooting

- **The agent asks you to sign in.** Use `codex login`, `claude auth login`, or `copilot login` for the corresponding CLI and start a new session.
- **Nothing ran.** Make sure the plugin is enabled, start a new session in your project, and make a real change with the agent’s file-edit tool. In Codex, review hook trust in `/hooks`. An unchanged edit or read-only turn usually skips validation.
- **Headless Copilot runs no checks.** `copilot -p` silently skips plugin hooks in an untrusted folder. Trust the folder first, or pass `--trust-folder`.
- **The check is still quiet.** Passing checks are silent by default. Use `latch explain <event>` with the standalone CLI to confirm the script or command is configured.
- **The command could not start.** Install the project dependencies and make sure the runner is on the agent’s `PATH`. For Copilot tool discovery, run `copilot mcp list` and look for `latch`.
- **Running in a hosted session.** Automatic checks depend on the host loading the plugin or command hooks. You can run the CLI directly from the checkout or in CI.
