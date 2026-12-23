"""The check tools whose output `record.py` records, and the small projects it runs them in."""

from __future__ import annotations

import json
from dataclasses import dataclass, field, replace


@dataclass(frozen=True)
class Case:
    """One tool setup. `old`, `new` and `ok` are code: a failure that was there before the edit,
    one the edit adds, and code without failures. Each goes in the file `main`."""

    tool: str
    command: str
    main: str
    old: str
    new: str
    ok: str
    # Text that only the old and only the new failure print. The lengths differ because tools with
    # caches, like mypy, skip a file whose size and time did not change.
    old_mark: str = "oldmark"
    new_mark: str = "freshmark"
    # A second file that gets the old failure too.
    other: str | None = None
    # Two failures with the same message, to check that the right position is shown.
    twins: tuple[str, str] | None = None
    # For formatters, which name files only: the new failure is this file (name, content).
    new_file: tuple[str, str] | None = None
    # Files the project needs, and text around the code in `main` and `other`.
    files: dict[str, str] = field(default_factory=dict)
    head: str = ""
    other_head: str | None = None
    tail: str = ""
    comment: str = "// pad"
    separator: str = "\n"
    color: bool = False
    # A key of CONTAINERS. Without one the tool runs on this machine.
    container: str | None = None


# Installed by record.py. A new tool on npm or PyPI needs its package here.
NPM = """@biomejs/biome @types/node eslint jest knip markdownlint-cli2 mocha oxlint stylelint turbo
typescript typescript-eslint vitest""".split()
PYPI = "mypy pylint pyright pytest pytest-xdist ruff sqlfluff ty yamllint".split()
CONTAINERS = {
    "dotnet": "mcr.microsoft.com/dotnet/sdk:9.0-alpine",
    "elixir": "elixir:1.18-alpine",
    "go": "golang:1.25-alpine",
    "golangci": "golangci/golangci-lint:latest-alpine",
    "maven": "maven:3-eclipse-temurin-21-alpine",
    "php": "php:8.4-cli-alpine",
    "ruby": "ruby:3.4-alpine",
}

CASES: dict[str, Case] = {}


def add(tool: str, command: str, main: str, **fields) -> None:
    CASES[tool] = Case(tool, command, main, **fields)


def add_colored(tool: str) -> None:
    CASES[f"{tool}+color"] = replace(CASES[tool], tool=f"{tool}+color", color=True)


# JavaScript and TypeScript
MODULE = '{"type":"module"}'
UNUSED = dict(old="const oldmark = 1;", new="const freshmark = 2;", ok="export const fine = 1;")
EQUALS = ("export const f1 = (a) => a == 2;", "export const f2 = (b) => b == 3;")
ESLINT = 'export default [{rules:{"no-unused-vars":"error",eqeqeq:"error"}}];'

add("eslint", "eslint .", "main.js", **UNUSED, other="other.js", twins=EQUALS,
    files={"eslint.config.js": ESLINT, "package.json": MODULE})
add_colored("eslint")
add("ts-eslint", "eslint .", "main.ts", **UNUSED, other="other.ts", files={
    "package.json": MODULE,
    "eslint.config.js": 'import t from "typescript-eslint"; '
                        "export default t.config(...t.configs.recommended);",
})
add("biome", "biome lint .", "main.js", other="other.js", twins=EQUALS, new_mark="debugger",
    old="export const oldmark = (a) => a == 1;",
    new="export const freshmark = (b) => { debugger; return b; };",
    ok="export const fine = 1;", files={"biome.json": "{}"})
add("oxlint", "oxlint -D no-unused-vars -D eqeqeq .", "main.js", **UNUSED, other="other.js",
    twins=EQUALS, files={"package.json": "{}"})
add("stylelint+color", 'stylelint "*.css"', "main.css", other="other.css",
    comment="/* pad */", old=".a { colr: red; }", new=".b { freshmark: red; }",
    ok=".fine { color: red; }",
    old_mark="colr", files={
        ".stylelintrc.json": '{"rules":{"property-no-unknown":true}}', "package.json": "{}",
    }, color=True)
add("markdownlint", 'markdownlint-cli2 "*.md"', "main.md", other="other.md", comment="",
    old="text http://oldmark.example here", new="text http://freshmark.example here", ok="fine",
    head="# T\n", other_head="# O\n", separator="\n\n",
    files={".markdownlint.json": '{"MD012":false}'})
