//! Delivery through the official Codex queue command.

use std::{
    collections::HashSet,
    env,
    io::Read,
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;

use crate::{
    envelope,
    store::{LogEvent, Mail, MailState, Session, Store, Tool},
};

const QUEUE_TIMEOUT: Duration = Duration::from_secs(30);

/// Result of an attempted Codex handoff.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Handed to Codex, awaiting prompt pickup.
    Queued,
    /// A previous handoff is still awaiting pickup.
    Refused(String),
}

/// Hand a retained message to the target's Codex queue.
///
/// # Errors
/// Returns an error for storage or Codex command failures.
pub fn deliver(session: &Session, mail: &Mail, append: bool) -> Result<Delivery> {
    ensure!(session.tool == Tool::Codex, "target is not a Codex session");
    ensure!(mail.to_sid == session.sid, "mail does not belong to target");
    let codex_home = session
        .codex_home
        .as_ref()
        .context("target has no recorded CODEX_HOME")?;
    let home = match env::var_os("MUXRIFT_HOME") {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?)
            .join(".local/share/muxrift"),
    };
    let store = Store::open(&home)?;
    let _lock = store.codex_lock(&session.sid)?;
    if !append {
        if let Some(pending) = pending(&store, &session.sid)?.first() {
            let id8: String = pending.id.chars().take(8).collect();
            let sid8: String = session.sid.chars().take(8).collect();
            return Ok(Delivery::Refused(format!(
                "target {sid8} has queued mail {id8} awaiting pickup; use --append to queue another"
            )));
        }
    }
    let sender = store
        .sessions()?
        .into_iter()
        .find(|sender| sender.sid == mail.from)
        .unwrap_or_else(|| Session {
            sid: mail.from.clone(),
            tool: Tool::Claude,
            project: "unknown".into(),
            cwd: PathBuf::new(),
            pid: 0,
            start: 0,
            codex_home: None,
            started_at: mail.sent.clone(),
            last_seen: String::new(),
            wake_count: 0,
            ended: false,
        });
    let now = Utc::now();
    let claimed = store.claim(&session.sid, now)?;
    let others: Vec<_> = claimed
        .iter()
        .filter(|item| item.id != mail.id)
        .map(|item| item.id.clone())
        .collect();
    store.release(&session.sid, &others, now)?;
    ensure!(
        claimed.iter().any(|item| item.id == mail.id),
        "mail {} is not queued for target {}",
        mail.id,
        session.sid
    );
    let ids = [mail.id.clone()];
    let output = run_queue(
        Command::new("codex")
            .args([
                "queue",
                "--thread",
                &session.sid,
                "--message",
                &envelope::batch(&[(mail.clone(), sender)]),
            ])
            .env("CODEX_HOME", codex_home)
            .stdin(Stdio::null()),
    );
    match output {
        Ok((status, _)) if status.success() => {
            store.confirm(&session.sid, &ids, Utc::now())?;
            Ok(Delivery::Queued)
        }
        Ok((_, stderr)) => {
            store.release(&session.sid, &ids, Utc::now())?;
            let stderr = String::from_utf8_lossy(&stderr);
            let first = stderr
                .lines()
                .next()
                .filter(|line| !line.is_empty())
                .unwrap_or("codex queue exited unsuccessfully");
            bail!("codex queue for {}: {first}", session.sid)
        }
        Err(error) => {
            store.release(&session.sid, &ids, Utc::now())?;
            let context = format!("cannot run codex queue for {}: {error}", session.sid);
            Err(error).context(context)
        }
    }
}

fn queue_timeout() -> Duration {
    #[cfg(test)]
    if let Ok(millis) = env::var("MUXRIFT_TEST_CODEX_TIMEOUT_MS") {
        if let Ok(millis) = millis.parse() {
            return Duration::from_millis(millis);
        }
    }
    QUEUE_TIMEOUT
}

fn run_queue(command: &mut Command) -> Result<(ExitStatus, Vec<u8>)> {
    let timeout = queue_timeout();
    let started = Instant::now();
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stderr = child.stderr.take().expect("stderr is configured as piped");
    let (sender, receiver) = mpsc::channel();
    // Drain diagnostics while polling so a full pipe cannot stall the child.
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stderr.read_to_end(&mut bytes).map(|_| bytes);
        let _ = sender.send(result);
    });
    let result = (|| loop {
        if let Some(status) = child.try_wait()? {
            let remaining = timeout.saturating_sub(started.elapsed());
            return match receiver.recv_timeout(remaining) {
                Ok(stderr) => Ok((status, stderr?)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    bail!("codex queue timed out after {timeout:?}")
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("cannot collect codex queue diagnostics")
                }
            };
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        ensure!(
            !remaining.is_zero(),
            "codex queue timed out after {timeout:?}"
        );
        thread::sleep(remaining.min(Duration::from_millis(10)));
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// Record prompt pickup of every pending envelope id belonging to this target.
/// Repeated markers or prompts do not create duplicate pickup events.
///
/// # Errors
/// Returns an error for invalid target ids or failed ledger reads and writes.
pub fn pickup(store: &Store, sid: &str, prompt: &str) -> Result<()> {
    let _lock = store.codex_lock(sid)?;
    let ids: HashSet<_> = prompt
        .lines()
        .filter_map(|line| line.strip_prefix("[from "))
        .filter_map(|line| line.split_once(']').map(|(header, _)| header))
        .filter_map(|header| header.rsplit_once("· id ").map(|(_, id)| id))
        .filter(|id| id.chars().count() == 8)
        .collect();
    for event in pending(store, sid)? {
        if ids.iter().any(|id| event.id.starts_with(id)) {
            store.mark(&event.id, MailState::PickedUp, Utc::now())?;
        }
    }
    Ok(())
}

/// Read Codex handoffs awaiting prompt pickup, newest first.
///
/// # Errors
/// Returns an error for unreadable or corrupt log data.
pub fn pending(store: &Store, sid: &str) -> Result<Vec<LogEvent>> {
    let mut seen = HashSet::new();
    Ok(store
        .log_events()?
        .into_iter()
        .rev()
        .filter(|event| event.to == sid)
        .filter(|event| seen.insert(event.id.clone()) && event.state == MailState::Delivered)
        .collect())
}

#[cfg(all(test, unix))]
mod tests;
