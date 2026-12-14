use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    home: PathBuf,
    cwd: PathBuf,
    runtime: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let home = root.path().join("home");
        let cwd = root.path().join("project");
        let runtime = root.path().join("run");
        for dir in [&home, &cwd, &runtime] {
            fs::create_dir(dir).unwrap();
        }
        Self {
            root,
            home,
            cwd,
            runtime,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pfwd"))
            .current_dir(&self.cwd)
            .env("HOME", &self.home)
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_DATA_HOME", self.root.path().join("data with spaces"))
            .env_remove("ZDOTDIR")
            .args(args)
            .output()
            .unwrap()
    }

    fn global_profile(&self, name: &str) {
        let dir = self.home.join(".config/pfwd");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{name}.toml")), profile("lab")).unwrap();
    }
}

fn profile(host: &str) -> String {
    format!("host = '{host}'\n[[forward]]\nlocal = 3000\nremote = '127.0.0.1:3000'\n")
}

#[test]
fn bare_commands_use_the_only_global_profile() {
    let fixture = Fixture::new();
    fixture.global_profile("purratrix");
    let status = fixture.run(&["status"]);
    assert_eq!(status.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&status.stdout).contains("purratrix -> lab\nstatus: stopped"));
    assert!(status.stderr.is_empty());

    let down = fixture.run(&["stop"]);
    assert!(down.status.success());
    assert!(String::from_utf8_lossy(&down.stdout).contains("purratrix is already stopped"));

    let list = fixture.run(&["ls"]);
    assert!(list.status.success());
    assert!(String::from_utf8_lossy(&list.stdout).starts_with("PROFILE"));
}

#[test]
fn local_profile_wins_unless_a_global_name_is_given() {
    let fixture = Fixture::new();
    fixture.global_profile("purratrix");
    fs::write(fixture.cwd.join(".pfwd.toml"), profile("elsewhere")).unwrap();

    let local = fixture.run(&["status"]);
    assert!(String::from_utf8_lossy(&local.stdout).contains(".pfwd.toml -> elsewhere"));
    let named = fixture.run(&["status", "purratrix"]);
    assert!(String::from_utf8_lossy(&named.stdout).contains("purratrix -> lab"));
}

#[test]
fn bare_commands_report_missing_or_ambiguous_profiles() {
    let fixture = Fixture::new();
    let missing = fixture.run(&["up"]);
    assert_eq!(missing.status.code(), Some(1));
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(error.contains("no forwarding profiles found"));
    assert!(error.contains(".pfwd.toml"));
    assert!(error.contains(".config/pfwd/*.toml"));

    fixture.global_profile("zeta");
    fixture.global_profile("alpha");
    let ambiguous = fixture.run(&["up"]);
    assert_eq!(ambiguous.status.code(), Some(1));
    let error = String::from_utf8_lossy(&ambiguous.stderr);
    assert!(error.contains("multiple forwarding profiles available: alpha, zeta"));
    assert!(error.contains("pfwd ls"));
}

#[test]
fn parser_rejects_incomplete_or_conflicting_targets() {
    let fixture = Fixture::new();
    for args in [
        &["up", "--host", "lab"][..],
        &["up", "-p", "3000"][..],
        &["up", "purratrix", "--host", "lab", "-p", "3000"][..],
    ] {
        assert_eq!(fixture.run(args).status.code(), Some(2));
    }
}

#[test]
fn completion_setup_is_repeatable_and_preserves_shell_configuration() {
    let fixture = Fixture::new();
    let rc = fixture.home.join(".zshrc");
    fs::write(&rc, "# Existing configuration\n").unwrap();

    let args = &["install-completion", "--shell", "zsh"];
    assert!(fixture.run(args).status.success());
    let first = fs::read_to_string(&rc).unwrap();
    assert!(first.starts_with("# Existing configuration\n"));
    assert_eq!(first.matches("# >>> pfwd >>>").count(), 1);
    assert!(first.contains("data with spaces/pfwd/completions/_pfwd"));
    let generated = fs::read(
        fixture
            .root
            .path()
            .join("data with spaces/pfwd/completions/_pfwd"),
    )
    .unwrap();
    let manual = fixture.run(&["completions", "zsh"]);
    assert!(manual.status.success());
    assert_eq!(generated, manual.stdout);

    assert!(fixture.run(args).status.success());
    assert_eq!(fs::read_to_string(rc).unwrap(), first);
}
