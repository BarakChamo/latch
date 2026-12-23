//! Runs configured commands in order or together and preserves their individual outcomes.

use crate::config::{
    CHANGED_FILES, FailureOutput, Failures, HookEntry, OnFailure, OnSuccess, RtkFilter, TailLines,
    Timeout,
};
use crate::known::{self, Lines, Session, Shown};
use crate::output::{self, PREVIEW_BYTES};
use crate::rtk;
use std::fmt::Write as _;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A turn-end wait that is long enough to mention to someone choosing checks.
const SLOW_SECONDS: u64 = 30;
const DOCS: &str = "https://barakchamo.github.io/latch/docs/configuration/";
const POLL_INTERVAL: Duration = Duration::from_millis(10);

// The running checks' process groups, read by the signal thread.
#[cfg(unix)]
static ACTIVE_GROUPS: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());

#[cfg(unix)]
fn active_groups() -> std::sync::MutexGuard<'static, Vec<i32>> {
    ACTIVE_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) struct Report {
    failed: bool,
    command_count: usize,
    elapsed: Duration,
    entries: Vec<Entry>,
    // Quiet passes. The report leaves them out, but later failures are compared with them.
    passes: Vec<Entry>,
}

/// What one command's result means for the check, apart from what the report shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Passed,
    Failed,
    /// It failed only as it already did in this session, turn, or run.
    StillFailing,
    /// It failed only as the saved baseline does.
    InBaseline,
    /// It did not start, timed out, or was killed, so it says nothing about the code.
    Incomplete,
}

pub(crate) struct CheckResult<'a> {
    pub(crate) command: &'a [String],
    pub(crate) directory: Option<&'a Path>,
    /// The files that stood in for `CHANGED_FILES`, if they were known.
    pub(crate) files: &'a [String],
    pub(crate) verdict: Verdict,
    /// Everything the command printed, without colors.
    pub(crate) output: String,
    /// One line that says what went wrong, or nothing after a pass.
    pub(crate) error: String,
}

struct Entry {
    number: usize,
    program: String,
    // As configured, so `CHANGED_FILES` does not make each run a different check.
    command: Vec<String>,
    // The files that stood in for `CHANGED_FILES`, if they were known.
    changed_files: Vec<String>,
    failures: Failures,
    // What to show of a failure, once compared with earlier results.
    shown: Option<Shown>,
    // The nested config directory the command ran in, shown in its report line.
    directory: Option<PathBuf>,
    outcome: Result<Output, io::Error>,
    elapsed: Duration,
    // The limit the command exceeded before Latch killed it, as shown in its report line.
    timed_out: Option<String>,
    failure_output: FailureOutput,
    tail_lines: TailLines,
    rtk_filter: RtkFilter,
}

/// Who reads the output. Agents get each tool's agent format and a default time limit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reader {
    /// A harness hook. The harness stops the whole hook, so its commands share one limit.
    Hook,
    /// An MCP tool call. The default limit applies to each command.
    Tool,
    /// A person or CI, who can stop a slow command. Only a configured limit applies.
    Terminal,
}

#[derive(Clone, Copy)]
enum Preview {
    Excerpt,
    Compact,
    Tail(usize),
}

impl Report {
    /// Records a result, keeping only what the report shows.
    fn add(&mut self, entry: Entry, on_success: OnSuccess) {
        let failed = entry.failed();
        self.failed |= failed;
        if failed || on_success == OnSuccess::Output {
            self.entries.push(entry);
        } else {
            self.passes.push(entry);
        }
    }

