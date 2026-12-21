use std::{ffi::OsStr, io::Write, process::ExitCode};

use clap::Parser;

mod cli;
mod commands;
mod hook_claude;
mod hook_codex;
mod hook_common;
mod install;

fn main() -> ExitCode {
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
        cli::Command::Install { with_prodex, yes } => {
            installer_result(install::install(with_prodex, yes))
        }
        cli::Command::Uninstall { yes } => installer_result(install::uninstall(yes)),
        command => match commands::run(command) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(1),
            Err(error) => {
                commands::error(&format!("{error:#}"));
                ExitCode::from(1)
            }
        },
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
