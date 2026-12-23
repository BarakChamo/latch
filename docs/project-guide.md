# Project guide

Template-Version: 1

## Stack

- Rust 2024 with a declared minimum of 1.88. Development uses rustup stable and Cargo.
- npm 11 runs the development scripts and installs Ajv, which validates the JSON Schema. The CLI uses Serde for JSON and the Rust MCP SDK for its local stdio tool.
- `tenets.json` selects the Rust profile for the repository. Releases target macOS and Linux on ARM64 and x64, and Windows on x64.

## Commands

| Command | Use |
| --- | --- |
| `npm ci` | Install locked development tooling |
| `cargo run --locked -p latch -- --version` | Check the CLI version during iteration |
| `npm run build:rust` | Build the Cargo workspace |
| `npm run check` | Full acceptance gate covering formatting, Clippy, Cargo tests, JSON Schema validation, and the version bump |
| `npm run bump -- <version>` | Move every manifest and install link to a new version |
| `npm run fmt` | Apply Rust formatting |
| `npm run package:release -- <target-or-npm>` | Stage packages and archives as described in the release guide |
| `npm run package:npm-cli -- <directory>` | Pack the `latch-hooks` npm package from one release's platform tarballs |
| `npm run test:plugin-installer` | Test the plugin launchers and their installer |
| `npm run test:release -- <target>` | Verify the native archive and install the npm tarballs for the current platform |
| `npm run test:live -- <local-release.tar.gz>` | Verify bundled plugins in signed-in harness sessions |
| `npm run test:extensions -- <local-release.tar.gz>` | Verify OpenCode and Pi using their CLIs and a scripted localhost model |
| `latch output <id> [--grep <text>]` | Recover a failed command's saved stdout and stderr from its project |
| `latch output --prune` | Remove expired output files across projects for the current user |

## Workspace map

| Path | Family | Responsibility |
| --- | --- | --- |
| `crates/latch` | App | Owns the `latch` binary and project command execution |
| `plugins/` | Integration | Harness plugin manifests and hook wiring |
| `examples/` | Examples | Runnable TypeScript and Python projects |
| `distribution/` | Distribution | npm launcher and native release packaging |
| `apps/docs/` | App | Static Fumadocs site with its own npm lockfile and build |

Cargo owns Rust crate membership and dependencies. The workspace has one private
crate, `latch`, with no inter-crate dependencies. The root `package.json` holds the
development scripts and is also the manifest that Pi and OpenCode load when they
install Latch from GitHub.

## Shared primitives

- Rust's `std::result::Result` and `assert!` are available from the standard library.
- The configuration boundary uses `serde_json::from_slice` and validates command arguments before execution.

## Tests

- Use Cargo's test harness. Unit tests live with their source in `#[cfg(test)]` modules.
- `claude plugin test plugins/claude-code` runs the tests of the line above the Claude Code prompt, and `claude plugin validate plugins/claude-code` checks that Claude Code will load it. Both need Claude Code, so CI does not run them.
- Local integration tests live in `crates/latch/tests/*.rs`. Tests that launch `sh` run on Unix.
- Pull requests run `npm run check` on Ubuntu and macOS without harness credentials. Release builds also run the Cargo tests on Windows.
- The [release guide](releasing.md#verify-a-real-harness-session) covers the archive smoke test and the opt-in live harness test.

## Documentation map

- Rust file preambles use a brief module-level `//!` comment explaining responsibility and context.
- Tenets templates live in `.agents/skills/tenets/templates/` and `.agents/skills/tenets-plan/templates/`.
- Package contracts live in workspace READMEs. The plugin boundary is documented in `plugins/README.md`.
- User-facing topic pages live in `apps/docs/content/docs/`, planned in the [documentation outline](outline.md).
- ADRs and the learnings inbox are pending.

## Vocabulary

- A harness is the host that runs a coding agent. A hook is its callback for a lifecycle event.
- A turn is one agent response cycle. A tool is an operation the agent can invoke directly.
- The dedicated glossary is pending.

## Data and runtime

- `latch.json` in the command working directory owns explicit command lists, hook defaults, and per-hook path filters. The editor contract is [`latch.schema.json`](../latch.schema.json), which ships in the native archive and npm wrapper. Local `package.json` and `pyproject.toml` own discovered script definitions.
- Git and per-file SHA-256 fingerprints supply changed paths for harness hooks. Untracked embedded checkouts have their own Git boundary.
- Baselines are disposable state in `latch/baselines-v1` under each harness's config directory and are scoped by session and canonical project root, the nearest config directory within the Git worktree. A prompt chooses that root, and `latch/pending-v1` records it by session and checkout so later events in the turn keep it. Codex, OpenCode, and Pi also key by turn. On hosts that accept a Stop without a prompt, each Stop replaces the turn baseline with the contents it compared, so a repeated Stop checks only later changes.
- Edit baselines use a sibling directory and are consumed after the edit or discarded at a turn boundary.
- Pending turn-end failure reports are stored in `latch/pending-v1` by session and project root until the next prompt consumes them, beside a prompt-time config fingerprint that withholds config changed mid-turn and the list of nested config directories held back for the same reason. The same directory holds the turn baseline that a `continue_once` follow-up's Stop rechecks against, and the once-per-session `agent_hint` marker.
- The once-per-project notice about missing checks is remembered in `latch/status-v1` under the user state directory.
- For the `failures` setting, `latch/known-v1` under the user state directory keeps hashes of each check's last output lines and saved baseline by directory, and a `.failures` directory in `latch/pending-v1` keeps what each session and turn started from. Both hold one file per check, or per changed file for `{changed_files}`, so concurrent hooks do not overwrite each other. `known/lines.rs` separates failure lines from quoted source and noise, and its `outputs.json` holds the recorded tool output it is tested against, which [`record.py`](../distribution/tool-output/record.py) writes. Output text is not stored in either.
- For the line above the Claude Code prompt, `latch/activity-v1` under the harness's config directory keeps one JSON file per session with running checks, the latest result and first error line of each check, and the session's counts. `activity.rs` writes it and `plugins/claude-code/hooks/band.tsx` reads it, so change both together.
- Hooks prune entries older than seven days in `baselines-v1`, `pending-v1`, and `activity-v1` hourly.
- OpenHands, Kimi Code, and the Devin and Kiro previews defer reports to the next prompt. Their Stop hooks only run after a foreground prompt registered a baseline. OpenHands keeps independent reports when multiple edits fail in the same turn.
- Failure previews that omit output keep both original streams in one readable `r-<id>.log` file under `latch/output-v1` in the user state directory. The cache is scoped to the canonical command directory. CLI and MCP lookup accept the saved path, filename, or ID, from that directory or one inside it. Reads reject expired entries, saves enforce per-project limits, and CLI and MCP activity periodically sweeps expired files across projects.

## Change delivery

- The repository starts on `main`. The [release guide](releasing.md) covers versioning and publication.

## Rule addenda and recorded deviations

None recorded.
