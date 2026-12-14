#!/bin/sh
set -eu

case "${1:-}" in
    -h|--help)
        printf '%s\n' 'Usage: ./install.sh [--shell bash|zsh|fish]' \
            'Install pfwd to ~/.local/bin and set up PATH and shell completions.' \
            'Set PFWD_INSTALL_ROOT to choose another installation directory.'
        exit 0
        ;;
    --shell)
        if [ "$#" -ne 2 ]; then
            printf '%s\n' 'Usage: ./install.sh [--shell bash|zsh|fish]' >&2
            exit 2
        fi
        shell=$2
        ;;
    '')
        shell=$(ps -p "$PPID" -o comm= 2>/dev/null || true)
        shell=${shell##*/}
        shell=${shell#-}
        case "$shell" in
            bash|zsh|fish) ;;
            *) shell=${SHELL:-}; shell=${shell##*/} ;;
        esac
        ;;
    *)
        printf '%s\n' 'Usage: ./install.sh [--shell bash|zsh|fish]' >&2
        exit 2
        ;;
esac

case "$shell" in
    bash|zsh|fish) ;;
    *)
        printf '%s\n' 'Choose a supported shell with --shell bash, --shell zsh, or --shell fish.' >&2
        exit 2
        ;;
esac

source_dir=$(CDPATH='' cd "$(dirname "$0")" && pwd -P)
install_root=${PFWD_INSTALL_ROOT:-"$HOME/.local"}
if command -v cargo >/dev/null 2>&1; then
    cargo=cargo
else
    cargo=${CARGO_HOME:-"$HOME/.cargo"}/bin/cargo
    if [ ! -x "$cargo" ]; then
        printf '%s\n' 'Cargo is required. Install Rust from https://rustup.rs and run the installer again.' >&2
        exit 1
    fi
fi
"$cargo" install --locked --path "$source_dir" --root "$install_root"
"$install_root/bin/pfwd" install-completion --shell "$shell"
