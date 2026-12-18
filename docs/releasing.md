# Releasing Latch

Keep the version in `crates/latch/Cargo.toml`, the root and distribution npm
manifests, and the harness plugin manifests aligned. Update `Cargo.lock` and
`package-lock.json` when the version changes. Then run
`npm run package:release -- cloud` to regenerate the docs site's cloud hook
downloads from the templates in `crates/latch/src/install/cloud/`. The
packager verifies the versions and those downloads before creating artifacts.

## Build the artifacts

Run the **Package release** workflow or push a matching `v<version>` tag.
The workflow runs Cargo tests and prepares archives and npm tarballs for
macOS and Linux on ARM64 and x64, and Windows on x64. Linux builds use glibc.
Before upload, each platform job installs both npm tarballs into a temporary
prefix and checks version output, a passing check, and a failed check. It also
verifies the platform tarball and standalone archive checksums and runs the extracted binary.

To build artifacts locally, use your Rust host triple in place of
`aarch64-apple-darwin`.

```sh
cargo build --release --locked -p latch --target aarch64-apple-darwin
npm run package:release -- aarch64-apple-darwin
npm run package:release -- npm
npm run test:release -- aarch64-apple-darwin
```

Each native archive includes the CLI, marketplace catalogs, and harness
plugins. The archive and npm wrapper both include `latch.schema.json`. A
SHA-256 checksum accompanies the archive. On macOS and Linux, the archive also contains an installer and a copy of Latch inside
each plugin. The release smoke test verifies hooks and MCP startup with
the standalone CLI absent from `PATH`.

## Cut a GitHub release

Run `npm run check` and build the docs before tagging the source. Build and
smoke-test the release assets from that commit. If hosted runners are
unavailable, use native or emulated runners locally and list the tested
platforms in the release notes.

Create a GitHub release on the matching `v<version>` tag. Attach the tested
archives, npm tarballs, platform checksums, and the
`<os>.<arch>.gemini-extension.tar.gz` files. Keep the release as a
draft until the assets are in place. The quickstart links
to the latest release. Access to a release follows the repository’s
visibility.

## Publish the plugin marketplace

The default branch contains the GitHub marketplace catalogs and the
self-contained launchers for Codex, Claude Code, and Copilot CLI. After
bumping the version in the manifests, regenerate the launchers with:

```sh
node distribution/package-marketplace.mjs --refresh-launchers
npm run test:plugin-installer
```

Publish the matching GitHub release before pushing a version update to
`main`. The launchers download and verify the corresponding binary. Verify
the default-branch commands in clean profiles with no Latch on `PATH`.

```sh
npm run test:live -- dist/latch-0.1.11-aarch64-apple-darwin.tar.gz --marketplace
npm run test:extensions -- dist/latch-0.1.11-aarch64-apple-darwin.tar.gz --marketplace
```