add("knip", "knip", "main.js", old='import "oldmark";', new='import "freshmark";',
    ok='console.log("fine");', files={
        "package.json": '{"name":"x","type":"module","main":"main.js"}'})
add("turbo", "turbo run lint", "packages/a/main.js", **UNUSED, other="packages/b/other.js", files={
    "package.json": '{"name":"r","private":true,"packageManager":"npm@11.0.0",'
                    '"workspaces":["packages/*"]}',
    "package-lock.json": json.dumps({"name": "r", "lockfileVersion": 3, "packages": {
        "": {"name": "r", "workspaces": ["packages/*"]},
        "node_modules/a": {"resolved": "packages/a", "link": True}, "packages/a": {"name": "a"},
        "node_modules/b": {"resolved": "packages/b", "link": True}, "packages/b": {"name": "b"},
    }}),
    "turbo.json": '{"tasks":{"lint":{}}}',
    "packages/a/package.json": '{"name":"a","type":"module","scripts":{"lint":"eslint ."}}',
    "packages/b/package.json": '{"name":"b","type":"module","scripts":{"lint":"eslint ."}}',
    "packages/b/m.js": "export const b = 1;",
    "eslint.config.js": ESLINT.replace("export default", "module.exports ="),
})

for tool, command in {"tsc": "tsc --noEmit", "tsc-pretty": "tsc --noEmit --pretty"}.items():
    add(tool, command, "main.ts", other="other.ts", old_mark="missingOld", new_mark="missingFresh",
        old="export const oldmark: number = missingOld;",
        new="export const freshmark: number = missingFresh;", ok="export const fine = 1;",
        twins=('export const t1: number = "x";', 'export const t2: number = "y";'),
        files={"tsconfig.json": json.dumps({"compilerOptions": {
            "strict": True, "noEmit": True, "module": "esnext", "moduleResolution": "bundler",
            "types": [], "skipLibCheck": True}})})


def expect(name: str) -> str:
    return f'test("{name}", () => {{ expect("{name}").toBe("nope"); }});'


def node_assert(name: str) -> str:
    return f'test("{name}", () => {{ assert.equal("{name}", "nope"); }});'


EXPECT = dict(old=expect("oldmark"), new=expect("freshmark"),
              ok='test("fine", () => { expect(1).toBe(1); });', other="other.test.js")
ASSERT = dict(old=node_assert("oldmark"), new=node_assert("freshmark"),
              ok='test("fine", () => {});', other="other.test.cjs", files={"package.json": "{}"})

add("vitest", "vitest run", "main.test.js", **EXPECT,
    head='import { test, expect } from "vitest";', files={
        "package.json": MODULE, "vitest.config.js": "export default {test:{watch:false}}"})
add_colored("vitest")
add("jest", "jest", "main.test.js", **EXPECT, files={"package.json": '{"jest":{}}'})
add("bun-test", "bun test", "main.test.js", **EXPECT, files={"package.json": "{}"},
    head='import { test, expect } from "bun:test";')
add("mocha", 'mocha "*.test.cjs"', "main.test.cjs", **ASSERT,
    head='const assert = require("assert"); const test = it;')
for tool, command in {"node-test": "node --test",
                      "node-test-tap": "node --test --test-reporter=tap"}.items():
    add(tool, command, "main.test.cjs", **ASSERT,
        head='const assert = require("assert"); const test = require("node:test");')

# Python
PYTHON = dict(comment="# pad", separator="\n\n")
IMPORTS = dict(old="import oldmark", new="import freshmark", ok="fine = 1", other="other.py",
               **PYTHON)
UNDEFINED = ("q1 = lambdax", "q2 = lambdax")
add("ruff", "ruff check .", "main.py", **IMPORTS, twins=UNDEFINED)
add("ruff-concise", "ruff check --output-format concise .", "main.py", **IMPORTS, twins=UNDEFINED)
add("ruff-format", "ruff format --check .", "main.py", other="other.py", **PYTHON,
    old="oldmark=1", new="", ok="fine = 1", old_mark="main.py", new_file=("freshmark.py", "a=1"))
