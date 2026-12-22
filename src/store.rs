//! File-based session registry and mail store. All clock-dependent operations
//! take an injected UTC time; log records contain metadata only.

use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::ids::mail_id;

/// Agent running a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
}

/// Persisted agent session, including the process identity needed for liveness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Full session identifier.
    pub sid: String,
    /// Agent kind.
    pub tool: Tool,
    /// Project name.
    pub project: String,
    /// Session working directory.
    pub cwd: PathBuf,
    /// Agent process identifier.
    pub pid: u32,
    /// Agent process start time.
    pub start: u64,
    /// Codex configuration directory recorded by the target.
    pub codex_home: Option<PathBuf>,
    /// Session start time in RFC3339 format.
    pub started_at: String,
    /// Latest hook time in RFC3339 format; empty for older registrations.
    #[serde(default)]
    pub last_seen: String,
    /// Idle wakes since the latest prompt typed by a person.
    #[serde(default)]
    pub wake_count: u32,
    /// Whether the session has ended.
    pub ended: bool,
}

/// Mail lifecycle state, also used in the metadata log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailState {
    /// Waiting for delivery.
    Queued,
    /// Held by a delivery worker.
    Claimed,
    /// Delivery confirmed.
    Delivered,
    /// Target hook observed the message.
    PickedUp,
    /// Retention time elapsed.
    Expired,
    /// Removed by the per-target retention cap.
    Dropped,
}

/// Retained message; its body is stored only in queue and claim files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mail {
    /// Stable message identifier.
    pub id: String,
    /// Sender identity.
    pub from: String,
    /// Full target session identifier.
    pub to_sid: String,
    /// Send time in RFC3339 format.
    pub sent: String,
    /// Message text.
    pub body: String,
    /// Current lifecycle state.
    pub state: MailState,
}

/// Outcome of an enqueue attempt.
#[derive(Debug, PartialEq, Eq)]
pub enum Enqueued {
    /// Mail was accepted, subject to retention.
    New,
    /// Matching mail is still queued or claimed.
    Duplicate(String),
}

/// A log entry deliberately has no message body field.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEvent {
    /// Time of the state change.
    pub at: DateTime<Utc>,
    /// Message identifier.
    pub id: String,
    /// Sender identity.
    pub from: String,
    /// Target session identifier.
    pub to: String,
    /// Recorded state.
    pub state: MailState,
}

/// Wakes allowed per Claude session between prompts a person typed.
pub const WAKE_LIMIT: u32 = 10;

/// File store rooted at an explicitly supplied home directory.
///
/// Target locks cover queues and claims together. Log and session locks have
/// separate files so replacing data files never replaces a held lock.
#[derive(Debug)]
pub struct Store {
    home: PathBuf,
}

