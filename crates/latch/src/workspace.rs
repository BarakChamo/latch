//! Compares Git-visible worktree contents against a fixed commit across a turn.

use crate::config;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Files this size or larger are compared by metadata, because hashing them slows every hook.
const LARGE_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Baseline {
    root: PathBuf,
    commit: String,
    files: Snapshot,
}

impl Baseline {
    /// Records the worktree, its reference commit, and the current content fingerprint.
    pub(crate) fn capture(directory: &Path) -> io::Result<Self> {
        // One Git process answers both questions. It fails when there is no commit yet.
        let output = git(
            directory,
            &["rev-parse", "--show-toplevel", "HEAD^{commit}"],
        )?;
        let output = without_newline(&output);
        // The commit is the last line. The root path before it may hold any other bytes.
        let split = output
            .iter()
            .rposition(|&byte| byte == b'\n')
            .ok_or_else(|| io::Error::other("unexpected Git worktree description"))?;
        let root = PathBuf::from(path_bytes(&output[..split])?);
        let commit = std::str::from_utf8(&output[split + 1..])
            .map_err(io::Error::other)?
            .to_owned();
        let files = snapshot(&root, &commit, None)?;
        Ok(Self {
            root,
            commit,
            files,
        })
    }

    /// The Git worktree root that changed paths are relative to.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// What a config file defined when the baseline was captured, as in `config::definition`.
    /// `path` is relative to the worktree root. `None` also covers a file Git cannot show.
    pub(crate) fn definition(&self, path: &Path) -> Option<String> {
        if let Some(entry) = self.files.get(path.as_os_str().as_encoded_bytes()) {
            return entry.definition.clone();
        }
        // A path outside the snapshot still matched the commit.
        let object = format!("{}:{}", self.commit, path.to_str()?);
        let contents = git(&self.root, &["cat-file", "blob", &object]).ok()?;
        config::definition(path, Some(&contents))
    }

    /// Lists paths whose fingerprints differ from the original snapshot, with a baseline of
    /// the contents they were compared against. Errors mean unknown.
    pub(crate) fn compare(&self, directory: &Path) -> io::Result<(Vec<PathBuf>, Self)> {
        // The worktree check runs beside the snapshot, since each waits on its own Git process.
        let (root, current) = std::thread::scope(|scope| {
            let root = scope.spawn(|| worktree(directory));
            let current = snapshot(&self.root, &self.commit, Some(&self.files));
            (
                root.join().expect("worktree lookup does not panic"),
                current,
            )
        });
        if root? != self.root {
            return Err(io::Error::other(
                "worktree changed during baseline comparison",
            ));
        }
        let current = current?;
        let mut changed = Vec::new();
        for entry in &current.0 {
            if self.files.get(&entry.path).map(|old| old.hash) != Some(entry.hash) {
                changed.push(PathBuf::from(path_bytes(&entry.path)?));
            }
        }
        for entry in &self.files.0 {
            if current.get(&entry.path).is_none() {
                changed.push(PathBuf::from(path_bytes(&entry.path)?));
            }
        }
        let latest = Self {
            root: self.root.clone(),
            commit: self.commit.clone(),
            files: current,
        };
        Ok((changed, latest))
    }
}

/// Entries sorted by path bytes.
#[derive(Clone, Deserialize, Serialize)]
#[serde(transparent)]
struct Snapshot(Vec<Entry>);

#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    #[serde(with = "path_text")]
    path: Vec<u8>,
    #[serde(with = "hex_hash")]
    hash: [u8; 32],
    /// Present only for regular files whose metadata can vouch for `hash` later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stat: Option<Stat>,
    /// What a config file defined, kept because Git has no copy of an uncommitted version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    definition: Option<String>,
}

/// Size, modification time in nanoseconds, and mode of a regular file.
#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
struct Stat(u64, u64, u32);

impl Snapshot {
    fn get(&self, path: &[u8]) -> Option<&Entry> {
        let index = self
            .0
            .binary_search_by(|entry| entry.path.as_slice().cmp(path))
            .ok()?;
        Some(&self.0[index])
    }
}

/// Writes UTF-8 paths as JSON strings and other byte paths as number arrays.
mod path_text {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        match std::str::from_utf8(bytes) {
            Ok(text) => serializer.serialize_str(text),
            Err(_) => serializer.collect_seq(bytes),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Text(String),
            Bytes(Vec<u8>),
        }
        Ok(match Repr::deserialize(deserializer)? {
            Repr::Text(text) => text.into_bytes(),
            Repr::Bytes(bytes) => bytes,
        })
    }
}

