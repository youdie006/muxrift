//! Per-target send limits.

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, Utc};

use crate::store::{MailState, Store};

/// Check for fewer than five sends to this target in two minutes.
/// Queued events count unless the previous event for that id is a claim requeued
/// by release or stale-claim recovery.
/// This only checks the ledger; callers must enqueue separately.
///
/// # Errors
/// Returns an error naming the target and the next available UTC time when
/// limited, or propagates log read, decoding and timestamp overflow errors.
pub fn check(store: &Store, to_sid: &str, now: DateTime<Utc>) -> Result<()> {
    let window = Duration::minutes(2);
    let mut previous = HashMap::new();
    let mut times = Vec::new();
    for event in store
        .log_events()?
        .into_iter()
        .filter(|event| event.to == to_sid)
    {
        let prior = previous.insert(event.id, event.state);
        if event.state == MailState::Queued && prior != Some(MailState::Claimed) {
            let age = now.signed_duration_since(event.at);
            if age >= Duration::zero() && age < window {
                times.push(event.at);
            }
        }
    }
    if times.len() >= 5 {
        times.sort_unstable();
        // More than five events can already exist; enough must expire to leave four.
        let available = times[times.len() - 5]
            .checked_add_signed(window)
            .context("send limit window timestamp overflow")?;
        let available = available.to_rfc3339_opts(SecondsFormat::AutoSi, true);
        let sid8: String = to_sid.chars().take(8).collect();
        bail!("send limit for target {sid8}: 5 sends per 2 minutes; window frees at {available}");
    }
    Ok(())
}
