# pfwd

`pfwd` starts and stops SSH local port forwards from named profiles. It uses the system OpenSSH client and a separate control socket for each session. Keep forwarding rules out of `~/.ssh/config` and open the ports you need on demand.

## Install

On macOS or Linux, you need Rust 1.89 or newer and the OpenSSH client (`ssh`) on your `PATH`. If you need Rust, follow the [rustup installation guide](https://rust-lang.github.io/rustup/installation/index.html).

### Install with shell completions

Clone the repository and run the installer.

```sh
git clone https://github.com/kriss-u/pfwd.git
cd pfwd
./install.sh
```

The installer puts `pfwd` in `~/.local/bin`, generates completions, and sets up PATH and completion loading for Bash, Zsh, or Fish. Use `./install.sh --shell zsh` to select a shell explicitly. Set `PFWD_INSTALL_ROOT` to choose another installation root. Open a new terminal and check the installation.

```sh
pfwd --version
pfwd ls
```

### Install with Cargo

Run these commands in Bash or Zsh to install directly from GitHub and configure your shell.

```sh
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
cargo install --locked --git https://github.com/kriss-u/pfwd.git --root "${CARGO_HOME:-$HOME/.cargo}"
pfwd install-completion
pfwd --version
```

For a local checkout, replace `--git https://github.com/kriss-u/pfwd.git` with `--path .`. This installs `pfwd` under the Cargo home directory, normally `~/.cargo/bin`. The `export` makes it available in the current shell, and `pfwd install-completion` configures future shells. [Cargo install reference](https://doc.rust-lang.org/cargo/commands/cargo-install.html)

To manage completions yourself, run `pfwd completions bash`, `pfwd completions zsh`, or `pfwd completions fish` to print the generated script.

## Configure a profile

Give OpenSSH the host alias and connection details in `~/.ssh/config`.

```sshconfig
Host lab
    HostName 10.10.20.30
    User bob
    IdentityFile ~/.ssh/lab_ed25519
```

OpenSSH reads your existing host aliases, credentials, agent settings, and jump hosts. Move any permanent forwarding entries you want `pfwd` to manage out of the SSH config, including matching `Host *` blocks. OpenSSH still applies forwards that remain in its own config.

Save the profile below as `~/.config/pfwd/my-proj.toml` for `pfwd up my-proj`, or as `.pfwd.toml` in the current directory for `pfwd up`.

```toml
host = "lab"

# Web app listening on the SSH server's loopback interface.
[[forward]]
local = 3000
remote = "127.0.0.1:3000"

# Database reachable from the SSH server.
[[forward]]
bind = "127.0.0.1"
local = 15432
remote = "postgres.internal:5432"
```

`bind` defaults to `127.0.0.1`. It accepts IPv4 and IPv6 addresses. Remote destinations use `host:port`, or `[IPv6]:port` for an IPv6 literal. The remote address is reached from the SSH server, so a remote `127.0.0.1` refers to that server.

A profile name selects the corresponding global profile. Without a name or ad-hoc options, `pfwd` uses `.pfwd.toml` in the current directory if it exists. Otherwise it uses the only global profile. If you have several profiles, pass a name or run `pfwd ls` to see the choices. Each directory-local profile has its own session.

## Commands

| Command | Behavior |
| --- | --- |
| `pfwd up [PROFILE]` | Start the profile's local forwards. Succeeds if the session is already running. `start` is an alias. |
| `pfwd down [PROFILE]` | Ask OpenSSH to stop the session. Succeeds if it is already stopped. `stop` is an alias. |
| `pfwd status [PROFILE]` | Show the SSH master state and configured forwards. Exits with status 1 if stopped. |
| `pfwd ls` | List global profiles and the current directory's `.pfwd.toml`, if present. |
| `pfwd completions SHELL` | Print completion code for Bash, Zsh, or Fish. |
| `pfwd install-completion [--shell SHELL]` | Install completion and PATH setup for the selected shell. Defaults to `$SHELL`. |

From a directory with a `.pfwd.toml` profile, start the forwards before running an application that needs them.

```bash
cd ~/code/my-proj
pfwd up
npm run dev
# After stopping the development server:
pfwd down
```

Use the global profile above to reach a web service and PostgreSQL through `lab`.

```bash
pfwd up my-proj
curl http://127.0.0.1:3000/
psql -h 127.0.0.1 -p 15432
pfwd down my-proj
```

### Ad-hoc forwarding

Pass an SSH host alias and a comma-separated list of ports to forward each port from local `127.0.0.1` to the matching port on the remote `127.0.0.1`. Port order is immaterial.

```bash
pfwd up --host lab -p 3000,8080,8040
pfwd status --host lab -p 8040,3000,8080
pfwd down --host lab -p 3000,8040,8080
```

## Security and sessions

- Project files supply a host alias and local forwards. `pfwd` validates names, addresses, and ports, rejects repeated listeners and unknown TOML fields, and invokes OpenSSH directly with separate arguments.
- The default loopback bind limits access to the local machine. An explicit bind such as `0.0.0.0` can expose a forwarded service to other machines.
- OpenSSH handles authentication and host-key checks using its own configuration. Keep SSH credentials in your normal OpenSSH setup.
- `pfwd` keeps control sockets and per-session locks in an owner-only `0700` directory. It uses `$XDG_RUNTIME_DIR/pfwd` when the base directory is usable and the socket path fits. Otherwise it uses `/tmp/pfwd-<uid>`.

## Troubleshooting

- **The local port is already in use.** Stop the program listening on that address and port, or change `local` and start the profile again. Check for leftover `LocalForward` entries in your SSH config. `pfwd` prints the original OpenSSH diagnostic when setup fails.
- **SSH cannot connect or authenticate.** Try `ssh lab` to check the alias, connection, and authentication directly. Replace `lab` with the profile's `host`.
- **Status is running, but the application cannot connect.** `status` checks the SSH master. Check whether the service is listening at the configured remote address and whether the SSH server can reach it. OpenSSH connects to the remote service when a client uses the local port.
- **The profile changed while the tunnel was up.** Stop it before changing the host or repository path, since those identify the session. To apply forward changes, run `pfwd down` followed by `pfwd up`. If you already changed the host, restore the earlier value to stop the original tunnel.
- **The runtime directory is unsafe.** Use an owned runtime directory, and ensure its `pfwd` subdirectory has mode `0700`. `pfwd` rejects symlinks and incorrectly owned session directories.

## Development

```bash
cargo fmt
cargo clippy --all-targets --all-features -- -D warnings
cargo test
```

Unit tests exercise configuration, session IDs, runtime paths, and SSH argument construction without a live SSH server.
