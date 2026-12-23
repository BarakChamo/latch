//! Verifies harness hook decisions across real Git and Latch processes.

#![cfg(unix)]

use serde_json::{Value, json};
use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

#[test]
fn status_distinguishes_automatic_checks_from_skipped_turns() {
    let project = Project::new();
    project.init();
    let status = || {
        let result = Command::new(env!("CARGO_BIN_EXE_latch"))
            .arg("status")
            .current_dir(project.root.path())
            .env("XDG_STATE_HOME", project.harness_home.path())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    assert!(status()["last_prompt_unix_seconds"].is_null());
    project.hook("UserPromptSubmit", "first", false);
    assert!(status()["last_prompt_unix_seconds"].is_number());
    assert!(status()["checks"][1]["last_check"].is_null());
    project.hook("Stop", "first", false);
    assert_eq!(status()["checks"][1]["last_check"]["outcome"], "unchanged");
    project.hook("UserPromptSubmit", "second", false);
    project.write("tracked", "second");
    assert_eq!(project.hook("Stop", "second", false), json!({}));
    assert_eq!(status()["checks"][1]["last_check"]["outcome"], "passed");
    assert!(project.checked());
    // Held checks must not leave the earlier pass as the latest result.
    project.hook("UserPromptSubmit", "third", false);
    project.write("latch.json", r#"{"commands":[["true"]]}"#);
    project.hook("Stop", "third", false);
    assert_eq!(
        status()["checks"][1]["last_check"]["outcome"],
        "config_changed"
    );
}

#[test]
fn bundled_skills_make_the_agent_confirm_coverage_before_trusting_silence() {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let [claude, codex, copilot] = ["claude-code", "codex", "copilot"].map(|plugin| {
        fs::read_to_string(plugins.join(plugin).join("skills/latch-checks/SKILL.md")).unwrap()
    });
    assert_eq!(claude, codex);
    assert_eq!(claude, copilot);
    assert!(claude.contains("`latch_status`"), "{claude}");
    // The description alone can decide whether the agent loads the rest.
    assert!(
        !claude.contains("Silence means the checks passed"),
        "{claude}"
    );
}

struct Project {
    root: tempfile::TempDir,
    harness_home: tempfile::TempDir,
}

impl Project {
    fn new() -> Self {
        let project = Self {
            root: tempfile::tempdir().expect("create project"),
            harness_home: tempfile::tempdir().expect("create harness home"),
        };
        project.write(
            "latch.json",
            r#"{"commands":[["sh","-c","touch checked"]]}"#,
        );
        project
    }

    fn write(&self, path: &str, contents: &str) {
        fs::write(self.root.path().join(path), contents).expect("write project file");
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(self.root.path())
            .args([
                "-c",
                "user.name=Latch Test",
                "-c",
                "user.email=latch@example.test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .expect("run Git");
        assert!(output.status.success(), "{output:?}");
    }

    fn init(&self) {
        self.git(&["init"]);
        self.write("tracked", "committed");
        self.write(".gitignore", "checked\nignored\n");
        self.git(&["add", "."]);
        self.git(&["commit", "-m", "initial"]);
    }

    fn hook(&self, event: &str, turn: &str, retry: bool) -> Value {
        self.hook_request("codex", event, Some(turn), retry)
    }

    fn claude_code_hook(&self, event: &str, retry: bool) -> Value {
        self.hook_request("claude-code", event, None, retry)
    }

    fn hook_request(&self, adapter: &str, event: &str, turn: Option<&str>, retry: bool) -> Value {
        let payload = json!({
            "hook_event_name": event,
            "session_id": "session",
            "cwd": self.root.path(),
            "stop_hook_active": retry,
        });
        self.send_hook(adapter, turn, payload)
    }

    fn send_hook(&self, adapter: &str, turn: Option<&str>, mut payload: Value) -> Value {
        if let Some(turn) = turn {
            payload["turn_id"] = json!(turn);
        }
        let output = self.invoke_hook(&[adapter], payload);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).expect("hook stdout is JSON")
    }

    fn copilot(&self, event: &str, mut fields: Value) -> Output {
        fields["sessionId"] = json!("session");
        fields["cwd"] = json!(self.root.path());
        self.invoke_hook(&["copilot", event], fields)
    }

    fn invoke_hook(&self, args: &[&str], payload: Value) -> Output {
        self.invoke_hook_with_env(args, payload, &[])
    }

    fn invoke_hook_with_env(
        &self,
        args: &[&str],
        payload: Value,
        extra_env: &[(&str, Option<&str>)],
    ) -> Output {
        let path = env::var_os("PATH").unwrap_or_default();
        let path = env::join_paths(
            std::iter::once(self.harness_home.path().to_path_buf()).chain(env::split_paths(&path)),
        )
        .expect("test executable search path");
        let mut command = Command::new(env!("CARGO_BIN_EXE_latch"));
        for &(key, value) in extra_env {
            if let Some(value) = value {
                command.env(key, value);
            } else {
                command.env_remove(key);
            }
        }
        let mut child = command
            .arg("hook")
            .args(args)
            .env("CODEX_HOME", self.harness_home.path())
            .env("CLAUDE_CONFIG_DIR", self.harness_home.path())
            .env("COPILOT_HOME", self.harness_home.path())
            .env("PI_CODING_AGENT_DIR", self.harness_home.path())
            .env("OPENHANDS_PERSISTENCE_DIR", self.harness_home.path())
            .env("KIMI_CODE_HOME", self.harness_home.path())
            .env("CURSOR_CONFIG_DIR", self.harness_home.path())
            .env("DEVIN_HOME", self.harness_home.path())
            .env("GROK_HOME", self.harness_home.path())
            .env("KIRO_HOME", self.harness_home.path())
            .env("GEMINI_CLI_HOME", self.harness_home.path())
            .env("ANTIGRAVITY_LATCH_HOME", self.harness_home.path())
            .env("XDG_STATE_HOME", self.harness_home.path())
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start Latch hook");
        writeln!(child.stdin.take().expect("hook stdin"), "{payload}").expect("send hook input");
        child.wait_with_output().expect("collect hook output")
    }

    fn checked(&self) -> bool {
        self.root.path().join(Path::new("checked")).exists()
    }
}

fn linked_worktree(project: &Project, path: &Path) {
    project.git(&[
        "worktree",
        "add",
        "--detach",
        path.to_str().unwrap(),
        "HEAD",
    ]);
}

fn worktree_hook(project: &Project, directory: &Path, event: &str) -> Value {
    project.send_hook(
        "codex",
        Some("shared-turn"),
        json!({
            "hook_event_name": event,
            "session_id": "shared-session",
            "cwd": directory,
            "tool_name": "apply_patch",
            "tool_use_id": "shared-edit",
            "stop_hook_active": false,
        }),
    )
}

#[test]
fn main_checkout_skips_changes_inside_an_unignored_nested_worktree() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"hooks":{
            "after_edit":{"commands":[["sh","-c","echo edit >> checked"]]},
            "turn_end":{"commands":[["sh","-c","echo turn >> checked"]]}
        }}"#,
    );
    project.init();
    let root = project.root.path();
    let nested = root.join("nested linked checkout");
    linked_worktree(&project, &nested);

    worktree_hook(&project, root, "UserPromptSubmit");
    worktree_hook(&project, root, "PreToolUse");
    fs::write(
        nested.join("tracked"),
        "changed only in the nested worktree",
    )
    .unwrap();
    worktree_hook(&project, root, "PostToolUse");
    worktree_hook(&project, root, "Stop");
    assert!(
        !project.checked(),
        "nested edits triggered the main checkout"
    );

    worktree_hook(&project, root, "UserPromptSubmit");
    worktree_hook(&project, root, "PreToolUse");
    project.write("tracked", "changed in the main checkout");
    worktree_hook(&project, root, "PostToolUse");
    worktree_hook(&project, root, "Stop");
    assert_eq!(
        fs::read_to_string(root.join("checked")).unwrap(),
        "edit\nturn\n"
    );
}

#[test]
fn linked_worktrees_use_their_own_config_and_baselines() {
    let project = Project::new();
    project.init();
    let root = project.root.path();
    let nested = root.join("nested linked checkout");
    let adjacent = tempfile::Builder::new()
        .prefix("latch adjacent checkout ")
        .tempdir_in(root.parent().unwrap())
        .unwrap();
    for (directory, label) in [(nested.as_path(), "nested"), (adjacent.path(), "adjacent")] {
        linked_worktree(&project, directory);
        fs::write(
            directory.join("latch.json"),
            json!({
                "defaults": {"on_success": "output"},
                "hooks": {
                    "after_edit": {"paths": ["tracked"], "commands": [["sh", "-c", "echo edit >> checked"]]},
                    "turn_end": {"paths": ["tracked"], "commands": [["sh", "-c", format!("echo turn >> checked; echo {label}")]]},
                }
            })
            .to_string(),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_latch"))
            .args(["run", "turn_end"])
            .current_dir(directory)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, format!("{label}\n").as_bytes());
        fs::remove_file(directory.join("checked")).unwrap();
        fs::write(directory.join("tracked"), "already dirty").unwrap();
    }

    // The same session, turn, and tool call IDs must not overwrite another worktree's state.
    let nested = nested.as_path();
    let adjacent = adjacent.path();
    for (changed, unchanged) in [(nested, adjacent), (adjacent, nested)] {
        for directory in [nested, adjacent] {
            worktree_hook(&project, directory, "UserPromptSubmit");
            worktree_hook(&project, directory, "PreToolUse");
        }
        fs::write(changed.join("tracked"), "edited an already-dirty file").unwrap();
        for directory in [nested, adjacent] {
            worktree_hook(&project, directory, "PostToolUse");
            worktree_hook(&project, directory, "Stop");
        }
        assert_eq!(
            fs::read_to_string(changed.join("checked")).unwrap(),
            "edit\nturn\n"
        );
        assert!(
            !unchanged.join("checked").exists(),
            "no-op triggered {}",
            unchanged.display()
        );
        fs::remove_file(changed.join("checked")).unwrap();
    }
    assert!(
        !project.checked(),
        "a linked worktree ran commands in the main checkout"
    );
}

#[test]
fn extensions_skip_no_ops_and_surface_changed_edit_and_turn_failures() {
    for adapter in ["opencode", "pi"] {
        let project = Project::new();
        project.write(
            "latch.json",
            r#"{"hooks":{
                "after_edit":{"commands":[["sh","-c","echo edit >&2; exit 1"]]},
                "turn_end":{"commands":[["sh","-c","echo turn >> checked; echo turn >&2; exit 1"]]}
            }}"#,
        );
        project.init();
        project.write("tracked", "already dirty");
        let hook = |event: &str, turn: &str| {
            let payload = json!({
                "hook_event_name": event, "session_id": "session", "cwd": project.root.path(),
                "turn_id": turn, "tool_use_id": "edit-call", "tool_name": "edit",
                "stop_hook_active": false,
            });
            let result = project.invoke_hook(&[adapter], payload);
            assert!(result.status.success(), "{result:?}");
            String::from_utf8(result.stdout).unwrap()
        };

        assert_eq!(hook("UserPromptSubmit", "first"), "");
        hook("PreToolUse", "first");
        assert_eq!(hook("PostToolUse", "first"), "");
        assert_eq!(hook("Stop", "first"), "");

        hook("UserPromptSubmit", "second");
        hook("PreToolUse", "second");
        project.write("tracked", "dirty with a new edit");
        assert!(hook("PostToolUse", "second").contains("Latch checks failed."));
        assert!(hook("Stop", "second").contains("Latch checks failed."));
        assert_eq!(
            fs::read_to_string(project.root.path().join("checked")).unwrap(),
            "turn\n"
        );

        let next = hook("UserPromptSubmit", "third");
        if adapter == "opencode" {
            assert!(next.contains("failed checks at the end of the previous turn"));
        } else {
            assert!(next.is_empty()); // Pi persists the turn-end report in its own history.
        }
        assert!(hook("UserPromptSubmit", "fourth").is_empty());
    }
}

#[test]
fn rejects_invalid_hook_events_without_blocking_copilot_edits() {
    let project = Project::new();
    let codex = project.invoke_hook(
        &["codex"],
        json!({
            "cwd": project.root.path(), "session_id": "session",
            "hook_event_name": "UserPromptSubmit"
        }),
    );
    assert_eq!(codex.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&codex.stderr).contains("turn ID for Codex"));
    let copilot = project.copilot("preToolUse", json!({}));
    assert!(copilot.status.success());
    assert!(copilot.stdout.is_empty());
    assert!(String::from_utf8_lossy(&copilot.stderr).contains("missing toolName"));
    assert!(!project.checked());
}

