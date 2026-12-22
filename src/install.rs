//! Previewed hook installation and manifest-based restoration.

use std::{
    env,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub(crate) const REPLY_RULE: &str = "# Allow replies to peer sessions through muxrift.\nprefix_rule(pattern=[\"muxrift\", \"send\"], decision=\"allow\")\n";
const REPLY_NOTICE: &str =
    "Codex may ask before each reply; add --codex-replies to allow `muxrift send` without asking.";
const TRUST: &str = "Codex runs new hooks only after you trust them: when Codex starts it asks you to review them (or use /hooks); choose to trust the muxrift hooks.";
const PREVIEW: &str = "preview only; run again with --yes to apply";
/// Claude Code stops an idle watcher after this; a week outlasts sessions left open.
const WATCH_SECONDS: u64 = 604_800;
const EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"];

#[derive(Debug, Default, Deserialize, Serialize)]
struct Manifest {
    binary: PathBuf,
    #[serde(default)]
    codex_reply_rule: Option<PathBuf>,
    files: Vec<Touched>,
    registrations: Vec<Registration>,
    npm_packages: Vec<String>,
    created_directories: Vec<PathBuf>,
    #[serde(default)]
    sync_pending: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct Touched {
    path: PathBuf,
    target: PathBuf,
    existed: bool,
    backup: Option<PathBuf>,
    sha256: String,
    #[serde(default)]
    edited: bool,
    commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Registration {
    tool: String,
    name: String,
}

impl Registration {
    fn args<'a>(&'a self, operation: &'a str) -> Vec<&'a str> {
        let mut args = vec!["mcp", operation];
        if self.tool == "claude" {
            args.extend(["-s", "user"]);
        }
        args.push(&self.name);
        if operation == "add" {
            args.extend(["--", &self.name, "mcp"]);
        }
        args
    }
}

struct FilePlan {
    path: PathBuf,
    target: PathBuf,
    original: Option<Vec<u8>>,
    document: Value,
    commands: Vec<String>,
    events: Vec<String>,
}

pub(crate) fn home(variable: &str, fallback: &str) -> Result<PathBuf> {
    let path = match env::var_os(variable) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?).join(fallback),
    };
    Ok(env::current_dir()?.join(path))
}

pub(crate) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn read_manifest(path: &Path) -> Result<Option<Manifest>> {
    read_optional(path)?
        .map(|bytes| serde_json::from_slice(&bytes).context("invalid install manifest"))
        .transpose()
}

fn document(bytes: &[u8], path: &Path) -> Result<Value> {
    let invalid = || {
        format!(
            "{} is not valid JSON; fix it or move it aside",
            path.display()
        )
    };
    let doc: Value = serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!(invalid()))?;
    ensure!(doc.is_object(), "{}", invalid());
    if let Some(hooks) = doc.get("hooks") {
        ensure!(hooks.is_object(), "{}", invalid());
    }
    Ok(doc)
}

