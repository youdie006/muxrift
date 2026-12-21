//! Shared hook state, project lookup and peer batch rendering.

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use muxrift::{
    envelope,
    store::{Mail, Session, Store, Tool},
};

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
