//! Tells the lines of a check's output that name a failure from quoted source and noise, and
//! selects the ones an earlier result did not have.
//!
//! Every tool prints lines, so this needs no parser for each. When unsure, it calls a line a
//! failure, because hiding a real one is worse than repeating an old one.

use super::hash;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How often each failure line of one result appeared, by hash. A pass has none.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct Lines(pub(super) BTreeMap<String, u32>);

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

impl Lines {
    /// The lines of a failed result.
    pub(crate) fn of(directory: &Path, streams: [&str; 2]) -> Self {
        let plain = streams.map(without_colors);
        let mut counts = BTreeMap::new();
        for line in parse(directory, &plain).into_iter().flatten() {
            if line.kind == Kind::Failure {
                *counts.entry(line.key).or_default() += 1;
            }
        }
        // Tells a silent failure from a pass.
        counts.insert(String::new(), 1);
        Self(counts)
    }

    /// Says what is known, for `latch baseline`.
    pub(crate) fn summary(&self) -> String {
        match self.0.values().sum::<u32>() {
            0 => "passes".into(),
            1 => "fails without output".into(),
            2 => "1 known line".into(),
            lines => format!("{} known lines", lines - 1),
        }
    }

    pub(super) fn select(
        &self,
        directory: &Path,
        streams: [&str; 2],
        since: &'static str,
    ) -> Shown {
        if self.0.is_empty() {
            return Shown::New {
                stdout: streams[0].into(),
                stderr: streams[1].into(),
                hidden: 0,
            };
        }
        let plain = streams.map(without_colors);
        let parsed = parse(directory, &plain);
        let new = self.new_lines(&parsed.iter().flatten().collect::<Vec<_>>());
        let (new_stdout, new_stderr) = new.split_at(parsed[0].len());
        let mut hidden = 0;
        let [stdout, stderr] = [(&parsed[0], new_stdout), (&parsed[1], new_stderr)]
            .map(|(lines, new)| render(lines, new, &mut hidden));
        if stdout.is_empty() && stderr.is_empty() {
            return Shown::NothingNew { since, hidden };
        }
        Shown::New {
            stdout,
            stderr,
            hidden,
        }
    }

    /// Which of `lines` are failures that appear more often than they are known.
    fn new_lines(&self, lines: &[&Line]) -> Vec<bool> {
        let mut copies = BTreeMap::<&str, Vec<usize>>::new();
        for (index, line) in lines.iter().enumerate() {
            if line.kind == Kind::Failure {
                copies.entry(&line.key).or_default().push(index);
            }
        }
        let known = |key: &str| self.0.get(key).map_or(0, |count| *count as usize);
        let unseen: BTreeSet<usize> = copies
            .iter()
            .filter(|(key, _)| known(key) == 0)
            .flat_map(|(_, copies)| copies.iter().copied())
            .collect();
        let mut new = vec![false; lines.len()];
        for index in &unseen {
            new[*index] = true;
        }
        for (key, mut copies) in copies {
            let known = known(key);
            if known == 0 || copies.len() <= known {
                continue;
            }
            // Which copy is new is unknown, and a wrong position misleads, so a few are all shown.
            const FEW: usize = 5;
            if copies.len() > FEW || !lines[copies[0]].has_position {
                let distance = |copy: usize| {
                    let before = unseen.range(..copy).next_back().map(|near| copy - near);
                    let after = unseen.range(copy..).next().map(|near| near - copy);
                    before.into_iter().chain(after).min()
                };
                copies.sort_by_key(|copy| (distance(*copy), std::cmp::Reverse(*copy)));
                copies.truncate(copies.len() - known);
            }
            for copy in copies {
                new[copy] = true;
            }
        }
        new
    }
}

/// Writes the new failures, each with its heading and the source it quotes.
fn render(lines: &[Line], new: &[bool], hidden: &mut usize) -> String {
    let belongs_to = failures_of_quotes(lines);
    let mut shown = String::new();
    let mut heading = None;
    for (index, line) in lines.iter().enumerate() {
        let show = match line.kind {
            Kind::Failure => new[index],
            Kind::Quote => belongs_to[index].is_some_and(|failure| new[failure]),
            Kind::Total | Kind::Pass => false,
        };
        if !show {
            *hidden += usize::from(line.kind == Kind::Failure);
            continue;
        }
        // A quote follows its failure, which has the heading.
        if line.kind == Kind::Failure && !line.in_frame {
            if let Some(above) = line.heading
                && line.heading != heading
            {
                shown.push_str(above);
                shown.push('\n');
                *hidden = hidden.saturating_sub(1);
            }
            heading = line.heading.or(Some(line.text));
        }
        shown.push_str(line.text);
        shown.push('\n');
    }
    shown
}

