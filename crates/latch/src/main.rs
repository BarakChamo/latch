//! Maps local command execution to the CLI's output streams and exit status.

mod activity;
mod config;
mod discovery;
mod hooks;
mod init;
mod install;
mod known;
mod mcp;
mod output;
mod rtk;
mod run;
mod status;
mod workspace;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use config::{HookEntries, HookEntry, HookName};
use serde_json::{Map, Value, json};

const USAGE: &str = "Usage: latch [--help|--version] | latch run <turn_end|after_edit> [--time] | latch explain [turn_end|after_edit] | latch status | latch config init | latch baseline | latch output <log-or-id> [--grep <text>] | latch output --prune | latch install <openhands|cursor|devin|grok|kiro> [--preview] | latch install cloud <claude|copilot|openhands> | latch hook <codex|claude-code|opencode|pi|openhands|kimi|cursor|devin|grok|kiro|gemini> | latch hook <copilot|antigravity> <event> | latch mcp [--require-project-directory]";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_none_or(|arg| arg != "output") {
        output::prune_if_due();
    }
    use config::HookName::TurnEnd;
    let mut is_timed = false;
    let selected = match args.next() {
        Some(arg) if arg == "status" && args.next().is_none() => {
            return print_json(env::current_dir().map(|directory| status::snapshot(&directory)));
        }
        None => TurnEnd,
        Some(arg) if arg == "run" || arg == "explain" => {
            let name = args.next();
            is_timed = arg == "run" && args.next_if(|arg| arg == "--time").is_some();
            if args.next().is_some() {
                return usage();
            }
            let selected = match name.as_deref().and_then(config::HookName::parse) {
                Some(selected) => selected,
                None if name.is_none() && arg == "explain" => TurnEnd,
                None => return usage(),
            };
            if arg == "explain" {
                return explain(selected);
            }
            selected
        }
        Some(arg) if (arg == "--help" || arg == "-h") && args.next().is_none() => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(arg) if arg == "--version" && args.next().is_none() => {
            println!("latch {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(arg) if arg == "config" => {
            return match args.next().as_deref() {
                Some(option) if option == "init" && args.next().is_none() => initialize_config(),
                _ => usage(),
            };
        }
        Some(arg) if arg == "baseline" && args.next().is_none() => return save_baseline(),
        Some(arg) if arg == "output" => {
            let Some(id) = args.next().and_then(|id| id.into_string().ok()) else {
                return usage();
            };
            if id == "--prune" {
                return if args.next().is_none() {
                    prune_output()
                } else {
                    usage()
                };
            }
            let query = match args.next() {
                None => None,
                Some(flag) if flag == "--grep" => {
                    let Some(query) = args.next().and_then(|query| query.into_string().ok()) else {
                        return usage();
                    };
                    if args.next().is_some() {
                        return usage();
                    }
                    Some(query)
                }
                _ => return usage(),
            };
            output::prune_if_due();
            return replay_output(&id, query.as_deref());
        }
        Some(arg) if arg == "mcp" => match args.next().as_deref() {
            None => return mcp::dispatch(mcp::ProjectDirectory::WorkingDirectory),
            Some(option) if option == "--require-project-directory" && args.next().is_none() => {
                return mcp::dispatch(mcp::ProjectDirectory::ToolArgument);
            }
            _ => return usage(),
        },
        Some(arg) if arg == "install" => {
            let target = args.next().and_then(|name| name.into_string().ok());
            if target.as_deref() == Some("cloud") {
                let host = args.next().and_then(|name| name.into_string().ok());
                return match host.as_deref().and_then(install::cloud::Target::parse) {
                    Some(host) if args.next().is_none() => {
                        report_install(install::cloud::install(host))
                    }
                    _ => usage(),
                };
            }
            let Some(target) = target.as_deref().and_then(install::Target::parse) else {
                return usage();
            };
            let option = args.next();
            if args.next().is_some() || option.as_deref().is_some_and(|arg| arg != "--preview") {
                return usage();
            }
            if target.is_preview() && option.is_none() {
                eprintln!("latch: this harness is in preview. Pass --preview to install it.");
                return ExitCode::from(2);
            }
            return report_install(install::install(target));
        }
        Some(arg) if arg == "hook" => {
            let harness = args.next();
            let event = args.next();
            if args.next().is_none()
                && let Some(host) = harness
                    .as_deref()
                    .and_then(|name| hooks::Harness::parse(name, event.as_deref()))
            {
                return hooks::dispatch(host);
            }
            return usage();
        }
        Some(_) => return usage(),
    };

    run_checks(selected, is_timed)
}

fn run_checks(selected: HookName, is_timed: bool) -> ExitCode {
    let directory = Path::new(".");
    let entries = match config::load(directory, selected) {
        Ok(Some(entries)) => entries,
        Ok(None) => {
            eprintln!("latch: hooks.{} is not configured", selected.name());
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("latch: {error}");
            return ExitCode::FAILURE;
        }
    };
    let report = run::run(
        directory,
        entries.into_vec(),
        run::Reader::Terminal,
        &AtomicBool::new(false),
    );
    if let Err(error) = report.replay(io::stdout(), io::stderr()) {
        eprintln!("latch: could not report command output: {error}");
        return ExitCode::FAILURE;
    }
    if is_timed {
        eprint!("{}", report.times());
    }
    if report.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn report_install(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("latch: could not install integration: {error}");
            ExitCode::FAILURE
        }
    }
}

