//! Tells new check failures from ones that were already there, for the opt-in `failures` setting.
//!
//! This keeps the results of earlier runs. `lines` compares their output.

mod lines;

pub(crate) use lines::{Lines, Shown, without_colors};

use crate::{config::Failures, output, status::replace_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use std::{fs, io};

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
    /// Reads the turn from `record`, the session's file that every prompt rewrites. A harness
    /// that sent no prompt gets one turn for the session, which repeats failures but hides none.
    pub(crate) fn from_record(record: &Path) -> Self {
        let written = fs::metadata(record).and_then(|metadata| metadata.modified());
        let turn = written
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        Self {
            path: record.with_extension("failures"),
            turn: turn.unwrap_or_default().as_nanos().to_string(),
        }
    }
}

/// A failing or passing result of one check.
pub(crate) struct Checked<'a> {
    /// Where the command ran.
    pub(crate) directory: &'a Path,
    pub(crate) command: &'a [String],
    /// The files that stood in for `{changed_files}`. Each keeps its own results, because a
    /// result says nothing about other files.
    pub(crate) files: &'a [String],
    pub(crate) failed: bool,
    pub(crate) streams: [&'a str; 2],
}

/// Records a result and selects what is new in it.
pub(crate) fn compare(checked: &Checked, mode: Failures, session: &Session) -> io::Result<Shown> {
    let Checked {
        directory, command, ..
    } = *checked;
    let store = store(directory)?;
    let now = match checked.failed {
        true => Lines::of(directory, checked.streams),
        false => Lines::default(),
    };
    let check = key(directory, command);
    let mut keys = vec![check.clone()];
    if !checked.files.is_empty() {
        keys = checked
            .files
            .iter()
            .map(|file| hash(&format!("{check}\0{file}")))
            .collect();
    }
    let mut earlier = None;
    for key in keys {
        // One file for each key, so that hooks running at once do not undo each other.
        let last = store.join("last").join(&key).with_extension("json");
        let started = session.path.join(&key).with_extension("json");
        let previous: Option<Lines> = read(&last);
        let known: Option<Before> = read(&started);
        // Without an earlier result, this one becomes the starting point after it is reported.
        let start = || previous.as_ref().unwrap_or(&now).clone();
        let has_start = known.is_some() || previous.is_some();
        let mut before = known.unwrap_or_else(|| Before {
            turn: session.turn.clone(),
            turn_start: start(),
            session_start: start(),
        });
        if before.turn != session.turn {
            before.turn.clone_from(&session.turn);
            before.turn_start = start();
        }
        replace_file(&last, &now)?;
        replace_file(&started, &before)?;
        let found = match mode {
            Failures::All | Failures::NewSinceBaseline => None,
            Failures::NewInRun => previous,
            Failures::NewInTurn => has_start.then_some(before.turn_start),
            Failures::NewInSession => has_start.then_some(before.session_start),
        };
        earlier = merged(earlier, found);
    }
    let baseline = read::<Results>(&store.join("baseline.json"))
        .and_then(|mut results| results.remove(&check));
    let since = match mode {
        Failures::All => "",
        Failures::NewInRun => "since the last run",
        Failures::NewInTurn => "since this turn began",
        Failures::NewInSession => "since this session began",
        Failures::NewSinceBaseline => "since the saved baseline",
    };
    Ok(match merged(earlier, baseline) {
        Some(known) => known.select(directory, checked.streams, since),
        None if mode == Failures::NewSinceBaseline => Shown::All(
            "No baseline is saved, so every failure is shown. To save one, run: latch baseline",
        ),
        None => Shown::All("First result for this check. Later reports show only new failures."),
    })
}

/// The lines known from either result.
fn merged(one: Option<Lines>, other: Option<Lines>) -> Option<Lines> {
    let Some(mut one) = one else { return other };
    for (line, count) in other.unwrap_or_default().0 {
        let known = one.0.entry(line).or_default();
        *known = count.max(*known);
    }
    Some(one)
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

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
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
