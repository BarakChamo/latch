---
name: latch-checks
description: Latch runs this project's lint and test commands automatically after file edits and at the end of each turn. Silence means the checks passed. Failures arrive as hook output starting with "Latch checks failed." Use when deciding whether to run project checks yourself or when a Latch failure appears.
---

# Latch checks

- Do not rerun a check to confirm that it passed. No Latch output means it passed.
- Fix what a failure reports, then continue. Latch checks the change again.
- When a report omits output, run `latch output <path> --grep <text>` with its saved log path.
- To check the turn without editing, run `latch run turn_end`.
