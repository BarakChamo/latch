# Harness plugins

Install from GitHub through your agent’s plugin manager. The plugin
downloads and verifies the Latch CLI on first use. For offline setup,
the macOS and Linux archives include the CLI and plugins.
[Installation instructions](../README.md#install-a-plugin)

The CLI handles project configuration, runs the commands, and takes the
workspace snapshots. Each plugin connects its harness's events to the CLI and
returns results in the format that harness's hooks expect.

The guides below cover the source plugins and their hook mappings.

- [Codex](codex/README.md)
- [Claude Code](claude-code/README.md)
- [GitHub Copilot CLI](copilot/README.md)
- [OpenCode](opencode/README.md)
- [Pi](pi/README.md)
- [Grok Build](../README.md#grok-build)
- [OpenHands](openhands/README.md)
- [Kimi Code CLI](kimi/README.md)
- [Cursor](https://barakchamo.github.io/latch/docs/plugins/#cursor)
- [Gemini CLI](../README.md#gemini-cli)
- [Google Antigravity CLI, App, and IDE](../README.md#google-antigravity)

## Local hook adapters

Run the command from the project with [the CLI installed](../docs/usage.md#install-the-cli).

| Agent | Setup |
| --- | --- |
| Cursor CLI | `latch install cursor` with Latch v0.1.9 or later |
| Devin CLI (preview) | `latch install devin --preview` |
| Kiro CLI V3 (preview) | `latch install kiro --preview` |

The preview adapters have automated protocol tests. See [hooks and feedback](../docs/usage.md#hooks-and-feedback) for the common lifecycle and where reports appear.