#[test]
fn compact_failure_output_preserves_late_diagnostics_and_other_failures() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"defaults":{"failure_output":"compact"},"hooks":{"turn_end":[
            {"when":"always","commands":[
                ["sh","-c","yes 'passing test' | head -500; printf '%s\\n' 'test parse_input ... FAILED' 'src/lib.rs:85: assertion failed' 'test result: FAILED. 1 failed'; exit 7"],
                ["sh","-c","echo 'another failure' >&2; exit 8"]
            ]},
            {"when":"always","failure_output":"excerpt","commands":[
                ["sh","-c","yes 'unrecognized log' | head -500; echo 'outside excerpt'; exit 9"]
            ]}
        ]}}"#,
    );
    let result = project.hook("Stop", "1", false);
    let report = result["systemMessage"]
        .as_str()
        .expect("failed check report");
    assert!(report.contains("test parse_input ... FAILED"), "{report}");
    assert!(
        report.contains("src/lib.rs:85: assertion failed"),
        "{report}"
    );
    assert!(report.contains("test result: FAILED. 1 failed"), "{report}");
    assert!(report.contains("another failure"), "{report}");
    assert!(!report.contains("passing test"), "{report}");
    assert!(report.contains("unrecognized log"), "{report}");
    assert!(!report.contains("outside excerpt"), "{report}");
}

#[test]
fn skips_preexisting_dirty_files_and_ignored_output() {
    let project = Project::new();
    project.init();
    project.write("tracked", "already dirty");
    project.write("untracked", "already here");
    assert_eq!(project.hook("UserPromptSubmit", "1", false), json!({}));
    project.write("ignored", "new generated output");
    assert_eq!(project.hook("Stop", "1", false), json!({}));
    assert!(!project.checked());
}

#[test]
fn detects_further_edits_to_dirty_tracked_and_untracked_files() {
    for file in ["tracked", "untracked"] {
        let project = Project::new();
        project.init();
        project.write(file, "baseline");
        project.hook("UserPromptSubmit", "1", false);
        project.write(file, "modified");
        assert_eq!(project.hook("Stop", "1", false), json!({}));
        assert!(project.checked(), "change to {file} was missed");
    }
}

#[test]
fn checks_after_an_edit_is_committed_during_the_turn() {
    let project = Project::new();
    project.init();
    project.hook("UserPromptSubmit", "1", false);
    project.write("tracked", "edited and committed");
    project.git(&["commit", "-am", "edit"]);
    project.hook("Stop", "1", false);
    assert!(project.checked());
}

#[test]
fn checks_when_baseline_is_missing_or_does_not_match_the_turn() {
    let project = Project::new();
    project.init();
    project.hook("UserPromptSubmit", "old", false);
    project.hook("Stop", "new", false);
    assert!(project.checked());
}

#[test]
fn checks_in_a_non_git_project() {
    let project = Project::new();
    project.hook("UserPromptSubmit", "1", false);
    project.hook("Stop", "1", false);
    assert!(project.checked());
}

#[test]
fn both_harnesses_report_failure_once_without_continuing() {
    for (adapter, turn) in [("codex", Some("1")), ("claude-code", None)] {
        let project = Project::new();
        project.init();
        project.write(
            "latch.json",
            r#"{"commands":[["sh","-c","echo ran >> ignored; echo stdout; echo stderr >&2; exit 7"]]}"#,
        );
        project.hook_request(adapter, "UserPromptSubmit", turn, false);
        project.write("tracked", "changed");

        let response = project.hook_request(adapter, "Stop", turn, false);
        let message = response["systemMessage"].as_str().expect("failure message");
        assert!(
            message.contains("stdout") && message.contains("stderr"),
            "{message}"
        );
        assert!(message.contains("exit status: 7"));
        assert_eq!(response.as_object().expect("hook response").len(), 1);

        // Another hook can continue the agent. Latch must still only run once.
        assert_eq!(project.hook_request(adapter, "Stop", turn, true), json!({}));
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "ran\n"
        );
    }
}

#[test]
fn hooks_skip_projects_without_config() {
    let project = Project::new();
    fs::remove_file(project.root.path().join("latch.json")).expect("remove fixture config");
    assert_eq!(project.hook("Stop", "1", false), json!({}));
}

#[test]
fn zero_config_hooks_run_native_scripts_only_after_changes() {
    let project = Project::new();
    fs::remove_file(project.root.path().join("latch.json")).unwrap();
    project.write(
        "package.json",
        r#"{"scripts":{"hook:afteredit":"echo edit","hook:turnend":"echo turn"}}"#,
    );
    project.init();
    let npm = project.harness_home.path().join("npm");
    fs::write(
        &npm,
        "#!/bin/sh\ntest \"$1\" = run || exit 9\nprintf '%s\\n' \"$2\" >> ignored\n",
    )
    .unwrap();
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).unwrap();
    let edit = |event, turn| {
        project.send_hook(
            "codex",
            Some(turn),
            json!({
                "hook_event_name":event, "session_id":"session", "cwd":project.root.path(),
                "tool_name":"apply_patch", "tool_use_id":"edit",
            }),
        )
    };
    let log = project.root.path().join("ignored");
    project.hook("UserPromptSubmit", "unchanged", false);
    assert_eq!(edit("PreToolUse", "unchanged"), json!({}));
    assert_eq!(edit("PostToolUse", "unchanged"), json!({}));
    assert_eq!(project.hook("Stop", "unchanged", false), json!({}));
    assert!(!log.exists());

    project.hook("UserPromptSubmit", "changed", false);
    assert_eq!(edit("PreToolUse", "changed"), json!({}));
    project.write("tracked", "new content");
    assert_eq!(edit("PostToolUse", "changed"), json!({}));
    assert_eq!(project.hook("Stop", "changed", false), json!({}));
    assert_eq!(
        fs::read_to_string(log).unwrap(),
        "hook:afteredit\nhook:turnend\n"
    );
}

#[test]
fn a_reverted_edit_leaves_the_workspace_unchanged() {
    let project = Project::new();
    project.init();
    project.hook("UserPromptSubmit", "1", false);
    project.write("tracked", "temporary edit");
    project.write("tracked", "committed");
    assert_eq!(project.hook("Stop", "1", false), json!({}));
    assert!(!project.checked());
}

#[test]
fn checks_after_a_tracked_file_is_deleted() {
    let project = Project::new();
    project.init();
    project.hook("UserPromptSubmit", "1", false);
    fs::remove_file(project.root.path().join("tracked")).expect("delete tracked file");
    project.hook("Stop", "1", false);
    assert!(project.checked());
}

#[test]
fn interrupt_discards_the_baseline_for_that_turn() {
    let project = Project::new();
    project.init();
    project.hook("UserPromptSubmit", "1", false);
    assert_eq!(project.hook("Interrupt", "1", false), json!({}));
    let snapshots = project.harness_home.path().join("latch/baselines-v1");
    assert_eq!(
        fs::read_dir(snapshots)
            .expect("read baseline directory")
            .count(),
        0
    );
}

#[test]
fn claude_code_pairs_prompt_and_stop_without_a_turn_id() {
    let project = Project::new();
    project.init();
    assert_eq!(
        project.claude_code_hook("UserPromptSubmit", false),
        json!({})
    );
    assert_eq!(project.claude_code_hook("Stop", false), json!({}));
    assert!(!project.checked());

    project.claude_code_hook("UserPromptSubmit", false);
    project.write("tracked", "changed in a new turn");
    assert_eq!(project.claude_code_hook("Stop", false), json!({}));
    assert!(project.checked());
}

#[test]
fn claude_code_discards_the_baseline_when_the_session_ends_or_fails() {
    let project = Project::new();
    project.init();

    for event in ["SessionEnd", "StopFailure"] {
        project.claude_code_hook("UserPromptSubmit", false);
        let snapshots = project.harness_home.path().join("latch/baselines-v1");
        assert_eq!(
            fs::read_dir(&snapshots)
                .expect("read baseline directory")
                .count(),
            1
        );
        assert_eq!(project.claude_code_hook(event, false), json!({}));
        assert_eq!(
            fs::read_dir(snapshots)
                .expect("read baseline directory")
                .count(),
            0
        );
    }
}

#[test]
fn hidden_git_index_flags_neither_miss_an_edit_nor_check_a_quiet_turn() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        // Given a file whose edits Git does not report
        let project = Project::new();
        project.init();
        project.git(&["update-index", flag, "tracked"]);

        // When a turn changes nothing, then no check runs
        project.hook("UserPromptSubmit", "1", false);
        project.hook("Stop", "1", false);
        assert!(!project.checked(), "checked a quiet turn with {flag}");

        // When a turn edits the hidden file, then the check runs
        project.hook("UserPromptSubmit", "2", false);
        project.write("tracked", "hidden change");
        project.hook("Stop", "2", false);
        assert!(project.checked(), "missed a change hidden by {flag}");
    }
}

#[test]
fn a_sparse_checkout_checks_only_turns_that_change_files() {
    // Given a checkout that leaves out a folder
    let project = Project::new();
    for directory in ["kept", "left-out"] {
        fs::create_dir(project.root.path().join(directory)).unwrap();
        project.write(&format!("{directory}/file"), "committed");
    }
    project.init();
    project.git(&["sparse-checkout", "set", "kept"]);
    assert!(!project.root.path().join("left-out").exists());

    // When a turn changes nothing, then no check runs
    project.hook("UserPromptSubmit", "1", false);
    project.hook("Stop", "1", false);
    assert!(!project.checked());

    // When a turn edits a file, or creates one that was left out, then the check runs
    for (turn, path) in [("2", "kept/file"), ("3", "left-out/file")] {
        project.hook("UserPromptSubmit", turn, false);
        fs::create_dir_all(project.root.path().join("left-out")).unwrap();
        project.write(path, "edited");
        project.hook("Stop", turn, false);
        assert!(project.checked(), "missed {path}");
        fs::remove_file(project.root.path().join("checked")).unwrap();
    }
}

#[test]
fn staging_existing_dirty_content_does_not_count_as_a_worktree_edit() {
    let project = Project::new();
    project.init();
    project.write("tracked", "already dirty");
    project.hook("UserPromptSubmit", "1", false);
    project.git(&["add", "tracked"]);
    project.hook("Stop", "1", false);
    assert!(!project.checked());
}

#[test]
fn notices_an_untracked_file_added_with_a_line_break_in_its_name() {
    let project = Project::new();
    project.init();
    project.hook("UserPromptSubmit", "1", false);
    project.write("new\nfile", "added");
    project.hook("Stop", "1", false);
    assert!(project.checked());
}

#[test]
fn checks_in_git_repositories_before_the_first_commit() {
    let project = Project::new();
    project.git(&["init"]);
    project.hook("UserPromptSubmit", "1", false);
    project.hook("Stop", "1", false);
    assert!(project.checked());
}

#[test]
fn hook_can_inherit_always_and_override_the_git_gate() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{
        "defaults":{"when":"always","on_success":"output"},
        "hooks":{"turn_end":{"commands":[["sh","-c","touch checked; echo visible"]]}}
    }"#,
    );
    project.hook("UserPromptSubmit", "1", false);
    let response = project.hook("Stop", "1", false);
    assert!(
        response["systemMessage"]
            .as_str()
            .expect("success message")
            .contains("visible")
    );
    fs::remove_file(project.root.path().join("checked")).expect("clear execution marker");

    project.write(
        "latch.json",
        r#"{
        "defaults":{"when":"always"},
        "hooks":{"turn_end":{"when":"workspace_changed","commands":[["sh","-c","touch checked"]]}}
    }"#,
    );
    project.hook("UserPromptSubmit", "2", false);
    assert_eq!(project.hook("Stop", "2", false), json!({}));
    assert!(!project.checked());
}

#[test]
fn collect_keeps_later_failures_in_the_hook_report_after_a_long_first_failure() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{
        "hooks":{"turn_end":{"when":"always","commands":[
            ["sh","-c","yes noise | head -900; echo 'error: early-failure'; yes noise | head -900; exit 7"],
            ["sh","-c","echo later-failure; exit 8"]
        ]}}
    }"#,
    );
    let response = project.hook("Stop", "1", false);
    let report = response["systemMessage"].as_str().expect("failure report");
    // Without a setting, a long report keeps its diagnostics instead of only its first bytes.
    assert!(report.contains("error: early-failure"), "{report}");
    assert!(report.len() < 1_000, "{report}");
    assert!(report.contains("later-failure"));
    assert!(report.find("exit status: 7").unwrap() < report.find("exit status: 8").unwrap());
    assert_eq!(response.as_object().expect("hook response").len(), 1);
}

