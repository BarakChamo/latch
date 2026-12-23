//! Tells new check failures from ones that were already there, for the opt-in `failures` setting.
//!
//! A failure is compared by its output lines, because every tool prints lines. Positions,
//! durations, and counts are ignored, since an unrelated edit changes them.

use crate::{config::Failures, output, status::replace_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use std::{fs, io};

/// How often each line of one result appeared, by hash. A pass has none.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct Lines(BTreeMap<String, u32>);

/// Results by command.
type Results = BTreeMap<String, Lines>;

/// What one session knew about a command before its current turn, and before it began.
#[derive(Deserialize, Serialize)]
struct Before {
    turn: String,
    turn_start: Lines,
    session_start: Lines,
}

/// The session and turn a hook belongs to.
pub(crate) struct Session {
    path: PathBuf,
    turn: String,
}

impl Session {
    /// Reads the turn from `record`, the session's file that every prompt rewrites.
    pub(crate) fn from_record(record: &Path) -> Option<Self> {
        let written = fs::metadata(record).ok()?.modified().ok()?;
        Some(Self {
            path: record.with_extension("failures"),
            turn: written
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos()
                .to_string(),
        })
    }
}

/// What a report shows of one failed result.
pub(crate) enum Shown {
    /// Everything, because nothing earlier is known. The note says why.
    All(&'static str),
    New {
        stdout: String,
        stderr: String,
        hidden: usize,
    },
    NothingNew {
        since: &'static str,
        hidden: usize,
    },
}

/// Records a result and selects what is new in it. `directory` is where the command ran.
pub(crate) fn compare(
    directory: &Path,
    command: &[String],
    mode: Failures,
    session: &Session,
    failed: bool,
    streams: [&str; 2],
) -> io::Result<Shown> {
    let store = store(directory)?;
    let key = key(directory, command);
    let now = match failed {
        true => Lines::of(directory, streams),
        false => Lines::default(),
    };
    let baseline = read::<Results>(&store.join("baseline.json")).remove(&key);
    let mut last: Results = read(&store.join("last.json"));
    let mut sessions: BTreeMap<String, Before> = read(&session.path);
    let previous = last.insert(key.clone(), now.clone());
    // Without an earlier result, this one becomes the starting point after it is reported.
    let start = || previous.clone().unwrap_or_else(|| now.clone());
    let known = sessions.contains_key(&key);
    let before = sessions.entry(key).or_insert_with(|| Before {
        turn: session.turn.clone(),
        turn_start: start(),
        session_start: start(),
    });
    if before.turn != session.turn {
        before.turn.clone_from(&session.turn);
        before.turn_start = start();
    }
    let has_start = known || previous.is_some();
    let (since, earlier) = match mode {
        Failures::All => ("", None),
        Failures::NewInRun => ("since the last run", previous.clone()),
        Failures::NewInTurn => (
            "since this turn began",
            has_start.then(|| before.turn_start.clone()),
        ),
        Failures::NewInSession => (
            "since this session began",
            has_start.then(|| before.session_start.clone()),
        ),
        Failures::NewSinceBaseline => ("since the saved baseline", None),
    };
    replace_file(&store.join("last.json"), &last)?;
    replace_file(&session.path, &sessions)?;
    let earlier = match (earlier, baseline) {
        (Some(mut earlier), Some(baseline)) => {
            for (line, count) in baseline.0 {
                let known = earlier.0.entry(line).or_default();
                *known = count.max(*known);
            }
            earlier
        }
        (None, None) => {
            return Ok(Shown::All(match mode {
                Failures::NewSinceBaseline => {
                    "No baseline is saved, so every failure is shown. To save one, run: latch baseline"
                }
                _ => "First result for this check. Later reports show only new failures.",
            }));
        }
        (earlier, baseline) => earlier.or(baseline).unwrap_or_default(),
    };
    Ok(earlier.select(directory, streams, since))
}

/// Replaces the saved baseline with these results.
pub(crate) fn save_baseline(
    directory: &Path,
    results: impl IntoIterator<Item = (Vec<String>, Lines)>,
) -> io::Result<()> {
    let results: Results = results
        .into_iter()
        .map(|(command, lines)| (key(directory, &command), lines))
        .collect();
    replace_file(&store(directory)?.join("baseline.json"), &results)
}

fn store(directory: &Path) -> io::Result<PathBuf> {
    Ok(output::state_root()?
        .join("known-v1")
        .join(output::project_key(directory)?))
}

fn read<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Identifies a command and the directory it runs in, since one session spans packages.
fn key(directory: &Path, command: &[String]) -> String {
    let directory = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.into());
    hash(&format!("{}\0{}", directory.display(), command.join("\0")))
}

fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))[..16].to_owned()
}

