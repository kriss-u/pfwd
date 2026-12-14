use std::{
    collections::HashSet,
    env, fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::error::{Error, Result};

const LOCAL_FILE: &str = ".pfwd.toml";

#[derive(Debug)]
pub struct ProjectConfig {
    pub host: String,
    pub forwards: Vec<LocalForward>,
}

#[derive(Debug)]
pub struct LocalForward {
    pub local: SocketAddr,
    pub remote: Remote,
}

#[derive(Debug)]
pub struct Remote {
    host: RemoteHost,
    port: u16,
}

#[derive(Debug)]
enum RemoteHost {
    Ip(IpAddr),
    Dns(String),
}

impl std::fmt::Display for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.host {
            RemoteHost::Ip(ip) => write!(f, "{}", SocketAddr::new(*ip, self.port)),
            RemoteHost::Dns(host) => write!(f, "{host}:{}", self.port),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    host: String,
    #[serde(default, rename = "forward")]
    forwards: Vec<RawForward>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawForward {
    bind: Option<String>,
    local: i64,
    remote: String,
}

impl ProjectConfig {
    pub fn parse(contents: &str) -> Result<Self> {
        let raw = toml::from_str::<RawConfig>(contents)
            .map_err(|err| Error::new(format!("invalid TOML: {}", err.message())))?;
        let forwards = raw
            .forwards
            .into_iter()
            .enumerate()
            .map(|(index, forward)| {
                forward
                    .validate()
                    .map_err(|err| Error::new(format!("forward {}: {err}", index + 1)))
            })
            .collect::<Result<Vec<_>>>()?;
        Self::new(raw.host, forwards)
    }

    fn ad_hoc(host: String, ports: &str) -> Result<Self> {
        reject_controls(ports, "ad-hoc ports")?;
        let mut ports = ports
            .split(',')
            .map(|port| parse_port(port.trim(), "ad-hoc"))
            .collect::<Result<Vec<_>>>()?;
        ports.sort_unstable();
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let forwards = ports
            .into_iter()
            .map(|port| LocalForward {
                local: SocketAddr::new(loopback, port),
                remote: Remote {
                    host: RemoteHost::Ip(loopback),
                    port,
                },
            })
            .collect();
        Self::new(host, forwards)
    }

    fn new(host: String, forwards: Vec<LocalForward>) -> Result<Self> {
        reject_controls(&host, "host")?;
        if host.is_empty() {
            return Err(Error::new("SSH host cannot be empty"));
        }
        if !valid_name(&host) {
            return Err(Error::new(format!("invalid SSH host alias {host:?}")));
        }
        if forwards.is_empty() {
            return Err(Error::new("at least one forward is required"));
        }
        let mut listeners = HashSet::new();
        for forward in &forwards {
            if !listeners.insert(forward.local) {
                return Err(Error::new(format!(
                    "duplicate local forward {}",
                    forward.local
                )));
            }
        }
        Ok(Self { host, forwards })
    }
}

impl RawForward {
    fn validate(self) -> Result<LocalForward> {
        let local = u16::try_from(self.local)
            .ok()
            .filter(|&port| port != 0)
            .ok_or_else(|| Error::new(format!("local port {} must be in 1..=65535", self.local)))?;
        let bind = self.bind.as_deref().unwrap_or("127.0.0.1");
        reject_controls(bind, "bind address")?;
        let bind = bind.parse::<IpAddr>().map_err(|_| {
            Error::new(format!(
                "invalid bind address {bind:?}; expected an IPv4 or IPv6 address"
            ))
        })?;
        Ok(LocalForward {
            local: SocketAddr::new(bind, local),
            remote: Remote::parse(&self.remote)?,
        })
    }
}

impl Remote {
    fn parse(target: &str) -> Result<Self> {
        reject_controls(target, "remote destination")?;
        let invalid = || {
            Error::new(format!(
                "invalid remote destination {target:?}; expected host:port or [IPv6]:port"
            ))
        };
        let (host, port) = target.rsplit_once(':').ok_or_else(invalid)?;
        let host = if let Some(ip) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let ip = ip.parse::<Ipv6Addr>().map_err(|_| invalid())?;
            RemoteHost::Ip(ip.into())
        } else if let Ok(ip) = host.parse::<Ipv4Addr>() {
            RemoteHost::Ip(ip.into())
        } else if valid_dns(host) {
            RemoteHost::Dns(host.to_owned())
        } else {
            return Err(invalid());
        };
        let port = parse_port(port, "remote")?;
        Ok(Self { host, port })
    }
}

fn reject_controls(value: &str, field: &str) -> Result<()> {
    if value.chars().any(char::is_control) {
        return Err(Error::new(format!("{field} contains a control character")));
    }
    Ok(())
}

fn valid_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|first| first.is_ascii_alphanumeric() || *first == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn valid_dns(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && !name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        && name.split('.').all(|label| {
            label.len() <= 63
                && label.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                && label.ends_with(|ch: char| ch.is_ascii_alphanumeric())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn parse_port(value: &str, field: &str) -> Result<u16> {
    value
        .parse::<u16>()
        .ok()
        .filter(|&port| port != 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| Error::new(format!("{field} port {value:?} must be in 1..=65535")))
}

pub enum Source {
    Global(String),
    Local(PathBuf),
    AdHoc,
}

pub struct Profile {
    pub source: Source,
    pub config: ProjectConfig,
}

impl Source {
    pub fn named(name: String) -> Result<Self> {
        if !valid_name(&name) {
            return Err(Error::new(format!("invalid profile name {name:?}")));
        }
        Ok(Self::Global(name))
    }

    pub fn automatic() -> Result<Self> {
        let local = local_path()?;
        if let Some(source) = existing_local_source(&local)? {
            return Ok(source);
        }

        let dir = global_dir()?;
        let mut sources = global_sources(&dir)?;
        match sources.len() {
            0 => Err(Error::new(format!(
                "no forwarding profiles found\nsearched:\n  {}\n  {}/*.toml\nCreate a profile or use --host and --ports for an ad-hoc session.",
                local.display(),
                dir.display()
            ))),
            1 => Ok(sources.remove(0)),
            _ => {
                let names = sources.iter().map(Source::label).collect::<Vec<_>>();
                Err(Error::new(format!(
                    "multiple forwarding profiles available: {}\nSpecify a profile name or run `pfwd ls` to see their status.",
                    names.join(", ")
                )))
            }
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Global(name) => name,
            Self::Local(_) => LOCAL_FILE,
            Self::AdHoc => "ad-hoc",
        }
    }

    pub fn load(self) -> Result<Profile> {
        let path = match &self {
            Self::Global(name) => global_dir()?.join(format!("{name}.toml")),
            Self::Local(path) => path.clone(),
            Self::AdHoc => return Err(Error::new("ad-hoc sessions require --host and --ports")),
        };
        // Open without blocking on a special file a profile might point to.
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    Error::new(format!(
                        "profile {:?} not found\nsearched:\n  {}",
                        self.label(),
                        path.display()
                    ))
                } else {
                    Error::io("could not read", &path, error)
                }
            })?;
        let metadata = file
            .metadata()
            .map_err(|error| Error::io("could not inspect", &path, error))?;
        if !metadata.is_file() {
            return Err(Error::new(format!(
                "expected a regular file at {}",
                path.display()
            )));
        }
        let contents =
            io::read_to_string(file).map_err(|error| Error::io("could not read", &path, error))?;
        let config = ProjectConfig::parse(&contents)
            .map_err(|error| Error::new(format!("{}: {error}", path.display())))?;
        Ok(Profile {
            source: self,
            config,
        })
    }
}

impl Profile {
    pub fn ad_hoc(host: String, ports: &str) -> Result<Self> {
        Ok(Self {
            source: Source::AdHoc,
            config: ProjectConfig::ad_hoc(host, ports)?,
        })
    }
}

fn global_dir() -> Result<PathBuf> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    home.map(|home| home.join(".config/pfwd"))
        .ok_or_else(|| Error::new("set HOME to an absolute path to use global profiles"))
}

