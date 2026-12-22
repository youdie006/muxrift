//! Read-only installation and session diagnostics.

use crate::{install, tools};
use anyhow::Result;
use muxrift::{liveness, store::Store};
use std::{env, fs};

pub(crate) fn run() -> Result<bool> {
    let binary = fs::canonicalize(env::current_exe()?)?;
    println!(
        "ok   muxrift {} {}",
        env!("CARGO_PKG_VERSION"),
        binary.display()
    );
    let mut healthy = true;
    for tool in ["claude", "codex"] {
        let Some(path) = tools::find(tool) else {
            println!("note {tool} is not on PATH");
            continue;
        };
        println!("ok   {tool} {}", fs::canonicalize(path)?.display());
        match install::hook_health(tool, &binary) {
            Ok((hooks, wakes)) => {
                check(hooks, &format!("{tool} hooks"), &mut healthy);
                if tool == "claude" {
                    if let Some(wakes) = wakes {
                        check(wakes, "claude wakes", &mut healthy);
                    } else {
                        println!("note claude waking is off; turn it on: muxrift install --yes");
                    }
                }
            }
            Err(error) => {
                let reason = format!("{error:#}")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                println!("fix  {tool} hooks: {reason}, then run muxrift install --yes");
                healthy = false;
            }
        }
    }
    for tool in ["sessionwiki", "swapdex", "prodex"] {
        if let Some(path) = tools::find(tool) {
            match tools::version(&path) {
                Ok(version) => println!("ok   {tool} {version}"),
                Err(error) => println!("note {tool} version unavailable: {error:#}"),
            }
        } else if tool != "prodex" {
            println!("note {tool} is optional; npm install -g @youdie006/{tool}");
        }
    }
    if tools::find("codex").is_some() {
        if install::reply_rule_present()? {
            println!("ok   codex may run muxrift send without asking");
        } else {
            println!("note codex may ask before each reply; allow it: muxrift install --codex-replies --yes");
        }
    }
    let sessions =
        Store::inspect_sessions(&install::home("MUXRIFT_HOME", ".local/share/muxrift")?)?;
    let live = sessions
        .iter()
        .filter(|session| !session.ended && liveness::alive(session.pid, session.start))
        .count();
    // As in ls: a session that ended normally is not stale, only one that vanished.
    let stale = sessions.iter().filter(|session| !session.ended).count() - live;
    println!(
        "note sessions: {live} live, {stale} stale{}",
        if stale > 0 { " (muxrift prune)" } else { "" }
    );
    Ok(healthy)
}

fn check(ok: bool, label: &str, healthy: &mut bool) {
    if ok {
        println!("ok   {label}");
    } else {
        println!("fix  {label} missing or outdated; muxrift install --yes");
        *healthy = false;
    }
}