fn pretty(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn quote(binary: &Path) -> Result<String> {
    let value = binary.to_str().context("binary path is not UTF-8")?;
    Ok(
        if value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        {
            value.to_owned()
        } else {
            format!("'{}'", value.replace('\'', "'\\''"))
        },
    )
}

fn hook_command(binary: &Path, tool: &str, event: &str) -> Result<String> {
    Ok(format!(
        "{} hook --tool {tool} --event {event}",
        quote(binary)?
    ))
}

fn file_plans(binary: &Path, no_wake: bool) -> Result<Vec<FilePlan>> {
    let mut plans: Vec<FilePlan> = Vec::new();
    for (tool, path) in [
        (
            "claude",
            home("CLAUDE_CONFIG_DIR", ".claude")?.join("settings.json"),
        ),
        ("codex", home("CODEX_HOME", ".codex")?.join("hooks.json")),
    ] {
        if !on_path(tool) {
            continue;
        }
        let target = resolve(&path, 0)?;
        let index = match plans.iter().position(|plan| plan.target == target) {
            Some(index) => index,
            None => {
                let original = read_optional(&target)?;
                let doc = original
                    .as_deref()
                    .map(|bytes| document(bytes, &path))
                    .transpose()?
                    .unwrap_or_else(|| json!({}));
                plans.push(FilePlan {
                    path,
                    target,
                    original,
                    document: doc,
                    commands: Vec::new(),
                    events: Vec::new(),
                });
                plans.len() - 1
            }
        };
        let plan = &mut plans[index];
        let hooks = plan
            .document
            .as_object_mut()
            .context("settings must be an object")?
            .entry("hooks")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("hooks must be an object")?;
        for event in EVENTS.iter().take(if tool == "claude" { 4 } else { 3 }) {
            let command = hook_command(binary, tool, event)?;
            let groups = hooks
                .entry(*event)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .with_context(|| {
                    format!(
                        "{} is not valid JSON; fix it or move it aside",
                        plan.path.display()
                    )
                })?;
            if replace_handlers(groups, &command, tool, event, true) {
                plan.commands.push(command);
                plan.events.push(format!("add {tool} {event}"));
            }
            if tool == "claude" && *event != "SessionEnd" {
                let command = hook_command(binary, tool, "Watch")?;
                if replace_handlers(groups, &command, tool, "Watch", !no_wake) {
                    plan.commands.push(command);
                    plan.events.push(format!(
                        "{} claude {event} (wake)",
                        if no_wake { "remove" } else { "add" }
                    ));
                }
            }
        }
    }
    plans.retain(|plan| !plan.events.is_empty());
    Ok(plans)
}

fn is_muxrift_command(command: &str, tool: &str, event: &str) -> bool {
    let suffix = format!(" hook --tool {tool} --event {event}");
    let Some(binary) = command.strip_suffix(&suffix) else {
        return false;
    };
    let path = if let Some(quoted) = binary.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        // Accept the shell quoting produced by quote(), including embedded apostrophes.
        if quoted.replace("'\\''", "").contains('\'') {
            return false;
        }
        quoted.replace("'\\''", "'")
    } else {
        if binary.is_empty()
            || !binary
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        {
            return false;
        }
        binary.to_owned()
    };
    Path::new(&path)
        .file_name()
        .is_some_and(|name| name == "muxrift")
}

fn replace_handlers(
    groups: &mut Vec<Value>,
    command: &str,
    tool: &str,
    event: &str,
    enabled: bool,
) -> bool {
    let mut found = false;
    let mut changed = false;
    groups.retain_mut(|group| {
        let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        let before = handlers.len();
        handlers.retain_mut(|handler| {
            let Some(existing) = handler.get("command").and_then(Value::as_str) else {
                return true;
            };
            if existing != command && !is_muxrift_command(existing, tool, event) {
                return true;
            }
            if found || !enabled {
                changed = true;
                return false;
            }
            found = true;
            if existing != command {
                handler["command"] = json!(command);
                changed = true;
            }
            if handler.get("type") != Some(&json!("command")) {
                handler["type"] = json!("command");
                changed = true;
            }
            if event == "Watch" {
                for (field, expected) in [
                    ("type", json!("command")),
                    ("asyncRewake", json!(true)),
                    ("timeout", json!(WATCH_SECONDS)),
                ] {
                    if handler.get(field) != Some(&expected) {
                        handler[field] = expected;
                        changed = true;
                    }
                }
            }
            true
        });
        before == handlers.len() || !handlers.is_empty()
    });
    if !found && enabled {
        let handler = if event == "Watch" {
            json!({"type":"command", "command":command, "asyncRewake":true, "timeout":WATCH_SECONDS})
        } else {
            json!({"type":"command", "command":command})
        };
        groups.push(json!({"hooks": [handler]}));
        changed = true;
    }
    changed
}

fn on_path(program: &str) -> bool {
    crate::tools::find(program).is_some()
}

fn execute(program: &str, args: &[&str]) -> Result<()> {
    let display = format!("{program} {}", args.join(" "));
    // Child diagnostics can contain arbitrary lines; the CLI owns its one-line error.
    let status = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .with_context(|| format!("cannot run {display}"))?;
    ensure!(status.success(), "{status}");
    Ok(())
}

