//! Codex registration, pickup detection and fallback Stop delivery.

use std::{
    env,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{ensure, Context, Result};
use muxrift::{
    codex, liveness,
    store::{MailState, Session, Tool},
};
use serde::{Deserialize, Serialize};

use crate::hook_common;

#[derive(Debug, Deserialize)]
struct HookInput {
    session_id: String,
    cwd: PathBuf,
    hook_event_name: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    stop_hook_active: bool,
}

#[derive(Debug, Serialize)]
struct StopOutput {
    decision: &'static str,
    reason: String,
}

/// Handle one invocation; the caller reports errors without failing hooks.
///
/// # Errors
/// Returns an error for invalid input, arguments, storage or output failures.
pub fn run(event: Option<&str>) -> Result<()> {
    let event = event.context("hook requires --event")?;
    ensure!(
        matches!(event, "SessionStart" | "UserPromptSubmit" | "Stop"),
        "unsupported Codex hook event"
    );
    let (store, now) = hook_common::store(true)?;
    let input: HookInput =
        serde_json::from_reader(io::stdin().lock()).context("invalid Codex hook input")?;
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
        tool: Tool::Codex,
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
        session.tool = Tool::Codex;
        session.codex_home = Some(match env::var_os("CODEX_HOME") {
            Some(home) => PathBuf::from(home),
            None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?).join(".codex"),
        });
        (session.pid, session.start) = liveness::current().unwrap_or((0, 0));
        session.ended = false;
        session.last_seen = now.to_rfc3339();
        store.register(&session)?;
    } else if let Err(error) = store.touch(&session.sid, now) {
        crate::hook_error(&format!("{error:#}"));
    }
    if event == "SessionStart" {
        let context = hook_common::context(event, hook_common::INTRO);
        writeln!(io::stdout().lock(), "{context}")?;
        return Ok(());
    }
    if event == "UserPromptSubmit" {
        return codex::pickup(&store, &session.sid, &input.prompt);
    }
    if event != "Stop" || input.stop_hook_active || session.ended {
        return Ok(());
    }
    let mail = store.claim(&session.sid, now)?;
    if mail.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = mail.iter().map(|mail| mail.id.clone()).collect();
    let response = StopOutput {
        decision: "block",
        reason: hook_common::batch(mail, &sessions, now),
    };
    let line = serde_json::to_string(&response)?;
    let mut stdout = io::stdout().lock();
    if let Err(error) = writeln!(stdout, "{line}").and_then(|()| stdout.flush()) {
        store.release(&session.sid, &ids, now)?;
        return Err(error.into());
    }
    store.confirm(&session.sid, &ids, now)?;
    // Stop reasons reach the model in this continuation, without a prompt hook.
    for id in ids {
        store.mark(&id, MailState::PickedUp, now)?;
    }
    Ok(())
}