fn local_path() -> Result<PathBuf> {
    let cwd = env::current_dir()
        .map_err(|error| Error::new(format!("could not find the current directory: {error}")))?;
    Ok(cwd.join(LOCAL_FILE))
}

pub fn known_sources() -> Result<Vec<Source>> {
    let mut sources = global_sources(&global_dir()?)?;
    if let Some(local) = existing_local_source(&local_path()?)? {
        sources.insert(0, local);
    }
    Ok(sources)
}

fn existing_local_source(path: &Path) -> Result<Option<Source>> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(Source::Local(path.to_path_buf()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io("could not inspect", path, error)),
    }
}

fn global_sources(dir: &Path) -> Result<Vec<Source>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::io("could not list", dir, error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| Error::io("could not list", dir, error))?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "toml")
            && let Some(name) = path.file_stem().and_then(|name| name.to_str())
            && valid_name(name)
        {
            names.push(name.to_owned());
        }
    }
    names.sort_unstable();
    Ok(names.into_iter().map(Source::Global).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(bind: &str, local: &str, remote: &str) -> String {
        format!("host = 'lab'\n[[forward]]\n{bind}\nlocal = {local}\nremote = {remote}\n")
    }

    #[test]
    fn parses_toml_with_a_loopback_default() {
        let config = ProjectConfig::parse(&config("", "3000", "'postgres.internal:5432'")).unwrap();
        assert_eq!(config.host, "lab");
        assert_eq!(config.forwards[0].local.to_string(), "127.0.0.1:3000");
        assert_eq!(
            config.forwards[0].remote.to_string(),
            "postgres.internal:5432"
        );
    }

    #[test]
    fn parses_ipv6_endpoints() {
        let config =
            ProjectConfig::parse(&config("bind = '::1'", "3000", "'[2001:db8::1]:80'")).unwrap();
        assert_eq!(config.forwards[0].local.to_string(), "[::1]:3000");
        assert_eq!(config.forwards[0].remote.to_string(), "[2001:db8::1]:80");
    }

    #[test]
    fn validates_port_bounds() {
        for port in ["0", "-1", "65536"] {
            assert!(ProjectConfig::parse(&config("", port, "'localhost:80'")).is_err());
            assert!(Remote::parse(&format!("localhost:{port}")).is_err());
            assert!(ProjectConfig::ad_hoc("lab".into(), port).is_err());
        }
        for port in ["1", "65535"] {
            let target = format!("'localhost:{port}'");
            assert!(ProjectConfig::parse(&config("", port, &target)).is_ok());
        }
    }

    #[test]
    fn rejects_duplicate_listeners() {
        let mut contents = config("", "3000", "'localhost:80'");
        contents
            .push_str("\n[[forward]]\nbind = '127.0.0.1'\nlocal = 3000\nremote = 'localhost:81'\n");
        let error = ProjectConfig::parse(&contents).unwrap_err();
        assert!(error.to_string().contains("duplicate"));
        assert!(ProjectConfig::ad_hoc("lab".into(), "3000,03000").is_err());
        assert!(ProjectConfig::parse(&contents.replace("127.0.0.1", "127.0.0.2")).is_ok());
    }

    #[test]
    fn rejects_malformed_remote_targets() {
        for target in [
            "localhost",
            ":80",
            "localhost:80:90",
            "::1:80",
            "[::1]80",
            "[host]:80",
            "a..b:80",
            "http://localhost:80",
            "a b:80",
            "999.0.0.1:80",
            "host:\n80",
        ] {
            assert!(Remote::parse(target).is_err(), "accepted {target:?}");
        }
    }

    #[test]
    fn rejects_unsafe_config_values_and_fields() {
        for host in [
            "''",
            "'-F'",
            "'bob@lab'",
            "'lab name'",
            r#""lab\nname""#,
            r#""lab\u007Fname""#,
        ] {
            let contents = config("", "3000", "'localhost:80'").replace("'lab'", host);
            assert!(
                ProjectConfig::parse(&contents).is_err(),
                "accepted {host:?}"
            );
        }
        for bind in ["'localhost'", "'*'", "'127.0.0.1:80'", r#""127.0.0.1\t""#] {
            let contents = config(&format!("bind = {bind}"), "3000", "'localhost:80'");
            assert!(ProjectConfig::parse(&contents).is_err());
        }
        assert!(ProjectConfig::parse("host = 'lab'\n").is_err());
        let contents = format!(
            "ssh_options = ['-F']\n{}",
            config("", "3000", "'localhost:80'")
        );
        assert!(ProjectConfig::parse(&contents).is_err());
        assert!(Source::named("../another-project".into()).is_err());
    }

    #[test]
    fn normalizes_ad_hoc_ports() {
        let profile = Profile::ad_hoc("lab".into(), "8080, 03000,8040").unwrap();
        let ports: Vec<_> = profile
            .config
            .forwards
            .iter()
            .map(|forward| forward.local.port())
            .collect();
        assert_eq!(ports, [3000, 8040, 8080]);
        assert!(Profile::ad_hoc("lab".into(), "8080,").is_err());
    }
}