#[test]
fn a_turn_end_failure_is_delivered_once_to_the_next_prompt() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{"hooks":{"turn_end":{"commands":[
        ["sh","-c","echo ran >> ignored; echo next-prompt-failure; exit 7"]
    ]}}}"#,
    );
    project.hook("UserPromptSubmit", "1", false);
    project.write("tracked", "changed");
    let report = project.hook("Stop", "1", false);
    assert!(
        report["systemMessage"]
            .as_str()
            .unwrap()
            .contains("next-prompt-failure")
    );
    let next = project.hook("UserPromptSubmit", "2", false);
    let context = &next["hookSpecificOutput"];
    assert_eq!(context["hookEventName"], "UserPromptSubmit");
    assert!(
        context["additionalContext"]
            .as_str()
            .unwrap()
            .contains("next-prompt-failure")
    );
    assert_eq!(project.hook("Stop", "2", false), json!({}));
    assert_eq!(project.hook("UserPromptSubmit", "3", false), json!({}));
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "ran\n"
    );
}

#[test]
fn opt_in_after_edit_runs_for_native_edits_and_only_delivers_context_in_the_current_turn() {
    for (adapter, turn, edit_tool) in [
        ("codex", Some("1"), "apply_patch"),
        ("claude-code", None, "Edit"),
    ] {
        let project = Project::new();
        project.init();
        project.write(
            "latch.json",
            r#"{"hooks":{"after_edit":{"commands":[
            ["sh","-c","echo ran >> ignored; echo edit-failure; exit 8"]
        ]}}}"#,
        );
        let post_tool = |tool| {
            project.send_hook(adapter, turn, json!({
            "hook_event_name":"PostToolUse", "session_id":"session", "cwd":project.root.path(), "tool_name":tool
        }))
        };
        project.hook_request(adapter, "UserPromptSubmit", turn, false);
        assert_eq!(post_tool("Read"), json!({}));
        project.write("tracked", "changed by the edit");
        let response = post_tool(edit_tool);
        let context = &response["hookSpecificOutput"];
        assert_eq!(context["hookEventName"], "PostToolUse");
        assert!(
            context["additionalContext"]
                .as_str()
                .unwrap()
                .contains("edit-failure")
        );
        assert_eq!(response.as_object().unwrap().len(), 1);
        assert_eq!(
            project.hook_request(adapter, "Stop", turn, false),
            json!({})
        );
        assert_eq!(
            project.hook_request(adapter, "UserPromptSubmit", turn.map(|_| "2"), false),
            json!({})
        );
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "ran\n"
        );
    }
}

#[test]
fn copilot_reports_a_failed_stop_without_continuation_and_delivers_it_once() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{"hooks":{"turn_end":{"commands":[
        ["sh","-c","echo checked >> ignored; echo copilot-turn-failure; exit 7"]
    ]}}}"#,
    );

    assert!(
        project
            .copilot("userPromptSubmitted", json!({}))
            .status
            .success()
    );
    let unchanged = project.copilot("agentStop", json!({"stop_hook_active":false}));
    assert!(unchanged.status.success(), "{unchanged:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&unchanged.stdout).unwrap(),
        json!({})
    );

    assert!(
        project
            .copilot("userPromptSubmitted", json!({}))
            .status
            .success()
    );
    project.write("tracked", "changed");
    let failed = project.copilot("agentStop", json!({"stop_hook_active":false}));
    assert_eq!(failed.status.code(), Some(2));
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("copilot-turn-failure"));

    let original = "Original user prompt";
    assert!(
        project
            .copilot("userPromptSubmitted", json!({}))
            .status
            .success()
    );
    let prompt = project.copilot(
        "userPromptTransformed",
        json!({"transformedPrompt":original}),
    );
    let output: Value = serde_json::from_slice(&prompt.stdout).expect("prompt result");
    let transformed = output["modifiedTransformedPrompt"]
        .as_str()
        .expect("modified prompt");
    assert!(transformed.starts_with(original) && transformed.contains("copilot-turn-failure"));
    let later = project.copilot(
        "userPromptTransformed",
        json!({"transformedPrompt":original}),
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&later.stdout).unwrap(),
        json!({})
    );
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "checked\n"
    );
}

#[test]
fn copilot_attaches_after_edit_feedback_to_the_successful_tool_result() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{"hooks":{"after_edit":{"commands":[
        ["sh","-c","echo copilot-edit-failure >&2; exit 8"]
    ]}}}"#,
    );
    let read = project.copilot("postToolUse", json!({"toolName":"view"}));
    assert_eq!(
        serde_json::from_slice::<Value>(&read.stdout).unwrap(),
        json!({})
    );
    let edit = project.copilot("postToolUse", json!({"toolName":"edit"}));
    assert!(edit.status.success(), "{edit:?}");
    let output: Value = serde_json::from_slice(&edit.stdout).expect("post-tool result");
    assert!(
        output["additionalContext"]
            .as_str()
            .unwrap()
            .contains("copilot-edit-failure")
    );
    assert_eq!(output.as_object().unwrap().len(), 1);
}

#[test]
fn after_edit_compares_each_call_against_its_own_dirty_baseline() {
    for (adapter, turn, tool) in [
        ("codex", Some("turn"), "apply_patch"),
        ("claude-code", None, "Write"),
        ("copilot", None, "edit"),
    ] {
        let project = Project::new();
        project.init();
        project.write("tracked", "already dirty");
        project.write(
            "latch.json",
            r#"{"hooks":{"after_edit":{"commands":[
            ["sh","-c","echo ran >> ignored"]
        ]}}}"#,
        );
        if adapter == "copilot" {
            assert!(
                project
                    .copilot("userPromptSubmitted", json!({}))
                    .status
                    .success()
            );
        } else {
            project.hook_request(adapter, "UserPromptSubmit", turn, false);
        }
        let call =
            |before, id, args| {
                if adapter == "copilot" {
                    let event = if before { "preToolUse" } else { "postToolUse" };
                    let output = project.copilot(event, json!({"toolName":tool,"toolArgs":args}));
                    assert!(output.status.success(), "{output:?}");
                } else {
                    let event = if before { "PreToolUse" } else { "PostToolUse" };
                    project.send_hook(adapter, turn, json!({
                    "hook_event_name":event, "session_id":"session", "cwd":project.root.path(),
                    "tool_name":tool, "tool_use_id":id,
                }));
                }
            };
        call(
            true,
            "first",
            json!({"path": "tracked", "content":"updated"}),
        );
        project.write("tracked", "updated");
        call(
            false,
            "first",
            json!({"path": "tracked", "content":"updated"}),
        );
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "ran\n",
            "the first edit must trigger a check in {adapter}"
        );
        call(
            true,
            "second",
            json!({"path": "tracked", "content":"updated"}),
        );
        project.write("tracked", "updated");
        call(
            false,
            "second",
            json!({"path": "tracked", "content":"updated"}),
        );
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "ran\n",
            "{adapter}"
        );
    }
}

#[test]
fn path_and_extension_filters_match_the_same_changed_file() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{"hooks":{"turn_end":{
        "paths":["src/**"],"extensions":["ts",".TSX"],"commands":[["sh","-c","echo ran >> ignored"]]
    }}}"#,
    );
    fs::create_dir(project.root.path().join("src")).unwrap();
    project.write("src/dirty.ts", "preexisting");

    project.hook("UserPromptSubmit", "1", false);
    project.write("src/README.md", "docs edit");
    project.write("outside.ts", "code outside src");
    project.hook("Stop", "1", false);
    assert!(!project.root.path().join("ignored").exists());

    project.hook("UserPromptSubmit", "2", false);
    project.write("src/dirty.ts", "updated");
    project.hook("Stop", "2", false);
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "ran\n"
    );
}

#[test]
fn after_edit_filters_apply_to_the_edit_even_with_always() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{"hooks":{"after_edit":{"when":"always","extensions":["ts"],
        "commands":[["sh","-c","echo ran >> ignored"]]
    }}}"#,
    );
    let edit = |event, id| {
        project.send_hook(
            "codex",
            Some("1"),
            json!({
                "hook_event_name":event, "session_id":"session","cwd":project.root.path(),
                "tool_name":"apply_patch","tool_use_id":id
            }),
        )
    };

    edit("PreToolUse", "docs");
    project.write("README.mdx", "new docs");
    edit("PostToolUse", "docs");
    assert!(!project.root.path().join("ignored").exists());

    edit("PreToolUse", "code");
    project.write("main.TS", "new code");
    edit("PostToolUse", "code");
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "ran\n"
    );
}

#[test]
fn after_edit_runs_all_matching_entries_in_order() {
    for (adapter, turn, tool) in [
        ("codex", Some("turn"), "apply_patch"),
        ("claude-code", None, "Write"),
        ("copilot", None, "edit"),
    ] {
        let project = Project::new();
        project.init();
        project.write(
            "latch.json",
            r#"{"hooks":{"after_edit":[
                {"commands":[["sh","-c","echo lint >> ignored; touch generated.ts"]]},
                {"extensions":["md","mdx"],"commands":[["sh","-c","echo markdown >> ignored"]]},
                {"extensions":["ts"],"commands":[["sh","-c","echo typescript >> ignored"]]}
            ]}}"#,
        );
        let log = project.root.path().join("ignored");
        for (id, paths, expected) in [
            ("none", &[][..], ""),
            ("markdown", &["readme.md"][..], "lint\nmarkdown\n"),
            ("typescript", &["main.ts"][..], "lint\ntypescript\n"),
            (
                "both",
                &["readme.md", "main.ts"][..],
                "lint\nmarkdown\ntypescript\n",
            ),
            ("json", &["settings.json"][..], "lint\n"),
        ] {
            project.write("ignored", "");
            let call = |before| {
                if adapter == "copilot" {
                    let event = if before { "preToolUse" } else { "postToolUse" };
                    let output = project.copilot(event, json!({"toolName":tool,"toolArgs":id}));
                    assert!(output.status.success(), "{output:?}");
                    assert_eq!(
                        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                        json!({})
                    );
                } else {
                    let event = if before { "PreToolUse" } else { "PostToolUse" };
                    assert_eq!(project.send_hook(adapter, turn, json!({
                        "hook_event_name":event, "session_id":"session", "cwd":project.root.path(),
                        "tool_name":tool, "tool_use_id":id,
                    })), json!({}));
                }
            };
            call(true);
            for path in paths {
                project.write(path, id);
            }
            call(false);
            assert_eq!(
                fs::read_to_string(&log).unwrap(),
                expected,
                "{adapter}: {id}"
            );
        }
    }
}

#[test]
fn a_rename_out_of_a_filtered_directory_still_triggers_checks() {
    let project = Project::new();
    project.init();
    fs::create_dir(project.root.path().join("src")).unwrap();
    project.write("src/source.ts", "committed");
    project.git(&["add", "src/source.ts"]);
    project.git(&["commit", "-m", "add source"]);
    project.write(
        "latch.json",
        r#"{"hooks":{"turn_end":{"paths":["src/**"],"commands":[
        ["sh","-c","touch checked"]
    ]}}}"#,
    );

    project.hook("UserPromptSubmit", "1", false);
    project.git(&["mv", "src/source.ts", "moved.ts"]);
    project.hook("Stop", "1", false);
    assert!(project.checked());
}

#[test]
fn kimi_recovers_an_unfinished_stop_on_resume_without_repeating_the_check() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"commands":[["sh","-c","echo checked >> ignored; echo resume-failure >&2; exit 1"]]}"#,
    );
    project.init();
    let payload = |event| {
        json!({
            "hook_event_name": event,
            "cwd": project.root.path(),
            "session_id": "resumed",
            "turn_id": 1
        })
    };
    let send = |event| {
        let output = project.invoke_hook(&["kimi"], payload(event));
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };

    // Given a read-only turn whose process exited before Stop could run.
    assert!(send("UserPromptSubmit").is_empty());
    assert!(send("UserPromptSubmit").is_empty());
    assert!(!project.root.path().join("ignored").exists());

    // When Kimi exits during Stop's Git comparison, the resumed prompt still gets the failure.
    project.write("tracked", "changed");
    let git = project.harness_home.path().join("git");
    fs::write(&git, "#!/bin/sh\nkill -KILL \"$PPID\"\n").unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let stopped = project.invoke_hook(&["kimi"], payload("Stop"));
    fs::remove_file(git).unwrap();
    assert!(stopped.status.code().is_none(), "{stopped:?}");
    assert!(!project.root.path().join("ignored").exists());
    assert!(send("UserPromptSubmit").contains("resume-failure"));

    // Then a normal Stop and another prompt produce neither a duplicate check nor a duplicate report.
    assert!(send("Stop").is_empty());
    assert!(send("UserPromptSubmit").is_empty());
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "checked\n"
    );
}

