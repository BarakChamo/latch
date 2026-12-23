//! Records what Latch is doing in one session, for the status line in the Claude Code plugin.
//!
//! The plugin reads this file while hooks write it. Recording is best effort: no failure here may
//! change what a hook does.

use crate::{
    config::{self, HookEntry},
    run::{self, CheckResult, Verdict},
    status::replace_file,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

pub(crate) const DIRECTORY: &str = "activity-v1";

/// A harness can stop a hook without letting it record that it ended, so a run expires this long
/// after its time limit.
const GRACE_MS: u64 = 5_000;

/// The record of one session, or nothing when it cannot be kept.
#[derive(Default)]
pub(crate) struct Activity(Option<PathBuf>);

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Record {
    /// By process, since a harness can run several hooks at once.
    running: BTreeMap<u32, Run>,
    checks: Vec<Check>,
    /// How many times a check began to fail, and how many of those it passed again.
    caught: u64,
    fixed: u64,
    notice: Option<Notice>,
    /// The config of each project at its latest prompt.
    configs: BTreeMap<PathBuf, String>,
}

#[derive(Deserialize, Serialize)]
struct Run {
    names: Vec<String>,
    started_unix_ms: u64,
    expires_unix_ms: u64,
}

#[derive(Deserialize, Serialize)]
struct Check {
    name: String,
    command: Vec<String>,
    project: PathBuf,
    /// Where it ran, when that is a nested config directory.
    directory: Option<PathBuf>,
    state: State,
    error: String,
    checked_unix_ms: u64,
    /// The files with an unresolved failure, or `.` when the check does not take files.
    open: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Passed,
    Failed,
    /// It fails only as it did before, which the project's `failures` setting hides.
    Known,
    Incomplete,
}

/// Why Latch is not checking what the user might expect.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "text")]
pub(crate) enum Notice {
    NoChecks,
    ConfigChanged,
    ConfigError(String),
}

impl Activity {
    pub(crate) fn of(home: Option<PathBuf>, session: &str) -> Self {
        // The plugin finds the file by session ID, so an ID that is not a plain name has none.
        let plain = session.len() <= 128
            && session
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        let path = |home: PathBuf| {
            home.join("latch")
                .join(DIRECTORY)
                .join(format!("{session}.json"))
        };
        Self(home.filter(|_| plain).map(path))
    }

    /// Clears what an interrupted turn left, and the results of checks that were since redefined.
    pub(crate) fn prompt(&self, project: &Path) {
        self.update(|record| {
            record.running.clear();
            let config = config::fingerprint(project);
            let earlier = record.configs.insert(project.into(), config.clone());
            let redefined = earlier.is_some_and(|earlier| earlier != config);
            // shortcut: a redefined nested config keeps its old results until those checks run
            // again; fingerprint nested configs too if a removed one is seen to linger.
            if redefined {
                record.checks.retain(|check| check.project != project);
            }
            if redefined || matches!(record.notice, Some(Notice::ConfigChanged)) {
                record.notice = None;
            }
        });
    }

    pub(crate) fn notice(&self, notice: Notice) {
        self.update(|record| record.notice = Some(notice));
    }

    pub(crate) fn start(&self, entries: &[HookEntry]) {
        self.update(|record| {
            let started = now();
            let run = Run {
                names: entries
                    .iter()
                    .flat_map(|entry| &entry.commands)
                    .map(|command| name(command))
                    .collect(),
                started_unix_ms: started,
                expires_unix_ms: started + run::hook_limit(entries) * 1_000 + GRACE_MS,
            };
            record.running.insert(std::process::id(), run);
        });
    }

    /// Records the results of this process's run. `clean` says no config problem came with them.
    pub(crate) fn finish(&self, project: &Path, results: &[CheckResult], clean: bool) {
        self.update(|record| {
            record.running.remove(&std::process::id());
            if clean {
                record.notice = None;
            }
            for result in results {
                record.add(project, result);
            }
            for check in &mut record.checks {
                // A deleted file cannot fail any more, and no later check would cover it.
                let location = check
                    .project
                    .join(check.directory.as_deref().unwrap_or(Path::new("")));
                if !check.open.is_empty() && location.is_dir() {
                    check.open.retain(|file| location.join(file).exists());
                    if check.open.is_empty() {
                        check.state = State::Passed;
                        check.error.clear();
                        record.fixed += 1;
                    }
                }
            }
        });
    }

    fn update(&self, change: impl FnOnce(&mut Record)) {
        let Some(path) = &self.0 else { return };
        let _ = (|| -> io::Result<()> {
            fs::create_dir_all(path.parent().expect("a record has a directory"))?;
            // The record itself is replaced on every write, so the lock needs its own file.
            let lock = fs::File::create(path.with_extension("lock"))?;
            // shortcut: without this lock on Windows, hooks that finish together can lose a result;
            // use File::lock there once the minimum Rust version is 1.89 and a plugin supports it.
            #[cfg(unix)]
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)?;
            let mut record = fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            change(&mut record);
            replace_file(path, &record)?;
            drop(lock);
            Ok(())
        })();
    }
}

