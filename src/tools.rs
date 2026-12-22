//! Companion tool execution and bounded read-only probes.

use anyhow::{bail, ensure, Context, Result};
#[cfg(unix)]
use std::os::unix::{fs::PermissionsExt, process::CommandExt};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn find(program: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join(program))
        .find(|path| {
            fs::metadata(path).is_ok_and(|metadata| {
                #[cfg(unix)]
                {
                    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                }
                #[cfg(not(unix))]
                {
                    metadata.is_file()
                }
            })
        })
}

pub(crate) fn run(tool: &str, args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut command = Command::new(tool);
    command.args(args);
    #[cfg(unix)]
    let error = command.exec();
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => return ExitCode::from(status.code().unwrap_or(1) as u8),
        Err(error) => error,
    };
    if error.kind() == io::ErrorKind::NotFound {
        eprintln!(
            "muxrift: {tool} is not on PATH; npm install -g @youdie006/{tool}{}",
            if tool == "prodex" {
                " (needs a ChatGPT Pro subscription)"
            } else {
                ""
            }
        );
        ExitCode::from(127)
    } else {
        crate::commands::error(&format!("cannot run {tool}: {error}"));
        ExitCode::from(1)
    }
}

// Drain concurrently so a full pipe cannot block the child. Both child exit and
// EOF share the deadline: a descendant inheriting stdout cannot hang a probe.
pub(crate) fn probe(program: &Path, args: &[&str], limit: Duration) -> Result<String> {
    let deadline = Instant::now() + limit;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {}", program.display()))?;
    let mut stdout = child.stdout.take().context("probe stdout is missing")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        // Keep probe output bounded even for a broken executable.
        let result = stdout
            .by_ref()
            .take(65_536)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = tx.send(result);
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "{} {} timed out after {} s",
                program.display(),
                args.join(" "),
                limit.as_secs()
            );
        }
        thread::sleep(Duration::from_millis(20));
    };
    ensure!(
        status.success(),
        "{} {} failed ({status}); check npm and network access",
        program.display(),
        args.join(" ")
    );
    let bytes = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .with_context(|| {
            format!(
                "{} {} timed out after {} s",
                program.display(),
                args.join(" "),
                limit.as_secs()
            )
        })??;
    Ok(String::from_utf8(bytes)?.trim().to_owned())
}

pub(crate) fn version(program: &Path) -> Result<String> {
    let text = probe(program, &["--version"], Duration::from_secs(5))?;
    text.split_whitespace()
        .find(|part| {
            part.trim_start_matches('v')
                .starts_with(|c: char| c.is_ascii_digit())
        })
        .map(|part| part.trim_start_matches('v').to_owned())
        .context("--version did not report a version")
}