    /// Compares each result with earlier ones and hides failures its `failures` setting does
    /// not report. When that is not possible, every failure stays visible.
    pub(crate) fn hide_known(&mut self, project: &Path, session: &Session) {
        for entry in self.passes.iter_mut().chain(&mut self.entries) {
            // A check that was cut short did not produce a comparable result.
            let Ok(output) = &entry.outcome else { continue };
            if entry.failures == Failures::All
                || entry.timed_out.is_some()
                || output.status.code().is_none()
            {
                continue;
            }
            let text = [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes));
            let checked = known::Checked {
                directory: &entry.location(project),
                command: &entry.command,
                files: &entry.changed_files,
                failed: entry.failed(),
                streams: text.each_ref().map(|text| text.as_ref()),
            };
            let compared = known::compare(&checked, entry.failures, session);
            match compared {
                Ok(shown) if entry.failed() => entry.shown = Some(shown),
                Ok(_) => {}
                Err(error) => eprintln!("latch: could not compare failures: {error}"),
            }
        }
        self.failed = self
            .entries
            .iter()
            .any(|entry| entry.failed() && !entry.is_known());
    }

    /// Every command that was run, in order.
    pub(crate) fn results(&self, project: &Path) -> Vec<CheckResult<'_>> {
        let mut entries: Vec<_> = self.entries.iter().chain(&self.passes).collect();
        entries.sort_by_key(|entry| entry.number);
        entries
            .into_iter()
            .map(|entry| entry.result(project))
            .collect()
    }

    /// Lists how long each command took, in order, for someone choosing checks.
    pub(crate) fn times(&self) -> String {
        let mut entries: Vec<_> = self.entries.iter().chain(&self.passes).collect();
        entries.sort_by_key(|entry| entry.number);
        let mut times = String::new();
        for entry in &entries {
            let result = if entry.failed() { "failed" } else { "passed" };
            writeln!(
                times,
                "{:>7.1} s  {result}  {}{}",
                entry.elapsed.as_secs_f64(),
                entry.command.join(" "),
                entry.place()
            )
            .expect("writing to a String cannot fail");
        }
        let limit = Timeout::default().seconds();
        if self.elapsed.as_secs() >= limit {
            writeln!(times, "Too slow for a hook, which stops its commands after {limit} s in total unless you set a longer timeout. Move the slowest to CI, or limit it to what changed: {DOCS}#choose-fast-checks")
                .expect("writing to a String cannot fail");
        } else if self.elapsed.as_secs() >= SLOW_SECONDS {
            writeln!(times, "The agent waits for these at the end of each turn that changes files. To shorten that, move the slowest to CI, or limit it to what changed: {DOCS}#choose-fast-checks")
                .expect("writing to a String cannot fail");
        }
        times
    }

    /// Whether a check failed only as it already did.
    pub(crate) fn has_known_failures(&self) -> bool {
        self.entries.iter().any(Entry::is_known)
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn command_count(&self) -> usize {
        self.command_count
    }

    /// Replays configured output on its original streams for direct CLI use.
    pub(crate) fn replay(&self, mut stdout: impl Write, mut stderr: impl Write) -> io::Result<()> {
        for entry in &self.entries {
            if let Some(diagnostic) = entry.diagnostic() {
                writeln!(stderr, "{diagnostic}")?;
            }
            if let Ok(output) = &entry.outcome {
                stdout.write_all(&output.stdout)?;
                stderr.write_all(&output.stderr)?;
            }
        }
        stdout.flush()?;
        stderr.flush()
    }

    /// Renders a single report with each failure and each requested success in execution order.
    pub(crate) fn message(&self, project: &Path) -> String {
        let mut message = String::new();
        let mut saved_log = false;
        for entry in &self.entries {
            match entry.diagnostic() {
                Some(diagnostic) => writeln!(message, "{diagnostic}"),
                None => writeln!(
                    message,
                    "latch: command {} ({:?}){} succeeded",
                    entry.number,
                    entry.program,
                    entry.place()
                ),
            }
            .expect("writing to a String cannot fail");
            if entry.is_known() {
                continue;
            }
            if let Ok(output) = &entry.outcome
                && entry.append_failure(project, &mut message, output)
            {
                match output::save(project, &output.stdout, &output.stderr) {
                    Ok(path) => {
                        saved_log = true;
                        writeln!(message, "Saved log: {}", path.display())
                    }
                    Err(error) => {
                        writeln!(message, "latch: could not save full output: {error}")
                    }
                }
                .expect("writing to a String cannot fail");
            }
        }
        if saved_log {
            message.push_str("For missing details, pass the log path and a literal query to Latch search_output, or search the file directly.\n");
        }
        message
    }
}

impl Entry {
    fn failed(&self) -> bool {
        self.timed_out.is_some()
            || self
                .outcome
                .as_ref()
                .map_or(true, |output| !output.status.success())
    }

