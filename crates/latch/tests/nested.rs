//! Verifies which nested config directories add checks across varied monorepo shapes:
//! ignored folders, repository boundaries, moved and deleted files, and configs changed mid-turn.

#![cfg(unix)]

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A monorepo whose root allows `nested` folders. Every check appends its label and the
/// folder it ran in, relative to the repository, to a log outside the worktree.
struct Monorepo {
    home: tempfile::TempDir,
    root: PathBuf,
    log: PathBuf,
}

impl Monorepo {
    /// Creates the root config plus `packages/api` and `packages/web`, without committing.
    fn new(nested: &[&str]) -> Self {
        let home = tempfile::tempdir().expect("create temp directory");
        let root = home.path().canonicalize().unwrap().join("repo");
        let repo = Self {
            log: home.path().join("log"),
            home,
            root,
        };
        repo.write(
            "latch.json",
            &json!({"nested": nested, "hooks": {
                "turn_end": {"commands": [repo.check("root")]},
                "after_edit": {"commands": [repo.check("root-edit")]},
            }})
            .to_string(),
        );
        for package in ["api", "web"] {
            repo.package(&format!("packages/{package}"), package);
            repo.write(&format!("packages/{package}/src/main.rs"), "committed");
        }
        repo.write(".gitignore", "node_modules/\nignored/\n");
        repo.write("README.md", "committed");
        repo
    }

    fn check(&self, label: &str) -> Value {
        json!([
            "sh",
            "-c",
            format!("echo \"{label}@$(pwd -P)\" >> '{}'", self.log.display())
        ])
    }

    /// Writes a nested config whose turn-end and edit checks log `label`.
    fn package(&self, directory: &str, label: &str) {
        self.write(
            &format!("{directory}/latch.json"),
            &json!({"hooks": {
                "turn_end": {"commands": [self.check(label)]},
                "after_edit": {"commands": [self.check(&format!("{label}-edit"))]},
            }})
            .to_string(),
        );
    }

