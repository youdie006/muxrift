//! Background Claude mail delivery through asyncRewake command hooks.

use std::{
    env, io, thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use muxrift::{liveness, store::WAKE_LIMIT};
use serde::Deserialize;

use crate::hook_common;

#[derive(Debug, Deserialize)]
struct HookInput {
    session_id: String,
    hook_event_name: String,
}

/// Wait for mail in an interactive terminal; true is the sole hook wake path.
///
/// # Errors
/// Returns an error for invalid input, storage or output failures.
pub fn run() -> Result<bool> {
    if env::var("CLAUDE_CODE_ENTRYPOINT").as_deref() != Ok("cli") {
        return Ok(false);
    }
    let input: HookInput =
        serde_json::from_reader(io::stdin().lock()).context("invalid Claude hook input")?;
    ensure!(
        matches!(
            input.hook_event_name.as_str(),
            "SessionStart" | "UserPromptSubmit" | "Stop"
        ),
        "unsupported Claude Watch input event"
    );
    let (pid, start) = liveness::current().unwrap_or((0, 0));
    if !liveness::alive(pid, start) {
        return Ok(false);
    }
    let (store, _) = hook_common::store(false)?;
    let Some(_lock) = store.watch_lock(&input.session_id)? else {
        return Ok(false);
    };
    let began = Instant::now();
    let mut existed = store.session(&input.session_id)?.is_some();
    loop {
        // Let the synchronous handler for the same event deliver first.
        thread::sleep(Duration::from_secs(1));
        if !liveness::alive(pid, start) {
            return Ok(false);
        }
        let Some(session) = store.session(&input.session_id)? else {
            if existed || began.elapsed() >= Duration::from_secs(10) {
                return Ok(false);
            }
            continue;
        };
        existed = true;
        if session.ended || (session.pid, session.start) != (pid, start) {
            return Ok(false);
        }
        if session.wake_count >= WAKE_LIMIT {
            continue;
        }
        if hook_common::deliver(
            &store,
            &session.sid,
            Utc::now(),
            Ok,
            &mut io::stderr().lock(),
        )? {
            // The mail is confirmed: a failed count must not turn the wake into a silent loss.
            let _ = store.record_wake(&session.sid);
            return Ok(true);
        }
    }
}