/// One output line with the unindented line above it, which often names the file.
struct Line<'a> {
    text: &'a str,
    heading: Option<&'a str>,
    key: String,
    summary: bool,
}

fn lines<'a>(directory: &Path, text: &'a str) -> Vec<Line<'a>> {
    let root = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.into());
    let root = root.display().to_string();
    let mut heading = None;
    text.lines()
        .filter(|line| !line.trim().is_empty() && !reports_a_pass(line))
        .map(|text| {
            let normal = |line: &str| normalize(&line.replace(&root, ""));
            let above = text
                .starts_with(char::is_whitespace)
                .then_some(heading)
                .flatten();
            if above.is_none() {
                heading = Some(text);
            }
            let normalized = normal(text);
            Line {
                text,
                heading: above,
                summary: is_total(&normalized) || is_progress(text),
                key: hash(&format!(
                    "{}\n{normalized}",
                    above.map(normal).unwrap_or_default()
                )),
            }
        })
        .collect()
}

impl Lines {
    /// The lines of a failed result.
    pub(crate) fn of(directory: &Path, streams: [&str; 2]) -> Self {
        let mut counts = BTreeMap::new();
        for line in streams.iter().flat_map(|text| lines(directory, text)) {
            *counts.entry(line.key).or_default() += 1;
        }
        // Tells a silent failure from a pass.
        counts.insert(String::new(), 1);
        Self(counts)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.values().sum::<u32>().saturating_sub(1) as usize
    }

    fn select(&self, directory: &Path, streams: [&str; 2], since: &'static str) -> Shown {
        let parsed = streams.map(|text| lines(directory, text));
        if self.0.is_empty() {
            return Shown::New {
                stdout: streams[0].into(),
                stderr: streams[1].into(),
                hidden: 0,
            };
        }
        // Totals change whenever anything does, so they count only when there is nothing else.
        let only_totals = parsed.iter().flatten().all(|line| line.summary);
        let mut seen = BTreeMap::<&str, u32>::new();
        let mut hidden = 0usize;
        let [stdout, stderr] = parsed.each_ref().map(|lines| {
            let mut shown = String::new();
            let mut heading = None;
            for line in lines {
                let count = seen.entry(&line.key).or_default();
                *count += 1;
                let known = self.0.get(&line.key).is_some_and(|known| *count <= *known);
                if known || (line.summary && !only_totals) {
                    hidden += 1;
                    continue;
                }
                if line.heading.is_some() && line.heading != heading {
                    let text = line.heading.unwrap_or_default();
                    shown.push_str(text);
                    shown.push('\n');
                    hidden = hidden.saturating_sub(1);
                }
                heading = line.heading.or(Some(line.text));
                shown.push_str(line.text);
                shown.push('\n');
            }
            shown
        });
        if stdout.is_empty() && stderr.is_empty() {
            return Shown::NothingNew { since, hidden };
        }
        Shown::New {
            stdout,
            stderr,
            hidden,
        }
    }
}

/// Replaces positions, counts, and durations, but keeps numbers in names such as `TS2304`.
fn normalize(line: &str) -> String {
    let mut normal = String::with_capacity(line.len());
    let mut rest = line.trim_end();
    while let Some(first) = rest.chars().next() {
        let in_name = normal
            .chars()
            .next_back()
            .is_some_and(|last| last.is_alphanumeric() || last == '_');
        if first.is_ascii_digit() && !in_name {
            let end = rest
                .find(|character: char| !character.is_ascii_digit() && character != '.')
                .unwrap_or(rest.len());
            rest = &rest[end..];
            normal.push('#');
            let after = rest.strip_prefix(' ').unwrap_or(rest);
            for unit in ["ms", "µs", "us", "ns", "s"] {
                if let Some(after) = after.strip_prefix(unit)
                    && !after.starts_with(char::is_alphanumeric)
                {
                    rest = after;
                    break;
                }
            }
            continue;
        }
        // Rules around a title change length with it.
        let repeated = matches!(first, '=' | '-' | '─' | '━' | '⎯') && normal.ends_with(first);
        if !repeated {
            normal.push(first);
        }
        rest = &rest[first.len_utf8()..];
    }
    normal
}

