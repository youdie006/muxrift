//! Shared hook state, project lookup and peer batch rendering.

use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use muxrift::{
    envelope,
    store::{Mail, Session, Store, Tool},
};

/// What a starting session is told, so its agent knows the command exists.
pub const INTRO: &str = "Other Claude Code and Codex sessions on this machine can be reached with the shell command `muxrift`: `muxrift ls` lists them by project folder (Codex sessions too, which ListAgents does not show), and `muxrift send <project> \"<message>\"` sends to one. A reply is delivered to you when it arrives; do not wait or poll for it. The user installed this so that sessions can ask and answer each other: when one asks you something, answer it with the reply command in its message.";

/// Hook output that adds context for the model, in the form Claude Code and Codex share.
pub fn context(event: &str, text: &str) -> String {
    serde_json::json!({
        "hookSpecificOutput": {"hookEventName": event, "additionalContext": text}
    })
    .to_string()
}

pub fn store(sweep: bool) -> Result<(Store, DateTime<Utc>)> {
    let home = match env::var_os("MUXRIFT_HOME") {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?)
            .join(".local/share/muxrift"),
    };
    let store = Store::open(&home)?;
    let now = Utc::now();
    if sweep {
        store.sweep(now)?;
    }
    Ok((store, now))
}

pub fn batch(mail: Vec<Mail>, sessions: &[Session], now: DateTime<Utc>) -> String {
    let items: Vec<_> = mail
        .into_iter()
        .map(|mail| {
            let sender = sessions
                .iter()
                .find(|session| session.sid == mail.from)
                .cloned()
                .unwrap_or_else(|| Session {
                    sid: mail.from.clone(),
                    tool: Tool::Claude,
                    project: "unknown".into(),
                    cwd: PathBuf::new(),
                    pid: 0,
                    start: 0,
                    codex_home: None,
                    started_at: now.to_rfc3339(),
                    last_seen: String::new(),
                    wake_count: 0,
                    ended: false,
                });
            (mail, sender)
        })
        .collect();
    envelope::batch(&items)
}

pub fn project(cwd: &Path) -> String {
    let toplevel = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|path| PathBuf::from(path.trim_end_matches(['\r', '\n'])));
    toplevel
        .as_deref()
        .unwrap_or(cwd)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Claim, bound, render, flush and confirm a Claude batch, releasing on output failure.
pub fn deliver(
    store: &Store,
    sid: &str,
    now: DateTime<Utc>,
    render: impl FnOnce(String) -> Result<String>,
    output: &mut impl Write,
) -> Result<bool> {
    let mail = store.claim(sid, now)?;
    if mail.is_empty() {
        return Ok(false);
    }
    let sessions = store.sessions()?;
    let mut count = 0;
    let mut text = String::new();
    for end in 1..=mail.len() {
        let candidate = batch(mail[..end].to_vec(), &sessions, now);
        let oversized = candidate.chars().count() >= 9000;
        if oversized && count != 0 {
            break;
        }
        count = end;
        text = candidate;
        // Drain legacy oversized mail once so it cannot block the target's queue.
        if oversized {
            break;
        }
    }
    let deferred: Vec<_> = mail[count..].iter().map(|mail| mail.id.clone()).collect();
    store.release(sid, &deferred, now)?;
    let ids: Vec<_> = mail[..count].iter().map(|mail| mail.id.clone()).collect();
    let result = (|| {
        let text = render(text)?;
        writeln!(output, "{text}")?;
        output.flush()?;
        Ok(())
    })();
    if let Err(error) = result {
        store.release(sid, &ids, now)?;
        return Err(error);
    }
    store.confirm(sid, &ids, now)?;
    Ok(true)
}
