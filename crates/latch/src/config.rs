//! Resolves project defaults and hook overrides before commands can run.

use crate::discovery::{self, DiscoveryError};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
};

pub(crate) const CONFIG_FILENAME: &str = "latch.json";
/// The argument that stands for the changed files a hook object matched.
pub(crate) const CHANGED_FILES: &str = "{changed_files}";
/// Keeps an expanded command under the 32 KiB that Windows allows.
const CHANGED_FILES_BYTES: usize = 24 * 1024;

/// Gives a staged replacement the target's permissions, or 0644 for a new Unix file,
/// because temporary files start owner-only.
pub(crate) fn match_target_mode(staged: &fs::File, target: &Path) -> io::Result<()> {
    match fs::metadata(target) {
        Ok(metadata) => staged.set_permissions(metadata.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                staged.set_permissions(fs::Permissions::from_mode(0o644))
            }
            #[cfg(not(unix))]
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(rename = "$schema")]
    _schema: Option<String>,
    commands: Option<Commands>,
    hooks: Option<Hooks>,
    #[serde(default)]
    turn_end_feedback: TurnEndFeedback,
    #[serde(default)]
    agent_hint: bool,
    nested: Option<Vec<String>>,
    #[serde(default)]
    defaults: Settings,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "a command string or an array of argument arrays"
)]
enum Commands {
    Multiple(Vec<Vec<String>>),
    Text(String),
}

impl Default for Commands {
    fn default() -> Self {
        Self::Multiple(Vec::new())
    }
}

impl Commands {
    fn resolve(self, name: HookName) -> Result<Vec<Vec<String>>, ConfigError> {
        let commands = match self {
            Self::Multiple(commands) => commands,
            Self::Text(text) => {
                if text.contains('\0') {
                    return Err(ConfigError::InvalidCommand(name, 1));
                }
                vec![shlex::split(&text).ok_or(ConfigError::InvalidCommandQuoting(name))?]
            }
        };
        validate_commands(name, &commands)?;
        Ok(commands)
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnEndFeedback {
    #[default]
    Report,
    ContinueOnce,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hooks {
    turn_end: Option<HookEntries<EntryConfig>>,
    after_edit: Option<HookEntries<EntryConfig>>,
}

pub(crate) enum HookEntries<T> {
    Single(T),
    Multiple(Vec<T>),
}

impl HookEntries<HookEntry> {
    pub(crate) fn needs_comparison(&self) -> bool {
        let entries = match self {
            Self::Single(entry) => std::slice::from_ref(entry),
            Self::Multiple(entries) => entries.as_slice(),
        };
        entries.iter().any(HookEntry::needs_comparison)
    }

    pub(crate) fn into_vec(self) -> Vec<HookEntry> {
        match self {
            Self::Single(entry) => vec![entry],
            Self::Multiple(entries) => entries,
        }
    }
}

impl<'de> Deserialize<'de> for HookEntries<EntryConfig> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntriesVisitor;

        impl<'de> Visitor<'de> for EntriesVisitor {
            type Value = HookEntries<EntryConfig>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a hook object or an array of hook objects")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                EntryObject.visit_map(map).map(HookEntries::Single)
            }

            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = seq.next_element_seed(EntryObject)? {
                    entries.push(entry);
                }
                Ok(HookEntries::Multiple(entries))
            }
        }

        deserializer.deserialize_any(EntriesVisitor)
    }
}

// Serde can also deserialize a struct from a positional sequence. Hook entries require objects.
struct EntryObject;

