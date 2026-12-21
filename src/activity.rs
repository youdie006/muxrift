//! Session activity timestamps and compact elapsed-time labels.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

use crate::store::Session;

/// Read the latest hook time, falling back to the start for old registrations.
///
/// # Errors
/// Returns an error if the selected timestamp is not RFC3339.
pub fn seen_at(session: &Session) -> Result<DateTime<Utc>> {
    let timestamp = if session.last_seen.is_empty() {
        &session.started_at
    } else {
        &session.last_seen
    };
    Ok(DateTime::parse_from_rfc3339(timestamp)
        .context("invalid session activity time")?
        .with_timezone(&Utc))
}

/// Format elapsed seconds in whole seconds, minutes, hours or days.
pub fn age(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86400 {
        format!("{}h", seconds / 3600)
    } else {
        format!("{}d", seconds / 86400)
    }
}
