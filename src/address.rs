//! Session target resolution.

use std::{cmp::Reverse, collections::BTreeSet};

use anyhow::{bail, Result};
use chrono::Utc;

use crate::{
    activity::{age, seen_at},
    store::{Session, Store, Tool},
};

/// Resolve a project and optional full-id prefix among sessions not marked ended.
///
/// # Errors
/// Returns an error listing live projects when there is no match, or candidate
/// short ids and tools when ambiguous. Storage errors are propagated.
pub fn resolve(store: &Store, project: &str, sid_prefix: Option<&str>) -> Result<Session> {
    let sessions: Vec<_> = store.sessions()?.into_iter().filter(|s| !s.ended).collect();
    let mut candidates = sessions.iter().filter(|s| {
        s.project == project && sid_prefix.is_none_or(|prefix| s.sid.starts_with(prefix))
    });
    let Some(first) = candidates.next() else {
        let projects = sessions
            .iter()
            .map(|s| s.project.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        let projects = if projects.is_empty() {
            "(none)"
        } else {
            &projects
        };
        bail!(
            "no live session for project {project} with sid prefix {}; live projects: {projects}",
            sid_prefix.unwrap_or("(any)")
        );
    };
    let candidates: Vec<_> = std::iter::once(first).chain(candidates).collect();
    if candidates.len() > 1 {
        let now = Utc::now();
        let mut candidates = candidates
            .iter()
            .map(|session| Ok((seen_at(session)?, session)))
            .collect::<Result<Vec<_>>>()?;
        candidates.sort_by_key(|candidate| Reverse(candidate.0));
        let listed = candidates
            .iter()
            .map(|(seen, s)| {
                let sid8: String = s.sid.chars().take(8).collect();
                let tool = match s.tool {
                    Tool::Claude => "claude",
                    Tool::Codex => "codex",
                };
                format!(
                    "{sid8} ({tool}, seen {} ago)",
                    age(now.signed_duration_since(*seen).num_seconds())
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        bail!("ambiguous project {project}; candidates: {listed}; select with --sid");
    }
    Ok(first.clone())
}
