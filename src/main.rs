mod cli;
mod completion;
mod config;
mod error;
mod session;
mod shell_setup;
mod ssh;

use std::{
    io::{self, Write},
    process::ExitCode,
};

use clap::Parser;
use cli::{Cli, Command, Target};
use config::{LocalForward, Profile, Source};
use error::Result;
use session::Runtime;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut out = io::stdout().lock();
    match run(cli.command, &mut out) {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(io::stderr(), "error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command, out: &mut impl Write) -> Result<ExitCode> {
    match command {
        Command::Up(options) => run_session(Action::Up, options.into_target(), out),
        Command::Down(options) => run_session(Action::Down, options.into_target(), out),
        Command::Status(options) => run_session(Action::Status, options.into_target(), out),
        Command::Ls => list(out),
        Command::Completions { shell } => {
            out.write_all(&completion::generate(shell))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::InstallCompletion { shell } => {
            let shell = shell.map_or_else(completion::Shell::from_env, Ok)?;
            shell_setup::install(shell, out)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

enum Action {
    Up,
    Down,
    Status,
}

fn run_session(action: Action, target: Target, out: &mut impl Write) -> Result<ExitCode> {
    let profile = match target {
        Target::Named(name) => Source::named(name)?.load()?,
        Target::Automatic => Source::automatic()?.load()?,
        Target::AdHoc { host, ports } => Profile::ad_hoc(host, &ports)?,
    };
    let runtime = Runtime::open()?;
    let session = runtime.session(&profile);
    let name = profile.source.label();
    let host = &profile.config.host;
    let forwards = &profile.config.forwards;
    match action {
        Action::Up => {
            if session.up()? {
                writeln!(out, "{name} -> {host}\n")?;
                write_forwards(out, forwards, true)?;
                let noun = if forwards.len() == 1 {
                    "forward"
                } else {
                    "forwards"
                };
                writeln!(out, "\n{} {noun} active", forwards.len())?;
            } else {
                writeln!(out, "{name} is already running")?;
            }
        }
        Action::Down => {
            if session.down()? {
                writeln!(out, "{name} stopped")?;
            } else {
                writeln!(out, "{name} is already stopped")?;
            }
        }
        Action::Status => {
            let running = session.is_running()?;
            writeln!(out, "{name} -> {host}\nstatus: {}\n", state_label(running))?;
            write_forwards(out, forwards, false)?;
            if !running {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn state_label(running: bool) -> &'static str {
    if running { "running" } else { "stopped" }
}

fn write_forwards(out: &mut impl Write, forwards: &[LocalForward], header: bool) -> io::Result<()> {
    let width = forwards
        .iter()
        .map(|forward| forward.local.to_string().len())
        .max()
        .unwrap_or(0)
        .max("LOCAL".len());
    if header {
        writeln!(out, "{:<width$}    REMOTE", "LOCAL")?;
    }
    for forward in forwards {
        writeln!(
            out,
            "{:<width$} -> {}",
            forward.local.to_string(),
            forward.remote
        )?;
    }
    Ok(())
}

struct Row {
    name: String,
    host: String,
    status: &'static str,
    ports: String,
}

fn list(out: &mut impl Write) -> Result<ExitCode> {
    let sources = config::known_sources()?;
    let runtime = Runtime::open()?;
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for source in sources {
        let mut row = Row {
            name: source.label().to_owned(),
            host: "-".to_owned(),
            status: "error",
            ports: "-".to_owned(),
        };
        match source.load() {
            Ok(profile) => {
                match runtime.session(&profile).is_running() {
                    Ok(running) => row.status = state_label(running),
                    Err(error) => errors.push(error),
                }
                row.host = profile.config.host;
                row.ports = profile
                    .config
                    .forwards
                    .iter()
                    .map(|forward| forward.local.port().to_string())
                    .collect::<Vec<_>>()
                    .join(",");
            }
            Err(error) => errors.push(error),
        }
        rows.push(row);
    }

    let profile_width = rows
        .iter()
        .map(|row| row.name.len())
        .max()
        .unwrap_or(0)
        .max(7);
    let host_width = rows
        .iter()
        .map(|row| row.host.len())
        .max()
        .unwrap_or(0)
        .max(4);
    writeln!(
        out,
        "{:<profile_width$}  {:<host_width$}  {:<7}  PORTS",
        "PROFILE", "HOST", "STATUS"
    )?;
    for row in rows {
        writeln!(
            out,
            "{:<profile_width$}  {:<host_width$}  {:<7}  {}",
            row.name, row.host, row.status, row.ports
        )?;
    }
    for error in &errors {
        writeln!(io::stderr(), "error: {error}")?;
    }
    Ok(if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