add("pylint", "pylint --disable=all --enable=unused-import,undefined-variable main.py other.py",
    "main.py", **IMPORTS, files={"other.py": '"""x"""\n'})
for tool, command in {"mypy": "mypy .", "mypy-pretty": "mypy --pretty .", "pyright": "pyright",
                      "ty": "ty check"}.items():
    add(tool, command, "main.py", other="other.py", **PYTHON,
        old="oldmark: int = missing_old", new="freshmark: int = missing_fresh", ok="fine: int = 1",
        old_mark="missing_old", new_mark="missing_fresh",
        twins=('t1: int = "x"', 't2: int = "y"'))


def pytest(name: str) -> str:
    return f'def test_{name}():\n    value = "{name}"\n    assert value == "nope"\n'


def unittest(name: str) -> str:
    return f'    def test_{name}(self):\n        self.assertEqual("{name}", "nope")\n'


for tool, command in {"pytest": "pytest", "pytest-v": "pytest -v",
                      "pytest-xdist-v": "pytest -n 3 -v"}.items():
    add(tool, f"{command} -p no:cacheprovider", "test_main.py", other="test_other.py", **PYTHON,
        old=pytest("oldmark"), new=pytest("freshmark"), ok="def test_fine():\n    pass\n")
add_colored("pytest")
add("unittest", "python -m unittest", "test_main.py", other="test_other.py", **PYTHON,
    old=unittest("oldmark"), new=unittest("freshmark"),
    ok="    def test_fine(self):\n        pass\n",
    head="import unittest\nclass T(unittest.TestCase):\n    def test_z(self): pass\n")
add("yamllint", "yamllint .", "main.yaml", other="other.yaml", head="---", **PYTHON,
    old="oldmark: 1\noldmark: 2", new="freshmark: 1\nfreshmark: 2", ok="fine: 1")
add("sqlfluff", "sqlfluff lint --dialect ansi --disable-progress-bar .", "main.sql",
    other="other.sql", comment="-- pad", old="SELECT  oldmark FROM a;",
    new="SELECT freshmark from b;", ok="SELECT 1;", old_mark="LT01", new_mark="CP01")

# Rust and Swift
CARGO = {"Cargo.toml": '[package]\nname="x"\nversion="0.1.0"\nedition="2021"\n'}


def rust_test(name: str) -> str:
    return f'#[test]\nfn {name}() {{ assert_eq!("{name}", "nope"); }}'


add("cargo-check", "cargo check", "src/lib.rs", files=CARGO,
    old="pub fn oldmark() -> i32 { missing_old }",
    new="pub fn freshmark() -> i32 { missing_fresh }",
    ok="pub fn fine() {}", old_mark="missing_old", new_mark="missing_fresh",
    twins=('pub fn t1() -> i32 { "x" }', 'pub fn t2() -> i32 { "x" }'))
add("clippy", "cargo clippy -- -D warnings", "src/lib.rs", files=CARGO,
    old="pub fn oldmark(a: i32) -> i32 { return a; }",
    new="pub fn freshmark(b: bool) -> bool { b == true }", ok="pub fn fine() {}",
    old_mark="return", new_mark="b == true")
add("cargo-test", "cargo test", "src/lib.rs", files=CARGO, old=rust_test("oldmark"),
    new=rust_test("freshmark"), ok="#[test]\nfn fine() {}")
add("cargo-fmt", "cargo fmt --check", "src/lib.rs", files=CARGO, old="pub fn oldmark(){}",
    new="pub fn freshmark(){}", ok="pub fn fine() {}")
add("swiftc", "swiftc -typecheck main.swift other.swift", "main.swift", files={"other.swift": ""},
    old="let oldmark: Int = missingOld", new="let freshmark: Int = missingFresh", ok="let fine = 1",
    old_mark="missingOld", new_mark="missingFresh")

# Tools that run in containers
GO = {"go.mod": "module x\ngo 1.25\n"}


def go_test(name: str) -> str:
    return f'func Test{name}(t *testing.T) {{ t.Errorf("{name} got 1 want 2") }}'


add("go-test-v", "go test -v ./...", "main_test.go", container="go", files=GO,
    head='package x\nimport "testing"', old=go_test("Oldmark"), new=go_test("Freshmark"),
    ok="func TestFine(t *testing.T) {}", old_mark="Oldmark", new_mark="Freshmark")
