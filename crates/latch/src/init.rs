//! Creates a project's first `latch.json`, suggesting checks from the tools it already uses.

use crate::config::{
    self, CHANGED_FILES, CONFIG_FILENAME, HookEntries, HookName, match_target_mode,
};
use crate::discovery::{self, DiscoveryError, manifest, package_manager};
use serde_json::{Value, json};
use std::{fs, io, io::Write, path::Path};

const SCRIPT_EXTENSIONS: [&str; 8] = ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"];

pub(crate) const NEXT_STEP: &str = "Next: if your agent does not have the Latch plugin yet, install it, then start a new session: https://barakchamo.github.io/latch/docs/quickstart/#install-a-plugin";

/// What an agent does after `setup_checks`, because only running the checks shows which are fast.
pub(crate) const AGENT_GUIDE: &str = r#"The checks in latch.json are a starting point. Finish the setup before you tell the user it is ready:
1. Look for checks that are missing, such as in CI workflows, a Makefile or justfile, task runners, pre-commit config, and other languages. Use only commands that end by themselves and do not change files.
2. Run each command once. Note how long it takes and whether it passes. For {changed_files}, use one real file.
3. Put a check in after_edit if it takes a few seconds, with {changed_files} if it accepts file names. Read the script behind a package command to find out. Put it in turn_end if all turn_end checks together take under about 30 s, since the user waits for them. Latch stops them after 100 s.
4. Limit a slower check to what changed, such as affected tests or one package. If you cannot, leave it out and say it belongs in CI.
5. Remove a command that cannot start here. If one finds failures that were already there, do not fix them. Ask the user whether to fix them or to report only new ones, with "failures": "new_in_session" in "defaults".
6. Edit latch.json, then call latch_status to confirm that it loads.
Then tell the user, briefly, which checks run after an edit and at turn end, how long each took, and what you left out and why. The checks start with the next prompt, and committing latch.json shares them with the team.
Example: {"hooks":{"after_edit":[{"paths":["src/**"],"extensions":["py"],"commands":[["ruff","check","{changed_files}"]]}],"turn_end":[{"commands":[["make","test-unit"]]},{"paths":["docs/**"],"commands":[["make","check-docs"]]}]}}
An entry runs only when a changed file matches its paths and extensions. This is enough for most projects. All settings: https://barakchamo.github.io/latch/docs/configuration/"#;

/// Checks for one event. `extensions` limits an `after_edit` check to the files it reads.
struct Suggestion {
    extensions: Vec<&'static str>,
    commands: Vec<Vec<String>>,
}

/// Writes the suggested checks without replacing an existing configuration.
pub(crate) fn initialize(directory: &Path) -> io::Result<()> {
    let contents = render(directory).map_err(io::Error::other)?;
    let mut starter = tempfile::NamedTempFile::new_in(directory)?;
    starter.write_all(contents.as_bytes())?;
    let path = directory.join(CONFIG_FILENAME);
    match_target_mode(starter.as_file(), &path)?;
    starter
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

/// Says why `initialize` failed.
pub(crate) fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => "latch.json already exists".into(),
        _ => format!("could not create latch.json: {error}"),
    }
}

/// Describes the checks that now run, including those from package scripts.
pub(crate) fn summary(directory: &Path) -> String {
    let checks: Vec<_> = [HookName::AfterEdit, HookName::TurnEnd]
        .into_iter()
        .flat_map(|name| {
            let entries = config::load(directory, name).ok().flatten();
            entries
                .map(HookEntries::into_vec)
                .unwrap_or_default()
                .into_iter()
                .flat_map(|entry| entry.commands)
                .map(move |command| (name, command.join(" ")))
        })
        .collect();
    if checks.is_empty() {
        return "Created latch.json. Found no checks to suggest, so nothing runs yet. Ask your agent to \"set up Latch\", which looks further, or add your own: https://barakchamo.github.io/latch/docs/configuration/#examples".into();
    }
    let mut summary = String::from("Created latch.json. These checks will run:\n");
    for (name, command) in &checks {
        summary.push_str(&format!("  {}: {command}\n", name.name()));
    }
    summary.push_str("Edit latch.json to change them.");
    summary
}