    fn result(&self, project: &Path) -> CheckResult<'_> {
        let verdict = match &self.outcome {
            _ if self.timed_out.is_some() => Verdict::Incomplete,
            Err(_) => Verdict::Incomplete,
            Ok(output) if output.status.code().is_none() => Verdict::Incomplete,
            Ok(output) if output.status.success() => Verdict::Passed,
            Ok(_) if !self.is_known() => Verdict::Failed,
            Ok(_) if self.failures == Failures::NewSinceBaseline => Verdict::InBaseline,
            Ok(_) => Verdict::StillFailing,
        };
        let output = match (&self.shown, &self.outcome) {
            (Some(Shown::New { stdout, stderr, .. }), _) => format!("{stdout}\n{stderr}"),
            (_, Ok(output)) => [&output.stdout, &output.stderr]
                .map(|bytes| String::from_utf8_lossy(bytes))
                .join("\n"),
            (_, Err(error)) => error.to_string(),
        };
        let output = known::without_colors(&output);
        let error = match (&self.timed_out, verdict) {
            (_, Verdict::Passed) => String::new(),
            (Some(limit), _) => format!("timed out after {limit}"),
            _ => first_error(&output, &self.location(project)),
        };
        CheckResult {
            command: &self.command,
            directory: self.directory.as_deref(),
            files: &self.changed_files,
            verdict,
            output,
            error,
        }
    }

    /// The directory the command ran in.
    fn location(&self, project: &Path) -> PathBuf {
        match &self.directory {
            Some(nested) => project.join(nested),
            None => project.to_path_buf(),
        }
    }

    fn is_known(&self) -> bool {
        matches!(self.shown, Some(Shown::NothingNew { .. }))
    }

    /// Appends the part of the output to show and returns whether the full log is needed.
    fn append_failure(&self, project: &Path, message: &mut String, output: &Output) -> bool {
        let new = match &self.shown {
            Some(Shown::New {
                stdout,
                stderr,
                hidden,
            }) if *hidden > 0 => Output {
                status: output.status,
                stdout: stdout.clone().into(),
                stderr: stderr.clone().into(),
            },
            Some(Shown::All(note)) => {
                let omitted = self.append_preview(project, message, output);
                // A baseline belongs to the folder it is saved in.
                if let Some(nested) = &self.directory {
                    message.push_str(&format!("In {}: ", nested.display()));
                }
                message.push_str(note);
                message.push('\n');
                return omitted;
            }
            _ => return self.append_preview(project, message, output),
        };
        self.append_preview(project, message, &new);
        if let Some(Shown::New { hidden, .. }) = &self.shown {
            writeln!(message, "Known lines hidden: {hidden}")
                .expect("writing to a String cannot fail");
        }
        true
    }

    fn append_preview(&self, project: &Path, message: &mut String, output: &Output) -> bool {
        if output.stdout.is_empty() && output.stderr.is_empty() {
            return false;
        }
        let style = match (output.status.success(), self.failure_output) {
            (false, FailureOutput::Rtk) => {
                let filter = self.rtk_filter.as_str();
                match rtk::filter(project, filter, output) {
                    Ok(preview) => {
                        writeln!(message, "RTK ({filter}):\n{preview}")
                            .expect("writing to a String cannot fail");
                        let missing_diagnostic = String::from_utf8_lossy(&output.stderr)
                            .lines()
                            .map(str::trim)
                            .any(|line| looks_like_diagnostic(line) && !preview.contains(line));
                        if missing_diagnostic {
                            append_stream(message, "stderr", &output.stderr, Preview::Compact);
                        }
                    }
                    Err(error) => {
                        writeln!(
                            message,
                            "RTK preview unavailable ({error}); using compact output."
                        )
                        .expect("writing to a String cannot fail");
                        append_stream(message, "stdout", &output.stdout, Preview::Compact);
                        append_stream(message, "stderr", &output.stderr, Preview::Compact);
                    }
                }
                return true;
            }
            (false, FailureOutput::Compact) => Preview::Compact,
            (false, FailureOutput::Tail) => Preview::Tail(self.tail_lines.get()),
            _ => Preview::Excerpt,
        };
        let stdout_omitted = append_stream(message, "stdout", &output.stdout, style);
        let stderr_omitted = append_stream(message, "stderr", &output.stderr, style);
        !output.status.success() && (stdout_omitted || stderr_omitted)
    }

    fn place(&self) -> String {
        self.directory
            .as_ref()
            .map(|directory| format!(" in {}", directory.display()))
            .unwrap_or_default()
    }

    fn diagnostic(&self) -> Option<String> {
        let number = self.number;
        let program = &self.program;
        let place = self.place();
        if let Some(limit) = &self.timed_out {
            return Some(format!(
                "latch: command {number} ({program:?}){place} failed: timed out after {limit}"
            ));
        }
        if let Some(Shown::NothingNew { since, hidden }) = &self.shown {
            return Some(format!(
                "latch: command {number} ({program:?}){place} still fails, with no new failures {since}. Known lines hidden: {hidden}."
            ));
        }
        match &self.outcome {
            Ok(output) if output.status.success() => None,
            Ok(output) => Some(format!(
                "latch: command {number} ({program:?}){place} failed: {}",
                output.status
            )),
            Err(error) => Some(format!(
                "latch: could not run command {number} ({program:?}){place}: {error}"
            )),
        }
    }
}