/// Writes a SHA-256 digest as 64 lowercase hex digits.
mod hex_hash {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};
    use std::fmt::Write;

    pub(super) fn serialize<S: Serializer>(
        hash: &[u8; 32],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(64);
        for byte in hash {
            let _ = write!(text, "{byte:02x}");
        }
        serializer.serialize_str(&text)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(deserializer)?;
        let mut hash = [0; 32];
        if text.len() != 64 || !text.is_ascii() {
            return Err(D::Error::custom("expected 64 hex digits"));
        }
        for (byte, pair) in hash.iter_mut().zip(text.as_bytes().chunks(2)) {
            let pair = std::str::from_utf8(pair).map_err(D::Error::custom)?;
            *byte = u8::from_str_radix(pair, 16).map_err(D::Error::custom)?;
        }
        Ok(hash)
    }
}

fn git(directory: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut command = Command::new("git");
    let incomplete_config = env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|count| count.parse::<usize>().ok())
        .is_some_and(|count| {
            (0..count).any(|index| {
                env::var_os(format!("GIT_CONFIG_KEY_{index}")).is_none()
                    || env::var_os(format!("GIT_CONFIG_VALUE_{index}")).is_none()
            })
        });
    if incomplete_config {
        // Antigravity IDE can forward the count and names while removing the values.
        // Git rejects the entire override in that case, including for read-only queries.
        command.env_remove("GIT_CONFIG_COUNT");
    }
    let output = command
        .current_dir(directory)
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

/// Resolves the Git worktree that contains the given directory.
pub(crate) fn worktree(directory: &Path) -> io::Result<PathBuf> {
    let output = git(directory, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(path_bytes(without_newline(&output))?))
}

fn without_newline(bytes: &[u8]) -> &[u8] {
    bytes.strip_suffix(b"\n").unwrap_or(bytes)
}

#[cfg(unix)]
fn path_bytes(bytes: &[u8]) -> io::Result<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn path_bytes(bytes: &[u8]) -> io::Result<OsString> {
    Ok(OsString::from(
        std::str::from_utf8(bytes).map_err(io::Error::other)?,
    ))
}

/// Fingerprints every path that differs from `commit`, and those whose edits Git may not
/// report. A `previous` entry's hash is reused
/// when the file's size, modification time, and mode still match its recorded stat.
fn snapshot(root: &Path, commit: &str, previous: Option<&Snapshot>) -> io::Result<Snapshot> {
    let started = SystemTime::now();
    // The two listings are independent, so their Git processes run at the same time.
    let (tracked, listing) = std::thread::scope(|scope| {
        let tracked = scope.spawn(|| {
            git(
                root,
                &[
                    "diff",
                    "--name-only",
                    "-z",
                    "--no-relative",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--ignore-submodules=none",
                    commit,
                    "--",
                ],
            )
        });
        let listing = git(
            root,
            &[
                "ls-files",
                "-v",
                "--cached",
                "--others",
                "--exclude-standard",
                "-z",
            ],
        );
        (tracked.join().expect("Git diff does not panic"), listing)
    });
    let (tracked, listing) = (tracked?, listing?);
    // Paths that Git's comparison with the commit leaves out.
    let mut unreported = Vec::new();
    for entry in listing
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        match entry {
            [b'?', b' ', path @ ..] => {
                // Without --directory, Git emits embedded checkouts as opaque directory
                // entries. Their contents belong to a different worktree.
                if !path.ends_with(b"/") {
                    unreported.push(path);
                }
            }
            // Git can omit edits to paths flagged assume-unchanged or skip-worktree. A sparse
            // checkout flags every path it leaves out, so those are normally absent.
            [b'S' | b's', b' ', path @ ..] => {
                if fs::symlink_metadata(root.join(path_bytes(path)?)).is_ok() {
                    unreported.push(path);
                }
            }
            [tag, b' ', path @ ..] if tag.is_ascii_lowercase() => unreported.push(path),
            [_, b' ', ..] => {}
            _ => return Err(io::Error::other("unexpected Git index listing")),
        }
    }
    let paths: BTreeSet<_> = tracked
        .split(|&byte| byte == 0)
        .chain(unreported)
        .filter(|path| !path.is_empty())
        .collect();

    let mut files = Vec::with_capacity(paths.len());
    for name in paths {
        let relative = PathBuf::from(path_bytes(name)?);
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(io::Error::other("Git returned a non-relative path"));
        }
        let previous = previous.and_then(|snapshot| snapshot.get(name));
        let (hash, stat) = file_fingerprint(root, &relative, previous, started)?;
        let definition = config::defines_commands(&relative)
            .then(|| fs::read(root.join(&relative)).ok())
            .flatten()
            .and_then(|contents| config::definition(&relative, Some(&contents)));
        files.push(Entry {
            path: name.to_vec(),
            hash,
            stat,
            definition,
        });
    }
    Ok(Snapshot(files))
}