/// How to run the checks from where setup was run. `npx` leaves no `latch` on the PATH.
pub(crate) fn time_command() -> &'static str {
    match std::env::var("npm_command").as_deref() {
        Ok("exec") => "npx latch-hooks run turn_end --time",
        _ => "latch run turn_end --time",
    }
}

fn render(directory: &Path) -> Result<String, DiscoveryError> {
    let (after_edit, turn_end) = suggest(directory)?;
    let mut events = Vec::new();
    for (name, suggestions) in [
        (HookName::AfterEdit, after_edit),
        (HookName::TurnEnd, turn_end),
    ] {
        // Latch already runs the project's own script for this event.
        if suggestions.is_empty() || !discovery::commands(directory, name)?.is_empty() {
            continue;
        }
        let entries: Vec<_> = suggestions.iter().map(Suggestion::render).collect();
        events.push(format!(
            "    \"{}\": [\n{}\n    ]",
            name.name(),
            entries.join(",\n")
        ));
    }
    let hooks = match events.is_empty() {
        true => String::new(),
        false => format!(",\n  \"hooks\": {{\n{}\n  }}", events.join(",\n")),
    };
    Ok(format!(
        r#"{{
  "$schema": "https://raw.githubusercontent.com/BarakChamo/latch/main/latch.schema.json",
  "defaults": {{
    "on_success": "silent",
    "on_failure": "collect"
  }}{hooks}
}}
"#
    ))
}

impl Suggestion {
    /// Keeps each command on one line, which the standard pretty printer does not.
    fn render(&self) -> String {
        let line = |words: &[String]| {
            let words: Vec<_> = words.iter().map(|word| json!(word).to_string()).collect();
            format!("[{}]", words.join(", "))
        };
        let commands: Vec<_> = self
            .commands
            .iter()
            .map(|command| format!("          {}", line(command)))
            .collect();
        let extensions = match self.extensions.is_empty() {
            true => String::new(),
            false => format!(
                "        \"extensions\": {},\n",
                line(
                    &self
                        .extensions
                        .iter()
                        .map(|&word| word.into())
                        .collect::<Vec<_>>()
                )
            ),
        };
        format!(
            "      {{\n{extensions}        \"commands\": [\n{}\n        ]\n      }}",
            commands.join(",\n")
        )
    }
}

fn suggest(directory: &Path) -> Result<(Vec<Suggestion>, Vec<Suggestion>), DiscoveryError> {
    let mut after_edit = Vec::new();
    let mut turn_end = Vec::new();
    javascript(directory, &mut after_edit, &mut turn_end)?;
    python(directory, &mut after_edit, &mut turn_end)?;
    if directory.join("Cargo.toml").is_file() {
        turn_end.push(words(&["cargo", "fmt", "--all", "--", "--check"]));
        turn_end.push(words(&["cargo", "test", "--workspace", "--quiet"]));
    }
    if directory.join("go.mod").is_file() {
        turn_end.push(words(&["go", "vet", "./..."]));
        turn_end.push(words(&["go", "test", "./..."]));
    }
    if after_edit.is_empty() && turn_end.is_empty() {
        // Beside other tools, a target would usually repeat what they already check.
        let makefile = fs::read_to_string(directory.join("Makefile")).unwrap_or_default();
        for target in ["lint", "typecheck", "test"] {
            let defines = |line: &str| {
                let rest = line
                    .strip_prefix(target)
                    .and_then(|rest| rest.strip_prefix(':'));
                rest.is_some_and(|rest| !rest.starts_with('='))
            };
            if makefile.lines().any(defines) {
                turn_end.push(words(&["make", target]));
            }
        }
    }
    let turn_end = match turn_end.is_empty() {
        true => Vec::new(),
        false => vec![Suggestion {
            extensions: Vec::new(),
            commands: turn_end,
        }],
    };
    Ok((after_edit, turn_end))
}