// Returns whether the preview mode omitted content that needs a retrieval ID.
fn append_stream(message: &mut String, label: &str, bytes: &[u8], style: Preview) -> bool {
    const LIMIT: usize = 2_000;
    if bytes.is_empty() {
        return false;
    }
    match style {
        Preview::Tail(lines) => {
            writeln!(message, "{label}:").expect("writing to a String cannot fail");
            return append_tail(message, bytes, lines);
        }
        Preview::Compact if bytes.len() > PREVIEW_BYTES => {
            writeln!(message, "{label}:").expect("writing to a String cannot fail");
            append_compact(message, &String::from_utf8_lossy(bytes), bytes.len());
            return true;
        }
        _ => {}
    }
    let excerpt = String::from_utf8_lossy(&bytes[..bytes.len().min(LIMIT)]);
    writeln!(message, "{label}:\n{excerpt}").expect("writing to a String cannot fail");
    if bytes.len() > LIMIT {
        message.push_str("[output truncated]\n");
    }
    bytes.len() > LIMIT
}

fn append_tail(message: &mut String, bytes: &[u8], count: usize) -> bool {
    const LINE_BYTES: usize = 240;
    let text = String::from_utf8_lossy(bytes);
    let mut reversed = text.lines().rev();
    let lines: Vec<_> = reversed.by_ref().take(count).collect();
    let mut omitted = reversed.next().is_some() || matches!(text, std::borrow::Cow::Owned(_));
    for line in lines.into_iter().rev() {
        let mut start = line.len().saturating_sub(LINE_BYTES);
        while !line.is_char_boundary(start) {
            start += 1;
        }
        if start > 0 {
            omitted = true;
            message.push('…');
        }
        writeln!(message, "{}", &line[start..]).expect("writing to a String cannot fail");
    }
    omitted
}

fn append_compact(message: &mut String, text: &str, original_bytes: usize) {
    // Walk the captured output once and reserve room for end-of-run summaries.
    let diagnostics = text
        .lines()
        .map(str::trim)
        .filter(|line| looks_like_diagnostic(line));
    let mut selected = Vec::with_capacity(8);
    for line in diagnostics {
        if !selected.contains(&line) {
            selected.push(line);
        }
        if selected.len() == 6 {
            break;
        }
    }

    let end: Vec<_> = text
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(if selected.is_empty() { 8 } else { 2 })
        .collect();
    for line in end.into_iter().rev() {
        if !selected.contains(&line) {
            selected.push(line);
        }
    }
    for line in selected {
        let preview = utf8_prefix(line, 140);
        let suffix = if preview.len() < line.len() {
            "…"
        } else {
            ""
        };
        writeln!(message, "{preview}{suffix}").expect("writing to a String cannot fail");
    }
    writeln!(message, "[output compacted from {original_bytes} bytes]")
        .expect("writing to a String cannot fail");
}

fn looks_like_diagnostic(line: &str) -> bool {
    let prefix = utf8_prefix(line, 240).to_ascii_lowercase();
    prefix.starts_with("fail ")
        || prefix.starts_with("(fail)")
        || prefix.starts_with("<error")
        || prefix.starts_with("fail:")
        || prefix.starts_with("failed ")
        || prefix.starts_with("--- fail:")
        || prefix.starts_with("error")
        || prefix.starts_with("panic")
        || prefix.contains("panicked at ")
        || prefix.contains("... failed")
        || prefix.contains("assertion failed")
        || prefix.contains("error:")
        || prefix.contains(" error ts")
}

