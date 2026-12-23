// Validates the public editor contract and the checked-in configuration example.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import Ajv from "ajv/dist/2020.js";

const readJson = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));
const validate = new Ajv({ allowUnionTypes: true, strictTuples: false, strictRequired: true })
  .compile(readJson("../latch.schema.json"));

test("accepts discovery defaults, legacy commands, and ordered filtered hooks", () => {
  for (const config of [
    readJson("../examples/python/latch.json"),
    readJson("../examples/filters/latch.json"),
    readJson("../examples/monorepo/latch.json"),
    readJson("../examples/monorepo/packages/api/latch.json"),
    readJson("../examples/monorepo/packages/web/latch.json"),
    readJson("../examples/monorepo/vendor/lib/latch.json"),
    { commands: [["check", ""]], turn_end_feedback: "continue_once", agent_hint: true },
    { commands: "bun run lint" },
    { nested: ["packages/*", "apps/**"] },
    { hooks: { turn_end: { commands: [["make", "lint"]] }, after_edit: { commands: "bun run lint" } } },
    { commands: null, hooks: { after_edit: [] } },
    {
      defaults: { when: "always", on_success: "output", on_failure: "collect", failure_output: "rtk" },
      hooks: {
        turn_end: { commands: [], on_failure: "stop", rtk_filter: "cargo-test" },
        after_edit: [
          { commands: [["npx", "eslint", "{changed_files}"]], paths: ["src/**"], extensions: [".TS"], on_success: "silent" },
          { commands: [["npx", "prettier", "--check", "."]], failure_output: "tail", tail_lines: 100, timeout: 300, parallel: true, failures: "new_in_turn" },
        ],
      },
    },
  ]) {
    assert.equal(validate(config), true, JSON.stringify(validate.errors));
  }
});

test("rejects invalid types, hook shapes, filters, commands, and output settings", () => {
  for (const config of [
    { $schema: false },
    { turn_end_feedback: "repeat" },
    { agent_hint: "yes" },
    { nested: [] },
    { nested: ["../packages/*"] },
    { nested: true },
    { commands: [], hooks: {} },
    { commands: "make lint", hooks: {} },
    { commands: " \t\n" },
    { commands: "check \0" },
    { commands: [""] },
    { commands: ["make", "lint"] },
    { hooks: { turn_end: { commands: ["bun run test", "bun run lint"] } } },
    { commands: ["check", ["other"]] },
    { commands: [[""]] },
    { commands: [["check", "\0"]] },
    { defaults: null },
    { defaults: { when: "changed" } },
    { defaults: { on_sucess: "output" } },
    { defaults: { failure_output: "summary" } },
    { defaults: { tail_lines: 0 } },
    { defaults: { tail_lines: 101 } },
    { defaults: { timeout: 0 } },
    { defaults: { timeout: 1.5 } },
    { defaults: { parallel: "yes" } },
    { defaults: { failures: "new" } },
    { defaults: { rtk_filter: "-vitest" } },
    { hooks: { before_edit: {} } },
    { hooks: { after_edit: [[[]]] } },
    { hooks: { after_edit: [{}, { commands: [] }] } },
    { hooks: { after_edit: { commands: [], typo: true } } },
    { hooks: { after_edit: { commands: [], extensions: [] } } },
    { hooks: { after_edit: { commands: [], extensions: ["tar.gz"] } } },
    { hooks: { after_edit: { commands: [], paths: ["src/../*"] } } },
  ]) {
    assert.equal(validate(config), false, JSON.stringify(config));
  }
});
