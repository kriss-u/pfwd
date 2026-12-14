use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{
    completion::{self, Shell},
    error::{Error, Result},
};

const START: &str = "# >>> pfwd >>>";
const END: &str = "# <<< pfwd <<<";

pub fn install(shell: Shell, out: &mut impl Write) -> Result<()> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| Error::new("set HOME to an absolute path to install shell completions"))?;
    let executable = env::current_exe()
        .map_err(|error| Error::new(format!("could not locate the pfwd executable: {error}")))?;
    let bin = executable
        .parent()
        .ok_or_else(|| Error::new("could not locate the pfwd installation directory"))?;
    if bin.as_os_str().as_encoded_bytes().contains(&b':') {
        return Err(Error::new(
            "pfwd's installation directory cannot contain ':' in PATH",
        ));
    }

    let completion = env_dir("XDG_DATA_HOME", home.join(".local/share"))
        .join("pfwd/completions")
        .join(shell.file_name());
    let hook = shell_hook(shell, bin, &completion)?;
    let startup_files = startup_files(shell, &home)?;
    write_file(&file_target(&completion)?, &completion::generate(shell))?;
    writeln!(out, "Installed completions at {}", completion.display())?;
    for path in startup_files {
        update_startup(&path, &hook)?;
        writeln!(out, "Configured {}", path.display())?;
    }
    writeln!(out, "Open a new shell to load PATH and completions.")?;
    Ok(())
}

fn env_dir(name: &str, fallback: PathBuf) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or(fallback)
}

fn startup_files(shell: Shell, home: &Path) -> Result<Vec<PathBuf>> {
    match shell {
        Shell::Zsh => Ok(vec![env_dir("ZDOTDIR", home.to_path_buf()).join(".zshrc")]),
        Shell::Fish => Ok(vec![
            env_dir("XDG_CONFIG_HOME", home.join(".config")).join("fish/config.fish"),
        ]),
        Shell::Bash => {
            let mut login = home.join(".bash_profile");
            for name in [".bash_profile", ".bash_login", ".profile"] {
                let path = home.join(name);
                match fs::symlink_metadata(&path) {
                    Ok(_) => {
                        login = path;
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(Error::io("could not inspect", &path, error)),
                }
            }
            Ok(vec![home.join(".bashrc"), login])
        }
    }
}

fn shell_hook(shell: Shell, bin: &Path, completion: &Path) -> Result<String> {
    let bin = quote(shell, bin)?;
    let completion = quote(shell, completion)?;
    let path = format!(
        "case \":$PATH:\" in\n    *:{bin}:*) ;;\n    *) export PATH={bin}:\"$PATH\" ;;\nesac"
    );
    Ok(match shell {
        Shell::Bash => format!(
            "if [ -n \"${{BASH_VERSION:-}}\" ]; then\n{path}\n    if [ -r {completion} ]; then . {completion}; fi\nfi"
        ),
        Shell::Zsh => format!(
            "{path}\nif [[ -r {completion} ]]; then\n    if (( ! $+functions[compdef] )); then\n        autoload -Uz compinit\n        compinit\n    fi\n    source {completion}\nfi"
        ),
        Shell::Fish => format!(
            "fish_add_path --path {bin}\nif test -r {completion}\n    source {completion}\nend"
        ),
    })
}

fn quote(shell: Shell, path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .filter(|value| !value.chars().any(char::is_control))
        .ok_or_else(|| Error::new(format!("unsupported shell setup path: {}", path.display())))?;
    let escaped = match shell {
        Shell::Fish => value.replace('\\', "\\\\").replace('\'', "\\'"),
        Shell::Bash | Shell::Zsh => value.replace('\'', "'\\''"),
    };
    Ok(format!("'{escaped}'"))
}

fn update_startup(path: &Path, hook: &str) -> Result<()> {
    let target = file_target(path)?;
    let old = match fs::read_to_string(&target) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Error::io("could not read", &target, error)),
    };
    let new = with_hook(&old, hook)
        .map_err(|error| Error::new(format!("{}: {error}", path.display())))?;
    if old != new {
        write_file(&target, new.as_bytes())?;
    }
    Ok(())
}

fn with_hook(old: &str, hook: &str) -> Result<String> {
    let mut start = None;
    let mut end = None;
    let mut offset = 0;
    for line in old.split_inclusive('\n') {
        match line.trim_end_matches(['\r', '\n']) {
            START if start.is_none() && end.is_none() => start = Some(offset),
            END if start.is_some() && end.is_none() => end = Some(offset + line.len()),
            START | END => return Err(Error::new("invalid pfwd shell setup markers")),
            _ => {}
        }
        offset += line.len();
    }

    let block = format!("{START}\n{hook}\n{END}\n");
    match (start, end) {
        (Some(start), Some(end)) => Ok(format!("{}{block}{}", &old[..start], &old[end..])),
        (None, None) => {
            let separator = if old.is_empty() || old.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            Ok(format!("{old}{separator}{block}"))
        }
        _ => Err(Error::new("incomplete pfwd shell setup block")),
    }
}

fn file_target(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(path.to_path_buf()),
        Ok(meta) if meta.is_symlink() => {
            let target = path
                .canonicalize()
                .map_err(|error| Error::io("could not resolve", path, error))?;
            file_target(&target)
        }
        Ok(_) => Err(Error::new(format!(
            "expected a regular file at {}",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(Error::io("could not inspect", path, error)),
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::new("file has no parent directory"))?;
    let io_error = |error| Error::io("could not write", path, error);
    fs::create_dir_all(dir).map_err(io_error)?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(io_error)?;
    match fs::metadata(path) {
        Ok(meta) => file
            .as_file()
            .set_permissions(meta.permissions())
            .map_err(io_error)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }
    file.write_all(bytes).map_err(io_error)?;
    file.persist(path).map_err(|error| io_error(error.error))?;
    Ok(())
}