/// The failure each quoted line belongs to: the closest above in its paragraph, below in its
/// paragraph, or above.
fn failures_of_quotes(lines: &[Line]) -> Vec<Option<usize>> {
    let paragraph = |failure: Option<usize>| failure.map(|index| lines[index].paragraph);
    let closest = |last: &mut Option<usize>, index: usize| {
        if lines[index].kind == Kind::Failure {
            *last = Some(index);
        }
        Some(*last)
    };
    let above: Vec<_> = (0..lines.len()).scan(None, closest).collect();
    let mut below: Vec<_> = (0..lines.len()).rev().scan(None, closest).collect();
    below.reverse();
    let pairs = above.into_iter().zip(below).zip(lines);
    pairs
        .map(|((above, below), line)| {
            let is_near = |failure| paragraph(failure) == Some(line.paragraph);
            if !is_near(above) && is_near(below) {
                below
            } else {
                above
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Failure,
    /// Source around a failure, or a stack frame. An edit nearby changes it.
    Quote,
    /// Totals, durations, and progress. They change whenever anything does.
    Total,
    Pass,
}

struct Line<'a> {
    text: &'a str,
    /// The less indented line above an indented one, which often names the file.
    heading: Option<&'a str>,
    kind: Kind,
    key: String,
    has_position: bool,
    /// Whether it is part of a code frame or diff.
    in_frame: bool,
    /// Counts the blank lines above.
    paragraph: usize,
}

fn parse<'a>(directory: &Path, streams: &'a [String; 2]) -> [Vec<Line<'a>>; 2] {
    let root = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.into())
        .display()
        .to_string();
    let mut parsed = streams.each_ref().map(|text| lines(&root, text));
    let failures = parsed
        .iter()
        .flatten()
        .any(|line| line.kind == Kind::Failure);
    if !failures {
        for line in parsed.iter_mut().flatten() {
            if line.kind != Kind::Pass {
                line.kind = Kind::Failure;
            }
        }
    }
    parsed
}

