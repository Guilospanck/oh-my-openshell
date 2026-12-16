//! `osh mcp provider update NAME`, run as the real binary against the fake `openshell`: the
//! value comes in on stdin, stdout is one line, the exit codes and stderr are as promised.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Not a real token; a distinctive text the tests can look for.
const VALUE: &str = "fake-credential-VALUE0123";

struct Env {
    root: PathBuf,
}

impl Env {
    fn new(tag: &str) -> Env {
        let root =
            std::env::temp_dir().join(format!("osh-tui-pupdate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        let data = root.join("data");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(data.join("providers")).unwrap();
        let fake = bin.join("openshell");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("core/tests/fake-openshell.sh");
        std::fs::copy(script, &fake).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            data.join("providers/github.yaml"),
            "id: github\ndisplay_name: GitHub\ndescription: x\ncredentials:\n  - name: t\n    env_vars: [GITHUB_TOKEN]\n",
        )
        .unwrap();
        std::fs::write(
            data.join("providers/rust.yaml"),
            "id: rust\ndisplay_name: Rust\ndescription: crates\nendpoints: []\n",
        )
        .unwrap();
        std::fs::write(root.join("calls.log"), "").unwrap();
        Env { root }
    }

    /// Run `osh mcp provider update ARGS` with `stdin` piped and `extra` environment.
    fn run(&self, args: &[&str], stdin: &str, extra: &[(&str, &str)]) -> Output {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut dirs = vec![self.root.join("bin")];
        dirs.extend(std::env::split_paths(&path));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_osh-tui"));
        cmd.args(["mcp", "provider", "update"])
            .args(args)
            .env("PATH", std::env::join_paths(dirs).unwrap())
            .env("OSH_DIR", self.root.join("data"))
            .env("HOME", &self.root)
            .env("OSH_FAKE_LOG", self.root.join("calls.log"))
            .env(
                "OSH_FAKE_PROVIDERS",
                r#"{"providers":[{"name":"github","type":"github","credential_keys":["GITHUB_TOKEN"]}]}"#,
            )
            .env("OSH_FAKE_ENV_KEYS", "GITHUB_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        // osh may exit before it reads stdin (a refused provider does, by design), so the
        // write can meet a closed pipe; the exit code and the output say what happened.
        match child.stdin.take().unwrap().write_all(stdin.as_bytes()) {
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
            r => r.unwrap(),
        }
        child.wait_with_output().unwrap()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("calls.log")).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn a_value_on_stdin_updates_and_stdout_is_one_line() {
    let e = Env::new("ok");
    let o = e.run(&["github"], &format!("{VALUE}\n"), &[]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), "Updated credentials for github\n");
    let calls = e.calls();
    assert!(
        calls.contains("provider update github --credential GITHUB_TOKEN\nenv GITHUB_TOKEN set"),
        "{calls}"
    );
    assert!(
        !calls.contains(VALUE),
        "the value is never an argument: {calls}"
    );
    assert!(!text(&o.stderr).contains(VALUE));
}

#[test]
fn an_empty_value_exits_2_and_changes_nothing() {
    let e = Env::new("empty");
    for input in ["", "\n", "   \n"] {
        let o = e.run(&["github"], input, &[]);
        assert_eq!(o.status.code(), Some(2), "{input:?}");
        assert_eq!(text(&o.stdout), "");
        assert!(text(&o.stderr).contains("nothing was changed"));
    }
    assert!(!e.calls().contains("provider update"), "{}", e.calls());
}

#[test]
fn a_refused_provider_exits_1_before_any_value_is_read() {
    let e = Env::new("refused");
    for name in ["nope", "rust", "-x"] {
        let o = e.run(&[name], &format!("{VALUE}\n"), &[]);
        assert_eq!(o.status.code(), Some(1), "{name}");
        assert_eq!(text(&o.stdout), "");
        assert!(!text(&o.stderr).contains(VALUE));
    }
    assert!(!e.calls().contains("provider update"), "{}", e.calls());
}

#[test]
fn a_failure_exits_1_and_stderr_never_holds_the_value() {
    let e = Env::new("fail");
    let o = e.run(
        &["github"],
        &format!("  {VALUE}\n"),
        &[
            ("OSH_FAKE_FAIL", "provider update"),
            ("OSH_FAKE_FAIL_ECHO", "GITHUB_TOKEN"),
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(text(&o.stdout), "");
    let err = text(&o.stderr);
    assert!(err.contains("bad value [redacted]"), "{err}");
    assert!(!err.contains(VALUE) && !err.contains("VALUE0123"), "{err}");
}

#[test]
fn a_value_as_an_extra_argument_is_refused_and_not_echoed() {
    let e = Env::new("argv");
    let o = e.run(&["github", VALUE], "", &[]);
    assert_ne!(o.status.code(), Some(0));
    assert_eq!(text(&o.stdout), "");
    assert!(!text(&o.stderr).contains(VALUE), "{}", text(&o.stderr));
    assert!(!e.calls().contains("provider update"));
}