#[test]
fn openhands_and_kimi_deliver_collected_failures_on_the_next_prompt() {
    for (host, tool) in [("openhands", "file_editor"), ("kimi", "Edit")] {
        let has_edit_hook = host == "openhands";
        let project = Project::new();
        project.write(
            "latch.json",
            r#"{"defaults":{"on_failure":"collect","failure_output":"tail","tail_lines":1},"hooks":{
                "after_edit":{"commands":[
                    ["sh","-c","echo edit >> ignored; printf 'full-log-marker\\nedit-first\\n'; exit 3"],
                    ["sh","-c","echo edit-second; exit 4"]
                ]},
                "turn_end":{"commands":[
                    ["sh","-c","echo stop >> ignored; printf 'full-stop-log\nstop-failed\n'; exit 5"],
                    ["sh","-c","echo stop-second; exit 6"]
                ]}
            }}"#,
        );
        project.init();
        project.write("tracked", "already dirty");
        let send = |event| {
            let fields = json!({"session_id":"session","tool_name":tool,
                "tool_input":{"path":"tracked","command":"str_replace"}});
            let mut payload = fields;
            if host == "openhands" {
                payload["event_type"] = json!(event);
                payload["working_dir"] = json!(project.root.path());
            } else {
                payload["hook_event_name"] = json!(event);
                payload["cwd"] = json!(project.root.path());
                payload["stop_hook_active"] = json!(false);
                if event == "Stop" {
                    payload["turn_id"] = json!(1);
                }
            }
            let output = project.invoke_hook(&[host], payload);
            assert!(output.status.success(), "{host}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };

        send("Stop"); // An internal session can stop without a foreground prompt.
        send("UserPromptSubmit");
        send("PreToolUse");
        send("PostToolUse");
        send("Stop");
        assert!(
            !project.root.path().join("ignored").exists(),
            "{host} ran checks for an unchanged turn"
        );

        send("UserPromptSubmit");
        send("PreToolUse");
        project.write("tracked", "new edit to dirty file");
        send("PostToolUse");
        let stop = send("Stop");
        if host == "openhands" {
            assert_eq!(serde_json::from_str::<Value>(&stop).unwrap(), json!({}));
        } else {
            assert!(stop.trim().is_empty());
        }

        let next_prompt = send("UserPromptSubmit");
        let markers = if has_edit_hook {
            &["edit-first", "edit-second", "stop-failed", "stop-second"][..]
        } else {
            &["stop-failed", "stop-second"][..]
        };
        for &marker in markers {
            assert!(
                next_prompt.contains(marker),
                "{host} lost {marker}: {next_prompt}"
            );
        }
        assert!(!send("UserPromptSubmit").contains("stop-failed"));
        let preview = next_prompt.replace("\\n", "\n");
        let log_path = preview
            .lines()
            .find_map(|line| line.strip_prefix("Saved log: "))
            .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_latch"))
            .current_dir(project.root.path())
            .env("XDG_STATE_HOME", project.harness_home.path())
            .args(["output", log_path, "--grep", "full-"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("full-"));
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            if has_edit_hook {
                "edit\nstop\n"
            } else {
                "stop\n"
            }
        );
    }
}

#[test]
fn cursor_keeps_edit_feedback_in_the_current_turn_and_allows_stop() {
    let project = Project::new();
    project.write("latch.json", r#"{"hooks":{
        "after_edit":{"commands":[["sh","-c","echo edit >> ignored; echo cursor-edit-failure; exit 1"]]},
        "turn_end":{"commands":[["sh","-c","echo stop >> ignored; echo cursor-stop-failure; exit 2"]]}
    }}"#);
    project.init();
    project.write("tracked", "already dirty");
    let send = |event, generation| {
        let output = project.invoke_hook(
            &["cursor"],
            json!({
                "hook_event_name": event,
                "conversation_id": "cursor-session",
                "generation_id": generation,
                "workspace_roots": [project.root.path()],
                "tool_name": "Write",
                "tool_use_id": "tool-call",
                "status": "completed"
            }),
        );
        assert!(output.status.success(), "{output:?}");
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        (response, String::from_utf8(output.stderr).unwrap())
    };
    send("beforeSubmitPrompt", "noop");
    send("preToolUse", "noop");
    assert_eq!(send("postToolUse", "noop").0, json!({}));
    send("stop", "noop");
    assert!(!project.root.path().join("ignored").exists());

    send("beforeSubmitPrompt", "edit");
    send("preToolUse", "edit");
    project.write("tracked", "new content in dirty file");
    assert!(
        send("postToolUse", "edit").0["additional_context"]
            .as_str()
            .unwrap()
            .contains("cursor-edit-failure")
    );
    let (stop, diagnostic) = send("stop", "edit");
    assert_eq!(stop, json!({}), "Stop must not request continuation");
    assert!(diagnostic.contains("cursor-stop-failure"));
    send("stop", "edit");
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "edit\nstop\n"
    );
}

#[test]
fn cursor_continues_once_after_a_failed_turn_and_rechecks_the_follow_up() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"turn_end_feedback":"continue_once","hooks":{"turn_end":{
            "commands":[["sh","-c","echo check >> ignored; grep -q fixed tracked || { echo cursor-failed; exit 1; }"]]
        }}}"#,
    );
    project.init();
    let send = |event, generation, loop_count, prompt: &str| {
        let output = project.invoke_hook(
            &["cursor"],
            json!({
                "hook_event_name": event,
                "conversation_id": "cursor-session",
                "generation_id": generation,
                "workspace_roots": [project.root.path()],
                "status": "completed",
                "loop_count": loop_count,
                "prompt": prompt,
            }),
        );
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    send("beforeSubmitPrompt", "original", 0, "Make an edit");
    project.write("tracked", "first edit");
    let stop = send("stop", "original", 0, "");
    let followup = stop["followup_message"].as_str().unwrap();
    assert!(followup.contains("cursor-failed"), "{stop}");

    // The follow-up generation's Stop rechecks the repair once, against the turn baseline.
    send("beforeSubmitPrompt", "auto", 0, followup);
    project.write("tracked", "fixed by the follow-up");
    assert_eq!(send("stop", "auto", 1, ""), json!({}));
    assert_eq!(send("stop", "auto", 0, ""), json!({}));
    assert_eq!(send("stop", "original", 0, ""), json!({}));
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "check\ncheck\n"
    );

    send("beforeSubmitPrompt", "manual", 0, "Try another edit");
    project.write("tracked", "manual follow-up edit");
    assert!(
        send("stop", "manual", 0, "")["followup_message"]
            .as_str()
            .is_some_and(|message| message.contains("cursor-failed"))
    );
}

#[test]
fn devin_grok_and_kiro_render_edit_reports_in_their_native_protocols() {
    for (host, tool) in [
        ("devin", "edit"),
        ("grok", "edit_file"),
        ("kiro", "fs_write"),
    ] {
        let project = Project::new();
        project.write("latch.json", r#"{"hooks":{
            "after_edit":{"commands":[["sh","-c","echo edit >> ignored; echo native-edit-failure; exit 1"]]},
            "turn_end":{"commands":[["sh","-c","echo stop >> ignored; echo native-stop-failure; exit 2"]]}
        }}"#);
        project.init();
        project.write("tracked", "already dirty");
        let send = |event| {
            let payload = if host == "grok" {
                json!({"hook_event_name":event,"sessionId":"session","cwd":project.root.path(),
                    "toolName":tool, "toolUseId":"tool-call", "toolInput":{"path":"tracked"},
                    "session_id":"session", "tool_name":tool, "tool_use_id":"tool-call",
                    "tool_input":{"path":"tracked"}})
            } else {
                json!({"hook_event_name":event,"session_id":"session","cwd":project.root.path(),
                    "tool_name":tool, "tool_use_id":"tool-call", "tool_input":{"path":"tracked"}})
            };
            let output = project.invoke_hook(&[host], payload);
            assert!(output.status.success(), "{host}: {output:?}");
            (
                String::from_utf8(output.stdout).unwrap(),
                String::from_utf8(output.stderr).unwrap(),
            )
        };
        send("UserPromptSubmit");
        send("PreToolUse");
        assert!(!send("PostToolUse").0.contains("native-edit-failure"));
        send("Stop");
        assert!(!project.root.path().join("ignored").exists());

        send("UserPromptSubmit");
        send("PreToolUse");
        project.write("tracked", "new content in dirty file");
        let (report, _) = send("PostToolUse");
        match host {
            "devin" | "grok" => assert!(serde_json::from_str::<Value>(&report).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("native-edit-failure")),
            _ => assert!(report.starts_with("Latch checks failed.") && report.contains("native-edit-failure")),
        }
        let (stop, diagnostic) = send("Stop");
        assert!(!stop.contains("decision"));
        assert!(!stop.contains("native-stop-failure"));
        if host == "grok" {
            assert!(diagnostic.contains("native-stop-failure"));
        } else {
            assert!(send("UserPromptSubmit").0.contains("native-stop-failure"));
        }
        send("Stop");
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "edit\nstop\n"
        );
    }
}

#[test]
fn opted_in_turn_failure_reaches_the_agent_and_rechecks_the_repair_once() {
    for host in [
        "codex",
        "claude-code",
        "copilot",
        "opencode",
        "openhands",
        "kimi",
        "grok",
        "pi",
    ] {
        let project = Project::new();
        project.write(
            "latch.json",
            r#"{"turn_end_feedback":"continue_once","defaults":{"when":"always"},
                "commands":[["sh","-c","echo ran >> checked; test -f fixed || { echo important-diagnostic >&2; exit 1; }"]]}"#,
        );
        let invoke = |event, active| {
            let mut payload = json!({
                "hook_event_name": event, "event_type": event,
                "session_id": "session", "sessionId": "session", "turn_id": "turn",
                "cwd": project.root.path(), "working_dir": project.root.path(),
            });
            let active_field = if host == "grok" {
                "stopHookActive"
            } else {
                "stop_hook_active"
            };
            payload[active_field] = json!(active);
            payload["extension_can_continue"] = json!(host == "opencode");
            if host == "copilot" {
                let name = if event == "Stop" {
                    "agentStop"
                } else {
                    "userPromptSubmitted"
                };
                project.invoke_hook(&[host, name], payload)
            } else {
                project.invoke_hook(&[host], payload)
            }
        };

        assert!(invoke("UserPromptSubmit", false).status.success());
        let report = invoke("Stop", false);
        if host == "kimi" {
            assert_eq!(report.status.code(), Some(2));
            assert!(String::from_utf8_lossy(&report.stderr).contains("important-diagnostic"));
        } else {
            assert!(report.status.success(), "{host}: {report:?}");
            let response: Value = serde_json::from_slice(&report.stdout).unwrap();
            match host {
                "claude-code" => {
                    assert!(response["decision"].is_null());
                    assert_eq!(response["hookSpecificOutput"]["hookEventName"], "Stop");
                    assert!(
                        response["hookSpecificOutput"]["additionalContext"]
                            .as_str()
                            .unwrap()
                            .contains("important-diagnostic")
                    );
                }
                "pi" | "opencode" => {
                    assert_eq!(response["continue"], true);
                    assert!(
                        response["systemMessage"]
                            .as_str()
                            .unwrap()
                            .contains("important-diagnostic")
                    );
                }
                _ => {
                    let decision = if host == "openhands" { "deny" } else { "block" };
                    assert_eq!(response["decision"], decision);
                    assert!(
                        response["reason"]
                            .as_str()
                            .unwrap()
                            .contains("important-diagnostic")
                    );
                }
            }
        }
        // The follow-up's Stop rechecks the repair. Pi and OpenCode send no second Stop.
        project.write("fixed", "");
        let active = !matches!(host, "kimi" | "openhands");
        let recheck = invoke("Stop", active);
        assert!(recheck.status.success(), "{host}: {recheck:?}");
        assert!(!String::from_utf8_lossy(&recheck.stdout).contains("decision"));
        let next_prompt = invoke("UserPromptSubmit", false);
        assert!(!String::from_utf8_lossy(&next_prompt.stdout).contains("important-diagnostic"));
        let runs = if matches!(host, "pi" | "opencode") {
            "ran\n"
        } else {
            "ran\nran\n"
        };
        assert_eq!(
            fs::read_to_string(project.root.path().join("checked")).unwrap(),
            runs,
            "{host}"
        );
    }
}

#[test]
fn copilot_without_a_continuation_guard_keeps_a_nonblocking_warning() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"turn_end_feedback":"continue_once","defaults":{"when":"always"},
            "commands":[["sh","-c","exit 1"]]}"#,
    );
    let response = project.copilot("agentStop", json!({}));
    assert_eq!(response.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&response.stderr).contains("Latch checks failed."));
    assert!(response.stdout.is_empty());
}

