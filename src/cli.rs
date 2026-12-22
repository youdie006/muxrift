//! Command-line interface for muxrift.

use clap::{Parser, Subcommand};

/// Arguments for the muxrift command-line interface.
#[derive(Debug, Parser)]
#[command(name = "muxrift", version, about = "multiverse harness")]
pub struct Cli {
    /// Operation to perform.
    #[command(subcommand)]
    pub command: Command,
}

/// Operations supported by muxrift.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// List live sessions
    Ls,
    /// Send a message to one session
    #[command(
        after_help = "Messages are limited to 4000 characters in the rendered envelope, including sender details and continuation-line indentation. Put long text in a file and send its path. A long backlog reaches an idle Claude session over several turns as wakes, prompts or resumes trigger hook delivery. Interactive terminal sessions wake when idle, up to 10 times between typed prompts; each wake starts a turn and spends tokens. Other idle Claude sessions wait for a prompt or resume."
    )]
    Send {
        /// Target project.
        project: String,
        /// Target session id prefix.
        #[arg(long)]
        sid: Option<String>,
        /// Queue another Codex message while one awaits pickup.
        #[arg(long)]
        append: bool,
        /// Peer request to send as one argument.
        message: String,
    },
    /// Send a message to every live session (preview without --yes)
    #[command(
        after_help = "Each rendered envelope is limited to 4000 characters, as for send. A Codex session that has not picked up its last message is skipped."
    )]
    Broadcast {
        /// Peer request to send as one argument.
        message: String,
        /// Send to the previewed recipients.
        #[arg(long)]
        yes: bool,
    },
    /// Show sent mail and its states
    Log {
        /// Number of recent events to show.
        #[arg(long, default_value_t = 20)]
        last: usize,
    },
    /// Show or take this session's waiting mail
    Inbox {
        /// Print waiting messages and confirm delivery.
        #[arg(long)]
        take: bool,
    },
    /// Remove ended or dead sessions
    Prune,
    /// Install hooks and MCP servers (preview without --yes)
    Install {
        /// Also install and register prodex.
        #[arg(long)]
        with_prodex: bool,
        /// Disable idle Claude wakes and remove installed wake handlers.
        #[arg(long)]
        no_wake: bool,
        /// Apply the previewed installation.
        #[arg(long)]
        yes: bool,
    },
    /// Undo what install changed (preview without --yes)
    Uninstall {
        /// Apply the previewed restoration.
        #[arg(long)]
        yes: bool,
    },
    /// Handle an agent hook event (called by hooks)
    Hook {
        /// Agent whose hook is being handled.
        #[arg(long)]
        tool: Option<String>,
        /// Documented hook event name.
        #[arg(long)]
        event: Option<String>,
    },
}