fn lines<'a>(root: &str, text: &'a str) -> Vec<Line<'a>> {
    let mut paragraph = 0;
    let mut texts = Vec::new();
    for line in text.lines() {
        match line.trim().is_empty() {
            true => paragraph += 1,
            false => texts.push((line, paragraph)),
        }
    }
    let sources = sources(&texts.iter().map(|(text, _)| *text).collect::<Vec<_>>());
    let passed: BTreeSet<String> = texts
        .iter()
        .filter_map(|(text, _)| passed_name(&without_progress(text)))
        .collect();
    let mut heading: Option<(&str, bool)> = None;
    let mut last_paragraph = 0;
    texts
        .into_iter()
        .zip(sources)
        .map(|((text, paragraph), source)| {
            let plain = without_progress(text);
            let normal = |line: &str| normalize(&without_progress(line).replace(root, ""));
            let normalized = normal(text);
            // One space after a blank line starts a block, as in Vitest's ` FAIL  a.test.js`.
            let starts_block = paragraph != last_paragraph && !text.starts_with("  ");
            last_paragraph = paragraph;
            // Wider numbers take up the indentation of ` 9) test` and ` 9 | source`.
            let in_frame = source != Source::No;
            let indented = in_frame
                || (is_below(text, heading.map(|(heading, _)| heading))
                    && !starts_block
                    && !is_numbered(text));
            let under_pass =
                indented && heading.is_some_and(|(_, pass)| pass) && !mentions_failure(&normalized);
            let kind =
                if passed_name(&plain).is_some() || passed.contains(plain.trim()) || under_pass {
                    Kind::Pass
                } else if is_progress(text) || is_total(&normalized) || is_run_detail(&normalized) {
                    Kind::Total
                } else if source == Source::Quote
                    || is_stack_frame(&normalized)
                    || is_advice(&normalized)
                    || !has_words(&normalized)
                {
                    Kind::Quote
                } else {
                    Kind::Failure
                };
            if !indented && matches!(kind, Kind::Failure | Kind::Pass) {
                heading = Some((text, kind == Kind::Pass));
            }
            let above = heading
                .filter(|(_, pass)| indented && !pass && !in_frame)
                .map(|(heading, _)| heading);
            Line {
                text,
                heading: above,
                kind,
                key: hash(&format!(
                    "{}\n{normalized}",
                    above.map(normal).unwrap_or_default()
                )),
                has_position: [":#", "(#,#)", "line #"]
                    .iter()
                    .any(|position| normalized.contains(position)),
                in_frame,
                paragraph,
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    No,
    /// The line a marker points at, a label, or a changed line. It identifies the failure.
    Failing,
    /// Source around a failure.
    Quote,
}

/// Finds the source in code frames and diffs.
fn sources(lines: &[&str]) -> Vec<Source> {
    let mut sources = vec![Source::No; lines.len()];
    let mut start = 0;
    while start < lines.len() {
        let in_frame =
            |line: &&&str| in_gutter(line).is_some() || points(line) || is_changed_line(line);
        let length = lines[start..].iter().take_while(in_frame).count();
        let frame = &lines[start..start + length];
        // A table can look like numbered source, but has no marker.
        if frame
            .iter()
            .any(|line| points(line) || is_changed_line(line))
        {
            for (index, line) in frame.iter().enumerate() {
                let pointed_at = frame.get(index + 1).is_some_and(|next| points(next));
                let numbered = in_gutter(line).is_some_and(|(numbered, _)| numbered);
                let is_quote = numbered && !pointed_at && !is_changed_line(line);
                if is_quote {
                    sources[start + index] = Source::Quote;
                } else if in_gutter(line).is_some() || is_changed_line(line) {
                    sources[start + index] = Source::Failing;
                }
            }
        }
        start += length.max(1);
    }
    let mut in_diff = false;
    for (line, source) in lines.iter().zip(&mut sources) {
        if line.starts_with("Diff in ") || line.starts_with("@@ ") {
            in_diff = true;
        } else if !line.starts_with([' ', '+', '-']) {
            in_diff = false;
        } else if in_diff && line.starts_with(' ') {
            *source = Source::Quote;
        }
    }
    sources
}

/// Whether a line is indented further than its heading, or at all when there is none.
fn is_below(line: &str, heading: Option<&str>) -> bool {
    let indentation = |line: &str| line.len() - line.trim_start().len();
    indentation(line) > heading.map_or(0, indentation)
}

/// Whether a line starts a numbered failure, such as `  1) test name`.
fn is_numbered(line: &str) -> bool {
    let line = line.trim_start();
    let rest = line.trim_start_matches(|character: char| character.is_ascii_digit());
    rest.len() < line.len() && rest.starts_with(") ")
}

/// The source in a line such as `> 12 | source`, and whether the line has a number.
fn in_gutter(line: &str) -> Option<(bool, &str)> {
    let line = line
        .trim_start()
        .trim_start_matches(['>', '❯'])
        .trim_start();
    let rest =
        line.trim_start_matches(|character: char| character.is_ascii_digit() || character == ' ');
    let source = rest.strip_prefix(['|', '│'])?;
    Some((rest.len() < line.len(), source))
}

/// Whether a line marks part of the source line above it, as `^^^^ not found` does.
fn points(line: &str) -> bool {
    let line = in_gutter(line).map_or(line, |(_, source)| source).trim();
    line.starts_with(['^', '~'])
        || line.starts_with("`-")
        || (line.starts_with("--") && line.contains('^'))
}

/// Whether a line in a code frame is an added or removed one, such as `12 + source`.
fn is_changed_line(line: &str) -> bool {
    let indented = line.starts_with(char::is_whitespace);
    let source = in_gutter(line).map(|(_, source)| source);
    let numbered = line.trim_start();
    let rest = numbered.trim_start_matches(|character: char| character.is_ascii_digit());
    let bare = (indented || rest.len() < numbered.len()).then_some(rest);
    source.or(bare).is_some_and(|text| {
        let text = text.trim_start();
        text.starts_with("- ") || text.starts_with("+ ")
    })
}

fn without_colors(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('\u{1b}') {
        plain.push_str(&rest[..start]);
        let code = &rest[start + 1..];
        rest = match code.strip_prefix('[') {
            Some(code) => {
                let end = code.find(|character: char| ('@'..='~').contains(&character));
                &code[end.map_or(code.len(), |end| end + 1)..]
            }
            None => code,
        };
    }
    plain + rest
}

/// Removes a parallel worker and a percentage, such as `[gw1] [ 50%]`.
fn without_progress(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find('[') {
        let inside = rest[start + 1..].split(']').next().unwrap_or_default();
        let number = inside.trim().trim_end_matches('%');
        let number = number.strip_prefix("gw").unwrap_or(number);
        let is_progress = number.len() < inside.trim().len()
            && !number.is_empty()
            && number.chars().all(|character| character.is_ascii_digit());
        let end = start + 1 + if is_progress { inside.len() + 1 } else { 0 };
        plain.push_str(&rest[..if is_progress { start } else { end }]);
        rest = rest.get(end..).unwrap_or_default();
    }
    plain + rest
}

/// Replaces positions, counts, durations, and ids, but keeps numbers in names such as `TS2304`.
fn normalize(line: &str) -> String {
    let mut normal = String::with_capacity(line.len());
    let mut rest = line.trim();
    while let Some(first) = rest.chars().next() {
        let last = normal.chars().next_back();
        let in_name = last.is_some_and(|last| last.is_alphanumeric() || last == '_');
        if !in_name && let Some(length) = id_length(rest) {
            normal.push('#');
            rest = &rest[length..];
            continue;
        }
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
                    // Runners leave out the duration of a fast test.
                    if matches!(rest, "" | ")" | "]") {
                        rest = "";
                        normal.truncate(normal.trim_end_matches(['#', '(', '[', ' ']).len());
                    }
                    break;
                }
            }
            // The time in `2026-01-31T12:00:00`.
            if let Some(time) = rest.strip_prefix('T')
                && time.starts_with(|character: char| character.is_ascii_digit())
            {
                rest = time;
                normal.push(' ');
            }
            continue;
        }
        // A whole-directory run prints `./a.py` where a run of one file prints `a.py`.
        if first == '.' && !in_name && rest.starts_with("./") && !matches!(last, Some('.' | '/')) {
            rest = &rest[2..];
            continue;
        }
        // Columns and rules change length with what is next to them.
        let first = if first.is_whitespace() { ' ' } else { first };
        let repeated =
            matches!(first, ' ' | '=' | '-' | '─' | '━' | '⎯' | '~' | '^') && last == Some(first);
        if !repeated {
            normal.push(first);
        }
        rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
    }
    // `1 test` becomes `2 tests`.
    let mut counted = false;
    let words = normal.split(' ').map(|word| {
        let name = word.trim_end_matches([',', ':', ';', ')', '.']);
        let singular = name.strip_suffix('s').filter(|_| counted);
        counted = word.ends_with('#');
        singular.unwrap_or(name).to_owned() + &word[name.len()..]
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The length of a leading address, hash, or part of a UUID.
fn id_length(text: &str) -> Option<usize> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    let end = digits
        .find(|character: char| !character.is_alphanumeric() && character != '_')
        .unwrap_or(digits.len());
    let word = &digits[..end];
    let is_hex = word
        .chars()
        .all(|character| matches!(character, '0'..='9' | 'a'..='f'));
    let has_digit = word.contains(|character: char| character.is_ascii_digit());
    let has_letter = word.contains(|character: char| character.is_ascii_lowercase());
    let is_address = digits.len() < text.len() && !word.is_empty();
    let long = word.len()
        >= if word.starts_with(|c: char| c.is_ascii_digit()) {
            4
        } else {
            8
        };
    (is_hex && (is_address || (has_digit && has_letter && long)))
        .then_some(text.len() - digits.len() + end)
}

/// Whether a normalized line is only a total, such as `Found # errors`. Every word must belong
/// to totals.
fn is_total(normalized: &str) -> bool {
    const WORDS: &str = " a across affecting all and assertion at be checked collect collected collecting \
        created diagnostic duration environment error example executed failed failing \
        failure file filtered finished fix fixable found ignored import in information \
        issue item line linted measured ok option out passed passing pending potentially \
        prepare problem ran reformatted remaining result run running s second setup \
        skipped snapshot source start successful suite task test tests the there time \
        total transform unexpected warning was were with worker would ";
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
            word == "#"
                || [word.as_str(), word.trim_end_matches('s')]
                    .iter()
                    .any(|word| WORDS.contains(&format!(" {word} ")))
        })
}