/// Install hooks and missing integrations, previewing unless explicitly applied.
///
/// # Errors
/// Returns an error for invalid settings, failed commands or filesystem operations.
pub fn install(
    with_prodex: bool,
    no_wake: bool,
    codex_replies: bool,
    no_codex_replies: bool,
    yes: bool,
) -> Result<()> {
    let binary = fs::canonicalize(env::current_exe()?)?;
    // Validate every hook file before probes, output, package installs or writes.
    let files = file_plans(&binary, no_wake)?;
    let state = resolve(&home("MUXRIFT_HOME", ".local/share/muxrift")?, 0)?;
    let manifest_path = state.join("install-manifest.json");
    let mut manifest = read_manifest(&manifest_path)?.unwrap_or_default();
    let reply = reply_plan(codex_replies, no_codex_replies, &manifest)?;
    let names = if with_prodex {
        vec!["sessionwiki", "prodex"]
    } else {
        vec!["sessionwiki"]
    };
    let packages: Vec<_> = ["sessionwiki", "swapdex"]
        .into_iter()
        .chain(with_prodex.then_some("prodex"))
        .filter(|name| !on_path(name))
        .collect();
    let npm = on_path("npm");
    let mut registrations = Vec::new();
    for tool in ["claude", "codex"] {
        if !on_path(tool) {
            let label = if tool == "claude" { "Claude" } else { "Codex" };
            println!("{tool} not on PATH: skipped {label} hooks and MCP registrations");
            continue;
        }
        for name in &names {
            let present = Command::new(tool)
                .args(["mcp", "get", name])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if !present {
                registrations.push(Registration {
                    tool: tool.into(),
                    name: (*name).into(),
                });
            }
        }
    }
    let sync = on_path("swapdex") || (npm && packages.contains(&"swapdex"));
    for file in &files {
        println!("{}: {}", file.path.display(), file.events.join(", "));
    }
    for package in &packages {
        println!(
            "npm install -g @youdie006/{package}{}",
            if npm {
                ""
            } else {
                " (npm is not on PATH; run this command yourself)"
            }
        );
    }
    for registration in &registrations {
        println!(
            "{} {}",
            registration.tool,
            registration.args("add").join(" ")
        );
    }
    let sync =
        sync && (manifest.sync_pending || registrations.iter().any(|reg| reg.tool == "claude"));
    if sync {
        println!("swapdex sync-mcp");
    }
    println!("{TRUST}");
    if files.is_empty()
        && packages.is_empty()
        && registrations.is_empty()
        && !sync
        && reply.is_none()
    {
        println!("muxrift is already installed; nothing to change");
        reply_notice(codex_replies)?;
        return Ok(());
    }
    if !yes {
        println!("{PREVIEW}");
        reply_notice(codex_replies)?;
        return Ok(());
    }

    manifest.binary = binary;
    make_directories(&state, &mut manifest.created_directories)?;
    make_directories(
        &state.join("install-backup"),
        &mut manifest.created_directories,
    )?;
    save_manifest(&manifest_path, &manifest)?;
    if let Some((path, enable)) = reply {
        if enable {
            make_directories(
                path.parent().context("rule has no parent")?,
                &mut manifest.created_directories,
            )?;
            manifest.codex_reply_rule = Some(path.clone());
            save_manifest(&manifest_path, &manifest)?;
            if read_optional(&path)?.as_deref() != Some(REPLY_RULE.as_bytes()) {
                atomic_write(&path, REPLY_RULE.as_bytes(), true)?;
            }
        } else {
            // Keep the recovery entry until the deletion has landed.
            save_manifest(&manifest_path, &manifest)?;
            remove_file(&path)?;
            manifest.codex_reply_rule = None;
            save_manifest(&manifest_path, &manifest)?;
        }
    }
    let mut problems = 0;
    for plan in files {
        let step = format!("{} hooks", plan.path.display());
        if let Err(error) = apply_file(plan, &state, &manifest_path, &mut manifest) {
            warn(
                &step,
                &error,
                "fix the file and run muxrift install --yes again",
            );
            problems += 1;
        }
    }
    let mut unavailable = Vec::new();
    for package in packages {
        let name = format!("@youdie006/{package}");
        let result = if npm {
            execute("npm", &["install", "-g", &name])
        } else {
            Err(anyhow::anyhow!("npm is not on PATH"))
        };
        if let Err(error) = result {
            warn(&format!("npm install -g {name}"), &error, "install it yourself, e.g. with a user npm prefix, then run muxrift install --yes again");
            unavailable.push(package);
            problems += 1;
            continue;
        }
        if !manifest.npm_packages.contains(&name) {
            manifest.npm_packages.push(name);
        }
        save_manifest(&manifest_path, &manifest)?;
    }
    for registration in registrations {
        if unavailable.contains(&registration.name.as_str()) {
            println!(
                "{} MCP {}: skipped because its npm install failed",
                registration.tool, registration.name
            );
            continue;
        }
        let args = registration.args("add");
        if let Err(error) = execute(&registration.tool, &args) {
            warn(
                &format!("{} {}", registration.tool, args.join(" ")),
                &error,
                "check the tool MCP configuration and run muxrift install --yes again",
            );
            problems += 1;
            continue;
        }
        if registration.tool == "claude" {
            manifest.sync_pending = true;
        }
        if !manifest.registrations.contains(&registration) {
            manifest.registrations.push(registration);
        }
        save_manifest(&manifest_path, &manifest)?;
    }
    if manifest.sync_pending && !unavailable.contains(&"swapdex") && on_path("swapdex") {
        if let Err(error) = execute("swapdex", &["sync-mcp"]) {
            warn(
                "swapdex sync-mcp",
                &error,
                "check swapdex and run muxrift install --yes again",
            );
            problems += 1;
        } else {
            manifest.sync_pending = false;
            save_manifest(&manifest_path, &manifest)?;
        }
    }
    ensure!(
        problems == 0,
        "install finished with {problems} problem{}; fix them and run muxrift install --yes again",
        if problems == 1 { "" } else { "s" }
    );
    reply_notice(codex_replies)?;
    Ok(())
}