fn file_fingerprint(
    root: &Path,
    relative: &Path,
    previous: Option<&Entry>,
    started: SystemTime,
) -> io::Result<([u8; 32], Option<Stat>)> {
    let mut digest = Sha256::new();
    let mut stat = None;
    // A tracked directory may have been replaced by a symlink or a regular file.
    // Inspect parents from the root so hashing never walks through that replacement.
    let mut path = root.to_path_buf();
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Sha256::digest(b"missing").into(), None));
            }
            Err(error) => return Err(error),
        };
        if parts.peek().is_some() {
            if !metadata.is_dir() {
                return Ok((Sha256::digest(b"missing").into(), None));
            }
        } else if metadata.is_symlink() {
            digest.update(b"symlink");
            digest.update(fs::read_link(&path)?.as_os_str().as_encoded_bytes());
        } else if metadata.is_file() {
            stat = file_stat(&metadata, started);
            if let Some(entry) = previous.filter(|entry| stat.is_some() && entry.stat == stat) {
                return Ok((entry.hash, stat));
            }
            digest.update(b"file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                digest.update([u8::from(metadata.permissions().mode() & 0o100 != 0)]);
            }
            if metadata.len() >= LARGE_FILE_BYTES
                && let Some(modified) = modified_nanos(&metadata)
            {
                digest.update(metadata.len().to_le_bytes());
                digest.update(modified.to_le_bytes());
                return Ok((digest.finalize().into(), None));
            }
            io::copy(&mut File::open(&path)?, &mut digest)?;
        } else if metadata.is_dir() {
            digest.update(b"directory");
            // Git reports a dirty submodule as its gitlink directory. Its own worktree
            // owns the contents, so fingerprint its checked-out commit and its changes.
            if worktree(&path)? == path {
                let head = git(&path, &["rev-parse", "--verify", "HEAD^{commit}"])?;
                let head = std::str::from_utf8(without_newline(&head)).map_err(io::Error::other)?;
                digest.update(head);
                for entry in snapshot(&path, head, None)?.0 {
                    digest.update(&entry.path);
                    digest.update([0]);
                    digest.update(entry.hash);
                }
            }
        } else {
            return Err(io::Error::other("unsupported Git path type"));
        }
    }
    Ok((digest.finalize().into(), stat))
}

/// Returns metadata that can vouch for a file's hash, or `None` when it was modified too
/// recently: an edit in the same timestamp tick would keep its size and mtime.
fn file_stat(metadata: &Metadata, started: SystemTime) -> Option<Stat> {
    const COARSEST_TICK: Duration = Duration::from_secs(2);
    let modified = metadata.modified().ok()?;
    if modified.checked_add(COARSEST_TICK)? > started {
        return None;
    }
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&metadata.permissions());
    #[cfg(not(unix))]
    let mode = u32::from(metadata.permissions().readonly());
    Some(Stat(metadata.len(), modified_nanos(metadata)?, mode))
}

