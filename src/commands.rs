//! User-facing session discovery, messaging and retained-mail commands.

use std::{
    cmp::Reverse,
    env,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use muxrift::{
    activity::{age, seen_at},
    address,
    codex::{self, Delivery},
    envelope,
    ids::mail_id,
    limits, liveness,
    store::{Enqueued, Mail, MailState, Session, Store, Tool, WAKE_LIMIT},
};

use crate::{cli::Command, hook_common};

/// Run a user command, returning whether all recipients succeeded.
///
/// # Errors
/// Returns an error for refused sends, invalid state or failed storage and output.
pub fn run(command: Command) -> Result<bool> {
    // Preview and log reads must not sweep: sweeping can append lifecycle events.
    let home = match env::var_os("MUXRIFT_HOME") {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?)
            .join(".local/share/muxrift"),
    };
    let store = Store::open(&home)?;
    match command {
        Command::Ls => ls(&store)?,
        Command::Send {
            project,
            sid,
            append,
            message,
        } => {
            let sender = sender(&store)?;
            validate_message(&message, &sender)?;
            let target = address::resolve(&store, &project, sid.as_deref())?;
            send_to(&store, &sender, &target, &message, append)?;
        }
        Command::Broadcast { message, yes } => return broadcast(&store, &message, yes),
        Command::Log { last } => log(&store, last)?,
        Command::Inbox { take } => inbox(&store, take)?,
        Command::Prune => prune(&store)?,
        _ => unreachable!("only user commands are dispatched here"),
    }
    Ok(true)
}

/// Print one diagnostic line without allowing message newlines to split it.
pub fn error(reason: &str) {
    let _ = writeln!(io::stderr().lock(), "muxrift: {}", one_line(reason));
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

fn tool(session: &Session) -> &'static str {
    match session.tool {
        Tool::Claude => "claude",
        Tool::Codex => "codex",
    }
}

fn started_at(session: &Session) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(&session.started_at)
        .context("invalid session start time")?
        .with_timezone(&Utc))
}

fn sender(store: &Store) -> Result<Session> {
    let sessions: Vec<_> = store.sessions()?.into_iter().filter(|s| !s.ended).collect();
    let mut stopped_at_claude = false;
    for (pid, start, name) in liveness::ancestors() {
        let claude = sessions
            .iter()
            .filter(|session| {
                session.tool == Tool::Claude && (pid, start) == (session.pid, session.start)
            })
            .map(|session| Ok((started_at(session)?, session)))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .max_by_key(|(at, _)| *at)
            .map(|(_, session)| session);
        if let Some(session) = claude {
            return Ok(session.clone());
        }
        if matches!(name.as_str(), "claude" | "codex") {
            // An unregistered claude may have inherited an outer Codex thread id.
            stopped_at_claude = name == "claude";
            break;
        }
    }
    if let Some(thread) = env::var("CODEX_THREAD_ID")
        .ok()
        .filter(|_| !stopped_at_claude)
        .filter(|id| !id.trim().is_empty())
    {
        return sessions.into_iter()
            .find(|session| session.tool == Tool::Codex && session.sid == thread)
            .with_context(|| format!("this Codex session (thread {}) is not registered yet; muxrift registers a Codex session at its first prompt after install", short(&thread)));
    }
    bail!("no registered Claude Code or Codex session runs this command (run it from a session with muxrift hooks installed)")
}

fn is_sender(session: &Session, sender: &Session) -> bool {
    session.sid == sender.sid
        || (sender.tool == Tool::Claude
            && session.tool == Tool::Claude
            && (session.pid, session.start) == (sender.pid, sender.start))
}