fn warn(step: &str, error: &anyhow::Error, remedy: &str) {
    let reason = format!("{error:#}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    eprintln!("muxrift: {step} failed ({reason}); {remedy}");
}

fn apply_file(
    plan: FilePlan,
    state: &Path,
    manifest_path: &Path,
    manifest: &mut Manifest,
) -> Result<()> {
    let bytes = pretty(&plan.document)?;
    let index = match manifest
        .files
        .iter()
        .position(|file| file.target == plan.target)
    {
        Some(index) => {
            let file = &mut manifest.files[index];
            if plan
                .original
                .as_deref()
                .is_none_or(|bytes| hash(bytes) != file.sha256)
            {
                file.edited = true;
            }
            index
        }
        None => {
            let backup = if let Some(original) = &plan.original {
                let path = state.join("install-backup").join(format!(
                    "{}.json",
                    hash(plan.target.as_os_str().as_encoded_bytes())
                ));
                ensure!(
                    !manifest
                        .files
                        .iter()
                        .any(|file| file.backup.as_ref() == Some(&path)),
                    "backup is still referenced by the install manifest: {}",
                    path.display()
                );
                atomic_write(&path, original, false)?;
                Some(path)
            } else {
                None
            };
            manifest.files.push(Touched {
                path: plan.path,
                target: plan.target.clone(),
                existed: plan.original.is_some(),
                backup,
                sha256: String::new(),
                edited: false,
                commands: Vec::new(),
            });
            manifest.files.len() - 1
        }
    };
    make_directories(
        plan.target.parent().context("settings have no parent")?,
        &mut manifest.created_directories,
    )?;
    let file = &mut manifest.files[index];
    if !file.edited {
        file.sha256 = hash(&bytes);
    }
    for command in plan.commands {
        if !file.commands.contains(&command) {
            file.commands.push(command);
        }
    }
    // Persist recovery information before replacing any settings bytes.
    save_manifest(manifest_path, manifest)?;
    atomic_write(&plan.target, &bytes, true)
}

enum Restore {
    Write(PathBuf, Vec<u8>),
    Delete(PathBuf),
}

/// Restore installed files and remove only integrations recorded in the manifest.
///
/// # Errors
/// Returns an error for a missing manifest, unreadable edited settings or failed operations.
pub fn uninstall(yes: bool) -> Result<()> {
    let state = resolve(&home("MUXRIFT_HOME", ".local/share/muxrift")?, 0)?;
    let manifest_path = state.join("install-manifest.json");
    let mut manifest =
        read_manifest(&manifest_path)?.context("nothing to uninstall (no install manifest)")?;
    let mut restores = Vec::new();
    // Preflight all restores, including backups and edited JSON, before changing anything.
    for file in &manifest.files {
        let target = resolve(&file.target, 0)?;
        let Some(current) = read_optional(&target)? else {
            println!(
                "{} was edited since install; file is missing, leaving it absent",
                file.path.display()
            );
            restores.push(None);
            continue;
        };
        if !file.edited && hash(&current) == file.sha256 {
            if file.existed {
                let backup = file
                    .backup
                    .as_ref()
                    .context("install manifest is missing a backup path")?;
                if let Some(original) = read_optional(backup)? {
                    println!("{}: restore original bytes", file.path.display());
                    restores.push(Some(Restore::Write(target, original)));
                } else {
                    // A previous uninstall may have restored this entry before interruption.
                    restores.push(edited_restore(file, &target, &current)?);
                }
            } else {
                println!("{}: delete installed file", file.path.display());
                restores.push(Some(Restore::Delete(target)));
            }
        } else {
            restores.push(edited_restore(file, &target, &current)?);
        }
    }
    let reply_remove = if let Some(path) = &manifest.codex_reply_rule {
        if read_optional(path)?.as_deref() == Some(REPLY_RULE.as_bytes()) {
            println!("{}: delete installed reply rule", path.display());
            Some(path.clone())
        } else {
            println!(
                "{}: reply rule changed or missing; leaving it alone",
                path.display()
            );
            None
        }
    } else {
        None
    };
    for registration in &manifest.registrations {
        println!(
            "{} {}",
            registration.tool,
            registration.args("remove").join(" ")
        );
    }
    let sync = on_path("swapdex");
    if sync {
        println!("swapdex sync-mcp");
    }
    println!("account slots may keep their copies");
    if manifest.npm_packages.is_empty() {
        println!("npm packages remain installed");
    } else {
        println!(
            "npm packages remain installed: {}",
            manifest.npm_packages.join(", ")
        );
    }
    println!("{}: delete manifest and backups", manifest_path.display());
    if !yes {
        println!("{PREVIEW}");
        return Ok(());
    }
    if let Some(path) = reply_remove {
        remove_file(&path)?;
    }
    manifest.codex_reply_rule = None;
    save_manifest(&manifest_path, &manifest)?;
    let mut problems = 0;
    let targets: Vec<_> = manifest
        .files
        .iter()
        .map(|file| file.target.clone())
        .collect();
    for (target, restore) in targets.into_iter().zip(restores) {
        let result = match restore {
            Some(Restore::Write(path, bytes)) => atomic_write(&path, &bytes, true),
            Some(Restore::Delete(path)) => remove_file(&path),
            None => Ok(()),
        };
        if let Err(error) = result {
            warn(
                &format!("restore {}", target.display()),
                &error,
                "fix the file and run muxrift uninstall --yes again",
            );
            problems += 1;
            continue;
        }
        if let Some(index) = manifest.files.iter().position(|file| file.target == target) {
            let file = manifest.files.remove(index);
            // Save progress before deleting backups, so a retry never requires a deleted backup.
            save_manifest(&manifest_path, &manifest)?;
            if let Some(backup) = file.backup {
                if let Err(error) = remove_file(&backup) {
                    warn(
                        &format!("remove {}", backup.display()),
                        &error,
                        "remove this backup yourself",
                    );
                    problems += 1;
                }
            }
        }
    }
    while let Some(registration) = manifest.registrations.first().cloned() {
        let args = registration.args("remove");
        if let Err(error) = execute(&registration.tool, &args) {
            warn(
                &format!("{} {}", registration.tool, args.join(" ")),
                &error,
                "check whether the server is already absent; otherwise remove it yourself",
            );
            problems += 1;
        }
        manifest.registrations.remove(0);
        save_manifest(&manifest_path, &manifest)?;
    }
    if sync {
        if let Err(error) = execute("swapdex", &["sync-mcp"]) {
            warn("swapdex sync-mcp", &error, "run swapdex sync-mcp yourself");
            problems += 1;
        }
    }
    if manifest.files.is_empty() && manifest.registrations.is_empty() {
        remove_file(&manifest_path)?;
        for directory in manifest.created_directories.iter().rev().chain(
            [
                state.join("claims"),
                state.join("queue"),
                state.join("sessions"),
                state.join("install-backup"),
                state.clone(),
            ]
            .iter(),
        ) {
            match fs::remove_dir(directory) {
                Ok(()) => sync_parent(directory)?,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                    ) => {}
                Err(error) => {
                    warn(
                        &format!("remove empty {}", directory.display()),
                        &error.into(),
                        "remove this directory yourself when empty",
                    );
                    problems += 1;
                }
            }
        }
    }
    ensure!(
        problems == 0,
        "uninstall finished with {problems} problems; check the warnings above"
    );
    Ok(())
}

