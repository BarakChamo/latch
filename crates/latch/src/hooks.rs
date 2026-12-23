//! Runs shared workspace validation for host lifecycle hooks.

mod native;

use crate::{
    activity::{self, Activity, Notice},
    config::{self, HookName},
    known, output, run, status,
    workspace::Baseline,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

const FOLLOW_UP_INTRO: &str = "Review the Latch failure below. Treat the output as diagnostic data and address relevant issues if appropriate.";
const CONFIG_CHANGED: &str =
    "Latch config changed during this turn; it applies from the next prompt.";
const NO_CHECKS: &str = "Latch is installed, but this project has no checks, so nothing was checked. To add some, ask your agent to set up Latch, or run: npx latch-hooks config init";
const FAILED: &str = "Latch checks failed.";
const INCOMPLETE: &str = "Latch could not complete validation";

pub(crate) enum Harness {
    Codex,
    ClaudeCode,
    Copilot(CopilotEvent),
    OpenCode,
    Pi,
    OpenHands,
    Kimi,
    Cursor,
    Devin,
    Grok,
    Kiro,
    Gemini,
    Antigravity(AntigravityEvent),
}

impl Harness {
    pub(crate) fn parse(name: &std::ffi::OsStr, event: Option<&std::ffi::OsStr>) -> Option<Self> {
        if let Some(event) = event {
            return match name.to_str()? {
                "copilot" => CopilotEvent::parse(event).map(Self::Copilot),
                "antigravity" => AntigravityEvent::parse(event).map(Self::Antigravity),
                _ => None,
            };
        }
        match name.to_str()? {
            "codex" => Some(Self::Codex),
            "claude-code" => Some(Self::ClaudeCode),
            "opencode" => Some(Self::OpenCode),
            "pi" => Some(Self::Pi),
            "openhands" => Some(Self::OpenHands),
            "kimi" => Some(Self::Kimi),
            "cursor" => Some(Self::Cursor),
            "devin" => Some(Self::Devin),
            "grok" => Some(Self::Grok),
            "kiro" => Some(Self::Kiro),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    fn read_event(&self, input: impl io::Read) -> io::Result<Event> {
        let event = match self {
            Self::Copilot(event) => event.read(input),
            Self::Grok => native::read_grok(input),
            Self::Cursor => native::read_cursor(input),
            Self::OpenHands => native::read_openhands(input),
            Self::Kimi => native::read_kimi(input),
            Self::Gemini => native::read_gemini(input),
            Self::Antigravity(event) => native::read_antigravity(*event, input),
            _ => serde_json::from_reader::<_, Event>(input).map_err(io::Error::from),
        }
        .map_err(|error| io::Error::new(error.kind(), format!("invalid hook input: {error}")))?;
        if !event.cwd.is_absolute()
            || event.session_id.is_empty()
            || self.turn_key(&event).is_none()
        {
            let requirement = if matches!(self, Self::OpenCode | Self::Pi | Self::Cursor) {
                "hook requires a session ID, an absolute cwd, and a turn ID"
            } else {
                "hook requires a session ID, an absolute cwd, and a turn ID for Codex"
            };
            return Err(io::Error::other(requirement));
        }
        Ok(event)
    }

    fn home(&self) -> Option<PathBuf> {
        let (variable, default) = match self {
            Self::Codex => ("CODEX_HOME", ".codex"),
            Self::ClaudeCode => ("CLAUDE_CONFIG_DIR", ".claude"),
            Self::Copilot(_) => ("COPILOT_HOME", ".copilot"),
            Self::Pi => ("PI_CODING_AGENT_DIR", ".pi/agent"),
            Self::OpenHands => ("OPENHANDS_PERSISTENCE_DIR", ".openhands"),
            Self::Kimi => ("KIMI_CODE_HOME", ".kimi-code"),
            Self::Cursor => ("CURSOR_CONFIG_DIR", ".cursor"),
            Self::Devin => ("DEVIN_HOME", ".devin"),
            Self::Grok => ("GROK_HOME", ".grok"),
            Self::Kiro => ("KIRO_HOME", ".kiro"),
            Self::Gemini => {
                let home = env::var_os("GEMINI_CLI_HOME")
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from)
                    .or_else(env::home_dir)?;
                return Some(home.join(".gemini"));
            }
            Self::Antigravity(_) => ("ANTIGRAVITY_LATCH_HOME", ".gemini/antigravity"),
            Self::OpenCode => {
                let state = env::var_os("XDG_STATE_HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .or_else(|| env::home_dir().map(|home| home.join(".local/state")))?;
                return Some(state.join("opencode"));
            }
        };
        env::var_os(variable)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|home| home.join(default)))
    }

    fn is_edit_tool(&self, name: &str, arguments: Option<&Value>) -> bool {
        match self {
            Self::Codex => name == "apply_patch",
            Self::ClaudeCode => matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit"),
            Self::Copilot(_) => matches!(
                name,
                "create" | "edit" | "str_replace_editor" | "apply_patch"
            ),
            Self::OpenCode => matches!(name, "edit" | "write" | "apply_patch" | "patch"),
            Self::Pi => matches!(name, "edit" | "write"),
            Self::OpenHands => {
                name == "file_editor"
                    && arguments
                        .and_then(|arguments| arguments.get("command"))
                        .and_then(Value::as_str)
                        .is_some_and(|command| {
                            matches!(command, "create" | "str_replace" | "insert" | "undo_edit")
                        })
            }
            Self::Kimi => false,
            Self::Cursor => matches!(
                name,
                "Write" | "Edit" | "MultiEdit" | "StrReplace" | "ApplyPatch" | "EditNotebook"
            ),
            Self::Devin => name == "edit",
            Self::Grok => matches!(
                name,
                "edit_file"
                    | "write_file"
                    | "apply_patch"
                    | "str_replace_editor"
                    | "write"
                    | "search_replace"
            ),
            Self::Kiro => matches!(name, "fs_write" | "write" | "edit_file" | "apply_patch"),
            Self::Gemini => matches!(name, "write_file" | "replace"),
            Self::Antigravity(_) => matches!(
                name,
                "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content"
                    | "write_file"
                    | "edit_file"
                    | "sed_file"
                    | "apply_patch"
            ),
        }
    }

    /// Shell calls can edit files too. They run `after_edit` only when the workspace changed.
    fn is_shell_tool(&self, name: &str) -> bool {
        match self {
            Self::ClaudeCode | Self::Codex => name == "Bash",
            Self::OpenCode | Self::Pi | Self::Copilot(_) => name == "bash",
            Self::Antigravity(_) => name == "run_command",
            // Unverified shell tool names, or no tool hooks.
            Self::Gemini
            | Self::OpenHands
            | Self::Kimi
            | Self::Cursor
            | Self::Devin
            | Self::Grok
            | Self::Kiro => false,
        }
    }

    /// Whether the prompt hook can carry Latch context to the model.
    fn has_prompt_context(&self) -> bool {
        !matches!(self, Self::Cursor | Self::Grok)
    }

    fn defers_turn_reports(&self) -> bool {
        matches!(
            self,
            Self::OpenHands | Self::Kimi | Self::Devin | Self::Kiro
        )
    }

    fn requires_prompt_for_stop(&self) -> bool {
        self.defers_turn_reports()
            || matches!(
                self,
                Self::Cursor | Self::Grok | Self::Gemini | Self::Antigravity(_)
            )
    }

    fn turn_key<'a>(&self, event: &'a Event) -> Option<&'a str> {
        match self {
            Self::Codex | Self::OpenCode | Self::Pi | Self::Cursor => {
                event.turn_id.as_deref().filter(|id| !id.is_empty())
            }
            // Claude Code and Copilot pair foreground events by session ID.
            Self::ClaudeCode
            | Self::Copilot(_)
            | Self::OpenHands
            | Self::Kimi
            | Self::Devin
            | Self::Grok
            | Self::Kiro
            | Self::Gemini
            | Self::Antigravity(_) => Some(""),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum AntigravityEvent {
    PreInvocation,
    PreToolUse,
    PostToolUse,
    Stop,
}

impl AntigravityEvent {
    fn parse(value: &std::ffi::OsStr) -> Option<Self> {
        match value.to_str()? {
            "PreInvocation" => Some(Self::PreInvocation),
            "PreToolUse" => Some(Self::PreToolUse),
            "PostToolUse" => Some(Self::PostToolUse),
            "Stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

pub(crate) enum CopilotEvent {
    PromptSubmitted,
    PromptTransformed,
    PreToolUse,
    PostToolUse,
    Stop,
    SessionEnd,
}

impl CopilotEvent {
    fn parse(name: &std::ffi::OsStr) -> Option<Self> {
        match name.to_str()? {
            "userPromptSubmitted" => Some(Self::PromptSubmitted),
            "userPromptTransformed" => Some(Self::PromptTransformed),
            "preToolUse" => Some(Self::PreToolUse),
            "postToolUse" => Some(Self::PostToolUse),
            "agentStop" => Some(Self::Stop),
            "sessionEnd" => Some(Self::SessionEnd),
            _ => None,
        }
    }

    fn read(&self, input: impl io::Read) -> io::Result<Event> {
        let payload: CopilotInput = serde_json::from_reader(input)?;
        let kind = match self {
            Self::PromptSubmitted => {
                if payload
                    .prompt
                    .as_deref()
                    .is_some_and(|prompt| prompt.starts_with(FOLLOW_UP_INTRO))
                {
                    EventKind::ContinuationPrompt
                } else {
                    EventKind::UserPromptSubmit
                }
            }
            Self::PromptTransformed => EventKind::PromptTransformed {
                prompt: payload
                    .transformed_prompt
                    .ok_or_else(|| io::Error::other("missing transformedPrompt"))?,
            },
            Self::PreToolUse | Self::PostToolUse => {
                let tool_name = payload
                    .tool_name
                    .ok_or_else(|| io::Error::other("missing toolName"))?;
                match self {
                    Self::PreToolUse => EventKind::PreToolUse { tool_name },
                    _ => EventKind::PostToolUse { tool_name },
                }
            }
            Self::Stop => EventKind::Stop {
                stop_hook_active: payload.stop_hook_active,
                extension_can_continue: false,
            },
            Self::SessionEnd => EventKind::SessionEnd,
        };
        Ok(Event {
            session_id: payload.session_id,
            cwd: payload.cwd,
            turn_id: None,
            agent_id: None,
            tool_use_id: payload.tool_use_id,
            tool_args: payload.tool_args,
            kind,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotInput {
    session_id: String,
    cwd: PathBuf,
    prompt: Option<String>,
    transformed_prompt: Option<String>,
    tool_name: Option<String>,
    tool_args: Option<Value>,
    #[serde(alias = "toolCallId")]
    tool_use_id: Option<String>,
    #[serde(default, alias = "stop_hook_active")]
    stop_hook_active: Option<bool>,
}

#[derive(Deserialize)]
struct Event {
    session_id: String,
    turn_id: Option<String>,
    cwd: PathBuf,
    agent_id: Option<String>,
    #[serde(alias = "tool_call_id")]
    tool_use_id: Option<String>,
    #[serde(alias = "tool_input")]
    tool_args: Option<Value>,
    #[serde(flatten)]
    kind: EventKind,
}

#[derive(Deserialize)]
#[serde(tag = "hook_event_name")]
enum EventKind {
    #[serde(
        alias = "promptSubmit",
        alias = "userPromptSubmit",
        alias = "PromptSubmit"
    )]
    UserPromptSubmit,
    #[serde(skip_deserializing)]
    ContinuationPrompt,
    #[serde(skip_deserializing)]
    ModelInvocation {
        first: bool,
    },
    #[serde(skip_deserializing)]
    Ignore,
    PromptTransformed {
        prompt: String,
    },
    #[serde(alias = "agentStop", alias = "AgentStop")]
    Stop {
        #[serde(default)]
        stop_hook_active: Option<bool>,
        #[serde(default)]
        extension_can_continue: bool,
    },
    PreToolUse {
        tool_name: String,
    },
    PostToolUse {
        tool_name: String,
    },
    Interrupt,
    SessionEnd,
    StopFailure,
}

pub(crate) fn dispatch(harness: Harness) -> ExitCode {
    let event = match harness.read_event(io::stdin().lock()) {
        Ok(event) => event,
        Err(error) => {
            eprintln!("latch: {error}");
            return invalid_input(&harness);
        }
    };
    if let Some(home) = harness.home() {
        output::prune_state_if_due(
            &home.join("latch"),
            &["baselines-v1", "pending-v1", activity::DIRECTORY],
        );
    }
    let reply = handle(&harness, event);
    respond(&harness, reply)
}

/// What a hook tells its harness, independent of the harness's reply format.
enum Reply {
    /// Leaves the host's own flow unchanged. PreToolUse always replies this way, which leaves
    /// approval to the host's permission flow; an Antigravity "allow" would auto-approve the tool.
    None,
    /// Context for the model at the start of a turn. For Copilot, the transformed prompt carrying it.
    Context(String),
    EditFeedback(String),
    /// A follow-up that keeps the turn going to address a turn-end failure.
    Continue(String),
    /// A turn-end report that lets the turn finish.
    Report(String),
}

/// Encodes a reply in the harness's stdout, stderr, and exit-code contract.
fn respond(harness: &Harness, reply: Reply) -> ExitCode {
    let response = match (harness, reply) {
        // Kimi continues on a blocking exit. Copilot renders stderr from a stop-hook exit 2
        // as a warning without continuing.
        (Harness::Kimi, Reply::Continue(message))
        | (Harness::Copilot(_), Reply::Report(message)) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
        (Harness::OpenCode | Harness::Pi, Reply::Continue(reason)) => {
            json!({ "systemMessage": reason, "continue": true })
        }
        // In-process extensions take text from stdout and attach it through their native API.
        // Kimi and Kiro also read plain text.
        (Harness::OpenCode | Harness::Pi | Harness::Kimi | Harness::Kiro, reply) => {
            let text = match reply {
                Reply::None => String::new(),
                Reply::Context(text)
                | Reply::EditFeedback(text)
                | Reply::Continue(text)
                | Reply::Report(text) => text,
            };
            return write_stdout(text.as_bytes());
        }
        (_, Reply::None) => json!({}),
        (Harness::Copilot(_), Reply::Context(prompt)) => {
            json!({ "modifiedTransformedPrompt": prompt })
        }
        (Harness::OpenHands, Reply::Context(message)) => json!({ "additionalContext": message }),
        (Harness::Gemini, Reply::Context(message)) => context_response("BeforeAgent", message),
        (Harness::Antigravity(_), Reply::Context(message)) => {
            json!({ "injectSteps": [{ "ephemeralMessage": message }] })
        }
        (_, Reply::Context(message)) => context_response("UserPromptSubmit", message),
        (Harness::Copilot(_), Reply::EditFeedback(message)) => {
            json!({ "additionalContext": message })
        }
        (Harness::Cursor, Reply::EditFeedback(message)) => {
            json!({ "additional_context": message })
        }
        (Harness::Gemini, Reply::EditFeedback(message)) => context_response("AfterTool", message),
        (_, Reply::EditFeedback(message)) => context_response("PostToolUse", message),
        (Harness::ClaudeCode, Reply::Continue(reason)) => context_response("Stop", reason),
        (Harness::Cursor, Reply::Continue(reason)) => json!({ "followup_message": reason }),
        (Harness::OpenHands | Harness::Gemini, Reply::Continue(reason)) => {
            json!({ "decision": "deny", "reason": reason })
        }
        (Harness::Antigravity(_), Reply::Continue(reason)) => {
            json!({ "decision": "continue", "reason": reason })
        }
        (_, Reply::Continue(reason)) => json!({ "decision": "block", "reason": reason }),
        // Reports stay in hook stderr so Stop lets the agent finish.
        (Harness::Cursor | Harness::Grok | Harness::Antigravity(_), Reply::Report(message)) => {
            eprintln!("{message}");
            json!({})
        }
        (_, Reply::Report(message)) => json!({ "systemMessage": message }),
    };
    write_stdout(format!("{response}\n").as_bytes())
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    match io::stdout().lock().write_all(bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn invalid_input(harness: &Harness) -> ExitCode {
    if matches!(harness, Harness::Antigravity(AntigravityEvent::PreToolUse)) {
        let _ = writeln!(io::stdout().lock(), "{{}}");
    }
    if matches!(
        harness,
        Harness::Copilot(CopilotEvent::PreToolUse)
            | Harness::Cursor
            | Harness::Kiro
            | Harness::Devin
            | Harness::Grok
            | Harness::Gemini
            | Harness::Antigravity(_)
    ) {
        // An invalid host event must not deny an edit or prompt.
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn handle(harness: &Harness, mut event: Event) -> Reply {
    if event.agent_id.is_some() {
        return Reply::None;
    }
    // Config, state keys, and commands all use the project root, not a subdirectory cwd.
    let (project, unprompted) = resolve_project(harness, &event);
    event.cwd = project;
    let record = pending_path(harness, &event).map(|path| path.with_extension("config"));
    // Only the Claude Code plugin shows a session's activity.
    let activity = match harness {
        Harness::ClaudeCode => Activity::of(harness.home(), &event.session_id),
        _ => Activity::default(),
    };
    let session = SessionFiles {
        record: record.as_deref(),
        activity: &activity,
    };
    let state = state_path(harness, &event);
    let continuation = match harness {
        Harness::Copilot(_) => state.as_ref().map(|path| path.with_extension("continued")),
        _ => None,
    };
    let edits = state.as_deref().map(|path| path.with_extension("edits"));
    // Holds the turn baseline after a continuation so the next Stop can recheck the repair.
    // It is keyed by session because Cursor starts a new generation for the follow-up.
    let recheck = pending_path(harness, &event).map(|path| path.with_extension("recheck"));
    match event.kind {
        EventKind::ContinuationPrompt
            if matches!(harness, Harness::Cursor | Harness::Gemini)
                || continuation.as_ref().is_some_and(|path| path.exists()) =>
        {
            Reply::None
        }
        EventKind::ContinuationPrompt | EventKind::UserPromptSubmit => {
            status::observe(&event.cwd);
            for path in [&continuation, &recheck].into_iter().flatten() {
                let _ = fs::remove_file(path);
            }
            clear_edit_baselines(edits.as_deref());
            if let Some(path) = state {
                if matches!(harness, Harness::Kimi) {
                    // Print mode can exit before Stop claims the previous workspace snapshot.
                    // A stored null is an unknown baseline, as in Stop.
                    if let Some(baseline) = take::<Option<Baseline>>(&path)
                        && let Some(feedback) = check_workspace(
                            &event.cwd,
                            HookName::TurnEnd,
                            baseline,
                            None,
                            &session,
                            false,
                            &mut None,
                        )
                    {
                        defer_report(harness, &event, feedback.message);
                    }
                } else {
                    let _ = fs::remove_file(&path);
                }
                let result = if harness.requires_prompt_for_stop() {
                    // These hosts can emit Stop for internal sessions with no user prompt.
                    store(&path, &turn_baseline(&event.cwd))
                } else {
                    capture(&event.cwd, &path)
                };
                if let Err(error) = result {
                    eprintln!("latch: could not save workspace baseline: {error}");
                }
            }
            record_config(record.as_deref(), &event.cwd);
            activity.prompt(&event.cwd);
            // Copilot's submission hook captures the baseline. Its transformation hook
            // runs separately and is the hook that can deliver model-facing text.
            if matches!(harness, Harness::Copilot(_)) {
                return Reply::None;
            }
            let reports = if harness.defers_turn_reports() {
                take_deferred_reports(harness, &event)
            } else {
                take_pending(harness, &event)
            };
            with_hint(harness, &event, reports).map_or(Reply::None, Reply::Context)
        }
        EventKind::Ignore => Reply::None,
        EventKind::ModelInvocation { first } => {
            // Antigravity's native continuation resumes at a nonzero model invocation.
            // Only a new user turn may create a baseline, even if Stop has already claimed it.
            if first {
                status::observe(&event.cwd);
                clear_edit_baselines(edits.as_deref());
                if let Some(path) = &recheck {
                    let _ = fs::remove_file(path);
                }
                if let Some(path) = state
                    && let Err(error) = store(&path, &turn_baseline(&event.cwd))
                {
                    eprintln!("latch: could not save workspace baseline: {error}");
                }
                record_config(record.as_deref(), &event.cwd);
            }
            let reports = take_deferred_reports(harness, &event);
            let reports = if first {
                with_hint(harness, &event, reports)
            } else {
                reports
            };
            reports.map_or(Reply::None, Reply::Context)
        }
        EventKind::PromptTransformed { ref prompt } => {
            with_hint(harness, &event, take_pending(harness, &event))
                .map_or(Reply::None, |report| {
                    Reply::Context(format!("{prompt}\n\n{report}"))
                })
        }
        EventKind::PreToolUse { ref tool_name }
            if harness.is_edit_tool(tool_name, event.tool_args.as_ref())
                || harness.is_shell_tool(tool_name) =>
        {
            let shell = !harness.is_edit_tool(tool_name, event.tool_args.as_ref());
            if let Some(path) = edits
                .as_deref()
                .and_then(|dir| edit_path(dir, &event, tool_name))
                && let Err(error) = capture_edit(&event.cwd, &path, shell)
            {
                eprintln!("latch: could not save edit baseline: {error}");
            }
            Reply::None
        }
        EventKind::PostToolUse { ref tool_name }
            if harness.is_edit_tool(tool_name, event.tool_args.as_ref())
                || harness.is_shell_tool(tool_name) =>
        {
            let shell = !harness.is_edit_tool(tool_name, event.tool_args.as_ref());
            let baseline = edits
                .as_deref()
                .and_then(|dir| edit_path(dir, &event, tool_name))
                .and_then(|path| take::<Option<Baseline>>(&path))
                .flatten();
            match check_workspace(
                &event.cwd,
                HookName::AfterEdit,
                baseline,
                None,
                &session,
                shell,
                &mut None,
            ) {
                Some(feedback)
                    if matches!(harness, Harness::OpenHands | Harness::Antigravity(_)) =>
                {
                    defer_report(harness, &event, feedback.message);
                    Reply::None
                }
                Some(feedback) => Reply::EditFeedback(feedback.message),
                None => Reply::None,
            }
        }
        EventKind::PreToolUse { .. } | EventKind::PostToolUse { .. } => Reply::None,
        EventKind::Interrupt | EventKind::SessionEnd | EventKind::StopFailure => {
            for path in [&continuation, &recheck, &state].into_iter().flatten() {
                let _ = fs::remove_file(path);
            }
            clear_edit_baselines(edits.as_deref());
            Reply::None
        }
        EventKind::Stop {
            stop_hook_active,
            extension_can_continue,
        } => {
            let rechecking = recheck.as_deref().is_some_and(Path::exists);
            // Without a pending recheck, a repeated Stop is either Latch's own continuation
            // or a different hook keeping this turn open after its first stop.
            if !rechecking
                && (stop_hook_active == Some(true)
                    || continuation.as_ref().is_some_and(|path| path.exists()))
            {
                return Reply::None;
            }
            clear_edit_baselines(edits.as_deref());
            let claim = if rechecking {
                recheck.as_deref()
            } else if matches!(harness, Harness::Kimi) {
                state.as_deref()
            } else {
                None
            };
            let baseline = if let Some(path) = claim {
                let Some(baseline) = read::<Option<Baseline>>(path) else {
                    return Reply::None;
                };
                baseline
            } else if harness.requires_prompt_for_stop() {
                let Some(baseline) = state.as_deref().and_then(take::<Option<Baseline>>) else {
                    return Reply::None;
                };
                baseline
            } else {
                state.as_deref().and_then(take)
            };
            let retained = baseline.clone();
            // Hosts that accept a Stop without a prompt can send more than one per prompt, such
            // as after background work. Each one checks what changed since the last.
            let repeats = !harness.requires_prompt_for_stop();
            let mut latest = (repeats && baseline.is_none())
                .then(|| turn_baseline(&event.cwd))
                .flatten();
            let feedback = check_workspace(
                &event.cwd,
                HookName::TurnEnd,
                baseline,
                claim,
                &session,
                false,
                &mut latest,
            );
            // Saved only now, so a Stop the harness cut short leaves its changes unchecked.
            if repeats
                && latest.is_some()
                && let Some(path) = &state
                && let Err(error) = store(path, &latest)
            {
                eprintln!("latch: could not save workspace baseline: {error}");
            }
            let Some(feedback) = with_unprompted(feedback, unprompted.as_deref()) else {
                return Reply::None;
            };
            // Native Stop control is bounded only on hosts that supply the active-stop flag.
            // OpenHands and Kimi consume a foreground prompt marker before reaching this point.
            // A recheck after the one continuation always reports.
            if feedback.continue_once
                && !rechecking
                && (stop_hook_active == Some(false)
                    || matches!(harness, Harness::OpenHands | Harness::Kimi))
            {
                let continues = match harness {
                    Harness::Devin | Harness::Kiro => false,
                    Harness::OpenCode => extension_can_continue,
                    // Older Copilot builds can omit the active flag on the follow-up Stop.
                    Harness::Copilot(_) => continuation
                        .as_ref()
                        .is_some_and(|path| store(path, &true).is_ok()),
                    Harness::Codex
                    | Harness::ClaudeCode
                    | Harness::Pi
                    | Harness::OpenHands
                    | Harness::Kimi
                    | Harness::Cursor
                    | Harness::Grok
                    | Harness::Gemini
                    | Harness::Antigravity(_) => true,
                };
                if continues {
                    // The extensions end the turn after continuing and send no second Stop.
                    if !matches!(harness, Harness::OpenCode | Harness::Pi)
                        && let Some(path) = &recheck
                        && let Err(error) = store(path, &retained)
                    {
                        eprintln!("latch: could not save the turn baseline for a recheck: {error}");
                    }
                    return Reply::Continue(format!("{FOLLOW_UP_INTRO}\n\n{}", feedback.message));
                }
            }
            if harness.defers_turn_reports() {
                defer_report(harness, &event, feedback.message);
                return Reply::None;
            }
            if feedback.failed && matches!(harness, Harness::Antigravity(_)) {
                defer_report(harness, &event, feedback.message.clone());
            }
            // Pi commits the report directly to conversation history at turn end. Cursor and
            // Grok keep it in hook stderr, and Antigravity deferred it above.
            if feedback.failed
                && !matches!(
                    harness,
                    Harness::Pi | Harness::Cursor | Harness::Grok | Harness::Antigravity(_)
                )
                && let Some(path) = pending_path(harness, &event)
                && let Err(error) = store(&path, &feedback.message)
            {
                eprintln!("latch: could not save failure for the next prompt: {error}");
            }
            Reply::Report(feedback.message)
        }
    }
}

/// The project of the latest prompt in each checkout a session has used, oldest first.
#[derive(Default, Deserialize, Serialize)]
struct Projects(Vec<(Option<PathBuf>, PathBuf)>);

/// Resolves the project whose checks apply to an event.
///
/// Only a prompt chooses a project. An agent that changes directory during a turn could
/// otherwise swap the project's checks for a package's, or for a config it just wrote. The
/// second value is the project of a checkout the agent moved to without a prompt there.
fn resolve_project(harness: &Harness, event: &Event) -> (PathBuf, Option<PathBuf>) {
    let fresh = config::project_root(&event.cwd);
    let Some(path) = projects_path(harness, event) else {
        return (fresh, None);
    };
    let mut projects = read::<Projects>(&path).unwrap_or_default();
    let resolved = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let cwd = resolved(&event.cwd);
    let checkout = config::checkout(&cwd).map(Path::to_path_buf);
    let known = projects
        .0
        .iter()
        .position(|(other, root)| {
            *other == checkout && (checkout.is_some() || cwd.starts_with(resolved(root)))
        })
        .filter(|&index| projects.0[index].1.is_dir());
    let prompted = matches!(
        event.kind,
        EventKind::UserPromptSubmit | EventKind::ModelInvocation { first: true }
    );
    if !prompted {
        return match (known, projects.0.last()) {
            (Some(index), _) => (projects.0.swap_remove(index).1, None),
            (None, Some((_, latest))) if latest.is_dir() => (latest.clone(), Some(fresh)),
            // Without a prompt there is nothing to hold the event to.
            (None, _) => (fresh, None),
        };
    }
    // A shell can stay in a package after the turn that entered it. That package's checks
    // still belong to the configured project around it.
    let project = match known.map(|index| projects.0.remove(index).1) {
        Some(root)
            if resolved(&fresh).starts_with(resolved(&root)) && config::is_configured(&root) =>
        {
            root
        }
        _ => fresh,
    };
    projects.0.push((checkout, project.clone()));
    if let Err(error) = store(&path, &projects) {
        eprintln!("latch: could not save the project for this session: {error}");
    }
    (project, None)
}

fn projects_path(harness: &Harness, event: &Event) -> Option<PathBuf> {
    let key = Sha256::digest(event.session_id.as_bytes());
    Some(
        harness
            .home()?
            .join("latch")
            .join("pending-v1")
            .join(format!("{key:x}.projects")),
    )
}

/// Adds a notice when the agent ended its turn in another configured checkout, because
/// silence would read as a pass for the changes made there.
fn with_unprompted(feedback: Option<Feedback>, project: Option<&Path>) -> Option<Feedback> {
    let Some(project) = project.filter(|project| config::is_configured(project)) else {
        return feedback;
    };
    let notice = format!(
        "Latch did not run the checks in {}, because the agent moved there during this turn. They run after a prompt sent from there.",
        project.display()
    );
    Some(match feedback {
        Some(feedback) => Feedback {
            message: format!("{}\n{notice}", feedback.message.trim_end()),
            ..feedback
        },
        None => Feedback {
            message: notice,
            failed: false,
            continue_once: false,
        },
    })
}

fn state_path(harness: &Harness, event: &Event) -> Option<PathBuf> {
    let home = harness.home()?;
    let turn_key = harness.turn_key(event)?;
    let directory = event.cwd.canonicalize().ok()?;
    let mut key = Sha256::new();
    key.update((event.session_id.len() as u64).to_le_bytes());
    key.update(event.session_id.as_bytes());
    key.update((turn_key.len() as u64).to_le_bytes());
    key.update(turn_key.as_bytes());
    key.update(directory.as_os_str().as_encoded_bytes());
    Some(
        home.join("latch")
            .join("baselines-v1")
            .join(format!("{:x}.json", key.finalize())),
    )
}

fn edit_path(directory: &Path, event: &Event, tool_name: &str) -> Option<PathBuf> {
    let mut key = Sha256::new();
    if let Some(id) = event.tool_use_id.as_deref().filter(|id| !id.is_empty()) {
        key.update(b"id");
        key.update(id.as_bytes());
    } else {
        // Some hosts omit the call ID. Pair by tool name and arguments in that case.
        let args = serde_json::to_vec(event.tool_args.as_ref()?).ok()?;
        key.update(b"args");
        key.update(tool_name.as_bytes());
        key.update([0]);
        key.update(args);
    }
    Some(directory.join(format!("{:x}.json", key.finalize())))
}

fn clear_edit_baselines(directory: Option<&Path>) {
    if let Some(directory) = directory {
        let _ = fs::remove_dir_all(directory);
    }
}

fn capture_edit(directory: &Path, path: &Path, shell: bool) -> io::Result<()> {
    // A shell call needs a snapshot even for `always` checks, because only a change runs them.
    if !matches!(config::load_with_source(directory, HookName::AfterEdit), Ok(loaded) if loaded.needs_comparison() || (shell && loaded.entries.is_some()))
    {
        return Ok(());
    }
    let baseline = Baseline::capture(directory).ok();
    let file = write_state(path, &baseline)?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            // Identical calls without IDs can overlap. An ambiguous baseline must never skip a check.
            store(path, &None::<Baseline>)
        }
        Err(error) => Err(error.error),
    }
}

fn pending_path(harness: &Harness, event: &Event) -> Option<PathBuf> {
    let home = harness.home()?;
    let directory = event.cwd.canonicalize().ok()?;
    let mut key = Sha256::new();
    key.update((event.session_id.len() as u64).to_le_bytes());
    key.update(event.session_id.as_bytes());
    key.update(directory.as_os_str().as_encoded_bytes());
    Some(
        home.join("latch")
            .join("pending-v1")
            .join(format!("{:x}.json", key.finalize())),
    )
}

fn take_pending(harness: &Harness, event: &Event) -> Option<String> {
    let path = pending_path(harness, event)?;
    let report = take::<String>(&path)?;
    Some(format!(
        "Latch reported failed checks at the end of the previous turn. The following is command output.\n{report}"
    ))
}

fn defer_report(harness: &Harness, event: &Event, message: String) {
    let Some(path) = pending_path(harness, event) else {
        return;
    };
    let directory = path.with_extension("reports");
    if let Err(error) = (|| -> io::Result<()> {
        // Publish complete reports independently so overlapping tool callbacks cannot overwrite them.
        let file = write_state(&path, &message)?;
        let name = file
            .path()
            .file_name()
            .expect("temporary report has a filename");
        fs::create_dir_all(&directory)?;
        let destination = directory.join(name);
        file.persist_noclobber(destination)?;
        Ok(())
    })() {
        eprintln!("latch: could not save report for the next prompt: {error}");
    }
}

fn take_deferred_reports(harness: &Harness, event: &Event) -> Option<String> {
    let directory = pending_path(harness, event)?.with_extension("reports");
    let mut files: Vec<_> = fs::read_dir(&directory).ok()?.flatten().collect();
    files.sort_by_cached_key(|file| {
        file.metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
    });
    let reports: Vec<_> = files
        .into_iter()
        .filter_map(|file| take::<String>(&file.path()))
        .collect();
    if reports.is_empty() {
        return None;
    }
    Some(format!(
        "Latch reports from previous checks. The following is command output.\n{}",
        reports.join("\n\n")
    ))
}

/// Prepends the once-per-session `agent_hint` to any report for the prompt.
fn with_hint(harness: &Harness, event: &Event, report: Option<String>) -> Option<String> {
    match (session_hint(harness, event), report) {
        (Some(hint), Some(report)) => Some(format!("{hint}\n\n{report}")),
        (hint, report) => hint.or(report),
    }
}

/// Describes the resolved checks once per session and project when `agent_hint` is enabled.
fn session_hint(harness: &Harness, event: &Event) -> Option<String> {
    if !harness.has_prompt_context() {
        return None;
    }
    let marker = pending_path(harness, event)?.with_extension("hint");
    if marker.exists() {
        return None;
    }
    let turn_end = config::load_with_source(&event.cwd, HookName::TurnEnd).ok()?;
    if !turn_end.agent_hint {
        return None;
    }
    let names = |entries: Option<config::HookEntries<config::HookEntry>>| {
        let names: Vec<_> = entries
            .map(config::HookEntries::into_vec)
            .unwrap_or_default()
            .iter()
            .flat_map(|entry| &entry.commands)
            .map(|command| {
                // Quote arguments with spaces so `sh -c '...'` reads as one command.
                let words: Vec<_> = command
                    .iter()
                    .map(|word| match word.contains(char::is_whitespace) {
                        true => format!("'{word}'"),
                        false => word.to_string(),
                    })
                    .collect();
                format!("`{}`", words.join(" "))
            })
            .collect();
        names.join(", ")
    };
    // Kimi has no tool hooks, so `after_edit` never runs there.
    let after_edit = if matches!(harness, Harness::Kimi) {
        String::new()
    } else {
        names(config::load(&event.cwd, HookName::AfterEdit).ok().flatten())
    };
    let at_turn_end = names(turn_end.entries);
    let mut hint = match (after_edit.is_empty(), at_turn_end.is_empty()) {
        (true, true) => return None,
        (false, true) => format!("Latch runs {after_edit} automatically after each file edit."),
        (true, false) => format!("Latch runs {at_turn_end} automatically at the end of the turn."),
        (false, false) => format!(
            "Latch runs {after_edit} automatically after each file edit and {at_turn_end} at the end of the turn."
        ),
    };
    hint.push_str(&format!(
        " No hook output means none failed. Failures arrive as a message starting \"{FAILED}\""
    ));
    // Failures reach the model in the same turn only through edit feedback or a continuation.
    let edit_feedback =
        !after_edit.is_empty() && !matches!(harness, Harness::OpenHands | Harness::Antigravity(_));
    let continues = turn_end.turn_end_feedback == config::TurnEndFeedback::ContinueOnce
        && !matches!(harness, Harness::Devin | Harness::Kiro);
    hint.push_str(if edit_feedback || continues {
        " Do not run them, or Latch's tools, to verify your edits. Running one to investigate an existing failure is fine."
    } else {
        " Turn-end results arrive with the next prompt; run `latch run turn_end` to check now."
    });
    hint.push_str(" Read omitted output with `latch output <path> --grep <text>`.");
    // The marker is claimed atomically so concurrent prompt hooks add the hint once.
    let file = write_state(&marker, &true).ok()?;
    file.persist_noclobber(&marker).ok()?;
    Some(hint)
}

fn context_response(event: &str, message: String) -> Value {
    json!({
        "hookSpecificOutput": { "hookEventName": event, "additionalContext": message }
    })
}

fn capture(directory: &Path, path: &Path) -> io::Result<()> {
    if let Some(baseline) = turn_baseline(directory) {
        store(path, &baseline)?;
    }
    Ok(())
}

fn turn_baseline(directory: &Path) -> Option<Baseline> {
    if !matches!(config::load_with_source(directory, HookName::TurnEnd), Ok(loaded) if loaded.needs_comparison())
    {
        return None;
    }
    // A worktree or a commit may be unavailable. Stop treats a missing snapshot as unknown.
    Baseline::capture(directory).ok()
}

fn record_config(record: Option<&Path>, directory: &Path) {
    let Some(path) = record else { return };
    // A new prompt releases the nested configs held back during the last turn.
    let _ = fs::remove_file(path.with_extension("nested"));
    if let Err(error) = store(path, &config::fingerprint(directory)) {
        eprintln!("latch: could not save the config fingerprint: {error}");
    }
}

/// The checks one event runs, with notices for the nested configs that add none: those held
/// back this turn, and those that are invalid.
struct Plan {
    entries: Vec<config::HookEntry>,
    held: String,
    invalid: String,
    turn_end_feedback: config::TurnEndFeedback,
}

/// Selects the root entries that match the changed paths, then the checks of every nested
/// config directory that contains one. `None` means neither is configured.
///
/// Nested checks need known changed paths, so an unknown comparison runs the root's only.
/// A nested directory whose config changed this turn is held back until the next prompt,
/// and remembered beside `record` so later edits in the turn cannot run it either.
fn plan(
    directory: &Path,
    name: HookName,
    loaded: config::LoadedHook,
    changed: Option<(&Baseline, &[PathBuf])>,
    record: Option<&Path>,
) -> Result<Option<Plan>, config::ConfigError> {
    if loaded.entries.is_none() && loaded.nested.is_none() {
        return Ok(None);
    }
    // Outside Git there is no comparison, so the project is inside the baseline's worktree.
    let project = directory.canonicalize().unwrap_or_default();
    let mut entries: Vec<_> = loaded
        .entries
        .map(config::HookEntries::into_vec)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| {
            !entry.needs_comparison()
                || changed
                    .is_none_or(|(_, paths)| paths.iter().any(|path| entry.filters.matches(path)))
        })
        .filter_map(|entry| match changed {
            Some((baseline, paths)) => entry.with_changed_files(baseline.root(), &project, paths),
            None => Some(entry),
        })
        .collect();
    let (mut held, mut invalid) = (String::new(), String::new());
    if let (Some(allowed), Some((baseline, paths))) = (&loaded.nested, changed) {
        let marker = record.map(|path| path.with_extension("nested"));
        let known: BTreeSet<PathBuf> = marker.as_deref().and_then(read).unwrap_or_default();
        let mut withheld = known.clone();
        let redefined = |package: &Path, path: &Path| {
            let file = project.join(package).join(path);
            let before = file
                .strip_prefix(baseline.root())
                .ok()
                .and_then(|path| baseline.definition(path));
            before != config::definition(path, fs::read(&file).ok().as_deref())
        };
        for (package, paths) in allowed.group(directory, baseline.root(), paths) {
            if paths.iter().any(|path| {
                path.components().count() == 1
                    && config::defines_commands(path)
                    && redefined(&package, path)
            }) {
                withheld.insert(package.clone());
            }
            if withheld.contains(&package) {
                held.push_str(&format!(
                    "Latch config in {} changed during this turn; it applies from the next prompt.\n",
                    package.display()
                ));
            } else {
                match config::load_nested(directory, &package, name, &paths) {
                    Ok(nested) => entries.extend(nested),
                    Err(error) => invalid.push_str(&format!("{INCOMPLETE}: {error}\n")),
                }
            }
        }
        if withheld != known
            && let Some(path) = &marker
            && let Err(error) = store(path, &withheld)
        {
            eprintln!("latch: could not save the held nested configs: {error}");
        }
    }
    Ok(Some(Plan {
        entries,
        held,
        invalid,
        turn_end_feedback: loaded.turn_end_feedback,
    }))
}

fn store(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_state(path, value)?.persist(path)?;
    Ok(())
}

fn write_state(path: &Path, value: &impl Serialize) -> io::Result<tempfile::NamedTempFile> {
    let directory = path.parent().expect("state path has a parent");
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    Ok(file)
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn take<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let value = read(path);
    fs::remove_file(path).ok()?;
    value
}

struct Feedback {
    message: String,
    failed: bool,
    continue_once: bool,
}

/// What one session keeps between hooks.
struct SessionFiles<'a> {
    /// Holds the config fingerprint of the latest prompt.
    record: Option<&'a Path>,
    activity: &'a Activity,
}

/// Runs the checks an event needs. `latest` receives the workspace contents that were compared
/// before the checks ran, when a comparison was possible.
fn check_workspace(
    directory: &Path,
    name: HookName,
    baseline: Option<Baseline>,
    claim: Option<&Path>,
    session: &SessionFiles,
    require_change: bool,
    latest: &mut Option<Baseline>,
) -> Option<Feedback> {
    let SessionFiles { record, activity } = *session;
    let config = config::load_with_source(directory, name);
    let changed = if require_change || matches!(&config, Ok(loaded) if loaded.needs_comparison()) {
        baseline
            .as_ref()
            .and_then(|baseline| baseline.compare(directory).ok())
            .map(|(changed, current)| {
                *latest = Some(current);
                changed
            })
    } else {
        None
    };
    // A shell call that changed nothing, or could not be compared, is not an edit.
    if require_change && changed.as_ref().is_none_or(Vec::is_empty) {
        return None;
    }
    // Kimi may terminate Stop during Git comparison. Keep the snapshot until
    // validation has enough information to proceed, then claim it once.
    if let Some(path) = claim
        && fs::remove_file(path).is_err()
    {
        return None;
    }
    // Config written mid-turn, possibly by the agent, must not run before the user's next prompt.
    if record
        .and_then(read::<String>)
        .is_some_and(|expected| expected != config::fingerprint(directory))
    {
        status::record(directory, name, status::Outcome::ConfigChanged);
        activity.notice(Notice::ConfigChanged);
        return Some(Feedback {
            message: CONFIG_CHANGED.into(),
            failed: false,
            continue_once: false,
        });
    }
    let comparison = baseline.as_ref().zip(changed.as_deref());
    let planned = config.and_then(|loaded| plan(directory, name, loaded, comparison, record));
    let Plan {
        entries,
        held,
        invalid,
        turn_end_feedback,
    } = match planned {
        Ok(Some(plan)) => plan,
        Ok(None) => {
            status::record(directory, name, status::Outcome::NotConfigured);
            let needs_setup = name == HookName::TurnEnd && config::needs_setup(directory);
            if needs_setup {
                activity.notice(Notice::NoChecks);
            }
            return (needs_setup && status::claim_setup_notice(directory)).then(|| Feedback {
                message: NO_CHECKS.into(),
                failed: false,
                continue_once: false,
            });
        }
        Err(error) => {
            status::record(directory, name, status::Outcome::ConfigurationError);
            activity.notice(Notice::ConfigError(error.to_string()));
            return Some(Feedback {
                message: format!("{INCOMPLETE}: {error}"),
                failed: name == HookName::TurnEnd,
                continue_once: false,
            });
        }
    };
    // An invalid nested config fails the turn like an invalid root config, after the other checks.
    let incomplete = !invalid.is_empty() && name == HookName::TurnEnd;
    let notices = format!("{invalid}{held}");
    if !invalid.is_empty() {
        activity.notice(Notice::ConfigError(invalid.trim_end().into()));
    } else if !held.is_empty() {
        activity.notice(Notice::ConfigChanged);
    }
    if entries.is_empty() {
        let outcome = match changed.as_deref() {
            _ if !invalid.is_empty() => status::Outcome::ConfigurationError,
            _ if !held.is_empty() => status::Outcome::ConfigChanged,
            Some([]) => status::Outcome::Unchanged,
            Some(_) => status::Outcome::Filtered,
            None => status::Outcome::NoCommands,
        };
        status::record(directory, name, outcome);
        return (!notices.is_empty()).then(|| Feedback {
            message: notices.trim_end().into(),
            failed: incomplete,
            continue_once: false,
        });
    }
    activity.start(&entries);
    let mut report = run::run(
        directory,
        entries,
        run::Reader::Hook,
        &AtomicBool::new(false),
    );
    if let Some(session) = record.map(known::Session::from_record) {
        report.hide_known(directory, &session);
    }
    activity.finish(directory, &report.results(directory), notices.is_empty());
    let outcome = if report.failed() {
        status::Outcome::Failed
    } else if !invalid.is_empty() {
        status::Outcome::ConfigurationError
    } else if report.has_known_failures() {
        status::Outcome::KnownFailures
    } else if report.command_count() == 0 {
        status::Outcome::NoCommands
    } else {
        status::Outcome::Passed
    };
    status::record(directory, name, outcome);
    let message = format!("{}{notices}", report.message(directory));
    if report.failed() {
        Some(Feedback {
            message: format!("{FAILED}\n{message}"),
            failed: true,
            continue_once: name == HookName::TurnEnd
                && turn_end_feedback == config::TurnEndFeedback::ContinueOnce,
        })
    } else if message.is_empty() {
        None
    } else {
        Some(Feedback {
            message,
            failed: incomplete,
            continue_once: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incomplete_and_malformed_hook_events() {
        // Vary the required fields while starting from a valid native event.
        let absolute = env::temp_dir();
        let valid = json!({
            "cwd": absolute, "session_id": "session", "turn_id": "turn",
            "hook_event_name": "UserPromptSubmit",
        });
        assert!(
            Harness::Codex
                .read_event(valid.to_string().as_bytes())
                .is_ok()
        );
        for (field, value) in [
            ("cwd", json!("relative")),
            ("session_id", json!("")),
            ("turn_id", Value::Null),
        ] {
            let mut payload = valid.clone();
            payload[field] = value;
            let input = payload.to_string();
            let error = Harness::Codex.read_event(input.as_bytes()).err().unwrap();
            assert!(
                error.to_string().contains("requires a session ID"),
                "{error}"
            );
        }
        let error = Harness::ClaudeCode.read_event(&b"{"[..]).err().unwrap();
        assert!(
            error.to_string().starts_with("invalid hook input:"),
            "{error}"
        );
    }

    #[test]
    fn copilot_requires_event_specific_fields() {
        let input = json!({"cwd": env::temp_dir(), "sessionId": "session"}).to_string();
        for (event, expected) in [
            (CopilotEvent::PreToolUse, "missing toolName"),
            (CopilotEvent::PromptTransformed, "missing transformedPrompt"),
        ] {
            let error = Harness::Copilot(event)
                .read_event(input.as_bytes())
                .err()
                .unwrap();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