    fn write(&self, path: &str, contents: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).expect("create parent directory");
        fs::write(path, contents).expect("write file");
    }

    fn git(&self, directory: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(directory)
            .args([
                "-c",
                "user.name=Latch Test",
                "-c",
                "user.email=latch@example.test",
            ])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .output()
            .expect("run Git");
        assert!(output.status.success(), "{output:?}");
    }

    fn commit(self) -> Self {
        self.git(&self.root, &["init", "-q"]);
        self.git(&self.root, &["add", "-A"]);
        self.git(&self.root, &["commit", "-qm", "initial"]);
        self
    }

    fn hook(&self, adapter: &str, session: &str, mut payload: Value) -> String {
        payload["session_id"] = json!(session);
        payload["turn_id"] = json!("turn");
        payload["stop_hook_active"] = json!(false);
        if payload.get("cwd").is_none() {
            payload["cwd"] = json!(self.root);
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_latch"))
            .args(["hook", adapter])
            .env("CLAUDE_CONFIG_DIR", self.home.path().join("claude"))
            .env("CODEX_HOME", self.home.path().join("codex"))
            .env("XDG_STATE_HOME", self.home.path().join("state"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start latch");
        std::io::Write::write_all(
            &mut child.stdin.take().unwrap(),
            payload.to_string().as_bytes(),
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn prompt(&self) {
        self.hook(
            "claude-code",
            "session",
            json!({"hook_event_name": "UserPromptSubmit"}),
        );
    }

    /// Ends the turn and returns the checks that ran since the last call, with the reply.
    fn stop(&self) -> (Vec<String>, String) {
        let reply = self.hook("claude-code", "session", json!({"hook_event_name": "Stop"}));
        (self.ran(), reply)
    }

    /// Runs one whole turn around `change`.
    fn turn(&self, change: impl FnOnce()) -> (Vec<String>, String) {
        self.prompt();
        change();
        self.stop()
    }

    /// Runs `change` as one tool call and returns the edit checks that ran, with the reply.
    fn tool(&self, tool: &str, id: &str, change: impl FnOnce()) -> (Vec<String>, String) {
        let call =
            |event: &str| json!({"hook_event_name": event, "tool_name": tool, "tool_use_id": id});
        self.hook("claude-code", "session", call("PreToolUse"));
        change();
        let reply = self.hook("claude-code", "session", call("PostToolUse"));
        (self.ran(), reply)
    }

    /// Returns `label` for the root or `label@folder` for each check that ran, then clears the log.
    fn ran(&self) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        let _ = fs::remove_file(&self.log);
        log.lines()
            .map(|line| {
                let (label, folder) = line.split_once('@').expect("label and folder");
                match Path::new(folder).strip_prefix(&self.root) {
                    Ok(inside) if inside.as_os_str().is_empty() => label.to_owned(),
                    Ok(inside) => format!("{label}@{}", inside.display()),
                    Err(_) => format!("{label}@{folder}"),
                }
            })
            .collect()
    }
}

const HELD: &str = "changed during this turn; it applies from the next prompt.";

#[test]
fn ignored_folders_never_contribute_changes_or_configs() {
    // Given every folder is allowed, and ignored folders hold their own configs
    let repo = Monorepo::new(&["**"]).commit();
    repo.package("packages/api/node_modules/dep", "DEPENDENCY");
    repo.package("ignored", "IGNORED");

    // When only ignored files change, nothing runs.
    let only_ignored = || {
        repo.write("packages/api/node_modules/dep/index.js", "edited");
        repo.write("ignored/file", "edited");
    };
    assert_eq!(repo.turn(only_ignored).0, [""; 0]);

    // When a tracked file beside them changes, its package runs and the ignored configs do not.
    let beside = || {
        repo.write("packages/api/node_modules/dep/index.js", "again");
        repo.write("packages/api/src/main.rs", "edited");
    };
    assert_eq!(repo.turn(beside).0, ["root", "api@packages/api"]);
}

#[test]
fn another_repository_inside_the_tree_keeps_its_own_configs() {
    let repo = Monorepo::new(&["packages/*"]).commit();
    // Given a submodule and an untracked embedded checkout, each with a config
    let source = repo.home.path().join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("latch.json"), r#"{"commands":[["false"]]}"#).unwrap();
    fs::write(source.join("file"), "committed").unwrap();
    for directory in [source.clone(), repo.root.join("packages/embedded")] {
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("latch.json"), r#"{"commands":[["false"]]}"#).unwrap();
        fs::write(directory.join("file"), "committed").unwrap();
        repo.git(&directory, &["init", "-q"]);
        repo.git(&directory, &["add", "-A"]);
        repo.git(&directory, &["commit", "-qm", "initial"]);
    }
    let source = source.to_str().unwrap();
    repo.git(
        &repo.root,
        &["submodule", "add", "-q", source, "packages/sub"],
    );
    repo.git(&repo.root, &["commit", "-qm", "add submodule"]);

    // A submodule edit is a root-level change. An embedded checkout is not part of this worktree.
    let (ran, reply) = repo.turn(|| repo.write("packages/sub/file", "edited"));
    assert_eq!((ran, reply.as_str()), (vec!["root".to_owned()], "{}"));
    assert_eq!(
        repo.turn(|| repo.write("packages/embedded/file", "edited"))
            .0,
        [""; 0]
    );
}

#[test]
fn a_symlink_cannot_pull_in_a_config_from_outside_the_project() {
    let repo = Monorepo::new(&["packages/*"]);
    let outside = repo.home.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("latch.json"), r#"{"commands":[["false"]]}"#).unwrap();
    std::os::unix::fs::symlink(&outside, repo.root.join("packages/out")).unwrap();
    std::os::unix::fs::symlink("api", repo.root.join("packages/alias")).unwrap();
    let repo = repo.commit();

    // An edit through the alias is an edit to the real package, which runs once.
    let through_links = || {
        repo.write("packages/alias/src/main.rs", "edited");
        fs::write(outside.join("file"), "edited").unwrap();
    };
    let (ran, reply) = repo.turn(through_links);
    assert_eq!(
        (ran, reply.as_str()),
        (vec!["root".to_owned(), "api@packages/api".to_owned()], "{}")
    );
}

#[test]
fn the_nearest_allowed_folder_owns_a_changed_file() {
    let repo = Monorepo::new(&["packages/*", "packages/*/plugins/*"]);
    repo.package("packages/api/plugins/auth", "auth");
    repo.write("packages/api/plugins/auth/file", "committed");
    // Not allowed: its files belong to the allowed folder above it.
    repo.package("packages/api/third_party", "THIRD-PARTY");
    repo.write("packages/api/third_party/file", "committed");
    // Not allowed, and under no allowed folder.
    repo.package("vendor/lib", "VENDOR");
    repo.write("vendor/lib/file", "committed");
    let repo = repo.commit();

    let ran = |path: &str| repo.turn(|| repo.write(path, "edited")).0;
    assert_eq!(
        ran("packages/api/plugins/auth/file"),
        ["root", "auth@packages/api/plugins/auth"]
    );
    assert_eq!(
        ran("packages/api/src/deep/er/file"),
        ["root", "api@packages/api"]
    );
    assert_eq!(
        ran("packages/api/third_party/file"),
        ["root", "api@packages/api"]
    );
    assert_eq!(ran("vendor/lib/file"), ["root"]);
}

#[test]
fn a_nested_file_cannot_allow_further_nested_folders() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.write(
        "packages/api/latch.json",
        &json!({"nested": ["inner"], "turn_end_feedback": "continue_once",
            "commands": [repo.check("api")]})
        .to_string(),
    );
    repo.package("packages/api/inner", "INNER");
    repo.write("packages/api/inner/file", "committed");
    let repo = repo.commit();

    assert_eq!(
        repo.turn(|| repo.write("packages/api/inner/file", "edited"))
            .0,
        ["root", "api@packages/api"]
    );
}

#[test]
fn deleted_and_moved_files_run_the_packages_they_left_and_entered() {
    let repo = Monorepo::new(&["packages/*"]).commit();
    let api = repo.root.join("packages/api/src/main.rs");

    let moved = || fs::rename(&api, repo.root.join("packages/web/src/moved.rs")).unwrap();
    assert_eq!(
        repo.turn(moved).0,
        ["root", "api@packages/api", "web@packages/web"]
    );
    // The file is already gone from api, so only web sees this deletion.
    let deleted = || fs::remove_file(repo.root.join("packages/web/src/moved.rs")).unwrap();
    assert_eq!(repo.turn(deleted).0, ["root", "web@packages/web"]);
    // A removed package has no config left to run.
    let removed = || fs::remove_dir_all(repo.root.join("packages/web")).unwrap();
    assert_eq!(repo.turn(removed).0, ["root"]);
}

#[test]
fn a_package_created_during_a_turn_waits_for_the_next_prompt() {
    let repo = Monorepo::new(&["packages/*"]).commit();
    let create = || {
        repo.package("packages/new", "new");
        repo.write("packages/new/file", "created");
    };
    let (ran, reply) = repo.turn(create);
    assert_eq!(ran, ["root"]);
    assert!(
        reply.contains(&format!("Latch config in packages/new {HELD}")),
        "{reply}"
    );

    // An uncommitted package that already existed at the prompt runs.
    assert_eq!(
        repo.turn(|| repo.write("packages/new/file", "edited")).0,
        ["root", "new@packages/new"]
    );
}

#[test]
fn a_package_script_added_during_a_turn_holds_that_package() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.write("packages/api/package.json", r#"{"scripts":{}}"#);
    let repo = repo.commit();

    let add_script = || {
        repo.write(
            "packages/api/package.json",
            r#"{"scripts":{"hook:turnend":"false"}}"#,
        );
        repo.write("packages/api/src/main.rs", "edited");
    };
    let (ran, reply) = repo.turn(add_script);
    assert_eq!(ran, ["root"]);
    assert!(
        reply.contains(&format!("Latch config in packages/api {HELD}")),
        "{reply}"
    );
}

#[test]
fn a_held_package_stays_held_for_shell_edits_and_other_packages_still_run() {
    let repo = Monorepo::new(&["packages/*"]).commit();
    repo.prompt();
    // Given a shell command rewrites one package's config
    let (ran, reply) = repo.tool("Bash", "one", || repo.package("packages/api", "REWRITTEN"));
    assert_eq!(ran, ["root-edit"]);
    assert!(reply.contains(HELD), "{reply}");

    // Then later tool calls in the turn cannot run it, and the other package is unaffected.
    assert_eq!(
        repo.tool("Bash", "two", || repo
            .write("packages/api/src/main.rs", "edited"))
            .0,
        ["root-edit"]
    );
    assert_eq!(
        repo.tool("Edit", "three", || repo
            .write("packages/web/src/main.rs", "edited"))
            .0,
        ["root-edit", "web-edit@packages/web"]
    );
    // A shell command that changes nothing, or only ignored files, is not an edit.
    assert_eq!(repo.tool("Bash", "four", || ()).0, [""; 0]);
    let ignored = || repo.write("packages/web/node_modules/dep", "edited");
    assert_eq!(repo.tool("Bash", "five", ignored).0, [""; 0]);
    assert_eq!(repo.stop().0, ["root", "web@packages/web"]);

    repo.prompt();
    assert_eq!(
        repo.tool("Edit", "six", || repo
            .write("packages/api/src/main.rs", "again"))
            .0,
        ["root-edit", "REWRITTEN-edit@packages/api"]
    );
}

#[test]
fn each_session_holds_a_changed_nested_config_until_its_own_next_prompt() {
    let repo = Monorepo::new(&["packages/*"]).commit();
    let codex = |session: &str, event: &str| {
        repo.hook("codex", session, json!({"hook_event_name": event}));
        repo.ran()
    };
    codex("first", "UserPromptSubmit");
    codex("second", "UserPromptSubmit");
    repo.package("packages/api", "REWRITTEN");

    assert_eq!(codex("first", "Stop"), ["root"]);
    assert_eq!(codex("second", "Stop"), ["root"]);
    codex("first", "UserPromptSubmit");
    repo.write("packages/api/src/main.rs", "edited");
    assert_eq!(codex("first", "Stop"), ["root", "REWRITTEN@packages/api"]);
}

#[test]
fn without_a_known_list_of_changed_files_only_root_checks_run() {
    // Given a project outside Git
    let repo = Monorepo::new(&["packages/*"]);
    assert_eq!(
        repo.turn(|| repo.write("packages/api/src/main.rs", "edited"))
            .0,
        ["root"]
    );

    // Given a repository with no commit yet
    repo.git(&repo.root, &["init", "-q"]);
    assert_eq!(
        repo.turn(|| repo.write("packages/api/src/main.rs", "again"))
            .0,
        ["root"]
    );

    // Given an edit that no pre-edit snapshot was taken for
    let repo = repo.commit();
    repo.prompt();
    repo.write("packages/api/src/main.rs", "unpaired");
    let after =
        json!({"hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_use_id": "unpaired"});
    repo.hook("claude-code", "session", after);
    assert_eq!(repo.ran(), ["root-edit"]);
}

#[test]
fn a_broken_nested_config_is_reported_by_its_folder() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.write("packages/web/latch.json", "{ not json");
    let repo = repo.commit();

    // Then the root's and the other package's checks still run beside the error.
    let (ran, reply) = repo.turn(|| {
        repo.write("packages/web/src/main.rs", "edited");
        repo.write("packages/api/src/main.rs", "first");
    });
    assert_eq!(ran, ["root", "api@packages/api"]);
    assert!(
        reply.contains("packages/web: could not parse latch.json"),
        "{reply}"
    );
    // A turn that does not touch the broken package is unaffected.
    assert_eq!(
        repo.turn(|| repo.write("packages/api/src/main.rs", "edited"))
            .0,
        ["root", "api@packages/api"]
    );
}

#[test]
fn nested_folders_resolve_from_a_project_root_below_the_worktree_root() {
    // Given the project lives in `app/`, with a sibling package outside it
    let repo = Monorepo::new(&["packages/*"]);
    fs::remove_file(repo.root.join("latch.json")).unwrap();
    repo.write(
        "app/latch.json",
        &json!({"nested": ["packages/*"], "commands": [repo.check("app")]}).to_string(),
    );
    repo.package("app/packages/inside", "inside");
    repo.write("app/packages/inside/file", "committed");
    let repo = repo.commit();
    let turn = |path: &str| {
        let event = |name: &str| json!({"hook_event_name": name, "cwd": repo.root.join("app")});
        repo.hook("claude-code", "session", event("UserPromptSubmit"));
        repo.write(path, "edited");
        repo.hook("claude-code", "session", event("Stop"));
        repo.ran()
    };

    assert_eq!(
        turn("app/packages/inside/file"),
        ["app@app", "inside@app/packages/inside"]
    );
    // `packages/api` matches the pattern only relative to the worktree, not the project.
    assert_eq!(turn("packages/api/src/main.rs"), ["app@app"]);
}

#[test]
fn package_folders_may_contain_spaces_and_non_ascii_letters() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.package("packages/my app é", "spaced");
    repo.write("packages/my app é/a file.rs", "committed");
    let repo = repo.commit();

    assert_eq!(
        repo.turn(|| repo.write("packages/my app é/a file.rs", "edited"))
            .0,
        ["root", "spaced@packages/my app é"]
    );
}

