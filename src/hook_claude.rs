//! Claude Code registration and mail delivery at documented hook boundaries.

use std::{io, path::PathBuf};

use anyhow::{ensure, Context, Result};
use muxrift::{
    liveness,
    store::{Session, Tool},
};
use serde::{Deserialize, Serialize};

use crate::hook_common;

#[derive(Debug, Deserialize)]
struct HookInput {
    session_id: String,
    cwd: PathBuf,
    hook_event_name: String,
    #[serde(default)]
    stop_hook_active: bool,
    prompt: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdditionalContext<'a> {
    hook_event_name: &'a str,
    additional_context: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum HookOutput<'a> {
    Context {
        #[serde(rename = "hookSpecificOutput")]
        context: AdditionalContext<'a>,
    },
    Stop {
        decision: &'static str,
        reason: String,
    },
}

/// Handle one hook invocation; the caller reports errors without failing hooks.
///
/// # Errors
/// Returns an error for invalid arguments, input, storage or output failures.
pub fn run(tool: Option<&str>, event: Option<&str>) -> Result<()> {
    ensure!(tool == Some("claude"), "hook requires --tool claude");
    let event = event.context("hook requires --event")?;
    ensure!(
        matches!(
            event,
            "SessionStart" | "UserPromptSubmit" | "Stop" | "SessionEnd"
        ),
        "unsupported Claude hook event"
    );
    let (store, now) = hook_common::store(event != "SessionEnd")?;

    let input: HookInput =
        serde_json::from_reader(io::stdin().lock()).context("invalid Claude hook input")?;
    ensure!(
        input.hook_event_name == event,
        "hook event does not match input"
    );
    ensure!(!input.cwd.as_os_str().is_empty(), "cwd must not be empty");
    let sessions = store.sessions()?;
    let known = sessions
        .iter()
        .find(|session| session.sid == input.session_id);
    let mut session = known.cloned().unwrap_or_else(|| Session {
        sid: input.session_id.clone(),
        tool: Tool::Claude,
        project: hook_common::project(&input.cwd),
        cwd: input.cwd,
        pid: 0,
        start: 0,
        codex_home: None,
        started_at: now.to_rfc3339(),
        last_seen: String::new(),
        wake_count: 0,
        ended: false,
    });
    if known.is_none() || event == "SessionStart" {
        (session.pid, session.start) = liveness::current().unwrap_or((0, 0));
        session.ended = false;
    }
    if known.is_none() || matches!(event, "SessionStart" | "SessionEnd") {
        session.last_seen = now.to_rfc3339();
        session.ended |= event == "SessionEnd";
        store.register(&session)?;
    } else if let Err(error) = store.touch(&session.sid, now) {
        crate::hook_error(&format!("{error:#}"));
    }
    if event == "UserPromptSubmit"
        && !input
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.starts_with("<task-notification>"))
    {
        store.reset_wakes(&session.sid)?;
    }

    if event == "SessionEnd" {
        return Ok(());
    }
    if event == "Stop" && (input.stop_hook_active || session.ended) {
        return Ok(());
    }
    hook_common::deliver(
        &store,
        &session.sid,
        now,
        |batch| {
            let response = if event == "Stop" {
                HookOutput::Stop {
                    decision: "block",
                    reason: batch,
                }
            } else {
                HookOutput::Context {
                    context: AdditionalContext {
                        hook_event_name: event,
                        additional_context: batch,
                    },
                }
            };
            Ok(serde_json::to_string(&response)?)
        },
        &mut io::stdout().lock(),
    )?;
    Ok(())
}
