use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::{Command, Output, Stdio},
};

use crate::{
    config::ProjectConfig,
    error::{Error, Result},
};

#[derive(Clone, Copy)]
pub enum Control {
    Check,
    Exit,
}

fn command() -> Command {
    let mut command = Command::new("ssh");
    command.env("LC_ALL", "C");
    command
}

fn start_command(config: &ProjectConfig, socket: &Path) -> Command {
    let mut command = command();
    command.arg("-M").arg("-S").arg(socket).args([
        "-fNT",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ClearAllForwardings=no",
    ]);
    for forward in &config.forwards {
        command
            .arg("-L")
            .arg(format!("{}:{}", forward.local, forward.remote));
    }
    command.arg(&config.host);
    command
}

fn control_command(operation: Control, host: &str, socket: &Path) -> Command {
    let operation = match operation {
        Control::Check => "check",
        Control::Exit => "exit",
    };
    let mut command = command();
    command.arg("-S").arg(socket).args(["-O", operation, host]);
    command
}

pub fn start(config: &ProjectConfig, socket: &Path, runtime: &Path) -> Result<()> {
    // The background master can keep stderr open. A pipe would wait for its EOF.
    let capture_error = |error| Error::io("could not capture OpenSSH stderr in", runtime, error);
    let mut stderr = tempfile::tempfile_in(runtime).map_err(capture_error)?;
    let status = start_command(config, socket)
        .stdin(Stdio::inherit())
        .stderr(stderr.try_clone().map_err(capture_error)?)
        .status()
        .map_err(|error| Error::new(format!("could not run OpenSSH (ssh): {error}")))?;
    if status.success() {
        return Ok(());
    }

    let mut captured = Vec::new();
    stderr.seek(SeekFrom::Start(0)).map_err(capture_error)?;
    stderr.read_to_end(&mut captured).map_err(capture_error)?;
    let captured = String::from_utf8_lossy(&captured);
    let message = occupied_port(&captured).map_or_else(
        || {
            format!(
                "failed to establish SSH connection to {:?} ({status})",
                config.host
            )
        },
        |port| format!("local port {port} is already in use"),
    );
    Err(with_stderr(message, &captured))
}

pub fn control(operation: Control, host: &str, socket: &Path) -> Result<Output> {
    control_command(operation, host, socket)
        .output()
        .map_err(|error| Error::new(format!("could not run OpenSSH (ssh): {error}")))
}

pub fn control_error(action: &str, host: &str, output: &Output) -> Error {
    with_stderr(
        format!(
            "could not {action} SSH session for {host:?} ({})",
            output.status
        ),
        &String::from_utf8_lossy(&output.stderr),
    )
}

fn with_stderr(mut message: String, stderr: &str) -> Error {
    let stderr = stderr.trim_end();
    if !stderr.is_empty() {
        message.push_str("\n\n");
        message.push_str(stderr);
    }
    Error::new(message)
}

fn occupied_port(stderr: &str) -> Option<u16> {
    stderr.lines().find_map(|line| {
        let endpoint = line.strip_suffix(": Address already in use")?;
        let (_, port) = endpoint.strip_prefix("bind ")?.rsplit_once(':')?;
        port.parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn constructs_start_arguments() {
        let config = ProjectConfig::parse(
            "host = 'lab'\n[[forward]]\nlocal = 3000\nremote = '127.0.0.1:3000'\n",
        )
        .unwrap();
        let command = start_command(&config, Path::new("/tmp/pfwd test/a.sock"));
        assert_eq!(command.get_program(), "ssh");
        let args = [
            "-M",
            "-S",
            "/tmp/pfwd test/a.sock",
            "-fNT",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ClearAllForwardings=no",
            "-L",
            "127.0.0.1:3000:127.0.0.1:3000",
            "lab",
        ];
        assert!(command.get_args().eq(args.map(OsStr::new)));
    }

    #[test]
    fn constructs_control_arguments() {
        for (operation, arg) in [(Control::Check, "check"), (Control::Exit, "exit")] {
            let command = control_command(operation, "lab", Path::new("/tmp/a.sock"));
            assert_eq!(command.get_program(), "ssh");
            let args = ["-S", "/tmp/a.sock", "-O", arg, "lab"];
            assert!(command.get_args().eq(args.map(OsStr::new)));
        }
    }

    #[test]
    fn recognizes_local_bind_conflicts() {
        assert_eq!(
            occupied_port("bind [127.0.0.1]:3000: Address already in use\n"),
            Some(3000)
        );
        assert_eq!(
            occupied_port("bind [::1]:8040: Address already in use\n"),
            Some(8040)
        );
        assert_eq!(occupied_port("ssh: Could not resolve hostname lab"), None);
    }
}
