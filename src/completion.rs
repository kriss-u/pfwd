use std::{env, path::Path};

use clap::{CommandFactory, ValueEnum};

use crate::{
    cli::Cli,
    error::{Error, Result},
};

#[derive(Clone, Copy, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}

impl Shell {
    pub fn from_env() -> Result<Self> {
        let shell = env::var_os("SHELL").ok_or_else(|| {
            Error::new("could not detect the shell; specify --shell bash, zsh, or fish")
        })?;
        let name = Path::new(&shell)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        Self::from_str(name, false).map_err(|_| {
            Error::new(format!(
                "unsupported shell {name:?}; specify --shell bash, zsh, or fish"
            ))
        })
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Bash => "pfwd.bash",
            Self::Zsh => "_pfwd",
            Self::Fish => "pfwd.fish",
        }
    }
}

pub fn generate(shell: Shell) -> Vec<u8> {
    let generator = match shell {
        Shell::Bash => clap_complete::Shell::Bash,
        Shell::Zsh => clap_complete::Shell::Zsh,
        Shell::Fish => clap_complete::Shell::Fish,
    };
    let mut script = Vec::new();
    clap_complete::generate(generator, &mut Cli::command(), "pfwd", &mut script);
    script
}