/// Whether a normalized line tells when or how a tool ran.
fn is_run_detail(normalized: &str) -> bool {
    let line = normalized.to_ascii_lowercase();
    [
        "duration #",
        "duration_ms: #",
        "finished in #",
        "ran all test suites",
        "randomized with seed #",
        "running with seed #",
        "run options: --seed #",
        "start at #",
        "time elapsed #",
        "time: #",
        "your code has been rated at #",
    ]
    .iter()
    .any(|start| line.trim_start_matches("# ").starts_with(start))
        || [
            "cache miss, executing",
            "cache hit, replaying",
            "cache bypass, force",
            "due to # previou",
            "found # error in ",
            "run prettier with -write",
        ]
        .iter()
        .any(|detail| line.contains(detail))
}

/// Whether a line is a test runner's progress, such as `test_a.py .F..  [100%]`.
fn is_progress(line: &str) -> bool {
    let is_marks = |word: &str| word.chars().all(|mark| ".FEsxX*·".contains(mark));
    let plain = without_progress(line);
    if plain.len() < line.len() && plain.split_whitespace().next_back().is_some_and(is_marks) {
        return true;
    }
    let mut words = line.split_whitespace();
    let marks = words.next().unwrap_or_default();
    let rest: String = words.collect();
    is_marks(marks)
        && !rest.contains(char::is_alphabetic)
        && (marks.contains(['.', '·']) || rest.is_empty() || rest.contains('%'))
}