fn modified_nanos(metadata: &Metadata) -> Option<u64> {
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(modified.as_nanos()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(directory: &Path, args: &[&str]) {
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

    fn repository(directory: &Path) {
        fs::create_dir_all(directory).expect("create repository");
        run_git(directory, &["init", "-q"]);
        fs::write(directory.join("tracked"), "committed").expect("write tracked file");
        run_git(directory, &["add", "."]);
        run_git(directory, &["commit", "-qm", "initial"]);
    }

    fn set_modified(path: &Path, time: SystemTime) {
        File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(time))
            .expect("set modification time");
    }

    #[test]
    fn baseline_compares_a_dirty_submodule_by_its_contents() {
        // Given a repository whose submodule has an uncommitted edit
        let temp = tempfile::tempdir().expect("create temp directory");
        let source = temp.path().join("source");
        let root = temp.path().join("root");
        repository(&source);
        repository(&root);
        let source = source.to_str().expect("UTF-8 temp path");
        run_git(&root, &["submodule", "add", "-q", source, "sub"]);
        run_git(&root, &["commit", "-qm", "add submodule"]);
        fs::write(root.join("sub/tracked"), "dirty").expect("dirty submodule");

        // When nothing changes during the turn
        let baseline = Baseline::capture(&root).expect("capture with dirty submodule");

        // Then the comparison is known and empty
        assert_eq!(
            baseline.compare(&root).expect("compare").0,
            Vec::<PathBuf>::new()
        );

        // When a file inside the submodule changes again
        fs::write(root.join("sub/tracked"), "dirtier").expect("edit submodule");

        // Then the submodule path is reported
        assert_eq!(
            baseline.compare(&root).expect("compare").0,
            vec![PathBuf::from("sub")]
        );
    }

    #[test]
    fn baseline_reuses_hashes_of_files_whose_metadata_is_unchanged() {
        // Given an untracked file last modified well before the baseline
        let temp = tempfile::tempdir().expect("create temp directory");
        let root = temp.path();
        repository(root);
        let file = root.join("large");
        let old = SystemTime::now() - Duration::from_secs(60);
        fs::write(&file, "aaaa").expect("write untracked file");
        set_modified(&file, old);
        let baseline = Baseline::capture(root).expect("capture");

        // When its bytes change but its size and mtime are restored
        fs::write(&file, "bbbb").expect("rewrite file");
        set_modified(&file, old);

        // Then the recorded hash is trusted without reading the file
        assert_eq!(
            baseline.compare(root).expect("compare").0,
            Vec::<PathBuf>::new()
        );

        // When the mtime differs as well
        set_modified(&file, old + Duration::from_secs(1));

        // Then the file is rehashed and reported
        assert_eq!(
            baseline.compare(root).expect("compare").0,
            vec![PathBuf::from("large")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn baseline_compares_a_large_file_without_reading_it() {
        use std::os::unix::fs::PermissionsExt;
        // Given a large untracked file that would fail to open
        let temp = tempfile::tempdir().expect("create temp directory");
        let root = temp.path();
        repository(root);
        let file = root.join("large");
        let large = File::create(&file).expect("create file");
        large.set_len(LARGE_FILE_BYTES).expect("size file");
        large
            .set_permissions(fs::Permissions::from_mode(0o000))
            .expect("make unreadable");

        // When nothing changes, then the comparison is known and empty
        let baseline = Baseline::capture(root).expect("capture without reading");
        assert_eq!(
            baseline.compare(root).expect("compare").0,
            Vec::<PathBuf>::new()
        );

        // When it is written again at the same size, then it is reported
        large
            .set_modified(SystemTime::now() + Duration::from_secs(1))
            .expect("set modification time");
        assert_eq!(
            baseline.compare(root).expect("compare").0,
            vec![PathBuf::from("large")]
        );
    }

    #[test]
    fn baseline_json_writes_hex_hashes_and_text_paths() {
        // Given a snapshot with a UTF-8 path and a non-UTF-8 path
        let snapshot = Snapshot(vec![
            Entry {
                path: b"src/main.rs".to_vec(),
                hash: [0xab; 32],
                stat: Some(Stat(4, 5, 6)),
                definition: None,
            },
            Entry {
                path: vec![b'a', 0xff],
                hash: [1; 32],
                stat: None,
                definition: None,
            },
        ]);

        // When it round-trips through JSON
        let json = serde_json::to_string(&snapshot).expect("serialize");
        let parsed: Snapshot = serde_json::from_str(&json).expect("deserialize");

        // Then hashes are hex, readable paths are strings, and other paths survive as bytes
        assert!(json.contains(&format!(
            r#""path":"src/main.rs","hash":"{}""#,
            "ab".repeat(32)
        )));
        assert!(json.contains(r#""path":[97,255]"#));
        assert_eq!(parsed.0[1].path, vec![b'a', 0xff]);
        assert_eq!(parsed.0[0].hash, [0xab; 32]);
        assert!(parsed.0[0].stat == Some(Stat(4, 5, 6)));
        assert!(serde_json::from_str::<Snapshot>(r#"[{"path":"a","hash":"zz"}]"#).is_err());
    }
}
