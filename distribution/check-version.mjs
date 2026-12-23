// Verifies that a version bump reaches every file a release needs.

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, cpSync, lstatSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));

test("a bump updates everything except notes about when a feature arrived", () => {
  const copy = mkdtempSync(join(tmpdir(), "latch-version-"));
  try {
    const list = ["ls-files", "-z", "--cached", "--others", "--exclude-standard"];
    const files = execFileSync("git", list, { cwd: root, encoding: "utf8" }).split("\0")
      .filter((file) => file && lstatSync(join(root, file)).isFile());
    for (const file of files) cpSync(join(root, file), join(copy, file));
    const { version } = JSON.parse(readFileSync(join(copy, "package.json"), "utf8"));
    const history = `From v${version}, this is the default.`;
    appendFileSync(join(copy, "README.md"), history);
    const bump = (next) => spawnSync(process.execPath, ["distribution/bump-version.mjs", next], { cwd: copy, encoding: "utf8" });

    for (const invalid of ["v99.0.0", "99", version, "0.0.1"]) assert.notEqual(bump(invalid).status, 0, invalid);

    const result = bump("99.0.0");
    assert.equal(result.status, 0, result.stderr);
    assert.ok(readFileSync(join(copy, "README.md"), "utf8").endsWith(history), "history was rewritten");
    const old = new RegExp(`(?<![\\d.])v?${version.replaceAll(".", "\\.")}(?![\\d.]*\\d)`);
    const stale = files
      .filter((file) => file !== "apps/docs/package-lock.json")
      .flatMap((file) => readFileSync(join(copy, file), "utf8").split("\n")
        .filter((line) => old.test(line))
        .map((line) => `${file}: ${line.slice(0, 200)}`));
    // What is left describes history, such as "From v0.3.0" or "v0.3.0 or later".
    assert.deepEqual(stale.filter((line) => !/(from|since|before|needs) v|or later|o posterior|以降|이상|或更高版本/i.test(line)), []);
    // The packager rejects a mismatch between the crate, lockfile, manifests, and downloads.
    assert.match(readFileSync(join(copy, "plugins/codex/bin/latch"), "utf8"), /version='99\.0\.0'/);
    assert.match(readFileSync(join(copy, "apps/docs/public/downloads/claude/settings.json"), "utf8"), /v99\.0\.0/);
  } finally {
    rmSync(copy, { recursive: true });
  }
});