/// Picks the line that best says what went wrong and shortens it for a one-line display.
fn first_error(output: &str, directory: &Path) -> String {
    const LIMIT: usize = 200;
    let mentions_failure = |line: &&str| {
        let line = line.to_ascii_lowercase();
        line.contains("error") || line.contains("fail")
    };
    let lines = || {
        // Package managers print the script they run on lines that start with `>` or `$`.
        let mut lines = output.lines().map(str::trim);
        std::iter::from_fn(move || {
            lines.find(|line| !line.is_empty() && !line.starts_with(['>', '$']))
        })
    };
    let line = lines()
        .find(|line| looks_like_diagnostic(line))
        .or_else(|| lines().find(mentions_failure))
        .or_else(|| lines().next())
        .unwrap_or_default();
    let mut line = line.replace(char::is_control, " ");
    let resolved = directory.canonicalize().ok();
    for directory in resolved.as_deref().into_iter().chain([directory]) {
        line = line.replace(&format!("{}/", directory.display()), "");
    }
    utf8_prefix(&line, LIMIT).to_owned()
}

fn utf8_prefix(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Runs entries in order with one report. A `parallel` entry starts its commands together.
/// A launch error counts as a failure, and so does a command left without time because earlier
/// ones used what the hook's commands share. Setting `stop` kills the running commands and
/// starts no more, leaving a partial report.
pub(crate) fn run(
    directory: &Path,
    entries: Vec<HookEntry>,
    reader: Reader,
    stop: &AtomicBool,
) -> Report {
    run_within(directory, entries, reader, Timeout::default(), stop)
}

/// Runs every command to the end and saves its failures as the baseline. Returns each command
/// with the number of lines saved, or `None` when it did not finish.
pub(crate) fn save_baseline(
    directory: &Path,
    entries: Vec<HookEntry>,
) -> io::Result<Vec<(String, Option<String>)>> {
    let stop = AtomicBool::new(false);
    let entries = entries.into_iter().map(|entry| HookEntry {
        on_success: OnSuccess::Output,
        on_failure: OnFailure::Collect,
        ..entry
    });
    // The output must look like a hook's, but slow checks need not share one limit.
    let report = run(directory, entries.collect(), Reader::Tool, &stop);
    let mut results = Vec::new();
    let mut summary = Vec::new();
    for entry in report.entries {
        let lines = match &entry.outcome {
            Ok(output) if entry.timed_out.is_none() && output.status.code().is_some() => {
                let text =
                    [&output.stdout, &output.stderr].map(|bytes| String::from_utf8_lossy(bytes));
                Some(match entry.failed() {
                    true => Lines::of(directory, text.each_ref().map(|text| text.as_ref())),
                    false => Lines::default(),
                })
            }
            _ => None,
        };
        summary.push((entry.command.join(" "), lines.as_ref().map(Lines::summary)));
        results.extend(lines.map(|lines| (entry.command, lines)));
    }
    known::save_baseline(directory, results)?;
    Ok(summary)
}

/// The seconds that the commands of one hook share.
pub(crate) fn hook_limit(entries: &[HookEntry]) -> u64 {
    shared_limit(entries, Timeout::default())
}

fn shared_limit(entries: &[HookEntry], default: Timeout) -> u64 {
    let configured = entries.iter().filter_map(|entry| entry.timeout);
    configured
        .map(Timeout::seconds)
        .fold(default.seconds(), u64::max)
}

/// `run` with an explicit default limit.
fn run_within(
    directory: &Path,
    entries: Vec<HookEntry>,
    reader: Reader,
    default: Timeout,
    stop: &AtomicBool,
) -> Report {
    let limits = Limits {
        default: (reader != Reader::Terminal).then_some(default.seconds()),
        // A longer configured timeout means the harness limit was raised to fit it.
        shared: (reader == Reader::Hook).then(|| shared_limit(&entries, default)),
        started: Instant::now(),
        stop,
    };
    let mut report = Report {
        failed: false,
        command_count: 0,
        elapsed: Duration::ZERO,
        entries: Vec::new(),
        passes: Vec::new(),
    };
    let mut number = 0;
    for entry in entries {
        run_entry(directory, entry, reader, &limits, &mut report, &mut number);
    }
    report.command_count = number;
    report.elapsed = limits.started.elapsed();
    report
}

/// What bounds the commands of one run. The numbers are seconds, and `None` means no limit.
struct Limits<'a> {
    default: Option<u64>,
    shared: Option<u64>,
    started: Instant,
    stop: &'a AtomicBool,
}