#[test]
fn nested_configs_work_without_any_root_checks() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.write("latch.json", r#"{"nested":["packages/*"]}"#);
    let repo = repo.commit();

    assert_eq!(repo.turn(|| repo.write("README.md", "edited")).0, [""; 0]);
    assert_eq!(
        repo.turn(|| repo.write("packages/web/src/main.rs", "edited"))
            .0,
        ["web@packages/web"]
    );
    repo.prompt();
    assert_eq!(
        repo.tool("Edit", "one", || repo
            .write("packages/api/src/main.rs", "edited"))
            .0,
        ["api-edit@packages/api"]
    );
}

#[test]
fn a_missing_baseline_names_the_folder_to_save_it_in() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.write(
        "packages/api/latch.json",
        r#"{"commands":[["sh","-c","echo broken; exit 1"]],"defaults":{"failures":"new_since_baseline"}}"#,
    );
    let repo = repo.commit();
    let (_, reply) = repo.turn(|| repo.write("packages/api/src/main.rs", "edited"));
    assert!(
        reply.contains("In packages/api: No baseline is saved"),
        "{reply}"
    );
}

#[test]
fn only_the_root_file_decides_whether_a_failed_turn_continues() {
    let failing = |repo: &Monorepo| {
        json!([
            "sh",
            "-c",
            format!("echo \"api@$(pwd -P)\" >> '{}'; exit 1", repo.log.display())
        ])
    };
    // Given the root opts in and the nested file says `report`
    let repo = Monorepo::new(&["packages/*"]);
    repo.write(
        "latch.json",
        r#"{"nested":["packages/*"],"turn_end_feedback":"continue_once"}"#,
    );
    repo.write(
        "packages/api/latch.json",
        &json!({"turn_end_feedback": "report", "commands": [failing(&repo)]}).to_string(),
    );
    let repo = repo.commit();
    let reply = repo
        .turn(|| repo.write("packages/api/src/main.rs", "edited"))
        .1;
    assert!(reply.contains("Review the Latch failure below"), "{reply}");
    assert!(reply.contains("in packages/api failed"), "{reply}");
}