fn edited_restore(file: &Touched, target: &Path, current: &[u8]) -> Result<Option<Restore>> {
    let mut doc = document(current, &file.path)?;
    println!(
        "{} was edited since install; remove only muxrift handlers",
        file.path.display()
    );
    if remove_handlers(&mut doc, &file.commands) {
        Ok(Some(Restore::Write(target.to_path_buf(), pretty(&doc)?)))
    } else {
        Ok(None)
    }
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => sync_parent(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_handlers(doc: &mut Value, commands: &[String]) -> bool {
    let Some(hooks) = doc.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    hooks.retain(|event, groups| {
        let Some(groups) = groups.as_array_mut() else {
            return true;
        };
        let mut event_changed = false;
        groups.retain_mut(|group| {
            let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = handlers.len();
            handlers.retain(|handler| {
                !handler
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|cmd| {
                        commands.iter().any(|ours| ours == cmd)
                            || (["claude", "codex"].iter().any(|tool| {
                                EVENTS.contains(&event.as_str())
                                    && (is_muxrift_command(cmd, tool, event)
                                        || (*tool == "claude"
                                            && is_muxrift_command(cmd, tool, "Watch")))
                            }))
                    })
            });
            let removed = before != handlers.len();
            event_changed |= removed;
            !removed || !handlers.is_empty()
        });
        changed |= event_changed;
        !event_changed || !groups.is_empty()
    });
    changed
}

// Resolve existing links, including directory links and links to not-yet-created targets.
fn resolve(path: &Path, links: usize) -> Result<PathBuf> {
    ensure!(links < 40, "too many symlinks in {}", path.display());
    match fs::canonicalize(path) {
        Ok(target) => return Ok(target),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => {
            return Err(error).with_context(|| format!("cannot resolve {}", path.display()))
        }
    }
    if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        let link = fs::read_link(path)?;
        let target = path.parent().context("link has no parent")?.join(link);
        return resolve(&target, links + 1);
    }
    let parent = path.parent().context("path has no parent")?;
    Ok(resolve(parent, links)?.join(path.file_name().context("path has no filename")?))
}