impl Limits<'_> {
    /// The time a command may take and how a report describes that limit, or an error when
    /// the commands before it left none.
    fn next(&self, configured: Option<Timeout>) -> io::Result<Option<(Duration, String)>> {
        let own = configured
            .map(Timeout::seconds)
            .or(self.default)
            .map(|seconds| (Duration::from_secs(seconds), format!("{seconds} s")));
        let Some(shared) = self.shared else {
            return Ok(own);
        };
        let left = Duration::from_secs(shared).saturating_sub(self.started.elapsed());
        if left.is_zero() {
            return Err(io::Error::other(format!(
                "earlier commands used the {shared} s that one hook's commands share"
            )));
        }
        Ok(match own {
            // The first command starts microseconds into the shared time, so allow for that.
            Some((limit, text)) if limit <= left + POLL_INTERVAL => Some((limit, text)),
            _ => Some((
                left,
                format!(
                    "{:.0} s, the rest of the {shared} s that one hook's commands share",
                    left.as_secs_f64()
                ),
            )),
        })
    }
}

fn run_entry(
    directory: &Path,
    entry: HookEntry,
    reader: Reader,
    limits: &Limits<'_>,
    report: &mut Report,
    number: &mut usize,
) {
    if limits.stop.load(Ordering::Relaxed) {
        return;
    }
    let first = *number + 1;
    if entry.parallel {
        // Every command has started before one can fail, so `on_failure` has nothing to hold back.
        let results: Vec<_> = std::thread::scope(|scope| {
            let running: Vec<_> = (first..)
                .zip(&entry.commands)
                .map(|(number, command)| {
                    let entry = &entry;
                    scope.spawn(move || {
                        run_command(directory, entry, number, command, reader, limits)
                    })
                })
                .collect();
            running
                .into_iter()
                .map(|command| command.join().expect("running a command does not panic"))
                .collect()
        });
        *number += results.len();
        for result in results {
            report.add(result, entry.on_success);
        }
        return;
    }
    for (index, command) in (first..).zip(&entry.commands) {
        if limits.stop.load(Ordering::Relaxed) {
            break;
        }
        *number = index;
        let result = run_command(directory, &entry, index, command, reader, limits);
        let failed = result.failed();
        report.add(result, entry.on_success);
        if failed && entry.on_failure == OnFailure::Stop {
            break;
        }
    }
}

fn run_command(
    directory: &Path,
    entry: &HookEntry,
    number: usize,
    command: &[String],
    reader: Reader,
    limits: &Limits<'_>,
) -> Entry {
    let (program, arguments) = command
        .split_first()
        .expect("validated commands have an executable");
    // When the changed files are unknown, check everything.
    let whole_directory = [".".to_owned()];
    let files = entry.changed_files.as_deref().unwrap_or(&whole_directory);
    let arguments: Vec<_> = arguments
        .iter()
        .flat_map(|argument| match argument == CHANGED_FILES {
            true => files,
            false => std::slice::from_ref(argument),
        })
        .map(String::as_str)
        .collect();
    let nested = entry
        .directory
        .as_ref()
        .map(|nested| directory.join(nested));
    let directory = nested.as_deref().unwrap_or(directory);
    let started = Instant::now();
    let result = limits.next(entry.timeout).and_then(|limit| {
        let (limit, text) = limit.unzip();
        let (output, timed_out) =
            execute(directory, program, &arguments, limit, reader, limits.stop)?;
        Ok((output, text.filter(|_| timed_out)))
    });
    let (outcome, timed_out) = match result {
        Ok((output, timed_out)) => (Ok(output), timed_out),
        Err(error) => (Err(error), None),
    };
    Entry {
        number,
        program: program.clone(),
        command: command.to_vec(),
        changed_files: match command.iter().any(|argument| argument == CHANGED_FILES) {
            true => entry.changed_files.clone().unwrap_or_default(),
            false => Vec::new(),
        },
        failures: entry.failures,
        shown: None,
        directory: entry.directory.clone(),
        outcome,
        elapsed: started.elapsed(),
        timed_out,
        failure_output: entry.failure_output,
        tail_lines: entry.tail_lines,
        rtk_filter: entry.rtk_filter.clone(),
    }
}