fn initialize_config() -> ExitCode {
    let directory = Path::new(".");
    if let Err(error) = init::initialize(directory) {
        eprintln!("latch: {}", init::describe(&error));
        return ExitCode::FAILURE;
    }
    println!("{}\n{}", init::summary(directory), init::NEXT_STEP);
    if !matches!(config::load(directory, HookName::TurnEnd), Ok(Some(_))) {
        return ExitCode::SUCCESS;
    }
    // Only a person can agree to run the checks now. A script or an agent gets the command.
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        println!(
            "To see how long the turn_end checks take, run: {}",
            init::time_command()
        );
        return ExitCode::SUCCESS;
    }
    print!("Run the turn_end checks once now to see how long they take? [Y/n] ");
    let mut answer = String::new();
    let is_read = io::stdout()
        .flush()
        .and_then(|()| io::stdin().read_line(&mut answer));
    let answer = answer.trim().to_ascii_lowercase();
    // Closing the input is not a yes.
    if is_read.is_ok_and(|bytes| bytes > 0) && matches!(answer.as_str(), "" | "y" | "yes") {
        println!("Running...");
        // Setup worked even when the project has failures.
        let _ = run_checks(HookName::TurnEnd, true);
    }
    ExitCode::SUCCESS
}

/// Runs every check in the directory and saves its failures as known.
fn save_baseline() -> ExitCode {
    let directory = Path::new(".");
    let saved = (|| -> Result<_, Box<dyn std::error::Error>> {
        let mut entries = Vec::new();
        for name in [HookName::AfterEdit, HookName::TurnEnd] {
            let configured = config::load(directory, name)?;
            entries.extend(configured.map(HookEntries::into_vec).unwrap_or_default());
        }
        if entries.is_empty() {
            return Err("no checks are configured".into());
        }
        let compares = entries
            .iter()
            .any(|entry| entry.failures != config::Failures::All);
        Ok((run::save_baseline(directory, entries)?, compares))
    })();
    let (results, compares) = match saved {
        Ok(saved) => saved,
        Err(error) => {
            eprintln!("latch: could not save a baseline: {error}");
            return ExitCode::FAILURE;
        }
    };
    println!("Saved a baseline:");
    for (command, known) in results {
        match known {
            Some(known) => println!("  {command}: {known}"),
            None => println!("  {command}: not saved, because it did not finish"),
        }
    }
    if !compares {
        println!(
            "Reports still show every failure. To hide known ones, set \"failures\": \"new_since_baseline\" in latch.json."
        );
    }
    ExitCode::SUCCESS
}

fn prune_output() -> ExitCode {
    match output::prune_expired() {
        Ok(removed) => {
            println!("Removed {removed} expired output files.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("latch: could not prune output: {error}");
            ExitCode::FAILURE
        }
    }
}

fn replay_output(id: &str, query: Option<&str>) -> ExitCode {
    match output::replay(
        Path::new("."),
        id,
        query,
        io::stdout().lock(),
        io::stderr().lock(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("latch: {error}");
            ExitCode::FAILURE
        }
    }
}

fn explain(selected: config::HookName) -> ExitCode {
    print_json(
        env::current_dir()
            .map_err(Box::<dyn std::error::Error>::from)
            .and_then(|directory| explanation(&directory, selected).map_err(Into::into)),
    )
}

fn explanation(
    directory: &Path,
    selected: HookName,
) -> Result<Map<String, Value>, config::ConfigError> {
    let config::LoadedHook {
        config_path,
        turn_end_feedback,
        nested,
        entries,
        ..
    } = config::load_with_source(directory, selected)?;
    let mut response = Map::from_iter([
        ("config".into(), json!(config_path)),
        ("hook".into(), json!(selected.name())),
        ("configured".into(), json!(entries.is_some())),
    ]);
    if selected == HookName::TurnEnd {
        response.insert("turn_end_feedback".into(), json!(turn_end_feedback));
    }
    if let Some(nested) = nested {
        response.insert("nested".into(), json!(nested.patterns));
    }
    match entries {
        None => {}
        Some(HookEntries::Single(entry)) => response.extend(explain_entry(selected, entry)),
        Some(HookEntries::Multiple(entries)) => {
            let explanations: Vec<_> = entries
                .into_iter()
                .map(|entry| Value::Object(explain_entry(selected, entry)))
                .collect();
            response.insert("entries".into(), Value::Array(explanations));
        }
    }
    Ok(response)
}

fn print_json<T, E: std::fmt::Display>(result: Result<T, E>) -> ExitCode
where
    T: serde::Serialize,
{
    let result = result.map_err(|error| error.to_string()).and_then(|value| {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &value).map_err(|error| error.to_string())?;
        writeln!(stdout).map_err(|error| error.to_string())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("latch: {error}");
            ExitCode::FAILURE
        }
    }
}

fn explain_entry(selected: HookName, entry: HookEntry) -> Map<String, Value> {
    let comparison = entry.needs_comparison().then_some(match selected {
        HookName::TurnEnd => "turn_start",
        HookName::AfterEdit => "before_edit",
    });
    Map::from_iter([
        ("when".into(), json!(entry.when)),
        ("comparison".into(), json!(comparison)),
        ("on_success".into(), json!(entry.on_success)),
        ("on_failure".into(), json!(entry.on_failure)),
        ("failure_output".into(), json!(entry.failure_output)),
        ("tail_lines".into(), json!(entry.tail_lines)),
        ("rtk_filter".into(), json!(entry.rtk_filter)),
        ("timeout".into(), json!(entry.timeout.unwrap_or_default())),
        ("parallel".into(), json!(entry.parallel)),
        ("failures".into(), json!(entry.failures)),
        ("commands".into(), json!(entry.commands)),
        ("paths".into(), json!(entry.filters.paths)),
        ("extensions".into(), json!(entry.filters.extensions)),
    ])
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
