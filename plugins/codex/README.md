# Latch for Codex

Install from the project’s GitHub marketplace:

```sh
codex plugin marketplace add BarakChamo/latch
codex plugin add latch@latch-tools
```

The plugin downloads Latch on first use for macOS and glibc Linux on ARM64 and x64.

Start Codex from the directory containing your project's
[Latch configuration or package scripts](https://github.com/BarakChamo/latch#configure-checks).
Review and trust the plugin hooks in Codex using `/hooks`. Use one installation
method per project.

After updating Latch, refresh the installed plugin and review the new hook
definitions in `/hooks`.

| Codex event | Latch behavior |
| --- | --- |
| `UserPromptSubmit` | Snapshot the Git worktree by session and turn. Deliver a saved failure report once. |
| `PreToolUse` | Capture the Git baseline when any edit check uses `workspace_changed` or a path filter. |
| `PostToolUse` | When `after_edit` is configured, run its checks after `apply_patch`, or a `Bash` command that changed the workspace. Attach the output as model context. |
| `Stop` | Compare with the baseline from the start of the turn. Skip unchanged worktrees and run checks on changes or when a comparison is unavailable. |
| `Interrupt` | Discard that turn's baseline. |

Snapshots cover the entire Git worktree. Checks run from the Codex event's
working directory. Snapshots include tracked
paths reported by Git and untracked, nonignored files. They compare net
content changes, including preexisting dirty files that change again.
Projects without Git or without a commit still run their checks at stop.
Snapshots are stored under
`$CODEX_HOME/latch/baselines-v1` (default `~/.codex` for `CODEX_HOME`) and
removed on interrupt or after seven days.

Latch also runs the checks if the Git index can hide edits, such as when
paths are marked assume-unchanged or skip-worktree.

Successful checks are quiet by default. In the default mode, Latch reports
the diagnostics and lets the turn finish. The next prompt in the same session and working
directory receives the saved failure once. The stop and post-tool hooks
allow up to 120 seconds for validation.

To create a `latch.json`, ask your agent to "set up Latch". It calls the
bundled `setup_checks` tool, times the checks, and keeps the fast ones.

The bundled `run_turn_end` tool runs the same checks on demand. It takes the project’s absolute
path and returns failure diagnostics as a tool result visible to the agent.
Codex may ask for approval because the configured commands can modify files.
See the [configuration reference](https://github.com/BarakChamo/latch#configure-checks) for defaults,
per-hook overrides, and output policies.