impl<'de> DeserializeSeed<'de> for EntryObject {
    type Value = EntryConfig;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<EntryConfig, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for EntryObject {
    type Value = EntryConfig;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a hook object")
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
        EntryConfig::deserialize(MapAccessDeserializer::new(map))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HookName {
    TurnEnd,
    AfterEdit,
}

impl HookName {
    pub(crate) fn parse(name: &std::ffi::OsStr) -> Option<Self> {
        match name.to_str()? {
            "turn_end" => Some(Self::TurnEnd),
            "after_edit" => Some(Self::AfterEdit),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::TurnEnd => "turn_end",
            Self::AfterEdit => "after_edit",
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryConfig {
    commands: Commands,
    paths: Option<Vec<String>>,
    extensions: Option<Vec<String>>,
    when: Option<When>,
    on_success: Option<OnSuccess>,
    on_failure: Option<OnFailure>,
    failure_output: Option<FailureOutput>,
    tail_lines: Option<TailLines>,
    rtk_filter: Option<RtkFilter>,
    timeout: Option<Timeout>,
    parallel: Option<bool>,
    failures: Option<Failures>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    when: Option<When>,
    on_success: Option<OnSuccess>,
    on_failure: Option<OnFailure>,
    failure_output: Option<FailureOutput>,
    tail_lines: Option<TailLines>,
    rtk_filter: Option<RtkFilter>,
    timeout: Option<Timeout>,
    parallel: Option<bool>,
    failures: Option<Failures>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum When {
    WorkspaceChanged,
    Always,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OnSuccess {
    #[default]
    Silent,
    Output,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OnFailure {
    #[default]
    Collect,
    Stop,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FailureOutput {
    Excerpt,
    #[default]
    Compact,
    Tail,
    Rtk,
}

/// Which failures an automatic report shows, compared with an earlier result.
#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failures {
    #[default]
    All,
    NewInRun,
    NewInTurn,
    NewInSession,
    NewSinceBaseline,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub(crate) struct RtkFilter(String);

impl Default for RtkFilter {
    fn default() -> Self {
        Self("log".into())
    }
}

impl TryFrom<String> for RtkFilter {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !value.is_empty()
            && value.len() <= 64
            && value.as_bytes()[0].is_ascii_alphanumeric()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            Ok(Self(value))
        } else {
            Err("rtk_filter must be a filter name such as vitest or cargo-test")
        }
    }
}

impl RtkFilter {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(try_from = "usize")]
pub(crate) struct TailLines(usize);

impl Default for TailLines {
    fn default() -> Self {
        Self(20)
    }
}

impl TryFrom<usize> for TailLines {
    type Error = &'static str;

    fn try_from(value: usize) -> Result<Self, Self::Error> {
        if (1..=100).contains(&value) {
            Ok(Self(value))
        } else {
            Err("tail_lines must be between 1 and 100")
        }
    }
}

impl TailLines {
    pub(crate) fn get(self) -> usize {
        self.0
    }
}

/// Seconds one command may run. The default stays under the 120-second harness hook timeouts,
/// so the commands of one hook also share it.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(try_from = "u64")]
pub(crate) struct Timeout(u64);

impl Default for Timeout {
    fn default() -> Self {
        Self(100)
    }
}

impl TryFrom<u64> for Timeout {
    type Error = &'static str;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        if (1..=86_400).contains(&value) {
            Ok(Self(value))
        } else {
            Err("timeout must be between 1 and 86400 seconds")
        }
    }
}

impl Timeout {
    pub(crate) fn seconds(self) -> u64 {
        self.0
    }
}

pub(crate) struct HookEntry {
    pub(crate) when: When,
    pub(crate) on_success: OnSuccess,
    pub(crate) on_failure: OnFailure,
    pub(crate) failure_output: FailureOutput,
    pub(crate) tail_lines: TailLines,
    pub(crate) rtk_filter: RtkFilter,
    /// `None` leaves the limit to whoever runs the command.
    pub(crate) timeout: Option<Timeout>,
    /// Whether the commands start together instead of in order.
    pub(crate) parallel: bool,
    pub(crate) filters: PathFilters,
    pub(crate) commands: Vec<Vec<String>>,
    /// Which failures an automatic report shows.
    pub(crate) failures: Failures,
    /// What `CHANGED_FILES` stands for, or `None` when the changes are unknown.
    pub(crate) changed_files: Option<Vec<String>>,
    /// The nested config directory, relative to the project root, that the commands run in.
    pub(crate) directory: Option<PathBuf>,
}

impl HookEntry {
    pub(crate) fn needs_comparison(&self) -> bool {
        self.when == When::WorkspaceChanged
            || self.filters.is_set()
            || self
                .commands
                .iter()
                .flatten()
                .any(|argument| argument == CHANGED_FILES)
    }

    /// Sets what `CHANGED_FILES` stands for: the matching files that still exist, relative to
    /// `base`, the directory the commands run in. `changed` is relative to `root`. A command
    /// left without files is dropped, and `None` means that left none.
    ///
    /// A list that is too long or not Unicode stays unknown, which runs the whole directory.
    pub(crate) fn with_changed_files(
        mut self,
        root: &Path,
        base: &Path,
        changed: &[PathBuf],
    ) -> Option<Self> {
        let uses_files =
            |command: &Vec<String>| command.iter().any(|argument| argument == CHANGED_FILES);
        if !self.commands.iter().any(uses_files) {
            return Some(self);
        }
        let files: Option<Vec<String>> = changed
            .iter()
            .filter(|path| self.filters.matches(path))
            .map(|path| root.join(path))
            .filter(|path| path.is_file())
            .filter_map(|path| path.strip_prefix(base).map(Path::to_path_buf).ok())
            .map(|path| {
                let path = path.to_str()?;
                // A leading dash would be read as an option.
                Some(match path.starts_with('-') {
                    true => format!("./{path}"),
                    false => path.to_owned(),
                })
            })
            .collect();
        let Some(files) = files else {
            return Some(self);
        };
        if files.is_empty() {
            self.commands.retain(|command| !uses_files(command));
        } else if files.iter().map(|file| file.len() + 1).sum::<usize>() <= CHANGED_FILES_BYTES {
            self.changed_files = Some(files);
        }
        (!self.commands.is_empty()).then_some(self)
    }
}

pub(crate) struct PathFilters {
    pub(crate) paths: Option<Vec<String>>,
    pub(crate) extensions: Option<Vec<String>>,
    globs: Option<GlobSet>,
}

impl PathFilters {
    fn is_set(&self) -> bool {
        self.paths.is_some() || self.extensions.is_some()
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        self.globs.as_ref().is_none_or(|globs| globs.is_match(path))
            && self.extensions.as_ref().is_none_or(|extensions| {
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        extensions
                            .iter()
                            .any(|allowed| allowed.eq_ignore_ascii_case(extension))
                    })
            })
    }
}

#[derive(Debug)]
pub(crate) enum ConfigError {
    Read(io::Error),
    Parse(serde_json::Error),
    Discovery(DiscoveryError),
    ConflictingLists,
    InvalidCommand(HookName, usize),
    InvalidCommandQuoting(HookName),
    InvalidChangedFiles(HookName, usize),
    EmptyFilter(HookName, &'static str),
    InvalidPath(HookName, String),
    CompilePaths(HookName, globset::Error),
    InvalidExtension(HookName, String),
    InvalidNested(PatternError),
    Nested(PathBuf, Box<ConfigError>),
}

/// Why a list of directory or path patterns was rejected.
#[derive(Debug)]
pub(crate) enum PatternError {
    Empty,
    Invalid(String),
    Compile(globset::Error),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "could not read latch.json: {error}"),
            Self::Parse(error) => write!(formatter, "could not parse latch.json: {error}"),
            Self::Discovery(error) => error.fmt(formatter),
            Self::ConflictingLists => {
                write!(formatter, "latch.json must choose either commands or hooks")
            }
            Self::EmptyFilter(name, field) => write!(
                formatter,
                "hooks.{}.{field} must contain at least one value",
                name.name()
            ),
            Self::InvalidPath(name, path) => write!(
                formatter,
                "hooks.{}.paths contains an invalid worktree-relative pattern: {path:?}",
                name.name()
            ),
            Self::CompilePaths(name, error) => {
                write!(formatter, "invalid hooks.{}.paths: {error}", name.name())
            }
            Self::InvalidExtension(name, extension) => write!(
                formatter,
                "invalid extension {extension:?} in hooks.{}.extensions",
                name.name()
            ),
            Self::InvalidNested(PatternError::Empty) => {
                write!(formatter, "nested must contain at least one value")
            }
            Self::InvalidNested(PatternError::Invalid(path)) => write!(
                formatter,
                "nested contains an invalid project-relative pattern: {path:?}"
            ),
            Self::InvalidNested(PatternError::Compile(error)) => {
                write!(formatter, "invalid nested: {error}")
            }
            Self::Nested(directory, error) => write!(formatter, "{}: {error}", directory.display()),
            Self::InvalidCommand(name, number) => write!(
                formatter,
                "command {number} for {} in latch.json needs a nonempty executable and arguments without NUL bytes",
                name.name()
            ),
            Self::InvalidChangedFiles(name, number) => write!(
                formatter,
                "command {number} for {} in latch.json must use {CHANGED_FILES} as a whole argument after the executable",
                name.name()
            ),
            Self::InvalidCommandQuoting(name) => write!(
                formatter,
                "command 1 for {} in latch.json has an unterminated quote or escape",
                name.name()
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Resolves the selected hook by appending native scripts to validated explicit entries.
pub(crate) fn load(
    directory: &Path,
    selected: HookName,
) -> Result<Option<HookEntries<HookEntry>>, ConfigError> {
    load_with_source(directory, selected).map(|loaded| loaded.entries)
}

pub(crate) struct LoadedHook {
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) turn_end_feedback: TurnEndFeedback,
    pub(crate) agent_hint: bool,
    pub(crate) nested: Option<NestedDirectories>,
    pub(crate) entries: Option<HookEntries<HookEntry>>,
}

impl LoadedHook {
    /// Whether deciding what to run needs the changed paths.
    pub(crate) fn needs_comparison(&self) -> bool {
        self.nested.is_some()
            || self
                .entries
                .as_ref()
                .is_some_and(HookEntries::needs_comparison)
    }
}

/// The root's `nested` list: the only directories whose own `latch.json` may add checks.
pub(crate) struct NestedDirectories {
    pub(crate) patterns: Vec<String>,
    globs: GlobSet,
}

impl NestedDirectories {
    /// Groups changed paths by their nearest allowed directory that has a `latch.json`.
    /// Keys are relative to `root`, the project root. Values are relative to their key.
    /// `changed` is relative to `worktree`. Paths outside every such directory are dropped.
    pub(crate) fn group(
        &self,
        root: &Path,
        worktree: &Path,
        changed: &[PathBuf],
    ) -> BTreeMap<PathBuf, Vec<PathBuf>> {
        let mut groups = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
        let Ok(root) = root.canonicalize() else {
            return groups;
        };
        let Ok(prefix) = root.strip_prefix(worktree) else {
            return groups;
        };
        // Files in one folder share an answer, so a large change costs a few lookups.
        let mut nearest = BTreeMap::<&Path, Option<&Path>>::new();
        for path in changed {
            let Ok(path) = path.strip_prefix(prefix) else {
                continue;
            };
            let Some(parent) = path.parent() else {
                continue;
            };
            let found = *nearest.entry(parent).or_insert_with(|| {
                // Ancestors end at the empty root path, which is not a nested directory.
                parent.ancestors().find(|directory| {
                    !directory.as_os_str().is_empty()
                        && self.globs.is_match(directory)
                        && root.join(directory).join(CONFIG_FILENAME).is_file()
                })
            });
            if let Some(directory) = found
                && let Ok(inside) = path.strip_prefix(directory)
            {
                groups
                    .entry(directory.to_path_buf())
                    .or_default()
                    .push(inside.to_path_buf());
            }
        }
        groups
    }
}

/// Whether a path names a file that can define commands for its own directory.
pub(crate) fn defines_commands(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name == CONFIG_FILENAME || MANIFESTS.iter().any(|manifest| name == *manifest)
    })
}

/// Resolves one nested directory's entries that apply to the paths changed inside it.
/// Session-wide settings in a nested file are ignored, because the root file owns them.
pub(crate) fn load_nested(
    root: &Path,
    directory: &Path,
    selected: HookName,
    changed: &[PathBuf],
) -> Result<Vec<HookEntry>, ConfigError> {
    let folder = root.join(directory);
    let entries = load(&folder, selected)
        .map_err(|error| ConfigError::Nested(directory.to_path_buf(), Box::new(error)))?;
    Ok(entries
        .map(HookEntries::into_vec)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| {
            !entry.filters.is_set() || changed.iter().any(|path| entry.filters.matches(path))
        })
        .filter_map(|entry| entry.with_changed_files(&folder, &folder, changed))
        .map(|entry| HookEntry {
            directory: Some(directory.to_path_buf()),
            ..entry
        })
        .collect())
}

const MANIFESTS: [&str; 2] = ["package.json", "pyproject.toml"];

/// Finds the nearest ancestor with `latch.json`, else one with a discovered manifest,
/// within the enclosing Git worktree. Outside Git, the directory itself is the root.
pub(crate) fn project_root(directory: &Path) -> PathBuf {
    let (mut config, mut manifest) = (None, None);
    for ancestor in directory.ancestors() {
        if config.is_none() && ancestor.join(CONFIG_FILENAME).is_file() {
            config = Some(ancestor);
        }
        if manifest.is_none() && MANIFESTS.iter().any(|file| ancestor.join(file).is_file()) {
            manifest = Some(ancestor);
        }
        if ancestor.join(".git").exists() {
            return config.or(manifest).unwrap_or(directory).to_path_buf();
        }
    }
    directory.to_path_buf()
}

/// The nearest ancestor that holds a Git worktree, or `None` outside Git.
pub(crate) fn checkout(directory: &Path) -> Option<&Path> {
    directory
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
}

/// Whether the directory's own config or scripts define any check. An invalid config counts,
/// because its error must be reported.
pub(crate) fn is_configured(directory: &Path) -> bool {
    [HookName::AfterEdit, HookName::TurnEnd]
        .into_iter()
        .any(|name| {
            !matches!(load_with_source(directory, name),
                Ok(loaded) if loaded.entries.is_none() && loaded.nested.is_none())
        })
}

/// Whether a Git project has no checks and did not ask for none. A folder outside Git is often
/// not a project, and an empty `hooks` object turns Latch off on purpose.
pub(crate) fn needs_setup(directory: &Path) -> bool {
    let is_deliberate = || {
        let config = fs::read(directory.join(CONFIG_FILENAME)).ok();
        config
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|config| config.get("hooks").is_some())
    };
    checkout(directory).is_some() && !is_configured(directory) && !is_deliberate()
}