fn javascript(
    directory: &Path,
    after_edit: &mut Vec<Suggestion>,
    turn_end: &mut Vec<Vec<String>>,
) -> Result<(), DiscoveryError> {
    let Some(package) = manifest(directory, "package.json")? else {
        return Ok(());
    };
    let package: Value = serde_json::from_slice(&package).map_err(DiscoveryError::PackageJson)?;
    let manager = package_manager(directory, package["packageManager"].as_str())?;
    let execute: &[&str] = match manager {
        "pnpm" => &["pnpm", "exec"],
        "yarn" => &["yarn", "run"],
        "bun" => &["bunx"],
        _ => &["npx"],
    };
    let installed = |name: &str| {
        ["devDependencies", "dependencies"]
            .iter()
            .any(|kind| package[kind].get(name).is_some())
    };
    if installed("eslint") {
        after_edit.push(Suggestion {
            extensions: SCRIPT_EXTENSIONS.into(),
            commands: vec![words(&[execute, &["eslint", CHANGED_FILES]].concat())],
        });
    }
    if installed("@biomejs/biome") {
        // Biome fails when every file it is given is one it ignores.
        let check = ["biome", "check", "--no-errors-on-unmatched", CHANGED_FILES];
        after_edit.push(Suggestion {
            extensions: [&SCRIPT_EXTENSIONS[..], &["json", "jsonc", "css"]].concat(),
            commands: vec![words(&[execute, &check].concat())],
        });
    }
    for script in ["lint", "typecheck", "type-check", "test"] {
        let Some(command) = package["scripts"][script].as_str() else {
            continue;
        };
        // A check must end, must not edit files, and must be more than npm's placeholder.
        let unusable = ["--watch", "--fix", "--write", "no test specified"];
        if !unusable.iter().any(|text| command.contains(text)) {
            turn_end.push(words(&[manager, "run", script]));
        }
    }
    Ok(())
}

fn python(
    directory: &Path,
    after_edit: &mut Vec<Suggestion>,
    turn_end: &mut Vec<Vec<String>>,
) -> Result<(), DiscoveryError> {
    let project: Value = match manifest(directory, "pyproject.toml")? {
        Some(project) => toml::from_slice(&project).map_err(DiscoveryError::Pyproject)?,
        None => Value::Null,
    };
    let exists = |file: &str| directory.join(file).is_file();
    let requires = |tool: &str| {
        project["tool"].get(tool).is_some()
            || [
                &project["project"]["dependencies"],
                &project["project"]["optional-dependencies"],
                &project["dependency-groups"],
            ]
            .into_iter()
            .any(|requirements| lists(requirements, tool))
    };
    let execute: &[&str] = if exists("uv.lock") {
        &["uv", "run"]
    } else if exists("poetry.lock") {
        &["poetry", "run"]
    } else {
        &[]
    };
    if requires("ruff") || exists("ruff.toml") || exists(".ruff.toml") {
        // Ruff checks files named directly even when the project excludes them.
        let check = ["ruff", "check", "--force-exclude", CHANGED_FILES];
        after_edit.push(Suggestion {
            extensions: vec!["py", "pyi"],
            commands: vec![words(&[execute, &check].concat())],
        });
    }
    if requires("pytest") || exists("pytest.ini") {
        turn_end.push(words(&[execute, &["pytest", "-q"]].concat()));
    }
    Ok(())
}

/// Whether nested lists of requirements such as `pytest>=8` include `tool`.
fn lists(requirements: &Value, tool: &str) -> bool {
    match requirements {
        Value::String(requirement) => requirement
            .split(|character: char| {
                !character.is_ascii_alphanumeric() && !matches!(character, '-' | '_' | '.')
            })
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(tool)),
        Value::Array(items) => items.iter().any(|item| lists(item, tool)),
        Value::Object(groups) => groups.values().any(|group| lists(group, tool)),
        _ => false,
    }
}

fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|&word| word.into()).collect()
}
