"""Records what real check tools print before and after an edit.

    python3 distribution/tool-output/record.py [tool ...]

Without names it records every tool in `cases.py`. Each recording replaces that tool's entry in
`crates/latch/src/known/outputs.json`, which `cargo test -p latch known` checks. To cover another
tool, add a case (and its package) to `cases.py`, record it by name, and run that test.

Needs Python 3.9 or later, npm, uv, and Docker for the tools that run in containers. Bun, Cargo and
Swift must already be installed to record their tools. Everything else is installed at its latest
version in a temporary directory, which is kept to make the next run faster. Set
LATCH_TOOL_OUTPUT_DIR to choose another one outside this repository.
"""

import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from cases import CASES, CONTAINERS, NPM, PYPI, Case

FIXTURE = Path(__file__).resolve().parents[2] / "crates/latch/src/known/outputs.json"
# Outside the repository, whose ignore rules and Cargo workspace would change what tools do.
WORK = Path(
    os.environ.get("LATCH_TOOL_OUTPUT_DIR") or Path(tempfile.gettempdir()) / "latch-tool-output"
).resolve()
RUNS = WORK / "runs"
CONTAINER = f"latch-tool-output-{os.getpid()}-"


def run(*command, **options) -> None:
    result = subprocess.run(command, capture_output=True, text=True, **options)
    if result.returncode:
        output = (result.stdout + result.stderr)[-2000:]
        raise RuntimeError(f"{shlex.join(map(str, command))} failed:\n{output}")


def install_npm() -> None:
    (WORK / "node").mkdir(exist_ok=True)
    (WORK / "node/package.json").write_text('{"private":true}')
    run("npm", "install", "--no-audit", "--no-fund", *NPM, cwd=WORK / "node")


def install_pypi() -> None:
    if not (WORK / "py").exists():
        run("uv", "venv", "--python", "3.13", WORK / "py")
    run("uv", "pip", "install", "--python", WORK / "py/bin/python", *PYPI)


def start(container: str) -> None:
    name = CONTAINER + container
    run("docker", "run", "-d", "--rm", "--name", name, "-v", f"{RUNS}:{RUNS}",
        "--entrypoint", "sleep", CONTAINERS[container], "3600")
    if container == "ruby":
        run("docker", "exec", name, "gem", "install", "--no-document",
            "rspec", "minitest", "rubocop")
    if container == "php":
        (RUNS / "php-tools").mkdir(exist_ok=True)
        run("docker", "run", "--rm", "-v", f"{RUNS}/php-tools:/app", "composer:2", "composer",
            "require", "--ignore-platform-reqs", "phpunit/phpunit", "phpstan/phpstan")


