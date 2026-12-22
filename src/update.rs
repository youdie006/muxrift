//! Preview and verify updates without crossing installation methods.

use crate::tools;
use anyhow::{ensure, Context, Result};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// A registry lookup on a slow connection can take a while.
const NPM_LIMIT: Duration = Duration::from_secs(30);

fn other_install(tool: &str, path: &Path, prefix: &Path) -> Option<String> {
    let package = prefix.join("lib/node_modules/@youdie006").join(tool);
    if path.starts_with(&package) || (path == prefix.join("bin").join(tool) && package.is_dir()) {
        return None;
    }
    let text = path.to_string_lossy();
    if text.contains("/Cellar/") || text.contains("/homebrew/") {
        return Some(format!("Homebrew; brew upgrade {tool}"));
    }
    if env::var_os("HOME")
        .is_some_and(|home| path.starts_with(PathBuf::from(home).join(".cargo/bin")))
    {
        return Some(format!("cargo; cargo install {tool}"));
    }
    Some("installed another way; update it the way you installed it".into())
}

pub(crate) fn run(yes: bool) -> Result<()> {
    let npm = tools::find("npm").context("npm is not on PATH; install npm to check for updates")?;
    let prefix = tools::probe(&npm, &["prefix", "-g"], NPM_LIMIT)?;
    ensure!(!prefix.is_empty(), "npm prefix -g returned no prefix");
    let prefix = fs::canonicalize(&prefix).context("cannot resolve npm global prefix")?;
    let mut updates = Vec::new();
    for tool in ["muxrift", "sessionwiki", "swapdex", "prodex"] {
        let Some(path) = tools::find(tool) else {
            continue;
        };
        let canonical = fs::canonicalize(&path)?;
        if let Some(reason) = other_install(tool, &canonical, &prefix) {
            println!("{tool} {}: {reason}", canonical.display());
            continue;
        }
        let installed = tools::version(&path)
            .with_context(|| format!("cannot read installed {tool} version"))?;
        let package = format!("@youdie006/{tool}");
        let latest = tools::probe(&npm, &["view", &package, "version"], NPM_LIMIT)?;
        ensure!(
            !latest.is_empty()
                && latest
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c)),
            "npm view {package} version returned an invalid version; check network access"
        );
        if installed == latest {
            println!("{tool} {installed}: up to date");
        } else {
            println!("{tool} {installed} -> {latest}");
            updates.push((tool, path, latest));
        }
    }
    if updates.is_empty() {
        return Ok(());
    }
    let packages: Vec<_> = updates
        .iter()
        .map(|(tool, _, version)| format!("@youdie006/{tool}@{version}"))
        .collect();
    println!("npm install -g {}", packages.join(" "));
    if !yes {
        println!("preview only; run again with --yes to apply");
        return Ok(());
    }
    let status = Command::new(npm)
        .args(["install", "-g"])
        .args(&packages)
        .stdin(Stdio::null())
        .status()
        .context("cannot run npm install -g")?;
    ensure!(
        status.success(),
        "npm install -g failed ({status}); check npm and network access"
    );
    let mut mismatches = Vec::new();
    for (tool, path, expected) in &updates {
        // Probe through PATH again: npm can replace either a shim or its link.
        let path = tools::find(tool).unwrap_or_else(|| path.clone());
        match tools::version(&path) {
            Ok(actual) if actual == *expected => println!("{tool} {actual}: updated"),
            Ok(actual) => mismatches.push(format!("{tool}: expected {expected}, found {actual}")),
            Err(error) => mismatches.push(format!(
                "{tool}: expected {expected}, version unavailable ({error:#})"
            )),
        }
    }
    ensure!(
        mismatches.is_empty(),
        "update did not land: {}",
        mismatches.join("; ")
    );
    if updates.iter().any(|(tool, _, _)| *tool == "muxrift") {
        println!("run muxrift install --yes once so the hooks match this version");
    }
    Ok(())
}
