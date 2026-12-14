use std::{
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io,
    mem::size_of,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

use crate::{
    config::{Profile, Source},
    error::{Error, Result},
    ssh::{self, Control},
};

const ID_BYTES: usize = 12;
const SOCKET_NAME_LEN: usize = ID_BYTES * 2 + ".sock".len();
// macOS has a 104-byte sun_path. OpenSSH temporarily adds a dot and 16 characters.
const MAX_SOCKET_PATH: usize = 104 - 1 - 17;

pub struct Runtime {
    dir: PathBuf,
}

impl Runtime {
    pub fn open() -> Result<Self> {
        // SAFETY: geteuid takes no arguments and has no caller preconditions.
        let uid = unsafe { libc::geteuid() };
        let dir = env::var_os("XDG_RUNTIME_DIR")
            .as_deref()
            .map(Path::new)
            .and_then(|base| xdg_dir(base, uid))
            .unwrap_or_else(|| PathBuf::from(format!("/tmp/pfwd-{uid}")));
        ensure_private_dir(&dir, uid)?;
        Ok(Self { dir })
    }

    pub fn session<'a>(&'a self, profile: &'a Profile) -> Session<'a> {
        let id = session_id(profile);
        Session {
            profile,
            socket: self.dir.join(format!("{id}.sock")),
            lock_path: self.dir.join(format!("{id}.lock")),
            runtime: &self.dir,
        }
    }
}

fn xdg_dir(base: &Path, uid: u32) -> Option<PathBuf> {
    let dir = base.join("pfwd");
    let bytes = dir.as_os_str().as_bytes();
    if !base.is_absolute()
        || bytes.len() + 1 + SOCKET_NAME_LEN > MAX_SOCKET_PATH
        || bytes
            .iter()
            .any(|byte| b"%$".contains(byte) || byte.is_ascii_control())
    {
        return None;
    }
    fs::metadata(base)
        .ok()
        .filter(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o722 == 0o700)
        .map(|_| dir)
}

fn ensure_private_dir(dir: &Path, uid: u32) -> Result<()> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(Error::io("could not create runtime directory", dir, error)),
    }
    let metadata = fs::symlink_metadata(dir)
        .map_err(|error| Error::io("could not inspect runtime directory", dir, error))?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700 {
        return Err(Error::new(format!(
            "unsafe runtime path {}; expected a directory owned by uid {uid} with mode 0700",
            dir.display()
        )));
    }
    Ok(())
}

fn session_id(profile: &Profile) -> String {
    let mut digest = Sha256::new();
    let (kind, project): (u8, &[u8]) = match &profile.source {
        Source::Global(name) => (0, name.as_bytes()),
        Source::Local(path) => (1, path.as_os_str().as_bytes()),
        Source::AdHoc => (2, &[]),
    };
    digest.update([kind]);
    digest.update(project);
    digest.update([0]);
    digest.update(profile.config.host.as_bytes());
    digest.update([0]);
    if matches!(&profile.source, Source::AdHoc) {
        for forward in &profile.config.forwards {
            digest.update(forward.local.port().to_be_bytes());
        }
    }
    let hash = digest.finalize();
    let mut id = [0; size_of::<u128>()];
    id[size_of::<u128>() - ID_BYTES..].copy_from_slice(&hash[..ID_BYTES]);
    format!("{:0width$x}", u128::from_be_bytes(id), width = 2 * ID_BYTES)
}

#[derive(PartialEq, Eq)]
enum State {
    Missing,
    Stale,
    Running,
}

pub struct Session<'a> {
    profile: &'a Profile,
    socket: PathBuf,
    lock_path: PathBuf,
    runtime: &'a Path,
}