#[test]
fn copilot_ignores_its_own_follow_up_prompt_and_stale_stop_flag() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"turn_end_feedback":"continue_once","defaults":{"when":"always"},
            "commands":[["sh","-c","echo ran >> checked; exit 1"]]}"#,
    );
    let prompt = |text| project.copilot("userPromptSubmitted", json!({ "prompt": text }));
    assert!(prompt("Run the task.").status.success());
    let first = project.copilot("agentStop", json!({ "stop_hook_active": false }));
    assert!(first.status.success());
    let response: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(response["decision"], "block");
    assert!(
        prompt(response["reason"].as_str().unwrap())
            .status
            .success()
    );
    // The first follow-up Stop rechecks once and reports as a nonblocking warning.
    let recheck = project.copilot("agentStop", json!({}));
    assert_eq!(recheck.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&recheck.stderr).contains("Latch checks failed."));
    let repeated = project.copilot("agentStop", json!({ "stop_hook_active": false }));
    assert!(repeated.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&repeated.stdout).unwrap(),
        json!({})
    );
    assert_eq!(
        fs::read_to_string(project.root.path().join("checked")).unwrap(),
        "ran\nran\n"
    );
    assert!(prompt("Run another task.").status.success());
    let next = project.copilot("agentStop", json!({ "stop_hook_active": false }));
    assert!(next.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&next.stdout).unwrap()["decision"],
        "block"
    );
    assert_eq!(
        fs::read_to_string(project.root.path().join("checked")).unwrap(),
        "ran\nran\nran\n"
    );
}

#[test]
fn gemini_delivers_edit_failures_and_bounds_turn_end_feedback() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"hooks":{
            "after_edit":{"commands":[["sh","-c","echo edit >> ignored; echo gemini-edit-failure; exit 1"]]},
            "turn_end":{"commands":[["sh","-c","echo stop >> ignored; echo gemini-stop-failure; exit 1"]]}
        }}"#,
    );
    project.init();
    project.write("tracked", "already dirty");
    let send = |event, mut fields: Value| {
        fields["hook_event_name"] = json!(event);
        fields["session_id"] = json!("gemini-session");
        fields["cwd"] = json!(project.root.path());
        project.send_hook("gemini", None, fields)
    };
    let tool = json!({"tool_name": "write_file", "tool_input": {"file_path": "tracked"}});
    send("BeforeAgent", json!({"prompt": "Edit this file"}));
    send("BeforeTool", tool.clone());
    assert_eq!(send("AfterTool", tool.clone()), json!({}));
    assert_eq!(
        send("AfterAgent", json!({"stop_hook_active":false})),
        json!({})
    );

    send("BeforeAgent", json!({"prompt": "Change the file"}));
    send("BeforeTool", tool.clone());
    project.write("tracked", "new edit");
    let edit = send("AfterTool", tool);
    assert!(
        edit["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("gemini-edit-failure")
    );
    let stop = send("AfterAgent", json!({"stop_hook_active":false}));
    assert!(
        stop["systemMessage"]
            .as_str()
            .unwrap()
            .contains("gemini-stop-failure")
    );
    assert!(stop["decision"].is_null(), "{stop}");
    let next = send("BeforeAgent", json!({"prompt":"What failed?"}));
    assert!(
        next["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("gemini-stop-failure")
    );
    assert_eq!(
        send("BeforeAgent", json!({"prompt":"Anything else?"})),
        json!({})
    );

    project.write(
        "latch.json",
        r#"{"turn_end_feedback":"continue_once","hooks":{"turn_end":{
            "commands":[["sh","-c","echo stop >> ignored; echo gemini-stop-failure; exit 1"]]
        }}}"#,
    );
    send("BeforeAgent", json!({"prompt": "Change the file again"}));
    project.write("tracked", "other edit");
    let stop = send("AfterAgent", json!({"stop_hook_active":false}));
    assert_eq!(stop["decision"], "deny");
    let reason = stop["reason"].as_str().unwrap();
    assert!(reason.contains("gemini-stop-failure"));
    send("BeforeAgent", json!({"prompt": reason}));
    project.write("tracked", "follow-up edit");
    let recheck = send("AfterAgent", json!({"stop_hook_active":true}));
    assert!(recheck["decision"].is_null(), "{recheck}");
    assert!(
        recheck["systemMessage"]
            .as_str()
            .unwrap()
            .contains("gemini-stop-failure")
    );
    assert_eq!(
        send("AfterAgent", json!({"stop_hook_active":false})),
        json!({})
    );
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "edit\nstop\nstop\nstop\n"
    );
}

#[test]
fn antigravity_queues_edit_reports_and_preserves_the_turn_baseline() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"hooks":{
            "after_edit":{"commands":[["sh","-c","echo edit >> ignored; echo antigravity-edit-failure; exit 1"]]},
            "turn_end":{"commands":[["sh","-c","echo stop >> ignored; echo antigravity-stop-failure; exit 1"]]}
        }}"#,
    );
    project.init();
    project.write("tracked", "already dirty");
    let send = |event, mut fields: Value| {
        fields["conversationId"] = json!("antigravity-session");
        fields["workspacePaths"] = json!([project.root.path()]);
        let result = project.invoke_hook_with_env(
            &["antigravity", event],
            fields,
            &[
                ("GIT_CONFIG_COUNT", Some("1")),
                ("GIT_CONFIG_KEY_0", Some("core.hooksPath")),
                ("GIT_CONFIG_VALUE_0", None),
            ],
        );
        assert!(result.status.success(), "{result:?}");
        let response: Value = serde_json::from_slice(&result.stdout).unwrap();
        let stderr = String::from_utf8(result.stderr).unwrap();
        (response, stderr)
    };
    let tool = json!({"toolCall":{"id":"edit-1", "name":"replace_file_content", "args":{"TargetFile":"tracked"}}});
    let idle = json!({"fullyIdle":true, "continuationActive":false});
    send("PreInvocation", json!({"invocationNum":0}));
    assert_eq!(send("PreToolUse", tool.clone()).0, json!({}));
    assert_eq!(send("PostToolUse", tool.clone()).0, json!({}));
    send("Stop", idle.clone());
    assert!(!project.root.path().join("ignored").exists());

    send("PreInvocation", json!({"invocationNum":0}));
    send("PreToolUse", tool.clone());
    project.write("tracked", "new edit");
    assert_eq!(send("PostToolUse", tool).0, json!({}));
    let next = send("PreInvocation", json!({"invocationNum":1})).0;
    assert!(
        next["injectSteps"][0]["ephemeralMessage"]
            .as_str()
            .unwrap()
            .contains("antigravity-edit-failure")
    );
    assert_eq!(
        send("PreInvocation", json!({"invocationNum":2})).0,
        json!({})
    );
    assert_eq!(
        send("Stop", json!({"fullyIdle":false})),
        (json!({}), String::new())
    );
    let (stop, diagnostic) = send("Stop", idle.clone());
    assert_eq!(stop, json!({}));
    assert!(
        diagnostic.contains("antigravity-stop-failure"),
        "{diagnostic}"
    );
    assert_eq!(send("Stop", idle.clone()), (json!({}), String::new()));
    let next = send("PreInvocation", json!({"invocationNum":0})).0;
    assert!(
        next["injectSteps"][0]["ephemeralMessage"]
            .as_str()
            .unwrap()
            .contains("antigravity-stop-failure")
    );
    send("Stop", idle.clone());

    project.write(
        "latch.json",
        r#"{"turn_end_feedback":"continue_once","hooks":{"turn_end":{
            "commands":[["sh","-c","echo stop >> ignored; echo antigravity-stop-failure; exit 1"]]
        }}}"#,
    );
    send("PreInvocation", json!({"invocationNum":0}));
    project.write("tracked", "other edit");
    let (stop, _) = send("Stop", idle.clone());
    assert_eq!(stop["decision"], "continue");
    assert!(
        stop["reason"]
            .as_str()
            .unwrap()
            .contains("antigravity-stop-failure")
    );
    send("PreInvocation", json!({"invocationNum":2}));
    project.write("tracked", "follow-up edit");
    // The follow-up's Stop rechecks the turn and reports instead of continuing again.
    let (recheck, diagnostic) = send(
        "Stop",
        // Antigravity marks the Stop that follows a blocked stop as an active continuation.
        json!({"fullyIdle":true, "continuationActive":true, "executionNum":1}),
    );
    assert_eq!(recheck, json!({}));
    assert!(
        diagnostic.contains("antigravity-stop-failure"),
        "{diagnostic}"
    );
    assert_eq!(send("Stop", idle).0, json!({}));
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "edit\nstop\nstop\nstop\n"
    );
}

#[test]
fn a_subdirectory_cwd_uses_the_project_root_config_and_baseline() {
    let project = Project::new();
    project.init();
    let sub = project.root.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let send = |event, cwd: &Path| {
        project.send_hook(
            "claude-code",
            None,
            json!({"hook_event_name": event, "session_id": "session", "cwd": cwd, "stop_hook_active": false}),
        )
    };
    send("UserPromptSubmit", project.root.path());
    project.write("tracked", "changed");
    assert_eq!(send("Stop", &sub), json!({}));
    assert!(project.checked());
}

#[test]
fn config_written_during_a_turn_applies_from_the_next_prompt() {
    let project = Project::new();
    project.init();
    let edit = || {
        project.send_hook(
            "claude-code",
            None,
            json!({"hook_event_name": "PostToolUse", "session_id": "session", "cwd": project.root.path(), "tool_name": "Edit"}),
        )
    };
    project.claude_code_hook("UserPromptSubmit", false);
    project.write(
        "latch.json",
        r#"{"defaults":{"when":"always"},"hooks":{
            "after_edit":{"commands":[["sh","-c","touch checked"]]},
            "turn_end":{"commands":[["sh","-c","touch checked"]]}}}"#,
    );
    let changed = "Latch config changed during this turn; it applies from the next prompt.";
    assert_eq!(
        edit()["hookSpecificOutput"]["additionalContext"],
        json!(changed)
    );
    assert_eq!(
        project.claude_code_hook("Stop", false),
        json!({ "systemMessage": changed })
    );
    assert!(!project.checked());

    project.claude_code_hook("UserPromptSubmit", false);
    assert_eq!(edit(), json!({}));
    assert!(project.checked());
}

#[test]
fn a_config_created_in_a_new_folder_cannot_run_by_moving_there() {
    let project = Project::new();
    project.init();
    let root = project.root.path();
    let send = |event: &str, cwd: &Path| {
        project.send_hook(
            "claude-code",
            None,
            json!({"hook_event_name": event, "session_id": "session", "cwd": cwd,
                "tool_name": "Edit", "tool_use_id": "one", "stop_hook_active": false}),
        )
    };
    let own_checks = r#"{"hooks":{
        "after_edit":{"commands":[["sh","-c","touch ran"]]},
        "turn_end":{"commands":[["sh","-c","touch ran"]]}}}"#;

    // Given the agent writes a config in a new folder and moves into it
    let tools = root.join("tools");
    fs::create_dir(&tools).unwrap();
    send("UserPromptSubmit", root);
    send("PreToolUse", &tools);
    fs::write(tools.join("latch.json"), own_checks).unwrap();
    send("PostToolUse", &tools);
    assert_eq!(send("Stop", &tools), json!({}));
    // Then the project's checks run and the new ones do not.
    assert!(project.checked());
    assert!(!tools.join("ran").exists());

    // Given the new folder is its own repository, so it is a separate checkout
    let other = tempfile::tempdir().unwrap();
    fs::remove_file(root.join("checked")).unwrap();
    send("UserPromptSubmit", root);
    project.write("tracked", "edited");
    fs::create_dir(other.path().join(".git")).unwrap();
    fs::write(other.path().join("latch.json"), own_checks).unwrap();
    let reply = send("Stop", other.path());
    assert!(project.checked());
    assert!(!other.path().join("ran").exists());
    // Then the skipped checks are reported, because silence would read as a pass.
    let message = reply["systemMessage"].as_str().unwrap();
    assert!(message.contains("did not run the checks in"), "{message}");

    // A prompt sent from there makes it the project.
    send("UserPromptSubmit", other.path());
    send("Stop", other.path());
    assert!(other.path().join("ran").exists());
}

#[test]
fn a_dependency_change_during_a_turn_does_not_hold_the_checks() {
    let project = Project::new();
    project.write("package.json", r#"{"scripts":{"test":"x"}}"#);
    project.write(
        "pyproject.toml",
        "[project]\nname = \"x\"\n[project.scripts]\nx = \"x:x\"\n",
    );
    project.init();
    project.claude_code_hook("UserPromptSubmit", false);
    project.write(
        "package.json",
        r#"{"scripts":{"test":"x"},"dependencies":{"zod":"4"}}"#,
    );
    project.write(
        "pyproject.toml",
        "[project]\nname = \"x\"\ndependencies = [\"httpx\"]\n[project.scripts]\nx = \"x:x\"\n",
    );
    assert_eq!(project.claude_code_hook("Stop", false), json!({}));
    assert!(project.checked());

    // A changed script can redefine what an explicit command runs, so it is still held.
    for (file, contents) in [
        ("package.json", r#"{"scripts":{"test":"y"}}"#),
        ("package.json", "{ not json"),
        ("pyproject.toml", "[project.scripts]\nx = \"y:y\"\n"),
    ] {
        let _ = fs::remove_file(project.root.path().join("checked"));
        project.claude_code_hook("UserPromptSubmit", false);
        project.write(file, contents);
        let reply = project.claude_code_hook("Stop", false).to_string();
        assert!(reply.contains("config changed during this turn"), "{reply}");
        assert!(!project.checked(), "{contents}");
    }
}

/// A monorepo whose root allows nested configs under `packages/`, with one outside the list.
fn monorepo() -> Project {
    let project = Project::new();
    for directory in ["packages/api/src", "packages/web", "vendor/lib"] {
        fs::create_dir_all(project.root.path().join(directory)).unwrap();
    }
    project.write(
        "latch.json",
        r#"{"nested":["packages/*"],"hooks":{"turn_end":{"commands":[["sh","-c","echo root >> ignored"]]}}}"#,
    );
    // The relative log path only resolves when the command runs inside its package.
    project.write(
        "packages/api/latch.json",
        r#"{"turn_end_feedback":"continue_once","hooks":{
            "after_edit":{"commands":[["sh","-c","echo api-edit >> ../../ignored"]]},
            "turn_end":{"paths":["src/**"],"commands":[["sh","-c","echo api >> ../../ignored; exit 1"]]}}}"#,
    );
    project.write(
        "packages/web/latch.json",
        r#"{"commands":[["sh","-c","echo web >> ../../ignored"]]}"#,
    );
    project.write(
        "vendor/lib/latch.json",
        r#"{"commands":[["sh","-c","echo vendor >> ../../ignored"]]}"#,
    );
    project.init();
    project
}

