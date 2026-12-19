---
name: latch-checks
description: Latch runs this project's lint and test commands automatically after file edits and at the end of each turn. Silence means the checks passed. Failures arrive as hook output starting with "Latch checks failed." Use when deciding whether to run project checks yourself or when a Latch failure appears.
---

# Latch checks

- Do not run a check, `latch run`, or the `run_turn_end` tool to verify your own edits. No Latch output means the checks passed.
- Running a check to investigate is fine, such as a test that already fails before you edit.
- Fix what a failure reports, then continue. Latch checks the change again.
- When a report omits output, run `latch output <path> --grep <text>` with its saved log path.