/// Runs one command in its own process group and kills the group at any deadline or on `stop`.
/// Returns the captured output and whether the deadline passed.
fn execute(
    directory: &Path,
    program: &str,
    arguments: &[&str],
    limit: Option<Duration>,
    reader: Reader,
    stop: &AtomicBool,
) -> io::Result<(Output, bool)> {
    // File-backed streams let the deadline loop poll without draining pipes.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    // Bun and other tools print shorter, tagged diagnostics when this is set.
    if reader != Reader::Terminal && std::env::var_os("AGENT").is_none() {
        command.env("AGENT", "1");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
        stop_checks_on_signal();
    }
    // Holding the list across the start means a signal cannot miss a command starting now.
    #[cfg(unix)]
    let mut groups = active_groups();
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let group = rustix::process::Pid::from_child(&child)
        .as_raw_nonzero()
        .get();
    #[cfg(unix)]
    {
        groups.push(group);
        drop(groups);
    }
    let waited = wait_until(&mut child, limit.map(|limit| Instant::now() + limit), stop);
    #[cfg(unix)]
    active_groups().retain(|&active| active != group);
    let (status, timed_out) = waited?;
    let read = |file: &mut std::fs::File| -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let output = Output {
        status,
        stdout: read(&mut stdout)?,
        stderr: read(&mut stderr)?,
    };
    Ok((output, timed_out))
}

fn wait_until(
    child: &mut Child,
    deadline: Option<Instant>,
    stop: &AtomicBool,
) -> io::Result<(ExitStatus, bool)> {
    // Short waits first, so a fast command does not pay a whole poll interval.
    let mut pause = Duration::from_micros(200);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok((status, false)),
            Ok(None) if stop.load(Ordering::Relaxed) => {
                kill(child);
                return Ok((child.wait()?, false));
            }
            Ok(None) if deadline.is_none_or(|deadline| Instant::now() < deadline) => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(POLL_INTERVAL);
            }
            Ok(None) => {
                kill(child);
                return Ok((child.wait()?, true));
            }
            Err(error) => {
                kill(child);
                let _ = child.wait();
                return Err(error);
            }
        }
    }
}

fn kill(child: &mut Child) {
    #[cfg(unix)]
    kill_group(
        rustix::process::Pid::from_child(child)
            .as_raw_nonzero()
            .get(),
    );
    // shortcut: on Windows only the direct child is killed, so grandchildren can outlive the
    // deadline; upgrade to a Job Object if Windows checks are reported to leak processes.
    let _ = child.kill();
}

#[cfg(unix)]
fn kill_group(group: i32) {
    if let Some(group) = rustix::process::Pid::from_raw(group) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
}