#[test]
fn nested_configs_run_in_their_package_when_a_file_inside_changes() {
    let project = monorepo();
    let log = project.root.path().join("ignored");
    let turns = std::cell::Cell::new(0);
    let turn = |paths: &[&str]| {
        let _ = fs::remove_file(&log);
        turns.set(turns.get() + 1);
        project.claude_code_hook("UserPromptSubmit", false);
        for path in paths {
            project.write(path, &format!("turn {}", turns.get()));
        }
        let reply = project.claude_code_hook("Stop", false);
        (reply, fs::read_to_string(&log).unwrap_or_default())
    };

    // Given two changed files in one package, its checks run once, after the root's.
    let (reply, ran) = turn(&["packages/api/src/a.rs", "packages/api/src/b.rs"]);
    assert_eq!(ran, "root\napi\n");
    // The report names the package, and only the root file may continue the turn.
    let message = reply["systemMessage"].as_str().unwrap();
    assert!(message.contains("in packages/api failed"), "{message}");
    assert!(reply.get("decision").is_none(), "{reply}");

    // A nested `paths` filter is relative to its package.
    assert_eq!(turn(&["packages/api/notes"]).1, "root\n");
    // Each touched package runs, in path order.
    assert_eq!(
        turn(&["packages/web/page", "packages/api/src/a.rs"]).1,
        "root\napi\nweb\n"
    );
    // A change to a gitignored file inside a package is not a change.
    assert_eq!(turn(&["packages/api/ignored"]).1, "");
    // A config outside the root's `nested` list never runs.
    assert_eq!(turn(&["vendor/lib/code", "tracked"]).1, "root\n");
}

#[test]
fn nested_after_edit_checks_run_for_the_edited_package_only() {
    let project = monorepo();
    let edit = |id: &str, path: &str| {
        let tool = json!({"session_id": "session", "cwd": project.root.path(), "tool_name": "Edit", "tool_use_id": id});
        let mut before = tool.clone();
        before["hook_event_name"] = json!("PreToolUse");
        project.send_hook("claude-code", None, before);
        project.write(path, id);
        let mut after = tool;
        after["hook_event_name"] = json!("PostToolUse");
        project.send_hook("claude-code", None, after)
    };
    project.claude_code_hook("UserPromptSubmit", false);
    assert_eq!(edit("one", "tracked"), json!({}));
    assert!(!project.root.path().join("ignored").exists());
    assert_eq!(edit("two", "packages/api/notes"), json!({}));
    assert_eq!(
        fs::read_to_string(project.root.path().join("ignored")).unwrap(),
        "api-edit\n"
    );
}

#[test]
fn a_nested_config_written_during_a_turn_applies_from_the_next_prompt() {
    let project = monorepo();
    let log = project.root.path().join("ignored");
    let edit = |id: &str, path: &str, contents: &str| {
        let tool = json!({"session_id": "session", "cwd": project.root.path(), "tool_name": "Edit", "tool_use_id": id});
        let mut before = tool.clone();
        before["hook_event_name"] = json!("PreToolUse");
        project.send_hook("claude-code", None, before);
        project.write(path, contents);
        let mut after = tool;
        after["hook_event_name"] = json!("PostToolUse");
        project.send_hook("claude-code", None, after)
    };
    let held =
        "Latch config in packages/web changed during this turn; it applies from the next prompt.";
    project.claude_code_hook("UserPromptSubmit", false);
    // Given the agent rewrites a nested config, then edits beside it in a later call.
    let rewritten = r#"{"defaults":{"when":"always"},"hooks":{
        "after_edit":{"commands":[["sh","-c","touch ../../checked"]]},
        "turn_end":{"commands":[["sh","-c","touch ../../checked"]]}}}"#;
    assert_eq!(
        edit("one", "packages/web/latch.json", rewritten)["hookSpecificOutput"]["additionalContext"],
        json!(held)
    );
    assert_eq!(
        edit("two", "packages/web/page", "x")["hookSpecificOutput"]["additionalContext"],
        json!(held)
    );
    // An edit in another package runs its own checks and does not repeat the notice.
    assert_eq!(edit("other", "packages/api/notes", "x"), json!({}));
    let stop = project.claude_code_hook("Stop", false);
    assert!(
        stop["systemMessage"].as_str().unwrap().contains(held),
        "{stop}"
    );
    // Then nothing from it ran, while the other package's and the root's checks still did.
    assert!(!project.checked());
    assert_eq!(fs::read_to_string(&log).unwrap(), "api-edit\nroot\n");

    project.claude_code_hook("UserPromptSubmit", false);
    assert_eq!(edit("three", "packages/web/page", "y"), json!({}));
    assert!(project.checked());
}

#[test]
fn hooks_prune_baselines_and_reports_left_by_interrupted_turns() {
    let project = Project::new();
    let state = project.harness_home.path().join("latch");
    let stale = [
        state.join("baselines-v1/stale.json"),
        state.join("pending-v1/stale.reports"),
        state.join("activity-v1/stale.json"),
    ];
    let fresh = state.join("baselines-v1/fresh.json");
    fs::create_dir_all(&stale[1]).unwrap();
    fs::create_dir_all(state.join("baselines-v1")).unwrap();
    fs::create_dir_all(state.join("activity-v1")).unwrap();
    fs::write(&stale[0], "null").unwrap();
    fs::write(&stale[2], "null").unwrap();
    fs::write(&fresh, "null").unwrap();
    // Older than the seven-day retention.
    let touched = Command::new("touch")
        .args(["-t", "202001010000"])
        .args(&stale)
        .status()
        .unwrap();
    assert!(touched.success());
    project.claude_code_hook("UserPromptSubmit", false);
    assert!(stale.iter().all(|path| !path.exists()));
    assert!(fresh.exists());
}

#[test]
fn kimi_recovers_an_unfinished_always_check_without_a_baseline() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"defaults":{"when":"always"},"commands":[["sh","-c","echo always-failure; exit 1"]]}"#,
    );
    project.init();
    let send = || {
        let payload = json!({
            "hook_event_name": "UserPromptSubmit",
            "cwd": project.root.path(),
            "session_id": "resumed",
        });
        let output = project.invoke_hook(&["kimi"], payload);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(send().is_empty());
    assert!(send().contains("always-failure"));
}

#[test]
fn a_failed_recheck_after_continuing_is_reported_without_a_second_continuation() {
    for (adapter, turn) in [("claude-code", None), ("codex", Some("1"))] {
        let project = Project::new();
        project.write(
            "latch.json",
            r#"{"turn_end_feedback":"continue_once","hooks":{"turn_end":{
                "commands":[["sh","-c","echo ran >> ignored; echo still-broken; exit 1"]]
            }}}"#,
        );
        project.init();
        project.hook_request(adapter, "UserPromptSubmit", turn, false);
        project.write("tracked", "broken edit");
        let first = project.hook_request(adapter, "Stop", turn, false);
        assert!(
            first.to_string().contains("still-broken"),
            "{adapter}: {first}"
        );

        project.write("tracked", "attempted repair");
        let recheck = project.hook_request(adapter, "Stop", turn, true);
        assert!(recheck["decision"].is_null(), "{adapter}: {recheck}");
        assert!(
            recheck["hookSpecificOutput"].is_null(),
            "{adapter}: {recheck}"
        );
        let report = recheck["systemMessage"].as_str().unwrap();
        assert!(report.starts_with("Latch checks failed.") && report.contains("still-broken"));
        assert_eq!(project.hook_request(adapter, "Stop", turn, true), json!({}));
        let next = project.hook_request(adapter, "UserPromptSubmit", turn.map(|_| "2"), false);
        assert!(
            next.to_string().contains("still-broken"),
            "{adapter}: {next}"
        );
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "ran\nran\n"
        );
    }
}

#[test]
fn another_hooks_stop_continuation_does_not_trigger_a_recheck() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"turn_end_feedback":"continue_once","defaults":{"when":"always"},
            "commands":[["sh","-c","echo ran >> checked"]]}"#,
    );
    project.claude_code_hook("UserPromptSubmit", false);
    assert_eq!(project.claude_code_hook("Stop", false), json!({}));
    assert_eq!(project.claude_code_hook("Stop", true), json!({}));
    assert_eq!(
        fs::read_to_string(project.root.path().join("checked")).unwrap(),
        "ran\n"
    );
}

#[test]
fn shell_tool_calls_run_after_edit_only_when_they_change_the_workspace() {
    for (adapter, turn, shell) in [("claude-code", None, "Bash"), ("pi", Some("1"), "bash")] {
        let project = Project::new();
        project.write(
            "latch.json",
            r#"{"hooks":{"after_edit":{"when":"always","commands":[
                ["sh","-c","echo ran >> ignored; echo shell-edit-failure; exit 1"]
            ]}}}"#,
        );
        project.init();
        let call = |event: &str, id: &str| {
            let mut payload = json!({
                "hook_event_name": event, "session_id": "session", "cwd": project.root.path(),
                "tool_name": shell, "tool_use_id": id, "tool_input": {"command": "sed -i ..."},
                "stop_hook_active": false,
            });
            if let Some(turn) = turn {
                payload["turn_id"] = json!(turn);
            }
            let output = project.invoke_hook(&[adapter], payload);
            assert!(output.status.success(), "{adapter}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        call("UserPromptSubmit", "");
        // A read-only command costs a snapshot and prints nothing, even for `always` checks.
        call("PreToolUse", "read-only");
        // Pi's extension protocol prints text only, so silence is an empty response.
        let silent = call("PostToolUse", "read-only");
        assert!(matches!(silent.trim(), "{}" | ""), "{adapter}: {silent}");
        assert!(!project.root.path().join("ignored").exists(), "{adapter}");

        call("PreToolUse", "sed");
        project.write("tracked", "edited with sed");
        let report = call("PostToolUse", "sed");
        assert!(report.contains("shell-edit-failure"), "{adapter}: {report}");
        assert_eq!(
            fs::read_to_string(project.root.path().join("ignored")).unwrap(),
            "ran\n",
            "{adapter}"
        );
    }
}

#[test]
fn agent_hint_describes_the_resolved_checks_once_per_session() {
    let project = Project::new();
    project.init();
    project.write(
        "latch.json",
        r#"{"agent_hint":true,"turn_end_feedback":"continue_once","hooks":{
            "after_edit":{"commands":[["npm","run","lint"]]},
            "turn_end":{"commands":"npm test"}
        }}"#,
    );
    let hint = project.claude_code_hook("UserPromptSubmit", false)["hookSpecificOutput"]
        ["additionalContext"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(hint.starts_with(
        "Latch runs `npm run lint` automatically after each file edit and `npm test` at the end of the turn."
    ), "{hint}");
    assert!(hint.contains("starting \"Latch checks failed.\""), "{hint}");
    // The agent may still run a check to investigate, such as a test that already fails.
    assert!(
        hint.contains("Do not run them, or Latch's tools, to verify your edits. Running one to investigate an existing failure is fine."),
        "{hint}"
    );
    assert!(hint.contains("latch output <path> --grep <text>"), "{hint}");
    assert!(!hint.contains("latch run turn_end"), "{hint}");
    // Roughly 70 tokens.
    assert!(hint.split_whitespace().count() < 70, "{hint}");
    assert_eq!(
        project.claude_code_hook("UserPromptSubmit", false),
        json!({})
    );
}

