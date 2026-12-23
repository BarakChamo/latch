---
name: latch-checks
description: Latch can run this project's lint and test commands automatically after file edits and at the end of each turn. Failures arrive as hook output starting with "Latch checks failed." Silence is a pass only for checks that `latch_status` shows are configured. Use when deciding whether to run project checks yourself or when a Latch failure appears.
---

# Latch checks

- Call `latch_status` once before relying on Latch. It covers an edit only when an event lists `commands` and its `paths` and `extensions` match the file, or when the file is in a `nested` folder with its own checks.
- If the project has no checks and the user wants Latch, call `setup_checks` and follow the steps it returns: time each check, keep the fast ones, and add any it missed. It keeps an existing `latch.json`.
- If nothing covers the edit, or you cannot confirm it, run the project's checks yourself.
- For covered edits, do not run a check, `latch run`, or the `run_turn_end` tool to verify them. No Latch output means none of those checks failed.
- If Latch says it held or did not run checks, treat them as not run.
- Running a check to investigate is fine, such as a test that already fails before you edit.
- Fix what a failure reports, then continue. Latch checks the change again.
- "Still fails, with no new failures" means the check fails only as it did before. Leave those failures unless the user asks, and do not call the check passing.
- Do not run `latch baseline` to hide failures. Run it only when the user asks.
- When a report omits output, run `latch output <path> --grep <text>` with its saved log path.