impl Store {
    /// Create the store directories without reading agent configuration.
    ///
    /// # Errors
    /// Returns an error if a directory cannot be created.
    pub fn open(home: &Path) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(home)?;
        for directory in ["sessions", "queue", "claims"] {
            builder.create(home.join(directory))?;
        }
        Ok(Self { home: home.into() })
    }

    /// Persist a session, replacing its previous registration atomically.
    ///
    /// # Errors
    /// Returns an error for an unsafe session id or failed storage operation.
    pub fn register(&self, session: &Session) -> Result<()> {
        validate_sid(&session.sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        let mut session = session.clone();
        if let Some(current) = self.read_session(&session.sid)? {
            session.wake_count = current.wake_count;
        }
        replace(
            &self.session_path(&session.sid),
            &serde_json::to_vec(&session)?,
        )
    }

    /// Read one session without changing its activity or wake count.
    ///
    /// # Errors
    /// Returns an error for an invalid id or unreadable stored data.
    pub fn session(&self, sid: &str) -> Result<Option<Session>> {
        validate_sid(sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        self.read_session(sid)
    }

    fn read_session(&self, sid: &str) -> Result<Option<Session>> {
        match File::open(self.session_path(sid)) {
            Ok(file) => Ok(Some(serde_json::from_reader(file)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Reset the wake guard after a person's prompt, preserving current metadata.
    ///
    /// # Errors
    /// Returns an error for an invalid id or storage failure.
    pub fn reset_wakes(&self, sid: &str) -> Result<()> {
        self.update_wakes(sid, |_| 0)
    }

    /// Record one successful wake, preserving concurrent registration and activity.
    ///
    /// # Errors
    /// Returns an error for an invalid id or storage failure.
    pub fn record_wake(&self, sid: &str) -> Result<()> {
        self.update_wakes(sid, |count| count.saturating_add(1))
    }

    fn update_wakes(&self, sid: &str, update: impl FnOnce(u32) -> u32) -> Result<()> {
        validate_sid(sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        if let Some(mut session) = self.read_session(sid)? {
            session.wake_count = update(session.wake_count);
            replace(&self.session_path(sid), &serde_json::to_vec(&session)?)?;
        }
        Ok(())
    }

    /// Acquire the session's watcher lock without waiting; None means already held.
    ///
    /// # Errors
    /// Returns an error for an invalid id or failed lock operation.
    pub fn watch_lock(&self, sid: &str) -> Result<Option<File>> {
        validate_sid(sid)?;
        // Serialize open/lock against cleanup so no waiter can lock an unlinked inode.
        let _lock = lock(&self.home.join("sessions/lock"))?;
        let file = private_options()
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.watch_path(sid))?;
        try_lock(file)
    }

    /// Whether a watcher currently holds this session's lock. Never creates it.
    ///
    /// # Errors
    /// Returns an error for an invalid id or failed lock operation.
    pub fn watching(&self, sid: &str) -> Result<bool> {
        validate_sid(sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.watch_path(sid))
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        Ok(try_lock(file)?.is_none())
    }

    fn watch_path(&self, sid: &str) -> PathBuf {
        self.home.join("sessions").join(format!("{sid}.watch.lock"))
    }

    // Caller holds sessions/lock, as does every watcher lock acquisition.
    fn clean_watch_lock(&self, path: &Path) -> Result<()> {
        let file = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if let Some(_lock) = try_lock(file)? {
            remove(path)?;
        }
        Ok(())
    }

    /// Update only the activity timestamp of an existing session under its lock.
    /// Missing registrations are left absent.
    ///
    /// # Errors
    /// Returns an error for an invalid id or failed storage operation.
    pub fn touch(&self, sid: &str, now: DateTime<Utc>) -> Result<()> {
        validate_sid(sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        let path = self.session_path(sid);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let mut session: Session = serde_json::from_reader(file)?;
        session.last_seen = now.to_rfc3339();
        replace(&path, &serde_json::to_vec(&session)?)
    }

    /// Mark a registered session ended while preserving its metadata.
    ///
    /// # Errors
    /// Returns an error for an unknown session, invalid id, or storage failure.
    pub fn end(&self, sid: &str) -> Result<()> {
        validate_sid(sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        let path = self.session_path(sid);
        let mut session: Session = serde_json::from_reader(File::open(&path)?)?;
        session.ended = true;
        replace(&path, &serde_json::to_vec(&session)?)
    }

    /// Remove a session registration without removing retained mail.
    ///
    /// # Errors
    /// Returns an error for an invalid id or failed storage operation.
    pub fn remove_session(&self, sid: &str) -> Result<()> {
        validate_sid(sid)?;
        let _lock = lock(&self.home.join("sessions/lock"))?;
        remove(&self.session_path(sid))?;
        self.clean_watch_lock(&self.watch_path(sid))
    }

    /// Read all sessions, including ended sessions, sorted by full id.
    ///
    /// # Errors
    /// Returns an error if stored session data cannot be read or decoded.
    pub fn sessions(&self) -> Result<Vec<Session>> {
        let _lock = lock(&self.home.join("sessions/lock"))?;
        Self::inspect_sessions(&self.home)
    }

    /// Read a session snapshot without creating directories or lock files.
    ///
    /// # Errors
    /// Returns an error if an existing session cannot be read or decoded.
    pub fn inspect_sessions(home: &Path) -> Result<Vec<Session>> {
        let directory = home.join("sessions");
        let paths = match json_paths(&directory, "json") {
            Ok(paths) => paths,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(Vec::new())
            }
            Err(error) => return Err(error),
        };
        let mut sessions: Vec<Session> = paths
            .into_iter()
            .map(|path| Ok(serde_json::from_reader(File::open(path)?)?))
            .collect::<Result<_>>()?;
        sessions.sort_by(|a, b| a.sid.cmp(&b.sid));
        Ok(sessions)
    }

    /// Append and fsync new mail, deduplicating queued and claimed messages.
    /// The canonical id is derived from target, sender and body. Retention expires
    /// queued mail after 7 days and caps the target at 100, protecting claims.
    ///
    /// # Errors
    /// Returns an error for an unsafe id, invalid time, or storage failure.
    pub fn enqueue(&self, mail: &Mail, now: DateTime<Utc>) -> Result<Enqueued> {
        validate_sid(&mail.to_sid)?;
        DateTime::parse_from_rfc3339(&mail.sent).context("invalid mail send time")?;
        let _lock = self.target_lock(&mail.to_sid)?;
        let batches = self.retain(&mail.to_sid, now)?;
        let id = mail_id(&mail.to_sid, &mail.from, &mail.body);
        if let Some(existing) = batches
            .iter()
            .flat_map(|(_, batch)| batch)
            .find(|item| mail_id(&item.to_sid, &item.from, &item.body) == id)
        {
            return Ok(Enqueued::Duplicate(existing.id.clone()));
        }
        let mut mail = mail.clone();
        mail.id = id;
        mail.state = MailState::Queued;
        append(&self.queue_path(&mail.to_sid), &mail)?;
        self.record(&mail, MailState::Queued, now)?;
        self.retain(&mail.to_sid, now)?;
        Ok(Enqueued::New)
    }

    /// Atomically rename a target's pending queue into a timestamped claim.
    /// Occupied claim timestamps advance to the next free millisecond.
    ///
    /// # Errors
    /// Returns an error for invalid data, failed I/O, or timestamp overflow.
    pub fn claim(&self, sid: &str, now: DateTime<Utc>) -> Result<Vec<Mail>> {
        let _lock = self.target_lock(sid)?;
        self.retain(sid, now)?;
        let queue = self.queue_path(sid);
        let mut batch: Vec<Mail> = read_lines(&queue)?;
        if batch.is_empty() {
            return Ok(batch);
        }
        let mut timestamp = now.timestamp_millis();
        let claim = loop {
            let path = self
                .home
                .join("claims")
                .join(format!("{sid}-{timestamp}.jsonl"));
            if !path.try_exists()? {
                break path;
            }
            timestamp = timestamp
                .checked_add(1)
                .context("claim timestamp overflow")?;
        };
        for mail in &mut batch {
            mail.state = MailState::Claimed;
        }
        write_batch(&queue, &batch)?;
        fs::rename(&queue, &claim)?;
        sync_parent(&queue)?;
        sync_parent(&claim)?;
        for mail in &batch {
            self.record(mail, MailState::Claimed, now)?;
        }
        Ok(batch)
    }

    /// Remove selected claimed messages and log delivery once per retained id.
    ///
    /// # Errors
    /// Returns an error for invalid data or failed storage operations.
    pub fn confirm(&self, sid: &str, ids: &[String], now: DateTime<Utc>) -> Result<()> {
        self.finish(sid, ids, MailState::Delivered, now)
    }

    /// Return selected claimed messages to the queue, preserving other claims.
    ///
    /// # Errors
    /// Returns an error for invalid data or failed storage operations.
    pub fn release(&self, sid: &str, ids: &[String], now: DateTime<Utc>) -> Result<()> {
        self.finish(sid, ids, MailState::Queued, now)
    }

    /// Withdraw queued mail after a refused handoff, recording it as dropped.
    /// Claims held by another worker are left alone.
    ///
    /// # Errors
    /// Returns an error for invalid ids, corrupt mail or storage failures.
    pub fn withdraw(&self, sid: &str, id: &str, now: DateTime<Utc>) -> Result<()> {
        let _lock = self.target_lock(sid)?;
        let path = self.queue_path(sid);
        let mut queue: Vec<Mail> = read_lines(&path)?;
        let removed: Vec<_> = queue.iter().filter(|mail| mail.id == id).cloned().collect();
        if removed.is_empty() {
            return Ok(());
        }
        queue.retain(|mail| mail.id != id);
        write_batch(&path, &queue)?;
        for mail in removed {
            self.record(&mail, MailState::Dropped, now)?;
        }
        Ok(())
    }

    /// Count queued and claimed mail once per id without claiming it.
    ///
    /// # Errors
    /// Returns an error for an invalid id, corrupt mail or storage failures.
    pub fn pending_count(&self, sid: &str) -> Result<usize> {
        let _lock = self.target_lock(sid)?;
        Ok(self
            .batches(sid)?
            .into_iter()
            .flat_map(|(_, batch)| batch)
            .map(|mail| mail.id)
            .collect::<HashSet<_>>()
            .len())
    }

    /// Recover claims aged at least 60 seconds and enforce mail retention.
    ///
    /// # Errors
    /// Returns an error for invalid stored data or failed storage operations.
    pub fn sweep(&self, now: DateTime<Utc>) -> Result<()> {
        {
            let _lock = lock(&self.home.join("sessions/lock"))?;
            for entry in fs::read_dir(self.home.join("sessions"))? {
                let path = entry?.path();
                if path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(".watch.lock"))
                {
                    self.clean_watch_lock(&path)?;
                }
            }
        }
        let mut targets = BTreeSet::new();
        for path in json_paths(&self.home.join("queue"), "jsonl")? {
            targets.insert(file_stem(&path)?.to_owned());
        }
        for path in json_paths(&self.home.join("claims"), "jsonl")? {
            let (sid, _) = claim_parts(&path)?;
            targets.insert(sid.to_owned());
        }
        for sid in targets {
            let _lock = self.target_lock(&sid)?;
            for (path, batch) in self.batches(&sid)?.into_iter().skip(1) {
                let (_, claimed_at) = claim_parts(&path)?;
                if i128::from(now.timestamp_millis()) - i128::from(claimed_at) >= 60_000 {
                    self.requeue(&sid, &batch)?;
                    remove(&path)?;
                    for mail in batch {
                        self.record(&mail, MailState::Queued, now)?;
                    }
                }
            }
            self.retain(&sid, now)?;
        }
        Ok(())
    }

    /// Append and fsync a metadata-only event under the log lock.
    ///
    /// # Errors
    /// Returns an error if the log cannot be locked or written.
    pub fn log(&self, event: &LogEvent) -> Result<()> {
        let _lock = lock(&self.home.join("log.lock"))?;
        append(&self.home.join("log.jsonl"), event)
    }

    /// Read a consistent metadata-only log snapshot under the writer lock.
    ///
    /// # Errors
    /// Returns an error for unreadable or corrupt log data.
    pub fn log_events(&self) -> Result<Vec<LogEvent>> {
        let _lock = lock(&self.home.join("log.lock"))?;
        read_lines(&self.home.join("log.jsonl"))
    }

    /// Log a state change using previously recorded sender and target metadata.
    ///
    /// # Errors
    /// Returns an error for an unknown mail id, corrupt log, or storage failure.
    pub fn mark(&self, id: &str, state: MailState, now: DateTime<Utc>) -> Result<()> {
        let _lock = lock(&self.home.join("log.lock"))?;
        let path = self.home.join("log.jsonl");
        let mut event = read_lines::<LogEvent>(&path)?
            .into_iter()
            .rev()
            .find(|event| event.id == id)
            .context("unknown mail id")?;
        event.at = now;
        event.state = state;
        append(&path, &event)
    }

    fn session_path(&self, sid: &str) -> PathBuf {
        self.home.join("sessions").join(format!("{sid}.json"))
    }
    fn queue_path(&self, sid: &str) -> PathBuf {
        self.home.join("queue").join(format!("{sid}.jsonl"))
    }

    fn target_lock(&self, sid: &str) -> Result<File> {
        validate_sid(sid)?;
        lock(&self.home.join("queue").join(format!("{sid}.lock")))
    }

    // Separate from queue locks: Codex handoffs hold this across claim/confirm
    // and command execution, while pickup waits for the handoff to be recorded.
    pub(crate) fn codex_lock(&self, sid: &str) -> Result<File> {
        validate_sid(sid)?;
        lock(&self.home.join("queue").join(format!("{sid}.codex.lock")))
    }

    /// Serialize send limit checks and enqueueing for one target.
    /// This lock is separate from queue and Codex delivery locks.
    ///
    /// # Errors
    /// Returns an error for an invalid id or a failed lock operation.
    pub fn send_lock(&self, sid: &str) -> Result<File> {
        validate_sid(sid)?;
        lock(&self.home.join("queue").join(format!("{sid}.send.lock")))
    }

    fn claim_paths(&self, sid: &str) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for path in json_paths(&self.home.join("claims"), "jsonl")? {
            if claim_parts(&path)?.0 == sid {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    fn record(&self, mail: &Mail, state: MailState, now: DateTime<Utc>) -> Result<()> {
        self.log(&LogEvent {
            at: now,
            id: mail.id.clone(),
            from: mail.from.clone(),
            to: mail.to_sid.clone(),
            state,
        })
    }

    // Queue writes commit before claim cleanup so interrupted requeues lose no
    // mail. Remove their claim shadows before the queue can be retained or handed
    // to another worker; otherwise a later sweep could deliver those ids again.
    // The caller holds the target lock.
    fn batches(&self, sid: &str) -> Result<Vec<(PathBuf, Vec<Mail>)>> {
        let mut paths = vec![self.queue_path(sid)];
        paths.extend(self.claim_paths(sid)?);
        let mut batches: Vec<_> = paths
            .into_iter()
            .map(|path| Ok((path.clone(), read_lines::<Mail>(&path)?)))
            .collect::<Result<_>>()?;
        let queued: HashSet<_> = batches[0].1.iter().map(|mail| mail.id.clone()).collect();
        for (path, batch) in batches.iter_mut().skip(1) {
            let previous = batch.len();
            batch.retain(|mail| !queued.contains(&mail.id));
            if batch.len() != previous {
                write_batch(path, batch)?;
            }
        }
        Ok(batches)
    }

    // Claims count toward the cap but cannot be expired or dropped while a
    // worker holds them. Only queued mail is eligible for retention removal.
    fn retain(&self, sid: &str, now: DateTime<Utc>) -> Result<Vec<(PathBuf, Vec<Mail>)>> {
        let mut batches = self.batches(sid)?;
        let claimed: usize = batches.iter().skip(1).map(|(_, batch)| batch.len()).sum();
        let mut expired = HashSet::new();
        let mut live = Vec::new();
        for (file, (_, batch)) in batches.iter().take(1).enumerate() {
            for (line, mail) in batch.iter().enumerate() {
                let sent = DateTime::parse_from_rfc3339(&mail.sent)
                    .context("invalid stored mail send time")?;
                if now.signed_duration_since(sent) >= Duration::days(7) {
                    expired.insert((file, line));
                } else {
                    live.push((sent, file, line));
                }
            }
        }
        live.sort();
        let dropped: HashSet<_> = live
            .iter()
            .take((live.len() + claimed).saturating_sub(100))
            .map(|(_, file, line)| (*file, *line))
            .collect();
        for (file, (path, batch)) in batches.iter_mut().take(1).enumerate() {
            let mut removed = Vec::new();
            let mut line = 0;
            batch.retain(|mail| {
                let state = if expired.contains(&(file, line)) {
                    Some(MailState::Expired)
                } else if dropped.contains(&(file, line)) {
                    Some(MailState::Dropped)
                } else {
                    None
                };
                line += 1;
                if let Some(state) = state {
                    removed.push((mail.clone(), state));
                }
                state.is_none()
            });
            if !removed.is_empty() {
                write_batch(path, batch)?;
                for (mail, state) in removed {
                    self.record(&mail, state, now)?;
                }
            }
        }
        Ok(batches)
    }

    // Persist the destination atomically before changing the source claim.
    // Retrying an interrupted transfer skips ids already in the destination.
    fn requeue(&self, sid: &str, batch: &[Mail]) -> Result<()> {
        let path = self.queue_path(sid);
        let mut queue: Vec<Mail> = read_lines(&path)?;
        let mut queued: HashSet<_> = queue.iter().map(|mail| mail.id.clone()).collect();
        let previous = queue.len();
        for mail in batch {
            if queued.insert(mail.id.clone()) {
                let mut mail = mail.clone();
                mail.state = MailState::Queued;
                queue.push(mail);
            }
        }
        if queue.len() != previous {
            write_batch(&path, &queue)?;
        }
        Ok(())
    }

    fn finish(
        &self,
        sid: &str,
        ids: &[String],
        state: MailState,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let _lock = self.target_lock(sid)?;
        for path in self.claim_paths(sid)? {
            let mut batch: Vec<Mail> = read_lines(&path)?;
            let mut selected = Vec::new();
            batch.retain(|mail| {
                if ids.contains(&mail.id) {
                    selected.push(mail.clone());
                    false
                } else {
                    true
                }
            });
            if selected.is_empty() {
                continue;
            }
            if state == MailState::Queued {
                self.requeue(sid, &selected)?;
            }
            write_batch(&path, &batch)?;
            for mail in selected {
                self.record(&mail, state, now)?;
            }
        }
        Ok(())
    }
}

fn validate_sid(sid: &str) -> Result<()> {
    ensure!(
        !sid.is_empty()
            && sid
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "invalid session id"
    );
    Ok(())
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true);
    #[cfg(unix)]
    options.mode(0o600);
    options
}

fn lock(path: &Path) -> Result<File> {
    let file = private_options()
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

fn try_lock(file: File) -> Result<Option<File>> {
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn read_lines<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    BufReader::new(file)
        .lines()
        .map(|line| {
            serde_json::from_str(&line?)
                .with_context(|| format!("invalid JSON in {}", path.display()))
        })
        .collect()
}

fn append(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    let mut file = private_options().append(true).open(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    sync_parent(path)
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = private_options()
        .truncate(true)
        .write(true)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(temporary, path)?;
    sync_parent(path)
}

fn write_batch(path: &Path, batch: &[Mail]) -> Result<()> {
    if batch.is_empty() {
        return remove(path);
    }
    let mut bytes = Vec::new();
    for mail in batch {
        serde_json::to_writer(&mut bytes, mail)?;
        bytes.push(b'\n');
    }
    replace(path, &bytes)
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => sync_parent(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn sync_parent(path: &Path) -> Result<()> {
    File::open(path.parent().context("store file has no parent")?)?.sync_all()?;
    Ok(())
}

fn json_paths(directory: &Path, extension: &str) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == extension) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn file_stem(path: &Path) -> Result<&str> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .context("invalid store filename")
}

fn claim_parts(path: &Path) -> Result<(&str, i64)> {
    let (sid, timestamp) = file_stem(path)?
        .rsplit_once('-')
        .context("invalid claim filename")?;
    validate_sid(sid)?;
    Ok((sid, timestamp.parse().context("invalid claim timestamp")?))
}