impl Record {
    fn add(&mut self, project: &Path, result: &CheckResult) {
        let same = |check: &Check| {
            check.project == project
                && check.directory.as_deref() == result.directory
                && check.command == result.command
        };
        let index = self.checks.iter().position(same).unwrap_or_else(|| {
            self.checks.push(Check {
                name: name(result.command),
                command: result.command.to_vec(),
                project: project.into(),
                directory: result.directory.map(Path::to_path_buf),
                state: State::Incomplete,
                error: String::new(),
                checked_unix_ms: 0,
                open: Vec::new(),
            });
            self.checks.len() - 1
        });
        let check = &mut self.checks[index];
        let was_open = !check.open.is_empty();
        check.checked_unix_ms = now();
        if matches!(
            result.verdict,
            Verdict::Passed | Verdict::InBaseline | Verdict::Failed
        ) {
            // A result says nothing about files it did not cover.
            check
                .open
                .retain(|file| !result.files.is_empty() && !result.files.contains(file));
        }
        if result.verdict == Verdict::Failed {
            let named = |file: &&String| result.output.contains(file.trim_start_matches("./"));
            let mut failing: Vec<_> = result.files.iter().filter(named).cloned().collect();
            if failing.is_empty() {
                failing = result.files.to_vec();
            }
            if failing.is_empty() {
                failing.push(".".into());
            }
            check.open.extend(failing);
        }
        match (was_open, check.open.is_empty()) {
            (false, false) => self.caught += 1,
            (true, true) => self.fixed += 1,
            _ => {}
        }
        let state = match result.verdict {
            _ if !check.open.is_empty() => State::Failed,
            Verdict::Passed => State::Passed,
            Verdict::Failed => State::Failed,
            Verdict::StillFailing | Verdict::InBaseline => State::Known,
            Verdict::Incomplete => State::Incomplete,
        };
        // While other files still fail, a pass has no error to replace theirs with.
        if !result.error.is_empty() || !matches!(state, State::Failed) {
            check.error.clone_from(&result.error);
        }
        check.state = state;
    }
}

/// A short name for a command: `eslint`, `cargo clippy`, or the script a package manager runs.
fn name(command: &[String]) -> String {
    let word = |index: usize| command.get(index).map_or("", String::as_str);
    let base = Path::new(word(0)).file_name();
    let base = base.map_or(word(0).into(), |base| base.to_string_lossy());
    match (word(0), word(1)) {
        ("npx" | "bunx" | "uvx", _) => {
            let tool = command[1..].iter().position(|word| !word.starts_with('-'));
            tool.map_or(base.into(), |index| name(&command[1 + index..]))
        }
        ("npm" | "pnpm" | "yarn" | "bun", "run") if command.len() > 2 => word(2).into(),
        (_, first) if is_subcommand(first) => format!("{base} {first}"),
        _ => base.into(),
    }
}

fn is_subcommand(word: &str) -> bool {
    word.starts_with(|first: char| first.is_ascii_lowercase())
        && word
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
}

fn now() -> u64 {
    let elapsed = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn results_that_arrive_together_are_all_kept() {
        let home = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for index in 0..16 {
                let activity = Activity::of(Some(home.path().into()), "session");
                scope.spawn(move || {
                    let result = CheckResult {
                        command: &[format!("check-{index}")],
                        directory: None,
                        files: &[],
                        verdict: Verdict::Failed,
                        output: String::new(),
                        error: "error".into(),
                    };
                    activity.finish(Path::new("/"), &[result], true);
                });
            }
        });
        let path = home.path().join("latch/activity-v1/session.json");
        let record: Record = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!((record.checks.len(), record.caught), (16, 16));
    }

    #[test]
    fn a_command_is_named_by_what_it_runs() {
        for (command, expected) in [
            ("npm run type-check", "type-check"),
            ("npx --no eslint .", "eslint"),
            ("cargo clippy --workspace", "cargo clippy"),
            ("node_modules/.bin/tsc --noEmit", "tsc"),
            ("npm test", "npm test"),
            ("pytest tests/unit", "pytest"),
            ("npx", "npx"),
        ] {
            let command: Vec<_> = command.split(' ').map(str::to_owned).collect();
            assert_eq!(name(&command), expected);
        }
    }
}