/// Hashes what defines commands so a turn can detect config written during it.
pub(crate) fn fingerprint(directory: &Path) -> String {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    for file in [CONFIG_FILENAME].iter().chain(&MANIFESTS) {
        let contents = fs::read(directory.join(file)).ok();
        // Definitions have a fixed length, so an absent one cannot be confused with another file's.
        hash.update(definition(Path::new(file), contents.as_deref()).unwrap_or_default());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

/// Hashes the part of a config file that decides which commands run: all of `latch.json`, and
/// only the scripts and package manager of a manifest, so adding a dependency changes nothing.
/// `None` means the file defines no commands. An unreadable manifest is hashed whole.
pub(crate) fn definition(file: &Path, contents: Option<&[u8]>) -> Option<String> {
    use sha2::Digest;
    let contents = contents?;
    let hash = |bytes: &[u8]| Some(format!("{:x}", sha2::Sha256::digest(bytes)));
    let selected = match file.file_name()?.to_str()? {
        "package.json" => serde_json::from_slice::<serde_json::Value>(contents)
            .map(|package| serde_json::json!([package["scripts"], package["packageManager"]]))
            .ok(),
        "pyproject.toml" => toml::from_slice::<toml::Table>(contents)
            .ok()
            .and_then(|project| {
                let scripts = project
                    .get("project")
                    .and_then(|table| table.get("scripts"));
                serde_json::to_value([scripts]).ok()
            }),
        _ => None,
    };
    let Some(selected) = selected else {
        return hash(contents);
    };
    let scripts = &selected[0];
    if scripts.is_null() || scripts.as_object().is_some_and(serde_json::Map::is_empty) {
        return None;
    }
    hash(selected.to_string().as_bytes())
}

/// Resolves the hook and reports the config file that was successfully read.
pub(crate) fn load_with_source(
    directory: &Path,
    selected: HookName,
) -> Result<LoadedHook, ConfigError> {
    let path = directory.join(CONFIG_FILENAME);
    let (config_path, mut config): (_, Config) = match fs::read(&path) {
        Ok(bytes) => (
            Some(path),
            serde_json::from_slice(&bytes).map_err(ConfigError::Parse)?,
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (None, Config::default()),
        Err(error) => return Err(ConfigError::Read(error)),
    };
    let nested = config
        .nested
        .take()
        .map(|patterns| {
            compile_paths(&patterns)
                .map(|globs| NestedDirectories { patterns, globs })
                .map_err(ConfigError::InvalidNested)
        })
        .transpose()?;
    Ok(LoadedHook {
        config_path,
        turn_end_feedback: config.turn_end_feedback,
        agent_hint: config.agent_hint,
        nested,
        entries: resolve_hook(directory, selected, config)?,
    })
}

fn resolve_hook(
    directory: &Path,
    selected: HookName,
    config: Config,
) -> Result<Option<HookEntries<HookEntry>>, ConfigError> {
    let hooks = match (config.commands, config.hooks) {
        (Some(_), Some(_)) => return Err(ConfigError::ConflictingLists),
        (None, None) => Hooks::default(),
        (None, Some(hooks)) if hooks.after_edit.is_none() && hooks.turn_end.is_none() => {
            return Ok(None);
        }
        (None, Some(hooks)) => hooks,
        (Some(commands), None) => Hooks {
            after_edit: None,
            turn_end: Some(HookEntries::Single(EntryConfig {
                commands,
                ..EntryConfig::default()
            })),
        },
    };
    let turn_end = hooks
        .turn_end
        .map(|hook| resolve_entries(HookName::TurnEnd, hook, &config.defaults))
        .transpose()?;
    let after_edit = hooks
        .after_edit
        .map(|hook| resolve_entries(HookName::AfterEdit, hook, &config.defaults))
        .transpose()?;
    let explicit = match selected {
        HookName::TurnEnd => turn_end,
        HookName::AfterEdit => after_edit,
    };
    if matches!(&explicit, Some(HookEntries::Multiple(entries)) if entries.is_empty()) {
        return Ok(explicit);
    }
    let commands = discovery::commands(directory, selected).map_err(ConfigError::Discovery)?;
    if commands.is_empty() {
        return Ok(explicit);
    }
    let discovered = resolve(
        selected,
        EntryConfig {
            commands: Commands::Multiple(commands),
            ..EntryConfig::default()
        },
        &config.defaults,
    )?;
    Ok(Some(match explicit {
        None => HookEntries::Single(discovered),
        Some(entries) => {
            let mut entries = entries.into_vec();
            entries.push(discovered);
            HookEntries::Multiple(entries)
        }
    }))
}

fn resolve_entries(
    name: HookName,
    entries: HookEntries<EntryConfig>,
    defaults: &Settings,
) -> Result<HookEntries<HookEntry>, ConfigError> {
    match entries {
        HookEntries::Single(entry) => resolve(name, entry, defaults).map(HookEntries::Single),
        HookEntries::Multiple(entries) => entries
            .into_iter()
            .map(|entry| resolve(name, entry, defaults))
            .collect::<Result<Vec<_>, _>>()
            .map(HookEntries::Multiple),
    }
}

fn resolve(
    name: HookName,
    hook: EntryConfig,
    defaults: &Settings,
) -> Result<HookEntry, ConfigError> {
    let commands = hook.commands.resolve(name)?;
    let filters = compile_filters(name, hook.paths, hook.extensions)?;
    Ok(HookEntry {
        when: hook
            .when
            .or(defaults.when)
            .unwrap_or(When::WorkspaceChanged),
        on_success: hook.on_success.or(defaults.on_success).unwrap_or_default(),
        on_failure: hook.on_failure.or(defaults.on_failure).unwrap_or_default(),
        failure_output: hook
            .failure_output
            .or(defaults.failure_output)
            .unwrap_or_default(),
        tail_lines: hook.tail_lines.or(defaults.tail_lines).unwrap_or_default(),
        rtk_filter: hook
            .rtk_filter
            .or_else(|| defaults.rtk_filter.clone())
            .unwrap_or_default(),
        timeout: hook.timeout.or(defaults.timeout),
        failures: hook.failures.or(defaults.failures).unwrap_or_default(),
        changed_files: None,
        parallel: hook.parallel.or(defaults.parallel).unwrap_or_default(),
        filters,
        commands,
        directory: None,
    })
}

fn compile_filters(
    name: HookName,
    paths: Option<Vec<String>>,
    mut extensions: Option<Vec<String>>,
) -> Result<PathFilters, ConfigError> {
    let globs = paths
        .as_deref()
        .map(compile_paths)
        .transpose()
        .map_err(|error| match error {
            PatternError::Empty => ConfigError::EmptyFilter(name, "paths"),
            PatternError::Invalid(path) => ConfigError::InvalidPath(name, path),
            PatternError::Compile(error) => ConfigError::CompilePaths(name, error),
        })?;
    if let Some(extensions) = &mut extensions {
        if extensions.is_empty() {
            return Err(ConfigError::EmptyFilter(name, "extensions"));
        }
        for extension in extensions {
            let suffix = extension.strip_prefix('.').unwrap_or(extension);
            if suffix.is_empty()
                || !suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(ConfigError::InvalidExtension(name, extension.clone()));
            }
            *extension = suffix.to_ascii_lowercase();
        }
    }
    Ok(PathFilters {
        paths,
        extensions,
        globs,
    })
}

fn compile_paths(patterns: &[String]) -> Result<GlobSet, PatternError> {
    if patterns.is_empty() {
        return Err(PatternError::Empty);
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        if pattern.is_empty()
            || Path::new(pattern).is_absolute()
            || pattern.split('/').any(|part| part == "..")
        {
            return Err(PatternError::Invalid(pattern.clone()));
        }
        builder.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .backslash_escape(true)
                .build()
                .map_err(PatternError::Compile)?,
        );
    }
    builder.build().map_err(PatternError::Compile)
}

fn validate_commands(name: HookName, commands: &[Vec<String>]) -> Result<(), ConfigError> {
    for (index, command) in commands.iter().enumerate() {
        if command.first().is_none_or(|program| program.is_empty())
            || command.iter().any(|argument| argument.contains('\0'))
        {
            return Err(ConfigError::InvalidCommand(name, index + 1));
        }
        if command.iter().enumerate().any(|(position, argument)| {
            argument.contains(CHANGED_FILES) && (position == 0 || argument != CHANGED_FILES)
        }) {
            return Err(ConfigError::InvalidChangedFiles(name, index + 1));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_settings_override_defaults_independently() {
        let defaults = Settings {
            when: Some(When::Always),
            on_failure: Some(OnFailure::Stop),
            ..Settings::default()
        };
        let hook = EntryConfig {
            on_success: Some(OnSuccess::Output),
            commands: Commands::Multiple(vec![vec!["verify".into(), "--quiet".into()]]),
            ..EntryConfig::default()
        };
        let resolved = resolve(HookName::TurnEnd, hook, &defaults).unwrap();
        assert!(resolved.when == When::Always);
        assert!(resolved.on_failure == OnFailure::Stop);
        assert!(resolved.on_success == OnSuccess::Output);
        assert_eq!(resolved.commands, [["verify", "--quiet"]]);
        assert!(!resolved.needs_comparison());

        let fallback = resolve(
            HookName::TurnEnd,
            EntryConfig::default(),
            &Settings::default(),
        )
        .unwrap();
        assert!(fallback.when == When::WorkspaceChanged);
        assert!(fallback.on_failure == OnFailure::Collect);
        assert!(fallback.on_success == OnSuccess::Silent);
        assert!(fallback.needs_comparison());
    }

    #[test]
    fn filters_combine_recursive_paths_and_normalized_final_extensions() {
        let filters = compile_filters(
            HookName::AfterEdit,
            Some(vec!["src/**".into()]),
            Some(vec![".TS".into(), "tsx".into()]),
        )
        .unwrap();
        for (path, matches) in [
            ("src/main.Ts", true),
            ("src/deep/view.tsx", true),
            ("Src/main.ts", false),
            ("docs/example.ts", false),
            ("src/file.ts.bak", false),
            ("src/types", false),
        ] {
            assert_eq!(filters.matches(Path::new(path)), matches, "{path}");
        }
    }

    #[test]
    fn rejects_parent_globs_and_compound_extensions() {
        assert!(matches!(
            compile_filters(HookName::AfterEdit, Some(vec!["src/../**".into()]), None),
            Err(ConfigError::InvalidPath(HookName::AfterEdit, path)) if path == "src/../**"
        ));
        assert!(matches!(
            compile_filters(HookName::TurnEnd, None, Some(vec![".tar.gz".into()])),
            Err(ConfigError::InvalidExtension(HookName::TurnEnd, suffix)) if suffix == ".tar.gz"
        ));
    }
}