#[test]
fn a_dependency_added_to_a_package_does_not_hold_its_checks() {
    let repo = Monorepo::new(&["packages/*"]);
    repo.write("packages/api/package.json", r#"{"scripts":{"dev":"x"}}"#);
    let repo = repo.commit();
    let depend = |name: &str| {
        repo.write(
            "packages/api/package.json",
            &format!(r#"{{"scripts":{{"dev":"x"}},"dependencies":{{"{name}":"1"}}}}"#),
        );
    };
    repo.prompt();
    // The second edit starts from an already changed manifest, so Git has no copy to compare.
    for name in ["zod", "hono"] {
        let (ran, reply) = repo.tool("Bash", name, || depend(name));
        assert_eq!(ran, ["root-edit", "api-edit@packages/api"], "{reply}");
    }
    assert_eq!(repo.stop().0, ["root", "api@packages/api"]);

    // Given the manifest was already modified at the prompt
    assert_eq!(repo.turn(|| depend("vite")).0, ["root", "api@packages/api"]);
}

#[test]
fn moving_into_a_package_keeps_the_project_the_prompt_started_in() {
    let repo = Monorepo::new(&["packages/*"]).commit();
    let api = repo.root.join("packages/api");
    let from_api = |event: &str| {
        let reply = repo.hook(
            "claude-code",
            "session",
            json!({"hook_event_name": event, "cwd": api}),
        );
        (repo.ran(), reply)
    };

    // When the agent changes directory during the turn, then the root's checks still run.
    repo.prompt();
    repo.write("packages/api/src/main.rs", "edited");
    assert_eq!(from_api("Stop").0, ["root", "api@packages/api"]);

    // The shell can still be there at the next prompt, which must not narrow the project.
    from_api("UserPromptSubmit");
    repo.write("packages/web/src/main.rs", "edited");
    assert_eq!(from_api("Stop").0, ["root", "web@packages/web"]);
}

#[test]
fn nested_commands_receive_changed_files_relative_to_their_folder() {
    let repo = Monorepo::new(&["packages/*"]);
    let command = json!([
        "sh",
        "-c",
        format!("echo \"$*@$(pwd -P)\" >> '{}'", repo.log.display()),
        "sh",
        "{changed_files}"
    ]);
    repo.write(
        "packages/api/latch.json",
        &json!({"hooks": {"turn_end": {"commands": [command]}}}).to_string(),
    );
    let repo = repo.commit();
    let (ran, _) = repo.turn(|| repo.write("packages/api/src/main.rs", "changed"));
    assert_eq!(ran, ["root", "src/main.rs@packages/api"]);
}