add("go-vet", "go vet ./...", "main.go", container="go", files=GO,
    head='package x\nimport "fmt"\nvar _ = fmt.Sprint',
    old='func Oldmark() { fmt.Printf("%d", "oldmark") }',
    new='func Freshmark() { fmt.Printf("%q %d", 1) }', ok="func Fine() {}",
    old_mark="wrong type", new_mark="reads arg")
add("golangci", "golangci-lint run", "main.go", container="golangci", files=GO, head="package x",
    old="func oldmark() {}", new="func freshmark() {}", ok="func Fine() {}")
add("rspec", "rspec .", "main_spec.rb", container="ruby", **PYTHON,
    head='RSpec.describe "main" do', tail="end", ok='  it("fine") { }',
    old='  it("oldmark") { expect("oldmark").to eq("nope") }',
    new='  it("freshmark") { expect("freshmark").to eq("nope") }')
add("minitest", "ruby main_test.rb", "main_test.rb", container="ruby", **PYTHON,
    head='require "minitest/autorun"\nclass T < Minitest::Test', tail="end",
    old='  def test_oldmark = assert_equal("oldmark", "nope")',
    new='  def test_freshmark = assert_equal("freshmark", "nope")',
    ok="  def test_fine = assert(true)")
add("rubocop", "rubocop --only Lint --cache false .", "main.rb", container="ruby", **PYTHON,
    other="other.rb", old="def a; oldmark = 1; end", new="def b; freshmark = 1; end",
    ok="def fine; end")
add("phpunit", "php ../php-tools/vendor/bin/phpunit MainTest.php", "MainTest.php", container="php",
    head="<?php\nclass MainTest extends PHPUnit\\Framework\\TestCase {", tail="}",
    old=' public function testOldmark(): void { $this->assertSame("Oldmark", "nope"); }',
    new=' public function testFreshmark(): void { $this->assertSame("Freshmark", "nope"); }',
    ok=" public function testFine(): void { $this->assertTrue(true); }",
    old_mark="Oldmark", new_mark="Freshmark")
add("phpstan", "php -d memory_limit=1G ../php-tools/vendor/bin/phpstan analyse --no-progress "
    "--level 5 .", "main.php", container="php", other="other.php", head="<?php",
    old="echo $oldmark;", new="echo $freshmark;", ok="echo 1;")
add("exunit", "elixir main_test.exs", "main_test.exs", container="elixir", **PYTHON,
    head="ExUnit.start()\ndefmodule MainTest do\n  use ExUnit.Case", tail="end",
    old='  test "oldmark" do\n    assert "oldmark" == "nope"\n  end',
    new='  test "freshmark" do\n    assert "freshmark" == "nope"\n  end',
    ok='  test "fine" do\n    assert true\n  end')
add("maven-junit", "mvn -q -B test", "src/test/java/MainTest.java", container="maven",
    head="import org.junit.jupiter.api.*;\nclass MainTest {", tail="}",
    old=' @Test void oldmark() { Assertions.assertEquals("oldmark", "nope"); }',
    new=' @Test void freshmark() { Assertions.assertEquals("freshmark", "nope"); }',
    ok=" @Test void fine() {}", files={"pom.xml": """<project>
<modelVersion>4.0.0</modelVersion><groupId>x</groupId><artifactId>x</artifactId><version>1</version>
<properties><maven.compiler.release>21</maven.compiler.release>
<project.build.sourceEncoding>UTF-8</project.build.sourceEncoding></properties>
<dependencies><dependency><groupId>org.junit.jupiter</groupId><artifactId>junit-jupiter</artifactId>
<version>5.11.4</version><scope>test</scope></dependency></dependencies>
<build><plugins><plugin><artifactId>maven-surefire-plugin</artifactId><version>3.5.2</version>
</plugin></plugins></build></project>"""})
add("dotnet-build", "dotnet build -nologo -v q", "Main.cs", container="dotnet",
    old="public class A { int f() => oldmark; }", new="public class B { int f() => freshmark; }",
    ok="public class Fine {}", files={
        "x.csproj": '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup>'
                    "<TargetFramework>net9.0</TargetFramework></PropertyGroup></Project>"})
