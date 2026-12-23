# Releasing Latch

A version tag on a release pull request builds, tests, and publishes it, then
merges it. The [Package release](https://github.com/BarakChamo/latch/actions/workflows/package-release.yml)
workflow does the work.

## Release a version

1. On a branch from `main`, run `npm run bump -- <version>` and commit the result.
   It updates the crate, lockfiles, manifests, plugin launchers, install links,
   and the docs site's cloud hook downloads.
2. Run `npm run check`, build the docs, and [verify real harness sessions](#verify-a-real-harness-session).
3. Open a pull request to `main`. **Its description becomes the release notes**,
   so write it for people who use Latch.
4. Tag the pull request's latest commit and push the tag. This publishes the release.

```sh
git tag -a v0.6.0 -m "Latch v0.6.0"
git push origin v0.6.0
```

The workflow then does this in order.

| Step | Stops the release when |
| --- | --- |
| Finds the pull request and waits for its checks | There is no matching pull request, it conflicts, its checks fail, or it changes `.github/workflows/`. GitHub does not let a workflow merge those, so merge them separately first. |
| Builds and tests all five platforms | A test or a checksum fails, or an asset is missing. |
| Publishes the GitHub release | |
| Publishes both npm packages | npm rejects the [trusted publisher](#npm-trusted-publishing). |
| Merges the pull request | The branch moved after the tag. |
| Publishes the docs and runs the [plugin smoke test](https://github.com/BarakChamo/latch/actions/workflows/plugin-release-smoke.yml) | |

The merge comes last because plugins installed from `main` download the version
that `main` names. If a step fails, fix the cause and choose **Re-run failed
jobs**. Finished steps are skipped. Check the smoke test afterwards, since it
runs separately.

### npm trusted publishing

npm accepts the packages from this workflow without a token or a two-factor
prompt once each package names it as a trusted publisher. Set this up once
with npm 11.15 or later. npm asks you to confirm in the browser.

```sh
npm trust github latch-hooks --file package-release.yml --repo BarakChamo/latch --allow-publish
npm trust github @barakchamo/latch-agent-plugins --file package-release.yml --repo BarakChamo/latch --allow-publish
```

Do this shortly before a release. npm drops a new trusted publisher that is not
used within two days.

## Build the artifacts

Run the **Package release** workflow on a branch to build without publishing.
It runs Cargo tests and prepares archives and npm tarballs for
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
SHA-256 checksum accompanies the archive. On macOS and Linux, the archive also
contains an installer and a copy of Latch inside each plugin. The release smoke
test verifies hooks and MCP startup with the standalone CLI absent from `PATH`.

## Check the plugin marketplace

The default branch contains the GitHub marketplace catalogs and the
self-contained launchers for Codex, Claude Code, and Copilot CLI. The
launchers download and verify the matching binary. After a release, verify
the default-branch commands in clean profiles with no Latch on `PATH`.

```sh
npm run test:live -- dist/latch-0.6.0-aarch64-apple-darwin.tar.gz --marketplace
npm run test:extensions -- dist/latch-0.6.0-aarch64-apple-darwin.tar.gz --marketplace
```

## Verify a real harness session

With the native archive built and signed-in harness CLIs on your `PATH`, run
the live test. Omit `--harness` to test Codex, Claude Code, and GitHub
Copilot CLI together, or repeat the option to select multiple harnesses.

```sh
npm run test:live -- dist/latch-0.6.0-aarch64-apple-darwin.tar.gz
npm run test:live -- dist/latch-0.6.0-aarch64-apple-darwin.tar.gz --harness copilot
```

Antigravity runs only when named, because its sign-in lives in the system
keychain and cannot be copied into a temporary profile. Sign in once to a
dedicated home with file token storage, then point the test at it. Each run
copies that sign-in into a throwaway home and never installs into yours.

```sh
mkdir -m 700 -p ~/.latch-smoke/agy
HOME=~/.latch-smoke/agy AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 agy login --no-browser
LATCH_SMOKE_AGY_HOME=~/.latch-smoke/agy npm run test:live -- dist/latch-0.6.0-aarch64-apple-darwin.tar.gz --harness antigravity
```

The test installs the plugin in temporary directories, sends a
synthetic Git fixture to the selected harness services, and checks that
one edit runs both checks once in order and surfaces both failure diagnostics.
To verify that a model actually sees an opt-in turn-end failure and that
the checks run once, add `--continue-on-failure` to the live test. The
fixture uses a diagnostic marker that appears only in the check output.
For Copilot, it checks the continuation prompt and verifies an assistant
response followed.

The test also retrieves a line that the compact preview omitted and checks
that an explicit plugin tool call returns its output. Codex uses a temporary
copy of its file-based credentials when available. The test removes its
temporary files on exit.

### OpenCode and Pi

Install OpenCode and Pi 1.5.2 on your `PATH`, then run:

```sh
npm run test:extensions -- dist/latch-0.6.0-aarch64-apple-darwin.tar.gz
```

The test runs both real CLIs against a scripted localhost model with
temporary profiles. It verifies that no-op edits skip checks, changed
edits report diagnostics in the same turn, and a turn-end failure is
available on the next prompt without an extra model call. It also invokes
the bundled MCP tool and verifies its failure reaches the model.
Run it with the v1 CLI (1.18.31 or 1.19.6) and again with the v2 CLI
(2.3.2) to verify both plugin APIs. Pass `opencode` after the archive to
run just that harness.

## The npm packages

The public CLI package is `latch-hooks`. Its packager takes the five platform
tarballs of one release, verifies their checksums, and includes all five
binaries. To build it by hand, download the release assets into `dist` and run:

```sh
npm run package:npm-cli -- dist
```

`@barakchamo/latch-agent-plugins` is the Pi and OpenCode package. Its
`pi-package` keyword makes it discoverable in the
[Pi package gallery](https://pi.dev/packages).

A publish can take several minutes to reach `npm install`. GitHub Releases and
the plugin launchers use the scoped platform tarballs, which are not on npm.

## Distribute the plugins

On macOS and Linux, extract the native archive, keep the folder in place, and
run `./install <harness>` from it. The archive's plugins include the binary, so
they do not download it. Most people should use the
[plugin installation instructions](../README.md#install-a-plugin) instead, which
install from GitHub.

On Windows, the [OpenCode](../plugins/opencode/README.md) and
[Pi](../plugins/pi/README.md) plugins use the `latch` on the harness's `PATH`.
The Windows Gemini CLI extension includes its own binary. The other marketplace
plugins have no Windows launcher.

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