Run the [published plugin smoke workflow](https://github.com/BarakChamo/latch/actions/workflows/plugin-release-smoke.yml)
after publishing the release and pushing `main`. It installs Gemini and
Antigravity from their public URLs in clean profiles.

## Verify a real harness session

With the native archive built and signed-in harness CLIs on your `PATH`, run
the live test. Omit `--harness` to test Codex, Claude Code, and GitHub
Copilot CLI together, or repeat the option to select multiple harnesses.

```sh
npm run test:live -- dist/latch-0.1.11-aarch64-apple-darwin.tar.gz
npm run test:live -- dist/latch-0.1.11-aarch64-apple-darwin.tar.gz --harness copilot
```

Antigravity runs only when named, because its sign-in lives in the system
keychain and cannot be copied into a temporary profile. Sign in once to a
dedicated home with file token storage, then point the test at it. Each run
copies that sign-in into a throwaway home and never installs into yours.

```sh
mkdir -m 700 -p ~/.latch-smoke/agy
HOME=~/.latch-smoke/agy AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 agy login --no-browser
LATCH_SMOKE_AGY_HOME=~/.latch-smoke/agy npm run test:live -- dist/latch-0.1.11-aarch64-apple-darwin.tar.gz --harness antigravity
```

The test installs the plugin in temporary directories, sends a
synthetic Git fixture to the selected harness services, and checks that
one edit runs both checks once in order and surfaces both failure diagnostics.
To verify that a model actually sees an opt-in turn-end failure and that
the checks run once, add `--continue-on-failure` to the live test. The
fixture uses a diagnostic marker that appears only in the check output.
For Copilot, it checks the continuation prompt and verifies an assistant
response followed.

The test also retrieves a line that the compact preview omitted.
It also checks that an explicit plugin tool call returns its output.
Codex uses a temporary copy of its file-based credentials
when available. The test removes its temporary files on exit.

### OpenCode and Pi

Install OpenCode and Pi 1.5.2 on your `PATH`, then run:

```sh
npm run test:extensions -- dist/latch-0.1.11-aarch64-apple-darwin.tar.gz
```

The test runs both real CLIs against a scripted localhost model with
temporary profiles. It verifies that no-op edits skip checks, changed
edits report diagnostics in the same turn, and a turn-end failure is
available on the next prompt without an extra model call. It also invokes
the bundled MCP tool and verifies its failure reaches the model.
Run it with the v1 CLI (1.18.31 or 1.19.6) and again with the v2 CLI
(2.3.2) to verify both plugin APIs. Pass `opencode` after the archive to
run just that harness.

## Publish to the npm registry

The public CLI package is `latch-hooks`. Gather the five platform tarballs
and their checksums from the same GitHub release. The packager verifies
the checksums and includes all five binaries in one npm package.

```sh
npm run package:npm-cli -- dist
npm publish dist/latch-hooks-0.1.11.tgz
```

Verify the published package with `npm install -g latch-hooks` and
`latch --version`. A first publish can take several minutes before the
registry serves the version and its tarball through the install command.
The scoped platform artifacts are used by GitHub Releases and plugin launchers.

The npm build also emits `barakchamo-latch-agent-plugins-0.1.11.tgz`, a
separate Pi and OpenCode package. Publishing it to npm with public access
makes its `pi-package` keyword discoverable in the
[Pi package gallery](https://pi.dev/packages). Publish the corresponding
GitHub release assets first so the plugin launcher can download the CLI.

## Distribute the plugins

On macOS and Linux, extract the native archive and follow the
[plugin installation instructions](../README.md#install-a-plugin). Keep the folder
in place.

The source, npm, and Windows options require the CLI on the harness's
`PATH`. See the [OpenCode](../plugins/opencode/README.md) and
[Pi](../plugins/pi/README.md) guides for their plugin setup.

| Harness | Marketplace file | Installation |
| --- | --- | --- |
| Codex | `.agents/plugins/marketplace.json` | Add the Git repository with `codex plugin marketplace add`, run `codex plugin add latch@latch-tools`, then review hooks in `/hooks`. |
| Claude Code | `.claude-plugin/marketplace.json` | Add the repository with `claude plugin marketplace add`, then run `claude plugin install latch@latch-tools`. |
| GitHub Copilot CLI | `.github/plugin/marketplace.json` | Add the repository with `copilot plugin marketplace add`, then run `copilot plugin install latch@latch-tools`. |
| Gemini CLI | Platform extension archive on GitHub Releases | Run `gemini extensions install https://github.com/BarakChamo/latch`. Keep a single asset with each `<os>.<arch>.` prefix so Gemini selects the extension. |
| Google Antigravity CLI | `plugins/antigravity/plugin.json` | Run `agy plugin install https://github.com/BarakChamo/latch/tree/main/plugins/antigravity`. |
| Cursor | `.cursor-plugin/marketplace.json` | Add the repository with `agent plugin marketplace add`, then install Latch from `/plugin`. For the public marketplace, submit the repository to Cursor for review. |

The hook-enabled Codex plugin uses repo or manual distribution. OpenAI's
public plugin directory requires lifecycle hooks to be removed before
submission. [OpenAI plugin submission requirements](https://developers.openai.com/plugins/deploy/submission).
