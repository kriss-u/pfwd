use clap::{Args, Parser, Subcommand};

use crate::completion::Shell;

#[derive(Parser)]
#[command(version, about = "Manage on-demand OpenSSH local port forwards")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Start the forwards for a profile or ad-hoc session.
    #[command(visible_alias = "start")]
    Up(TargetOptions),
    /// Stop the forwards for a profile or ad-hoc session.
    #[command(visible_alias = "stop")]
    Down(TargetOptions),
    /// Show the state and configured forwards for a session.
    Status(TargetOptions),
    /// List profiles and their state.
    Ls,
    /// Print a shell completion script.
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
    /// Install completions and configure PATH for your shell.
    InstallCompletion {
        /// Shell to configure. Defaults to the shell in $SHELL.
        #[arg(long, value_enum)]
        shell: Option<Shell>,
    },
}

#[derive(Args)]
pub struct TargetOptions {
    /// Global profile name. Defaults to .pfwd.toml or the only global profile.
    #[arg(value_name = "PROFILE", conflicts_with_all = ["host", "ports"])]
    profile: Option<String>,
    /// OpenSSH host alias for an ad-hoc session.
    #[arg(long, requires = "ports")]
    host: Option<String>,
    /// Comma-separated ports for an ad-hoc session.
    #[arg(short, long, requires = "host")]
    ports: Option<String>,
}

pub enum Target {
    Named(String),
    Automatic,
    AdHoc { host: String, ports: String },
}

impl TargetOptions {
    pub fn into_target(self) -> Target {
        if let Some(profile) = self.profile {
            Target::Named(profile)
        } else if let Some((host, ports)) = self.host.zip(self.ports) {
            Target::AdHoc { host, ports }
        } else {
            Target::Automatic
        }
    }
}