#[test]
fn agent_hint_in_report_mode_points_to_next_prompt_results_and_joins_a_pending_report() {
    let project = Project::new();
    project.init();
    let config = |hint: bool| {
        project.write(
            "latch.json",
            &format!(
                r#"{{"agent_hint":{hint},"commands":[["sh","-c","echo hinted-failure; exit 1"]]}}"#
            ),
        )
    };
    config(false);
    let codex = |event, session: &str, turn: &str| {
        project.send_hook(
            "codex",
            Some(turn),
            json!({"hook_event_name": event, "session_id": session, "cwd": project.root.path(),
                "stop_hook_active": false}),
        )
    };
    codex("UserPromptSubmit", "old", "1");
    project.write("tracked", "edit");
    assert!(
        codex("Stop", "old", "1")
            .to_string()
            .contains("hinted-failure")
    );
    // Enabling the hint mid-session makes it coincide with the pending report.
    config(true);
    let context = codex("UserPromptSubmit", "old", "2")["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(context.starts_with("Latch runs `sh -c"), "{context}");
    assert!(context.contains("at the end of the turn."), "{context}");
    assert!(!context.contains("Do not run"), "{context}");
    assert!(
        context.contains("next prompt; run `latch run turn_end`"),
        "{context}"
    );
    assert!(context.contains("hinted-failure"), "{context}");

    assert_eq!(codex("UserPromptSubmit", "old", "3"), json!({}));
    config(false);
    assert_eq!(codex("UserPromptSubmit", "new", "1"), json!({}));
}

#[test]
fn a_repeated_stop_checks_only_what_changed_since_the_last_one() {
    let runs = |project: &Project| {
        fs::read_to_string(project.root.path().join("ignored"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    for (adapter, turn) in [("codex", Some("1")), ("claude-code", None)] {
        let project = Project::new();
        project.write(
            "latch.json",
            r#"{"commands":[["sh","-c","echo ran >> ignored; exit 7"]]}"#,
        );
        project.init();
        let hook = |event| project.hook_request(adapter, event, turn, false);
        hook("UserPromptSubmit");
        project.write("tracked", "edited");
        assert!(hook("Stop")["systemMessage"].is_string());

        // When the agent stops again without a prompt or a change, nothing runs again.
        assert_eq!(hook("Stop"), json!({}));
        assert_eq!(runs(&project), 1);

        // When something changed in between, the checks run.
        project.write("tracked", "edited again");
        assert!(hook("Stop")["systemMessage"].is_string());
        assert_eq!(hook("Stop"), json!({}));
        assert_eq!(runs(&project), 2);

        // The quiet Stop does not consume the failure waiting for the next prompt.
        let context = hook("UserPromptSubmit")["hookSpecificOutput"]["additionalContext"].clone();
        assert!(context.as_str().unwrap().contains("exit status: 7"));
    }
}

#[test]
fn a_file_changed_while_checks_run_is_checked_at_the_next_stop() {
    // Given a check during which a file changes once
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"commands":[["sh","-c","echo ran >> ignored; echo late > tracked"]]}"#,
    );
    project.init();
    let runs = || fs::read_to_string(project.root.path().join("ignored")).unwrap();

    // When no prompt recorded a baseline, the first Stop still runs and records one.
    project.claude_code_hook("Stop", false);
    assert_eq!(runs(), "ran\n");

    // Then the late change is checked once, and an unchanged Stop after it is quiet.
    project.claude_code_hook("Stop", false);
    assert_eq!(runs(), "ran\nran\n");
    project.claude_code_hook("Stop", false);
    assert_eq!(runs(), "ran\nran\n");
}

/// Runs one Claude Code turn around `change` and returns the arguments of the check that ran.
fn changed_file_arguments(project: &Project, change: impl FnOnce()) -> Option<Vec<String>> {
    let log = project.harness_home.path().join("arguments");
    let _ = fs::remove_file(&log);
    project.claude_code_hook("UserPromptSubmit", false);
    change();
    assert_eq!(project.claude_code_hook("Stop", false), json!({}));
    let log = fs::read_to_string(log).ok()?;
    Some(log.lines().map(String::from).collect())
}

fn log_changed_files(project: &Project, filters: Value) {
    let log = project.harness_home.path().join("arguments");
    let mut entry = filters;
    entry["commands"] = json!([[
        "sh",
        "-c",
        format!("printf '%s\\n' \"$@\" > '{}'", log.display()),
        "sh",
        "{changed_files}"
    ]]);
    project.write(
        "latch.json",
        &json!({"hooks": {"turn_end": entry}}).to_string(),
    );
}

#[test]
fn a_command_receives_only_the_changed_files_that_match_its_filters() {
    let project = Project::new();
    log_changed_files(&project, json!({"extensions": ["ts"]}));
    for file in ["kept.ts", "gone.ts"] {
        project.write(file, "committed");
    }
    project.init();
    let changed = changed_file_arguments(&project, || {
        project.write("two words.ts", "new");
        project.write("--fix.ts", "a name that looks like an option");
        project.write("notes.md", "not matched");
        fs::remove_file(project.root.path().join("gone.ts")).unwrap();
    });
    assert_eq!(
        changed.unwrap(),
        ["./--fix.ts", "two words.ts"],
        "unchanged, deleted, and unmatched files are left out"
    );
    // Nothing is left to check when every matching file was deleted.
    let deleted = changed_file_arguments(&project, || {
        fs::remove_file(project.root.path().join("kept.ts")).unwrap();
    });
    assert_eq!(deleted, None);
}

#[test]
fn an_unfiltered_changed_files_command_is_skipped_when_nothing_changed() {
    let project = Project::new();
    log_changed_files(&project, json!({"when": "always"}));
    project.init();
    assert_eq!(changed_file_arguments(&project, || {}), None);
}

#[test]
fn unknown_or_very_long_changes_check_the_whole_directory() {
    let project = Project::new();
    log_changed_files(&project, json!({}));
    // Outside Git there is no comparison.
    assert_eq!(changed_file_arguments(&project, || {}).unwrap(), ["."]);
    project.init();
    let many = changed_file_arguments(&project, || {
        for number in 0..200 {
            project.write(&format!("{number}-{}", "long".repeat(40)), "new");
        }
    });
    assert_eq!(many.unwrap(), ["."]);
}

#[test]
fn changed_files_are_relative_to_a_project_below_the_worktree_root() {
    let project = Project::new();
    let app = project.root.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    log_changed_files(&project, json!({}));
    fs::rename(
        project.root.path().join("latch.json"),
        app.join("latch.json"),
    )
    .unwrap();
    project.init();
    let hook = |event: &str| {
        let payload = json!({"hook_event_name": event, "session_id": "session", "cwd": app,
            "stop_hook_active": false});
        assert_eq!(project.send_hook("claude-code", None, payload), json!({}));
    };
    hook("UserPromptSubmit");
    fs::write(app.join("src/main"), "new").unwrap();
    project.write("outside", "new");
    hook("Stop");
    let log = fs::read_to_string(project.harness_home.path().join("arguments")).unwrap();
    assert_eq!(log, "src/main\n");
}

#[test]
fn a_project_without_checks_is_told_once() {
    let project = Project::new();
    fs::remove_file(project.root.path().join("latch.json")).unwrap();
    let turn = |session: &str| {
        let hook = |event: &str| {
            project.send_hook(
                "claude-code",
                None,
                json!({"hook_event_name": event, "session_id": session,
                    "cwd": project.root.path(), "stop_hook_active": false}),
            )
        };
        assert_eq!(hook("UserPromptSubmit"), json!({}));
        hook("Stop")
    };
    // A folder outside Git is often not a project.
    assert_eq!(turn("scratch"), json!({}));
    project.init();
    let notice = turn("first")["systemMessage"].as_str().unwrap().to_owned();
    assert!(notice.contains("no checks"), "{notice}");
    assert!(notice.contains("npx latch-hooks config init"), "{notice}");
    assert_eq!(notice.lines().count(), 1, "{notice}");
    assert_eq!(turn("first"), json!({}));
    assert_eq!(turn("second"), json!({}));
}

#[test]
fn a_config_that_never_got_a_check_still_counts_as_no_checks() {
    let project = Project::new();
    fs::remove_file(project.root.path().join("latch.json")).unwrap();
    project.init();
    let created = Command::new(env!("CARGO_BIN_EXE_latch"))
        .args(["config", "init"])
        .current_dir(project.root.path())
        .output()
        .unwrap();
    assert!(created.status.success(), "{created:?}");
    project.claude_code_hook("UserPromptSubmit", false);
    let notice = project.claude_code_hook("Stop", false)["systemMessage"].to_string();
    assert!(notice.contains("no checks"), "{notice}");
}

#[test]
fn a_project_with_only_edit_checks_or_disabled_hooks_gets_no_notice() {
    for config in [
        r#"{"hooks":{"after_edit":{"commands":[["true"]]}}}"#,
        // An empty hooks object turns Latch off on purpose.
        r#"{"hooks":{}}"#,
    ] {
        let project = Project::new();
        project.write("latch.json", config);
        project.init();
        project.claude_code_hook("UserPromptSubmit", false);
        assert_eq!(
            project.claude_code_hook("Stop", false),
            json!({}),
            "{config}"
        );
    }
}

/// A project whose turn-end check prints `failures` and fails unless that file is empty.
fn project_with_failures(mode: &str) -> Project {
    let project = Project::new();
    project.write(
        "latch.json",
        &json!({"hooks": {"turn_end": {
            "failures": mode,
            "commands": [["sh", "-c", "cat failures; test ! -s failures"]],
        }}})
        .to_string(),
    );
    project.write("failures", "a.js\n  1:7  error  old one\n");
    project.init();
    project
}

/// Runs one turn that replaces the check's failures and returns the report.
fn failing_turn(project: &Project, session: &str, failures: &str) -> String {
    let hook = |event: &str| {
        project.send_hook(
            "claude-code",
            None,
            json!({"hook_event_name": event, "session_id": session,
                "cwd": project.root.path(), "stop_hook_active": false}),
        )
    };
    hook("UserPromptSubmit");
    project.write("failures", failures);
    let reply = hook("Stop");
    reply["systemMessage"].as_str().unwrap_or_default().into()
}

const OLD: &str = "a.js\n  9:7  error  old one\n";
const OLD_AND_NEW: &str = "a.js\n  9:7  error  old one\n  12:1  error  new one\n";

#[test]
fn a_turn_reports_only_failures_that_are_new_since_it_began() {
    let project = project_with_failures("new_in_turn");
    // With nothing to compare against, the first result is shown whole.
    let first = failing_turn(&project, "one", OLD);
    assert!(first.contains("old one"), "{first}");
    assert!(first.contains("First result"), "{first}");

    let second = failing_turn(&project, "one", OLD_AND_NEW);
    assert!(second.starts_with("Latch checks failed."), "{second}");
    assert!(second.contains("a.js\n  12:1  error  new one"), "{second}");
    assert!(!second.contains("old one"), "{second}");
    assert!(second.contains("Known lines hidden: 1"), "{second}");
    assert!(second.contains("Saved log: "), "{second}");

    // The failure from the last turn is known now, and the report still says it is there.
    let third = failing_turn(&project, "one", &format!("{OLD_AND_NEW}\n"));
    assert!(!third.contains("Latch checks failed."), "{third}");
    assert!(!third.contains("new one"), "{third}");
    assert!(
        third.contains("no new failures since this turn began"),
        "{third}"
    );
    assert_eq!(third.trim().lines().count(), 1, "{third}");
}

#[test]
fn a_session_keeps_reporting_its_own_failures_until_they_are_fixed() {
    let project = project_with_failures("new_in_session");
    failing_turn(&project, "earlier", OLD);
    for blank in ["", "\n"] {
        let report = failing_turn(&project, "now", &format!("{OLD_AND_NEW}{blank}"));
        assert!(report.contains("new one"), "{report}");
        assert!(!report.contains("old one"), "{report}");
    }
    let fixed = failing_turn(&project, "now", OLD);
    assert!(fixed.contains("since this session began"), "{fixed}");
    // The next session starts from what this one left.
    failing_turn(&project, "now", OLD_AND_NEW);
    let next = failing_turn(&project, "next", &format!("{OLD_AND_NEW}\n"));
    assert!(!next.contains("new one"), "{next}");
}

#[test]
fn a_failure_that_returns_after_a_pass_is_new_again() {
    let project = project_with_failures("new_in_run");
    failing_turn(&project, "one", OLD);
    assert_eq!(failing_turn(&project, "one", ""), "");
    let report = failing_turn(&project, "one", OLD);
    assert!(report.contains("old one"), "{report}");
}

#[test]
fn a_saved_baseline_is_known_in_every_mode() {
    for mode in ["new_since_baseline", "new_in_run"] {
        let project = project_with_failures(mode);
        let saved = Command::new(env!("CARGO_BIN_EXE_latch"))
            .arg("baseline")
            .current_dir(project.root.path())
            .env("XDG_STATE_HOME", project.harness_home.path())
            .output()
            .unwrap();
        assert!(saved.status.success(), "{saved:?}");
        let first = failing_turn(&project, "one", OLD_AND_NEW);
        assert!(first.contains("new one"), "{mode}: {first}");
        assert!(!first.contains("old one"), "{mode}: {first}");
        // Without a new baseline, the new failure stays new in baseline mode only.
        let second = failing_turn(&project, "one", &format!("{OLD_AND_NEW}\n"));
        assert_eq!(
            second.contains("new one"),
            mode == "new_since_baseline",
            "{mode}: {second}"
        );
    }
}

#[test]
fn a_missing_baseline_shows_every_failure_and_how_to_save_one() {
    let project = project_with_failures("new_since_baseline");
    for blank in ["", "\n"] {
        let report = failing_turn(&project, "one", &format!("{OLD}{blank}"));
        assert!(report.contains("old one"), "{report}");
        assert!(report.contains("latch baseline"), "{report}");
    }
}

#[test]
fn timeouts_are_never_treated_as_known() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"hooks":{"turn_end":{"failures":"new_in_run","timeout":1,
            "commands":[["sh","-c","echo stuck; sleep 9"]]}}}"#,
    );
    project.init();
    for text in ["one", "two"] {
        project.claude_code_hook("UserPromptSubmit", false);
        project.write("tracked", text);
        let report = project.claude_code_hook("Stop", false).to_string();
        assert!(report.contains("timed out after 1 s"), "{report}");
        assert!(report.contains("stuck"), "{report}");
    }
}

#[test]
fn failures_are_compared_on_a_harness_that_sent_no_prompt() {
    for mode in ["new_in_run", "new_in_turn", "new_in_session"] {
        let project = project_with_failures(mode);
        let stop = |failures: &str| {
            project.write("failures", failures);
            project.claude_code_hook("Stop", false).to_string()
        };
        stop(OLD);
        let report = stop(OLD_AND_NEW);
        assert!(report.contains("new one"), "{mode}: {report}");
        assert!(!report.contains("old one"), "{mode}: {report}");
    }
}

/// A project whose edit check prints each changed file's own failures.
fn project_with_file_checks(mode: &str) -> Project {
    let project = Project::new();
    project.write(
        "latch.json",
        &json!({"hooks": {"after_edit": {
            "failures": mode,
            "commands": [["sh", "-c", "grep -rnH bad \"$@\" && exit 1 || exit 0", "sh", "{changed_files}"]],
        }}})
        .to_string(),
    );
    for file in ["a.txt", "b.txt"] {
        project.write(file, &format!("bad old in {file}\n"));
    }
    project.init();
    project
}

fn edit(project: &Project, file: &str, content: &str) -> String {
    let hook = |event: &str| {
        project.send_hook(
            "claude-code",
            None,
            json!({"hook_event_name": event, "session_id": "one", "tool_name": "Edit",
                "tool_use_id": format!("{file}{}", content.len()), "cwd": project.root.path(),
                "tool_input": {"file_path": project.root.path().join(file)}}),
        )
    };
    hook("PreToolUse");
    project.write(file, content);
    hook("PostToolUse").to_string()
}

#[test]
fn an_edit_check_compares_each_file_with_its_own_last_result() {
    for mode in ["new_in_run", "new_in_turn", "new_in_session"] {
        let project = project_with_file_checks(mode);
        project.claude_code_hook("UserPromptSubmit", false);
        assert!(edit(&project, "a.txt", "bad old in a.txt\n1\n").contains("old in a"));
        assert!(edit(&project, "b.txt", "bad old in b.txt\n1\n").contains("old in b"));
        let report = edit(&project, "a.txt", "bad old in a.txt\nbad new in a.txt\n");
        assert!(report.contains("new in a"), "{mode}: {report}");
        assert!(!report.contains("old in a"), "{mode}: {report}");
    }
}

#[test]
fn a_baseline_of_the_whole_project_covers_a_check_of_one_file() {
    let project = project_with_file_checks("new_since_baseline");
    let saved = Command::new(env!("CARGO_BIN_EXE_latch"))
        .arg("baseline")
        .current_dir(project.root.path())
        .env("XDG_STATE_HOME", project.harness_home.path())
        .output()
        .unwrap();
    assert!(saved.status.success(), "{saved:?}");
    project.claude_code_hook("UserPromptSubmit", false);
    let report = edit(&project, "a.txt", "bad old in a.txt\nbad new in a.txt\n");
    assert!(report.contains("new in a"), "{report}");
    assert!(!report.contains("old in a"), "{report}");
}

#[test]
fn hooks_that_finish_together_keep_each_others_results() {
    let project = project_with_file_checks("new_in_run");
    let files: Vec<String> = (0..12).map(|number| format!("f{number}.txt")).collect();
    project.claude_code_hook("UserPromptSubmit", false);
    std::thread::scope(|scope| {
        for file in &files {
            let project = &project;
            scope.spawn(move || edit(project, file, &format!("bad old in {file}\n")));
        }
    });
    for file in &files {
        let report = edit(&project, file, &format!("bad old in {file}\n\n"));
        assert!(!report.contains("First result"), "{file}: {report}");
    }
}

#[test]
fn a_baseline_tells_a_silent_failure_from_a_pass() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"hooks":{"turn_end":{"commands":[["true"],["false"],["sh","-c","echo x; exit 1"]]}}}"#,
    );
    let saved = Command::new(env!("CARGO_BIN_EXE_latch"))
        .arg("baseline")
        .current_dir(project.root.path())
        .env("XDG_STATE_HOME", project.harness_home.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&saved.stdout);
    for line in [
        "true: passes",
        "false: fails without output",
        "exit 1: 1 known line\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

/// What the Claude Code band reads: the session's checks, counts, and what is running.
fn activity(project: &Project) -> Value {
    let path = project
        .harness_home
        .path()
        .join("latch/activity-v1/session.json");
    fs::read(path).map_or(Value::Null, |bytes| serde_json::from_slice(&bytes).unwrap())
}

/// Runs a Claude Code turn that writes `contents` to `file`.
fn claude_turn(project: &Project, file: &str, contents: &str) -> Value {
    project.claude_code_hook("UserPromptSubmit", false);
    project.write(file, contents);
    project.claude_code_hook("Stop", false);
    activity(project)
}

#[test]
fn a_session_records_each_check_and_counts_what_it_caught_and_fixed() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"commands":[["sh","-c","if grep -q bad tracked; then echo; echo 'tracked:1 error: bad value'; exit 1; fi"],["true"]],"defaults":{"on_failure":"collect"}}"#,
    );
    project.init();

    let passed = claude_turn(&project, "tracked", "good");
    assert_eq!(passed["caught"], 0);
    assert_eq!(passed["checks"][0]["state"], "passed");
    assert_eq!(passed["checks"][1]["name"], "true");
    assert!(passed["checks"][0]["checked_unix_ms"].is_number());
    assert_eq!(passed["running"], json!({}));

    let failed = claude_turn(&project, "tracked", "bad");
    assert_eq!(failed["checks"][0]["state"], "failed");
    assert_eq!(failed["checks"][0]["error"], "tracked:1 error: bad value");
    assert_eq!(failed["checks"][1]["state"], "passed");
    assert_eq!(
        (&failed["caught"], &failed["fixed"]),
        (&json!(1), &json!(0))
    );

    // A check that keeps failing was caught once.
    let still = claude_turn(&project, "tracked", "bad again");
    assert_eq!((&still["caught"], &still["fixed"]), (&json!(1), &json!(0)));

    let fixed = claude_turn(&project, "tracked", "good again");
    assert_eq!(fixed["checks"][0]["state"], "passed");
    assert_eq!(fixed["checks"][0]["error"], "");
    assert_eq!((&fixed["caught"], &fixed["fixed"]), (&json!(1), &json!(1)));
}

#[test]
fn a_session_shows_what_is_running_and_until_when() {
    let project = Project::new();
    // The check copies the record while it runs.
    let record = project
        .harness_home
        .path()
        .join("latch/activity-v1/session.json");
    let copy = project.harness_home.path().join("during.json");
    let script = format!("cp '{}' '{}'", record.display(), copy.display());
    project.write(
        "latch.json",
        &json!({"commands": [["sh", "-c", script], ["npx", "--no", "eslint", "."], ["cargo", "clippy"], ["npm", "run", "lint"]]}).to_string(),
    );
    project.init();
    claude_turn(&project, "tracked", "changed");

    let during: Value = serde_json::from_slice(&fs::read(copy).unwrap()).unwrap();
    let running = during["running"].as_object().unwrap();
    let (_, run) = running.iter().next().unwrap();
    assert_eq!(
        run["names"],
        json!(["sh", "eslint", "cargo clippy", "lint"])
    );
    let [started, expires] =
        ["started_unix_ms", "expires_unix_ms"].map(|key| run[key].as_u64().unwrap());
    assert!(expires > started + 60_000, "{run}");
}

#[test]
fn a_pass_closes_only_the_failures_in_the_files_it_covered() {
    let project = project_with_file_checks("all");
    let states = |activity: Value| {
        [
            activity["checks"][0]["state"].clone(),
            activity["caught"].clone(),
            activity["fixed"].clone(),
        ]
    };
    let run = |file: &str, contents: &str| {
        let call = |event: &str| {
            json!({
                "hook_event_name": event, "session_id": "session", "cwd": project.root.path(),
                "tool_name": "Write", "tool_use_id": "call",
                "tool_input": { "file_path": project.root.path().join(file) },
            })
        };
        project.send_hook("claude-code", None, call("PreToolUse"));
        project.write(file, contents);
        project.send_hook("claude-code", None, call("PostToolUse"));
        states(activity(&project))
    };
    project.claude_code_hook("UserPromptSubmit", false);
    assert_eq!(run("a.txt", "bad"), [json!("failed"), json!(1), json!(0)]);
    // The other file passes, but the failure in the first is still there.
    assert_eq!(run("b.txt", "good"), [json!("failed"), json!(1), json!(0)]);
    assert_eq!(run("a.txt", "good"), [json!("passed"), json!(1), json!(1)]);
    // A deleted file cannot fail any more.
    assert_eq!(run("a.txt", "bad"), [json!("failed"), json!(2), json!(1)]);
    fs::remove_file(project.root.path().join("a.txt")).unwrap();
    assert_eq!(run("b.txt", "fine"), [json!("passed"), json!(2), json!(2)]);
}

#[test]
fn a_check_that_did_not_finish_is_neither_caught_nor_passed() {
    let project = Project::new();
    project.write(
        "latch.json",
        r#"{"defaults":{"timeout":1},"commands":[["sleep","5"]]}"#,
    );
    project.init();
    let record = claude_turn(&project, "tracked", "changed");
    assert_eq!(record["checks"][0]["state"], "incomplete");
    assert_eq!(record["checks"][0]["error"], "timed out after 1 s");
    assert_eq!(record["caught"], 0);
}

#[test]
fn a_known_failure_is_not_shown_as_a_pass_or_a_catch() {
    let project = project_with_failures("new_since_baseline");
    project.write("failures", "error: old\n");
    let saved = Command::new(env!("CARGO_BIN_EXE_latch"))
        .arg("baseline")
        .current_dir(project.root.path())
        .env("XDG_STATE_HOME", project.harness_home.path())
        .output()
        .unwrap();
    assert!(saved.status.success(), "{saved:?}");
    let record = claude_turn(&project, "tracked", "changed");
    assert_eq!(record["checks"][0]["state"], "known");
    assert_eq!(record["caught"], 0);
}

#[test]
fn a_session_notes_missing_changed_and_broken_config() {
    let project = Project::new();
    fs::remove_file(project.root.path().join("latch.json")).unwrap();
    project.init();
    let missing = claude_turn(&project, "tracked", "changed");
    assert_eq!(missing["notice"]["kind"], "no_checks");

    // The agent sets Latch up during a turn.
    let added = claude_turn(&project, "latch.json", r#"{"commands":[["false"]]}"#);
    assert_eq!(added["notice"]["kind"], "config_changed");
    let ran = claude_turn(&project, "tracked", "again");
    assert_eq!(ran["notice"], Value::Null);
    assert_eq!(ran["checks"][0]["state"], "failed");

    // A check that no longer exists cannot stay failed.
    project.write("latch.json", "{");
    let broken = claude_turn(&project, "tracked", "more");
    assert_eq!(broken["checks"], json!([]));
    assert_eq!(broken["notice"]["kind"], "config_error");
    assert!(
        broken["notice"]["text"]
            .as_str()
            .unwrap()
            .contains("latch.json")
    );
}

#[test]
fn a_session_id_that_is_not_a_plain_name_records_nothing() {
    let project = Project::new();
    project.init();
    project.send_hook(
        "claude-code",
        None,
        json!({"hook_event_name": "UserPromptSubmit", "session_id": "../escape", "cwd": project.root.path()}),
    );
    let state = project.harness_home.path().join("latch");
    assert!(!state.join("escape.json").exists());
    assert!(!state.join("activity-v1").exists());
}