impl Session<'_> {
    // True means this invocation started the session.
    pub fn up(&self) -> Result<bool> {
        let _lock = self.lock()?;
        match self.state()? {
            State::Running => return Ok(false),
            State::Stale => self.remove_stale_socket()?,
            State::Missing => {}
        }
        ssh::start(&self.profile.config, &self.socket, self.runtime)?;
        if self.state()? != State::Running {
            return Err(Error::new(format!(
                "OpenSSH did not leave an active control socket at {}",
                self.socket.display()
            )));
        }
        Ok(true)
    }

    // True means this invocation stopped the session.
    pub fn down(&self) -> Result<bool> {
        let _lock = self.lock()?;
        match self.state()? {
            State::Missing => return Ok(false),
            State::Stale => {
                self.remove_stale_socket()?;
                return Ok(false);
            }
            State::Running => {}
        }
        let host = &self.profile.config.host;
        let output = ssh::control(Control::Exit, host, &self.socket)?;
        if !output.status.success() {
            return match self.state()? {
                State::Missing => Ok(false),
                State::Stale => {
                    self.remove_stale_socket()?;
                    Ok(false)
                }
                State::Running => Err(ssh::control_error("stop", host, &output)),
            };
        }

        // The master can acknowledge exit just before unlinking its socket.
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.socket_exists()? {
            if Instant::now() >= deadline {
                return Err(Error::new(format!(
                    "OpenSSH acknowledged exit but its control socket remains at {}",
                    self.socket.display()
                )));
            }
            thread::sleep(Duration::from_millis(20));
        }
        Ok(true)
    }

    pub fn is_running(&self) -> Result<bool> {
        let _lock = self.lock()?;
        Ok(self.state()? == State::Running)
    }

    fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.lock_path)
            .map_err(|error| Error::io("could not open session lock", &self.lock_path, error))?;
        file.lock()
            .map_err(|error| Error::io("could not lock session", &self.lock_path, error))?;
        Ok(file)
    }

    fn state(&self) -> Result<State> {
        if !self.socket_exists()? {
            return Ok(State::Missing);
        }
        let host = &self.profile.config.host;
        let output = ssh::control(Control::Check, host, &self.socket)?;
        if output.status.success() {
            return Ok(State::Running);
        }
        // A failed SSH check alone does not prove the socket has no listener.
        match UnixStream::connect(&self.socket) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(State::Missing),
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => Ok(State::Stale),
            _ => Err(ssh::control_error("check", host, &output)),
        }
    }

    fn socket_exists(&self) -> Result<bool> {
        match fs::symlink_metadata(&self.socket) {
            Ok(meta) if meta.file_type().is_socket() => Ok(true),
            Ok(_) => Err(Error::new(format!(
                "expected an OpenSSH control socket at {}",
                self.socket.display()
            ))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::io(
                "could not inspect control socket",
                &self.socket,
                error,
            )),
        }
    }

    fn remove_stale_socket(&self) -> Result<()> {
        match fs::remove_file(&self.socket) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::io(
                "could not remove stale control socket",
                &self.socket,
                error,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn profile(source: Source, host: &str) -> Profile {
        let mut profile = Profile::ad_hoc(host.into(), "3000").unwrap();
        profile.source = source;
        profile
    }

    #[test]
    fn ids_are_deterministic_and_include_project_kind_and_host() {
        let a = profile(Source::Global("my-proj".into()), "lab");
        let b = profile(Source::Global("my-proj".into()), "lab");
        let c = profile(Source::Global("my-proj".into()), "other-host");
        let d = profile(Source::Global("another-project".into()), "lab");
        let local_a = profile(Source::Local("/a/my-proj/.pfwd.toml".into()), "lab");
        let local_b = profile(Source::Local("/b/my-proj/.pfwd.toml".into()), "lab");
        let id = session_id(&a);
        assert_eq!(id, "8be0f6084e4f3c1f554d273e");
        assert_eq!(id, session_id(&b));
        for other in [&c, &d, &local_a, &local_b] {
            assert_ne!(id, session_id(other));
        }
        assert_ne!(session_id(&local_a), session_id(&local_b));
    }

    #[test]
    fn reordered_ad_hoc_ports_share_a_session() {
        let a = Profile::ad_hoc("lab".into(), "3000,8080,8040").unwrap();
        let b = Profile::ad_hoc("lab".into(), "8040,03000,8080").unwrap();
        let c = Profile::ad_hoc("lab".into(), "8040,3000").unwrap();
        assert_eq!(session_id(&a), session_id(&b));
        assert_ne!(session_id(&a), session_id(&c));
    }

    #[test]
    fn builds_short_socket_paths_and_rejects_unsafe_runtime_parents() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let uid = fs::metadata(temp.path()).unwrap().uid();
        let runtime = Runtime {
            dir: xdg_dir(temp.path(), uid).unwrap(),
        };
        let profile = Profile::ad_hoc("lab".into(), "3000").unwrap();
        let session = runtime.session(&profile);
        assert_eq!(
            session.socket,
            temp.path()
                .join("pfwd")
                .join(format!("{}.sock", session_id(&profile)))
        );
        assert!(session.socket.as_os_str().as_bytes().len() <= MAX_SOCKET_PATH);
        assert!(xdg_dir(&temp.path().join("x".repeat(104)), uid).is_none());
        assert!(xdg_dir(Path::new("relative"), uid).is_none());
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(xdg_dir(temp.path(), uid).is_none());
    }

    #[test]
    fn runtime_directory_must_be_private_and_cannot_be_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let uid = fs::metadata(temp.path()).unwrap().uid();
        let dir = temp.path().join("pfwd");
        ensure_private_dir(&dir, uid).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        let link = temp.path().join("link");
        symlink(&dir, &link).unwrap();
        assert!(ensure_private_dir(&link, uid).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_private_dir(&dir, uid).is_err());
    }
}