fn send_to(
    store: &Store,
    sender: &Session,
    target: &Session,
    message: &str,
    append: bool,
) -> Result<()> {
    ensure!(
        !is_sender(target, sender),
        "cannot send to your own session"
    );
    let sid8 = short(&target.sid);
    ensure!(
        liveness::alive(target.pid, target.start),
        "target {} sid={sid8} is not running (pid {} exited or was reused); run muxrift prune",
        target.project,
        target.pid
    );
    let _lock = store.send_lock(&target.sid)?;
    if target.tool == Tool::Codex && !append {
        if let Some(pending) = codex::pending(store, &target.sid)?.first() {
            bail!(
                "target {sid8} has queued mail {} awaiting pickup; use --append to queue another",
                short(&pending.id)
            );
        }
    }
    let now = Utc::now();
    limits::check(store, &target.sid, now)?;
    let mail = Mail {
        id: mail_id(&target.sid, &sender.sid, message),
        from: sender.sid.clone(),
        to_sid: target.sid.clone(),
        sent: now.to_rfc3339(),
        body: message.into(),
        state: MailState::Queued,
    };
    if let Enqueued::Duplicate(id) = store.enqueue(&mail, now)? {
        writeln!(io::stdout().lock(), "already queued as {}", short(&id))?;
        return Ok(());
    }
    let id8 = short(&mail.id);
    if target.tool == Tool::Claude {
        let arrival = if store.watching(&target.sid)?
            && store
                .session(&target.sid)?
                .is_some_and(|session| session.wake_count < WAKE_LIMIT)
        {
            "it wakes the session if idle"
        } else {
            "it arrives at the target's next turn boundary"
        };
        writeln!(
            io::stdout().lock(),
            "queued for {} sid={sid8} (claude) id {id8}; {arrival}",
            target.project
        )?;
        return Ok(());
    }
    match codex::deliver(target, &mail, append) {
        Ok(Delivery::Queued) => writeln!(
            io::stdout().lock(),
            "queued in codex for {} sid={sid8} id {id8}; picked up when the target reads it",
            target.project
        )?,
        Ok(Delivery::Refused(reason)) => {
            store.withdraw(&target.sid, &mail.id, Utc::now())?;
            bail!("{reason}");
        }
        Err(failure) => {
            let failure = format!("{failure:#}")
                .replace(&target.sid, &sid8)
                .replace(&mail.id, &id8);
            error(&format!("codex queue failed ({failure}); mail {id8} stays queued and is handed over at the target's next Stop"));
        }
    }
    Ok(())
}

fn broadcast(store: &Store, message: &str, yes: bool) -> Result<bool> {
    let sender = sender(store)?;
    validate_message(message, &sender)?;
    let mut recipients = store
        .sessions()?
        .into_iter()
        .filter(|session| {
            !session.ended
                && !is_sender(session, &sender)
                && liveness::alive(session.pid, session.start)
        })
        .map(|session| Ok((started_at(&session)?, session)))
        .collect::<Result<Vec<_>>>()?;
    recipients.sort_by_key(|recipient| Reverse(recipient.0));
    let omitted = recipients.len().saturating_sub(40);
    recipients.truncate(40);
    let mut success = true;
    if !yes {
        writeln!(
            io::stdout().lock(),
            "preview: would send to {} sessions",
            recipients.len()
        )?;
        for (_, session) in &recipients {
            writeln!(
                io::stdout().lock(),
                "{} {} {}",
                session.project,
                tool(session),
                short(&session.sid)
            )?;
        }
    } else {
        for (_, session) in &recipients {
            if let Err(failure) = send_to(store, &sender, session, message, false) {
                error(&format!("{failure:#}"));
                success = false;
            }
        }
    }
    if omitted != 0 {
        writeln!(
            io::stdout().lock(),
            "{omitted} more sessions not included (limit 40)"
        )?;
    }
    if !yes {
        writeln!(io::stdout().lock(), "run again with --yes to send")?;
    }
    Ok(success)
}

fn validate_message(message: &str, sender: &Session) -> Result<()> {
    ensure!(!message.trim().is_empty(), "message must not be empty");
    let mail = Mail {
        id: mail_id("", &sender.sid, message),
        from: sender.sid.clone(),
        to_sid: String::new(),
        sent: Utc::now().to_rfc3339(),
        body: message.into(),
        state: MailState::Queued,
    };
    let length = envelope::render(&mail, sender).chars().count();
    ensure!(
        length <= 4000,
        "rendered message is {length} characters; the limit is 4000 - put long text in a file and send its path"
    );
    Ok(())
}

