use std::{ffi::OsStr, io::Write, process::ExitCode};

use clap::Parser;

mod cli;
mod commands;
mod doctor;
mod hook_claude;
mod hook_codex;
mod hook_common;
mod hook_watch;
mod install;
mod tools;
mod update;

fn main() -> ExitCode {
    // Dispatch before clap so even help flags, -- and non-UTF-8 reach the tool.
    if let Some(tool) = std::env::args_os()
        .nth(1)
        .and_then(|arg| match arg.to_str() {
            Some("wiki") => Some("sessionwiki"),
            Some("account") => Some("swapdex"),
            Some("pro") => Some("prodex"),
            _ => None,
        })
    {
        return tools::run(tool, std::env::args_os().skip(2));
    }
    let cli = match cli::Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            if std::env::args_os().nth(1).as_deref() == Some(OsStr::new("hook"))
                && error.use_stderr()
            {
                hook_error(&error.to_string());
                return ExitCode::SUCCESS;
            }
            error.exit();
        }
    };
    match cli.command {
        cli::Command::Hook { tool, event } => {
            if tool.as_deref() == Some("claude") && event.as_deref() == Some("Watch") {
                return match hook_watch::run() {
                    Ok(true) => ExitCode::from(2),
                    Ok(false) => ExitCode::SUCCESS,
                    Err(error) => {
                        hook_error(&format!("{error:#}"));
                        ExitCode::SUCCESS
                    }
                };
            }
            let result = if tool.as_deref() == Some("codex") {
                hook_codex::run(event.as_deref())
            } else {
                hook_claude::run(tool.as_deref(), event.as_deref())
            };
            if let Err(error) = result {
                hook_error(&format!("{error:#}"));
            }
            ExitCode::SUCCESS
        }
        cli::Command::Install {
            with_prodex,
            no_wake,
            codex_replies,
            no_codex_replies,
            yes,
        } => installer_result(install::install(
            with_prodex,
            no_wake,
            codex_replies,
            no_codex_replies,
            yes,
        )),
        cli::Command::Uninstall { yes } => installer_result(install::uninstall(yes)),
        cli::Command::Doctor => command_result(doctor::run()),
        cli::Command::Update { yes } => installer_result(update::run(yes)),
        command => command_result(commands::run(command)),
    }
}

fn command_result(result: anyhow::Result<bool>) -> ExitCode {
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            commands::error(&format!("{error:#}"));
            ExitCode::from(1)
        }
    }
}

fn installer_result(result: anyhow::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            commands::error(&format!("{error:#}"));
            ExitCode::from(1)
        }
    }
}

fn hook_error(error: &str) {
    let _ = writeln!(
        std::io::stderr().lock(),
        "muxrift hook: {}",
        error.split_whitespace().collect::<Vec<_>>().join(" ")
    );
}