fn is_stack_frame(normalized: &str) -> bool {
    (normalized.starts_with("at ") && normalized.contains(":#"))
        || normalized.contains("(node:internal/")
}

/// Whether a line suggests a fix. Bun adds or drops these as nearby code changes.
fn is_advice(normalized: &str) -> bool {
    ["<help>", "<suggestion>", "help: "]
        .iter()
        .any(|start| normalized.starts_with(start))
}

fn has_words(line: &str) -> bool {
    line.contains(|character: char| character.is_alphanumeric())
}

fn mentions_failure(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    ["error", "fail", "panic", "✗", "✖", "×"]
        .iter()
        .any(|word| line.contains(word))
}

/// What passed, when a line reports that, so that adding a test is not a new failure.
fn passed_name(line: &str) -> Option<String> {
    let line = line.trim();
    let name = [" ... ok", " PASSED"]
        .iter()
        .find_map(|mark| line.strip_suffix(mark))
        .or_else(|| {
            [
                "✓ ",
                "✔ ",
                "√ ",
                "ok ",
                "ok\t",
                "PASS ",
                "PASSED ",
                "(pass) ",
                "--- PASS: ",
                "=== RUN ",
                "=== PAUSE ",
                "=== CONT ",
                "# Subtest: ",
            ]
            .iter()
            .find_map(|mark| line.strip_prefix(mark))
        })?;
    Some(name.trim().to_owned())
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

    #[derive(serde::Deserialize)]
    struct Recorded {
        tool: String,
        old: String,
        new: String,
        other: String,
        steps: BTreeMap<String, Output>,
    }

    #[derive(serde::Deserialize)]
    struct Output {
        stdout: String,
        stderr: String,
        line: Option<usize>,
    }

    /// Output of real tools, recorded before and after edits. `old` and `new` are text that only
    /// the old and the new failure print.
    #[test]
    fn real_tools_report_new_failures_and_only_those() {
        let recorded: Vec<Recorded> = serde_json::from_str(include_str!("outputs.json")).unwrap();
        let mut wrong = Vec::new();
        for tool in &recorded {
            let shown = |before: &str, now: &str| {
                let [before, now] = [before, now].map(|step| {
                    let step = tool.steps.get(step)?;
                    Some([step.stdout.as_str(), step.stderr.as_str()])
                });
                let directory = Path::new("/project");
                Some(
                    match Lines::of(directory, before?).select(directory, now?, "") {
                        Shown::New { stdout, stderr, .. } => stdout + &stderr,
                        _ => String::new(),
                    },
                )
            };
            let mut check = |right: bool, problem: &str, shown: &str| {
                if !right {
                    wrong.push(format!("{}: {problem}\n{shown}", tool.tool));
                }
            };
            let moved = shown("first", "ok-before").unwrap();
            check(moved.is_empty(), "an edit without failures", &moved);
            let new = shown("ok-before", "fresh").unwrap();
            check(new.contains(&tool.new), "the new failure is missing", &new);
            // Source around the new failure may quote the old one.
            let old = new
                .lines()
                .filter(|line| !in_gutter(line).is_some_and(|(numbered, _)| numbered))
                .any(|line| line.replace(&tool.new, "").contains(&tool.old));
            check(!old, "the old failure is repeated", &new);
            let swapped = shown("swap-base", "swap").unwrap();
            let is_shown = swapped.contains(&tool.new);
            check(is_shown, "the failure that replaced another", &swapped);
            if let Some(other) = shown("ok-before", "other-file") {
                check(
                    other.contains(&tool.other),
                    "the other file is missing",
                    &other,
                );
            }
            if let Some(twin) = shown("twin-base", "twin-above") {
                let line = tool.steps["twin-above"].line.unwrap().to_string();
                let has_line = twin
                    .split(|character: char| !character.is_ascii_digit())
                    .any(|number| number == line);
                check(has_line, "the position of the same failure above", &twin);
            }
        }
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn the_same_output_is_never_new_and_damaged_output_is_read() {
        let recorded: Vec<Recorded> = serde_json::from_str(include_str!("outputs.json")).unwrap();
        let directory = Path::new("/project");
        let mut seed = 7usize;
        for output in recorded.iter().flat_map(|tool| tool.steps.values()) {
            let streams = [output.stdout.as_str(), output.stderr.as_str()];
            let same = Lines::of(directory, streams).select(directory, streams, "");
            assert!(
                matches!(same, Shown::NothingNew { .. }),
                "{}",
                output.stdout
            );
            let mut characters: Vec<char> = streams.concat().chars().collect();
            for piece in ['[', '\u{1b}', '%', '│', '\n', '9', '^', 'é'].repeat(4) {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let at = (seed >> 16) % (characters.len() + 1);
                characters.insert(at, piece);
            }
            let damaged: String = characters.into_iter().collect();
            Lines::of(directory, streams).select(directory, [&damaged, ""], "");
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
    fn wider_numbers_and_missing_durations_are_not_new() {
        for (before, now) in [
            (
                "\n  1) test a\n     left: 1\n\n  2) test b\n     left: 1",
                "\n 10) test a\n     left: 1\n\n100) test b\n     left: 1",
            ),
            (
                "a.swift:9:1: error: x\n 9 | let a = b\n   | `- error: x",
                "a.swift:100:1: error: x\n100 | let a = b\n    | `- error: x",
            ),
            (" × a.js > adds", " × a.js > adds 7ms"),
            ("  ✕ adds", "  ✕ adds (5 ms)"),
        ] {
            assert_eq!(new_lines(before, now), None, "{now}");
        }
    }

    #[test]
    fn a_heading_is_shown_once_around_a_code_frame() {
        let now =
            "F401 unused\n  |\n5 | import x\n  |        ^\nhelp: Remove\n  |\n  - import x\n  |";
        let shown = new_lines("other", now).unwrap();
        assert_eq!(shown.matches("F401").count(), 1, "{shown}");
    }

    #[test]
    fn a_long_output_is_compared_quickly() {
        let frames = "    at run (a.js:1:2)\n".repeat(100_000);
        let start = std::time::Instant::now();
        new_lines("boom", &format!("{frames}\n\n{frames}boom\nother"));
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn failures_at_one_indentation_are_not_headings_for_each_other() {
        let known = "\n × a.js > b\n × a.js > c";
        let now = "\n × a.js > new\n × a.js > b\n × a.js > c";
        assert_eq!(new_lines(known, now).unwrap(), " × a.js > new\n");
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
        assert_eq!(
            new_lines(one, two).unwrap(),
            "a.js\n  1:7  error  unused\n  2:7  error  unused\n"
        );
    }

    #[test]
    fn a_tool_that_prints_only_a_total_still_reports_a_different_problem() {
        assert_eq!(new_lines("Found 3 errors", "Found 5 errors"), None);
        assert!(new_lines("Found 3 errors", "2 tests failed").is_some());
    }
}