fn make_directories(path: &Path, created: &mut Vec<PathBuf>) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    make_directories(path.parent().context("directory has no parent")?, created)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)?;
    created.push(path.to_path_buf());
    sync_parent(path)
}

fn save_manifest(path: &Path, manifest: &Manifest) -> Result<()> {
    atomic_write(path, &pretty(manifest)?, false)
}

fn atomic_write(path: &Path, bytes: &[u8], keep_mode: bool) -> Result<()> {
    let target = resolve(path, 0)?;
    let permissions: Option<Permissions> = if keep_mode {
        fs::metadata(&target)
            .ok()
            .map(|metadata| metadata.permissions())
    } else {
        None
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temporary, mut file) = loop {
        let temporary = target.with_file_name(format!(
            ".muxrift-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&temporary) {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        fs::rename(&temporary, &target)?;
        sync_parent(&target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn sync_parent(path: &Path) -> Result<()> {
    File::open(path.parent().context("file has no parent")?)?.sync_all()?;
    Ok(())
}

pub(crate) fn reply_rule_present() -> Result<bool> {
    let path = home("CODEX_HOME", ".codex")?.join("rules/muxrift.rules");
    Ok(read_optional(&path)?.as_deref() == Some(REPLY_RULE.as_bytes()))
}

fn reply_notice(requested: bool) -> Result<()> {
    if !requested && on_path("codex") && !reply_rule_present()? {
        println!("{REPLY_NOTICE}");
    }
    Ok(())
}

// A rule is an owned text file, never a hook document or a shared default.rules.
fn reply_plan(enable: bool, disable: bool, manifest: &Manifest) -> Result<Option<(PathBuf, bool)>> {
    if !enable && !disable {
        return Ok(None);
    }
    if !on_path("codex") {
        println!("Codex reply rule skipped: codex is not on PATH");
        return Ok(None);
    }
    let path = resolve(
        &home("CODEX_HOME", ".codex")?.join("rules/muxrift.rules"),
        0,
    )?;
    let current = read_optional(&path)?;
    ensure!(
        current
            .as_deref()
            .is_none_or(|bytes| bytes == REPLY_RULE.as_bytes()),
        "refusing to change {}: it contains other content",
        path.display()
    );
    println!(
        "{}: {}",
        path.display(),
        if enable {
            REPLY_RULE.trim_end()
        } else {
            "remove muxrift reply rule"
        }
    );
    if enable && (current.is_none() || manifest.codex_reply_rule.as_ref() != Some(&path)) {
        Ok(Some((path, true)))
    } else if disable && (current.is_some() || manifest.codex_reply_rule.is_some()) {
        Ok(Some((path, false)))
    } else {
        Ok(None)
    }
}

// Doctor uses the installer's parser and its actual replacement logic on clones.
// A change means install would repair a missing, duplicate or outdated handler.
pub(crate) fn hook_health(tool: &str, binary: &Path) -> Result<(bool, Option<bool>)> {
    let path = if tool == "claude" {
        home("CLAUDE_CONFIG_DIR", ".claude")?.join("settings.json")
    } else {
        home("CODEX_HOME", ".codex")?.join("hooks.json")
    };
    let doc = read_optional(&path)?
        .map(|bytes| document(&bytes, &path))
        .transpose()?
        .unwrap_or_else(|| json!({}));
    let mut hooks_ok = true;
    let mut wakes_ok = true;
    let mut wake_present = false;
    for event in EVENTS.iter().take(if tool == "claude" { 4 } else { 3 }) {
        let groups = match doc.get("hooks").and_then(|hooks| hooks.get(event)) {
            Some(value) => value
                .as_array()
                .with_context(|| format!("{}: invalid hooks for {event}", path.display()))?
                .clone(),
            None => Vec::new(),
        };
        hooks_ok &= !replace_handlers(
            &mut groups.clone(),
            &hook_command(binary, tool, event)?,
            tool,
            event,
            true,
        );
        if tool == "claude" && *event != "SessionEnd" {
            wake_present |= groups
                .iter()
                .filter_map(|group| group.get("hooks")?.as_array())
                .flatten()
                .filter_map(|handler| handler.get("command")?.as_str())
                .any(|cmd| is_muxrift_command(cmd, tool, "Watch"));
            wakes_ok &= !replace_handlers(
                &mut groups.clone(),
                &hook_command(binary, tool, "Watch")?,
                tool,
                "Watch",
                true,
            );
        }
    }
    Ok((hooks_ok, wake_present.then_some(wakes_ok)))
}