/// When a harness stops Latch, stop every running check's group before Latch exits.
#[cfg(unix)]
fn stop_checks_on_signal() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        // Without the handler, the per-command deadline still bounds each check.
        let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP]) else {
            return;
        };
        std::thread::spawn(move || {
            for signal in signals.forever() {
                // Held until exit, so no command starts after this.
                let groups = active_groups();
                groups.iter().copied().for_each(kill_group);
                let _ = signal_hook::low_level::emulate_default_handler(signal);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::config::{HookName, load};

    #[cfg(unix)]
    #[test]
    fn deadline_kills_the_command_group_and_reports_the_timeout() {
        let directory = tempfile::tempdir().unwrap();
        // The shell is the group leader; the background sleep is a grandchild in its group.
        let script = "sleep 30 & echo $! > pid; echo started; wait";
        let started = Instant::now();
        let (output, timed_out) = execute(
            directory.path(),
            "sh",
            &["-c", script],
            Some(Duration::from_secs(1)),
            Reader::Hook,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(timed_out);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(output.stdout, b"started\n");

        let entry = Entry {
            number: 1,
            program: "sh".into(),
            command: Vec::new(),
            changed_files: Vec::new(),
            failures: Failures::All,
            shown: None,
            directory: None,
            outcome: Ok(output),
            elapsed: Duration::ZERO,
            timed_out: Some("1 s".into()),
            failure_output: FailureOutput::default(),
            tail_lines: TailLines::default(),
            rtk_filter: RtkFilter::default(),
        };
        let message = entry.diagnostic().unwrap();
        assert_eq!(
            message,
            "latch: command 1 (\"sh\") failed: timed out after 1 s"
        );

        // An orphaned member is reparented and reaped shortly after the group is killed.
        let pid = std::fs::read_to_string(directory.path().join("pid")).unwrap();
        let alive = || {
            Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive() && Instant::now() < deadline {
            std::thread::sleep(POLL_INTERVAL);
        }
        assert!(!alive(), "grandchild {pid} outlived the deadline");
    }

    #[cfg(unix)]
    #[test]
    fn commands_within_the_deadline_keep_their_status_and_streams() {
        let directory = tempfile::tempdir().unwrap();
        let (output, timed_out) = execute(
            directory.path(),
            "sh",
            &["-c", "echo out; echo err >&2; exit 3"],
            Some(Duration::from_secs(100)),
            Reader::Hook,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(!timed_out);
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
    }

    /// Runs `commands` with a 2 s default and returns the report and whether `ran` was created.
    #[cfg(unix)]
    fn run_limited(settings: &str, commands: &str, reader: Reader) -> (String, bool) {
        let directory = tempfile::tempdir().unwrap();
        let config = format!(r#"{{"defaults":{{{settings}}},"commands":[{commands}]}}"#);
        std::fs::write(directory.path().join("latch.json"), config).unwrap();
        let entries = load(directory.path(), HookName::TurnEnd).unwrap().unwrap();
        let limit = Timeout::try_from(2).unwrap();
        let report = run_within(
            directory.path(),
            entries.into_vec(),
            reader,
            limit,
            &AtomicBool::new(false),
        );
        (
            report.message(directory.path()),
            directory.path().join("ran").exists(),
        )
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_reports_every_result_when_its_commands_use_up_the_shared_time() {
        // Given commands that each finish within the limit but not together
        let commands =
            r#"["sh","-c","echo first; exit 3"],["sleep","1.2"],["sleep","1.2"],["touch","ran"]"#;
        std::thread::scope(|scope| {
            // When a hook runs them, the report keeps every result and names what did not run.
            scope.spawn(|| {
                let (hook, ran) = run_limited("", commands, Reader::Hook);
                assert!(hook.contains("exit status: 3\nstdout:\nfirst"), "{hook}");
                let cut = "command 3 (\"sleep\") failed: timed out after";
                assert!(hook.contains(cut), "{hook}");
                let skipped = "command 4 (\"touch\"): earlier commands used the 2 s";
                assert!(hook.contains(skipped), "{hook}");
                assert!(!ran);
            });
            // A longer configured timeout raises the shared limit. Tool calls do not share one.
            for (settings, reader) in [(r#""timeout":30"#, Reader::Hook), ("", Reader::Tool)] {
                scope.spawn(move || {
                    let (message, ran) = run_limited(settings, commands, reader);
                    assert!(!message.contains("sleep") && ran, "{message}");
                });
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_run_has_no_limit_until_one_is_configured() {
        let slow = r#"["sleep","2.5"]"#;
        std::thread::scope(|scope| {
            for (settings, reader, expected) in [
                ("", Reader::Terminal, ""),
                (r#""timeout":1"#, Reader::Terminal, "after 1 s"),
                ("", Reader::Tool, "after 2 s"),
            ] {
                scope.spawn(move || {
                    let (message, _) = run_limited(settings, slow, reader);
                    assert!(message.contains(expected), "{message}");
                    assert_eq!(message.is_empty(), expected.is_empty(), "{message}");
                });
            }
        });
    }

    #[test]
    fn tail_preserves_blank_lines_and_shortens_long_unicode_lines_from_the_left() {
        let raw = format!("first\n\n{} suffix", "火".repeat(200));
        let mut preview = String::new();
        assert!(append_tail(&mut preview, raw.as_bytes(), 2));
        assert!(preview.starts_with("\n…火"));
        assert!(preview.ends_with(" suffix\n"));
        assert_eq!(preview.lines().count(), 2);
        assert!(!preview.contains("first"));
        preview.clear();
        assert!(!append_tail(&mut preview, b"short\n", 2));
        assert_eq!(preview, "short\n");
    }

    #[test]
    fn compact_output_deduplicates_diagnostics_and_bounds_long_unicode_lines() {
        let source = format!(
            "{}{}\nfinal line",
            "error: duplicate\n".repeat(100),
            "火".repeat(200)
        );
        let mut message = String::new();
        append_stream(&mut message, "stderr", source.as_bytes(), Preview::Compact);
        assert_eq!(message.matches("error: duplicate").count(), 1);
        assert!(message.contains("火…\nfinal line"));
        assert!(message.len() < 1_200);
    }

    #[test]
    fn compact_output_falls_back_to_the_tail_for_unknown_formats() {
        let source = format!(
            "starting...\n{}step 42: could not bind port\n",
            "working\n".repeat(500)
        );
        let mut message = String::new();
        append_stream(&mut message, "stdout", source.as_bytes(), Preview::Compact);
        assert!(message.contains("step 42: could not bind port"));
        assert!(!message.contains("starting..."));
        assert!(message.contains("[output compacted from"));
    }
}
