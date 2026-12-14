# Working on pfwd

`pfwd` is a Rust CLI for on-demand OpenSSH local port forwarding on macOS and Linux. Keep the minimum Rust version in `Cargo.toml` and commit `Cargo.lock` with dependency updates.

## Code layout

- `src/cli.rs` defines the Clap commands and options. `src/completion.rs` generates completion scripts from those same definitions.
- `src/config.rs` loads and validates TOML. Global profiles live in `~/.config/pfwd/NAME.toml`. A bare session command uses `.pfwd.toml` in the working directory first, then the only global profile if there is one.
- `src/session.rs` owns session IDs, runtime paths, locks, and the lifecycle of OpenSSH control sockets. A session starts and stops all forwards in one profile together.
- `src/ssh.rs` builds OpenSSH argument lists and invokes `ssh` with `std::process::Command`. Keep SSH operations in OpenSSH and pass arguments directly without a shell.
- `install.sh` installs the binary through Cargo. `src/shell_setup.rs` installs completions and updates the managed PATH and completion block in supported shell startup files.

## Development checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
sh -n install.sh
```

Keep automated tests independent of live SSH hosts and use temporary directories for profiles, runtime state, and shell startup files. Preserve loopback as the default bind address and keep OpenSSH credentials in the user's SSH setup. Update the README when changing CLI behavior, profile locations, or installation steps.

`CLAUDE.md` is a relative symlink to this file. Edit `AGENTS.md` to update both entry points.
