# Latch for Claude Code

Install from the project’s GitHub marketplace:

```sh
claude plugin marketplace add BarakChamo/latch
claude plugin install latch@latch-tools
```

Start a new session in your project. The plugin downloads Latch on first
use for macOS and glibc Linux on ARM64 and x64.

Use one installation method per project.

| Claude Code event | Latch behavior |
| --- | --- |
| `UserPromptSubmit` | Capture a Git baseline keyed by session ID. Deliver a saved failure report once. |
| `PreToolUse` | Capture the Git baseline when any edit check uses `workspace_changed` or a path filter. |
| `PostToolUse` | When `after_edit` is configured, run its checks after `Edit`, `Write`, `MultiEdit`, or `NotebookEdit`, or a `Bash` command that changed the workspace. Attach the output as model context. |
| `Stop` | By default, compare the worktree with the baseline from the start of the turn. Run the commands if it changed or when a comparison is unavailable. |
| `StopFailure` / `SessionEnd` | Discard any pending baseline. |

Latch compares Git-visible files across the worktree, including untracked,
nonignored files. It resolves [checks](https://github.com/BarakChamo/latch#configure-checks) from the
hook event's working directory. Baselines live in
`$CLAUDE_CONFIG_DIR/latch/baselines-v1`, with `~/.claude` as the default
config directory.

Latch also runs the checks if the Git index can hide edits, such as when
paths are marked assume-unchanged or skip-worktree.

Successful checks are quiet by default. In the default mode, Latch reports
the diagnostics and lets the turn finish. The next prompt in the same session and working
directory receives the saved failure once. The stop and post-tool hooks
allow up to 120 seconds for validation.

With the [opt-in follow-up](../../docs/usage.md#act-on-a-turn-end-failure),
Claude receives a failed check as native Stop hook context. It can act before
the turn settles, without another prompt from you.

One line above the prompt shows running checks, results, and failures that wait
for you. `hooks/band.tsx` draws it from `latch/activity-v1` in the config
directory. Run `/latch-band` to turn it off or on.
[What it shows](https://barakchamo.github.io/latch/docs/plugins/#the-latch-line-in-claude-code)

To create a `latch.json`, ask your agent to "set up Latch". It calls the
bundled `setup_checks` tool, times the checks, and keeps the fast ones.

The bundled `run_turn_end` tool runs the same checks on demand. It takes no
arguments and returns failure diagnostics as a tool result visible to the agent.
See the [configuration reference](https://github.com/BarakChamo/latch#configure-checks) for defaults,
per-hook overrides, and output policies.