def record(case: Case) -> dict:
    directory = RUNS / case.tool
    shutil.rmtree(directory, ignore_errors=True)

    def put(name: str, text: str) -> None:
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    for name, text in case.files.items():
        put(name, text)
    if case.tool == "ts-eslint":
        (directory / "node_modules").symlink_to(WORK / "node/node_modules")

    environment = {
        **os.environ, "AGENT": "1", "VIRTUAL_ENV": str(WORK / "py"),
        "PATH": f"{WORK}/node/node_modules/.bin:{WORK}/py/bin:{os.environ['PATH']}",
    }
    for name in ("FORCE_COLOR", "NO_COLOR"):
        environment.pop(name, None)
    if case.color:
        environment.update(FORCE_COLOR="1", CLICOLOR_FORCE="1", PY_COLORS="1")
    command = ["sh", "-c", case.command]
    if case.container:
        command = ["docker", "exec", "-w", str(directory), "-e", "AGENT=1",
                   CONTAINER + case.container, *command]

    def source(head: str, *blocks: str) -> str:
        code = case.separator.join(block for block in blocks if block)
        return "".join(f"{part}\n" for part in (head, code, case.tail) if part)

    old, new, ok = case.old, case.new, case.ok
    also_ok = ok.replace("fine", "good").replace("Fine", "Good")
    # Each step: the blocks in the main file and how many lines come before them.
    steps = {
        "first": (0, old),
        "ok-before": (12, also_ok, old, ok),
        "fresh": (12, also_ok, old, ok, new),
        "swap-base": (3, ok, old),
        "swap": (3, ok, new),
    }
    if case.twins:
        first, second = case.twins
        steps.update({"twin-base": (3, ok, first), "twin-above": (3, ok, second, first)})
    if case.other:
        steps["other-file"] = (12, also_ok, old, ok)

    recorded, problems = {}, []
    for step, (padding, *blocks) in steps.items():
        head = "\n".join([*([case.head] if case.head else []), *[case.comment] * padding])
        main = source(head, *blocks)
        put(case.main, main)
        if case.other:
            if step == "other-file":
                put(case.other, source(case.other_head or case.head, old))
            elif case.other not in case.files:
                (directory / case.other).unlink(missing_ok=True)
        if case.new_file:
            (directory / case.new_file[0]).unlink(missing_ok=True)
            if step in ("fresh", "swap"):
                put(*case.new_file)
        if case.container:
            time.sleep(1.5)  # Build tools compare file times, which containers see late.
        result = subprocess.run(command, cwd=directory, env=environment, capture_output=True,
                                text=True, errors="replace", stdin=subprocess.DEVNULL, timeout=180)
        output = result.stdout + result.stderr
        expected = {"first": case.old_mark, "fresh": case.new_mark, "swap": case.new_mark}
        if result.returncode == 0 or expected.get(step, "") not in output:
            problems.append(f"{step}: exit {result.returncode}, expected a failure "
                            f"with {expected.get(step)!r}:\n{output[-600:]}")
        # Some tools do not name the file, so there is nothing to look for.
        if step == "other-file" and Path(case.other).name not in output:
            continue
        recorded[step] = {"stdout": private(result.stdout, directory),
                          "stderr": private(result.stderr, directory)}
        if step == "twin-above":
            recorded[step]["line"] = main[:main.index(case.twins[1])].count("\n") + 1
    if problems:
        raise RuntimeError("\n".join(problems))
    return {"tool": case.tool, "old": case.old_mark, "new": case.new_mark,
            "other": Path(case.other or "").name, "steps": recorded}


def private(text: str, directory: Path) -> str:
    """Replaces this machine's paths. The fixture is public."""
    for path, name in ((directory, "/project"), (WORK / "py", "/py"), (WORK, "/tools"),
                       (Path.home(), "/home")):
        # macOS names its temporary directory with and without /private.
        for spelling in (str(path), re.sub("^/private", "", str(path))):
            text = text.replace(spelling, name)
    return re.sub(r"(/private)?/var/folders/[^\s\"':]*", "/tmp/x", text)


def main() -> None:
    names = sys.argv[1:] or list(CASES)
    unknown = [name for name in names if name not in CASES]
    if unknown:
        sys.exit(f"Not in cases.py: {', '.join(unknown)}. Known: {', '.join(CASES)}")
    cases = [CASES[name] for name in names]
    containers = {case.container for case in cases if case.container}
    RUNS.mkdir(parents=True, exist_ok=True)
    recordings, failed = {}, False
    try:
        with ThreadPoolExecutor(8) as pool:
            started = {name: pool.submit(start, name) for name in containers}
            for install in [pool.submit(install_npm), pool.submit(install_pypi)]:
                install.result()

            def record_when_ready(case: Case) -> dict:
                if case.container:
                    started[case.container].result()
                return record(case)

            tasks = {case.tool: pool.submit(record_when_ready, case) for case in cases}
            for tool, task in tasks.items():
                try:
                    recordings[tool] = task.result()
                except (RuntimeError, OSError, subprocess.TimeoutExpired) as error:
                    failed = True
                    print(f"{tool} was not recorded: {error}", file=sys.stderr)
    finally:
        if containers:
            subprocess.run(["docker", "rm", "-f", *(CONTAINER + name for name in containers)],
                           capture_output=True)

    entries = {entry["tool"]: entry for entry in json.loads(FIXTURE.read_text())}
    entries.update(recordings)
    lines = ",\n".join(json.dumps(entry, ensure_ascii=False) for entry in entries.values())
    FIXTURE.write_text(f"[\n{lines}\n]\n")
    print(f"Recorded {len(recordings)} of {len(cases)} in {FIXTURE}")
    sys.exit(failed)


if __name__ == "__main__":
    main()
