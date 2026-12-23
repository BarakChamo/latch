# Latch documentation outline

| Page | What it should answer |
| --- | --- |
| Introduction | What Latch is, which harnesses it supports, and when checks run. |
| Quickstart | How to install the plugin for each agent, choose checks by asking the agent or running `config init`, and confirm the first check ran. |
| Package scripts | Which JavaScript and uv script names Latch discovers, how it chooses a runner, and where to find runnable examples. |
| Harness plugins | How to install and manage each plugin, what the Latch line in Claude Code shows, how to call the tools from chat, and which commands a harness launches. |
| Configuration | How to create a config and choose fast checks, how `latch.json` merges with discovery, how filters and nested configs work, and how to report only new failures. |
| Hooks and feedback | Which edits trigger checks, how Git baselines handle dirty worktrees, and where each harness shows diagnostics. |
| Cloud sessions | Which hosted environments can run Latch, how to set each one up, and what has been verified. |
| CLI reference | How to run and inspect checks from a terminal and interpret exit codes. |
| Troubleshooting | How to diagnose missing runners, skipped hooks, missing tools, and missing reports. |