fn log(store: &Store, last: usize) -> Result<()> {
    let sessions = store.sessions()?;
    let mut events = store.log_events()?;
    events.sort_by_key(|event| event.at);
    let skip = events.len().saturating_sub(last);
    let label = |sid: &str| {
        format!(
            "{} {}",
            sessions
                .iter()
                .find(|s| s.sid == sid)
                .map(|s| s.project.as_str())
                .unwrap_or("?"),
            short(sid)
        )
    };
    let mut stdout = io::stdout().lock();
    for event in events.into_iter().skip(skip) {
        let state = match event.state {
            MailState::Queued => "queued",
            MailState::Claimed => "claimed",
            MailState::Delivered => match sessions.iter().find(|s| s.sid == event.to) {
                Some(session) if session.tool == Tool::Codex => "queued (codex)",
                Some(_) => "delivered",
                None => "handed over",
            },
            MailState::PickedUp => "picked-up",
            MailState::Expired => "expired",
            MailState::Dropped => "dropped",
        };
        writeln!(
            stdout,
            "{} {} {} -> {} {state}",
            event.at.to_rfc3339_opts(SecondsFormat::Secs, true),
            short(&event.id),
            label(&event.from),
            label(&event.to)
        )?;
    }
    Ok(())
}

fn inbox(store: &Store, take: bool) -> Result<()> {
    let session = sender(store)?;
    let now = Utc::now();
    store.sweep(now)?;
    let mut stdout = io::stdout().lock();
    if !take {
        let count = store.pending_count(&session.sid)?;
        if count == 0 {
            writeln!(stdout, "no messages")?;
        } else {
            writeln!(stdout, "{count} messages waiting; muxrift inbox --take prints them and marks them delivered")?;
        }
        return Ok(());
    }
    let sessions = store.sessions()?;
    let mail = store.claim(&session.sid, now)?;
    if mail.is_empty() {
        writeln!(stdout, "no messages")?;
        return Ok(());
    }
    let ids: Vec<_> = mail.iter().map(|mail| mail.id.clone()).collect();
    let text = hook_common::batch(mail, &sessions, now);
    if let Err(failure) = writeln!(stdout, "{text}").and_then(|()| stdout.flush()) {
        store.release(&session.sid, &ids, now)?;
        return Err(failure.into());
    }
    store.confirm(&session.sid, &ids, now)
}

fn ls(store: &Store) -> Result<()> {
    let now = Utc::now();
    store.sweep(now)?;
    let sessions = store.sessions()?;
    // Ended rows left cleanly; only crashed sessions are worth a prune hint.
    let stale = sessions
        .iter()
        .filter(|s| !s.ended && !liveness::alive(s.pid, s.start))
        .count();
    let mut live = sessions
        .into_iter()
        .filter(|s| !s.ended && liveness::alive(s.pid, s.start))
        .map(|session| Ok((seen_at(&session)?, started_at(&session)?, session)))
        .collect::<Result<Vec<_>>>()?;
    live.sort_by(|a, b| a.2.project.cmp(&b.2.project).then_with(|| b.0.cmp(&a.0)));
    let mut stdout = io::stdout().lock();
    if live.is_empty() {
        writeln!(stdout, "no live sessions")?;
    } else {
        writeln!(stdout, "project tool sid age seen pending")?;
    }
    for (seen, started, session) in &live {
        let mut pending = store.pending_count(&session.sid)?;
        if session.tool == Tool::Codex {
            pending += codex::pending(store, &session.sid)?.len();
        }
        writeln!(
            stdout,
            "{} {} {} {} {} {pending}",
            session.project,
            tool(session),
            short(&session.sid),
            age(now.signed_duration_since(*started).num_seconds()),
            age(now.signed_duration_since(*seen).num_seconds())
        )?;
    }
    if stale != 0 {
        writeln!(stdout, "{stale} stale sessions; run muxrift prune")?;
    }
    Ok(())
}

fn prune(store: &Store) -> Result<()> {
    store.sweep(Utc::now())?;
    let mut removed = 0;
    let mut stdout = io::stdout().lock();
    for session in store.sessions()? {
        let reason = if session.ended {
            "ended"
        } else if !liveness::alive(session.pid, session.start) {
            "not running"
        } else {
            continue;
        };
        store.remove_session(&session.sid)?;
        writeln!(
            stdout,
            "removed {} sid={} ({reason})",
            session.project,
            short(&session.sid)
        )?;
        removed += 1;
    }
    if removed == 0 {
        writeln!(stdout, "nothing to prune")?;
    }
    Ok(())
}
