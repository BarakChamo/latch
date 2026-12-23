// Moves every manifest, launcher, download, and install link to a new release version.

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { pluginManifests } from "./plugin-manifests.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const [next, extra] = process.argv.slice(2);
const current = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
const parts = (version) => version.split(".").map(Number);
const isNewer = (a, b) => {
  const index = a.findIndex((part, position) => part !== b[position]);
  return index >= 0 && a[index] > b[index];
};
if (extra || !/^\d+\.\d+\.\d+$/.test(next ?? "") || !isNewer(parts(next), parts(current))) {
  throw new Error(`Usage: npm run bump -- <version newer than ${current}>`);
}

const escaped = current.replaceAll(".", "\\.");
for (const manifest of [...pluginManifests, "distribution/npm/package.json"]) {
  replace(manifest, `"version": "${current}"`, `"version": "${next}"`);
}
replace("crates/latch/Cargo.toml", `version = "${current}"`, `version = "${next}"`);
replace("Cargo.lock", `name = "latch"\nversion = "${current}"`, `name = "latch"\nversion = "${next}"`);
// The lockfile repeats the root version before any dependency's.
replace("package-lock.json", `"version": "${current}"`, `"version": "${next}"`);
replace("package-lock.json", `"version": "${current}"`, `"version": "${next}"`);
// Install links and commands move. Notes about when a feature arrived stay.
const link = new RegExp(`(?<!\\b(?:from|since|before|needs) v?)(v?)${escaped}(?! or later)`, "gi");
for (const document of ["README.md", "docs/releasing.md", "apps/docs/content/docs/cli.mdx"]) {
  replace(document, link, `$1${next}`);
}
run(join(root, "distribution/package-marketplace.mjs"), "--refresh-launchers");
run(join(root, "distribution/package-release.mjs"), "cloud");
console.log(`Moved from ${current} to ${next}. Review the changes with git diff.`);

function replace(path, from, to) {
  const file = join(root, path);
  const before = readFileSync(file, "utf8");
  const after = before.replace(from, to);
  if (after === before) throw new Error(`${path} does not mention ${current}.`);
  writeFileSync(file, after);
}

function run(...script) {
  execFileSync(process.execPath, script, { cwd: root, stdio: "inherit" });
}