/// Whether a normalized line is only a total, such as `Found # errors`. Every word must belong
/// to totals, because hiding a real failure is worse than repeating one.
fn is_total(normalized: &str) -> bool {
    const WORDS: &str = " all and at checked collect duration environment error failed failure \
        file filtered finished fix fixable found ignored import in measured ok option out passed \
        potentially prepare problem ran result setup skipped snapshot source start suite test \
        tests the time total transform warning with ";
    let mut words = normalized
        .split(|character: char| !character.is_alphanumeric() && character != '#')
        .filter(|word| !word.is_empty())
        .peekable();
    let has_place = normalized.contains("#:#") && !normalized.contains("#:#:#");
    words.peek().is_some()
        && !has_place
        && normalized.contains('#')
        && words.all(|word| {
            let word = word.to_ascii_lowercase();
            word == "#" || WORDS.contains(&format!(" {} ", word.trim_end_matches('s')))
        })
}

/// Whether a line is a test runner's progress, such as `.F..  [100%]`.
fn is_progress(line: &str) -> bool {
    let line = line.split(" [").next().unwrap_or_default().trim();
    line.contains('.') && line.chars().all(|mark| ".FEsxX".contains(mark))
}

/// Whether a line names something that passed, so that adding a test is not a new failure.
fn reports_a_pass(line: &str) -> bool {
    let line = line.trim();
    line.ends_with(" ... ok")
        || ["✓ ", "✔ ", "ok ", "PASS ", "(pass) "]
            .iter()
            .any(|mark| line.starts_with(mark))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a report shows of `now` when `before` was known.
    fn new_lines(before: &str, now: &str) -> Option<String> {
        let directory = std::env::temp_dir();
        match Lines::of(&directory, [before, ""]).select(&directory, [now, ""], "") {
            Shown::New { stdout, .. } => Some(stdout),
            Shown::NothingNew { .. } => None,
            Shown::All(_) => unreachable!(),
        }
    }

    #[test]
    fn moved_lines_new_durations_and_smaller_totals_are_not_new() {
        for (before, now) in [
            (
                "/p/a.js\n  1:7  error  unused  no-unused-vars\n  2:1  error  gone  no-undef\n\n✖ 2 problems (2 errors, 0 warnings)",
                "/p/a.js\n  31:7  error  unused  no-unused-vars\n\n✖ 1 problem (1 error, 0 warnings)",
            ),
            (
                "F.       [100%]\nE   assert 1 == 2\nFAILED test_a.py::test_x - assert 1 == 2\n==== 1 failed, 3 passed in 0.12s ====",
                ".F.      [100%]\nE   assert 1 == 2\nFAILED test_a.py::test_x - assert 1 == 2\n===== 1 failed in 12ms =====",
            ),
            (
                "test a ... FAILED\nthread 'a' (812) panicked at src/lib.rs:10:5:\ntest result: FAILED. 3 passed; 1 failed; finished in 0.10s",
                "test b ... ok\ntest a ... FAILED\nthread 'a' (977) panicked at src/lib.rs:14:5:\ntest result: FAILED. 4 passed; 1 failed; finished in 1.52 s",
            ),
        ] {
            assert_eq!(new_lines(before, now), None, "{now}");
        }
    }

    #[test]
    fn a_new_failure_is_shown_under_the_line_that_names_its_place() {
        let known = "/p/a.js\n  1:7  error  unused  no-unused-vars";
        let now = "/p/a.js\n  1:7  error  unused  no-unused-vars\n/p/b.js\n  1:7  error  unused  no-unused-vars\n\n✖ 2 problems";
        assert_eq!(
            new_lines(known, now).unwrap(),
            "/p/b.js\n  1:7  error  unused  no-unused-vars\n"
        );
        let typescript = "src/a.ts(3,5): error TS2304: Cannot find name 'x'.";
        let other_code = "src/a.ts(3,5): error TS2305: Cannot find name 'x'.";
        assert!(new_lines(typescript, other_code).is_some());
    }

    #[test]
    fn failures_that_mention_totals_are_still_failures() {
        for now in [
            "  3:5  error  failed test",
            "Expected 2 errors, got 1",
            "FAILED test_total.py::test_files - 3 failed",
        ] {
            let now = format!("known\n{now}");
            assert!(new_lines("known", &now).is_some(), "{now}");
        }
    }

    #[test]
    fn another_copy_of_a_known_failure_is_new() {
        let one = "a.js\n  1:7  error  unused";
        let two = "a.js\n  1:7  error  unused\n  2:7  error  unused";
        assert_eq!(new_lines(one, two).unwrap(), "a.js\n  2:7  error  unused\n");
    }

    #[test]
    fn a_tool_that_prints_only_a_total_still_reports_a_different_problem() {
        assert_eq!(new_lines("Found 3 errors", "Found 5 errors"), None);
        assert!(new_lines("Found 3 errors", "2 tests failed").is_some());
    }
}
