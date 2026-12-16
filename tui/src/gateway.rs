//! Gateway lifecycle in Rust: config install, service restart, the macOS Docker gateway,
//! reset and uninstall. Each returns `Step`s for `setup::execute`, so the logic is testable
//! without touching the host.
use crate::assets;
use crate::platform::{Facts, Host, Os, PkgMgr, Runtime};
use crate::setup::{Options, Step, StepKind};
use std::path::{Path, PathBuf};

pub const DOCKER_LABEL: &str = "dev.guilospanck.openshell-docker";
pub const DOCKER_GATEWAY: &str = "openshell-docker";

/// Polls the gateway for up to 90 seconds (it returns as soon as the gateway answers), then
/// prints its status either way. A launchd agent's first start on a fresh Mac took over 20.
pub(crate) const WAIT_SCRIPT: &str = r#"for _ in $(seq 90); do openshell -g "$1" status >/dev/null 2>&1 && break; sleep 1; done; openshell -g "$1" status"#;

/// Deletes the gateway's sandboxes through the gateway. $1 = gateway name.
pub(crate) const DELETE_SANDBOXES_SCRIPT: &str = r#"if openshell -g "$1" status >/dev/null 2>&1; then
  openshell -g "$1" sandbox delete --all || echo "sandbox delete failed; sweeping leftovers next"
else
  echo "gateway not reachable; sweeping leftovers next"
fi"#;

/// Removes leftover containers and volumes of a Docker or Podman driver.
/// $1 = runtime binary (its full path when osh found it: gateway.env's PATH lists only Homebrew's
/// folders, and osh's own PATH is kept behind it for the same reason), $2 = state dir, $3 = the gateway environment file (`envfile::path`), $4 = darwin flag, $5 = `shared` when
/// another gateway drives the same runtime, $6 = the gateway's driver. OpenShell's labels do not
/// say which gateway owns a container, so a shared runtime only loses its stopped leftovers
/// (`sandbox delete --all` has already removed this gateway's live ones) and its volumes stay.
/// Sandbox tokens: only OpenShell's Docker driver writes them, to
/// `docker-sandbox-tokens/<sandbox_label>/<sandbox id>/` (`openshell-driver-docker`), and osh's
/// configs leave `sandbox_label` at its default, so every Docker gateway's tokens share one folder
/// and only the sandbox id (in the database this reset deletes) tells them apart. They go only
/// when this is a Docker gateway that has the runtime to itself.
pub(crate) const SWEEP_CONTAINERS_SCRIPT: &str = r#"osh_path="$PATH"
[ -f "$3" ] && { set -a; . "$3"; set +a; }
export PATH="${PATH:+$PATH:}$osh_path"
[ "$4" = darwin ] && export DOCKER_HOST="${DOCKER_HOST:-unix://$HOME/.colima/docker.sock}"
if command -v "$1" >/dev/null 2>&1 && "$1" info >/dev/null 2>&1; then
  for f in label=openshell.ai/managed-by=openshell label=openshell.managed=true; do
    if [ "$5" = shared ]; then
      ids="$("$1" ps -aq --filter "$f" --filter status=exited --filter status=created --filter status=dead)"
    else
      ids="$("$1" ps -aq --filter "$f")"
    fi
    [ -z "$ids" ] || "$1" rm -f $ids
  done
  if [ "$5" != shared ]; then
    vols="$("$1" volume ls -q --filter label=openshell.ai/managed-by=openshell)"
    [ -z "$vols" ] || "$1" volume rm $vols
  fi
else
  echo "$1 unreachable; containers not swept" >&2
fi
if [ "$6" = docker ] && [ "$5" != shared ]; then
  rm -rf "$2"/docker-sandbox-tokens/*
fi"#;

/// vm driver microVMs are child processes; kill orphans, drop their state. $1 = state dir.
pub(crate) const SWEEP_VMS_SCRIPT: &str = r#"pkill -f "$1/vm-driver/sandboxes" 2>/dev/null || true
rm -rf "$1"/vm-driver/sandboxes/*"#;

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    /// `~/.config/openshell`: gateway.toml and gateway.env live here.
    pub config_home: PathBuf,
    /// `~/.local/state/openshell`
    pub state: PathBuf,
    /// `~/.local/share/openshell`
    pub share: PathBuf,
    /// The osh data dir: edited copies of the gateway configs there win over the embedded ones.
    pub data: PathBuf,
    /// This binary, for the launchd agent to run.
    pub exe: PathBuf,
}

impl Paths {
    /// From the process environment. Exits when HOME is not an absolute path: every path below
    /// hangs off it, and relative ones would act on the current directory.
    pub fn detect() -> Paths {
        let data = Some(assets::data_dir());
        Paths::from_env(
            std::env::var_os("HOME"),
            std::env::var_os("XDG_CONFIG_HOME"),
            data,
        )
        .unwrap_or_else(|e| {
            eprintln!("osh: {e}");
            std::process::exit(1);
        })
    }

    pub fn from_env(
        home: Option<std::ffi::OsString>,
        xdg_config: Option<std::ffi::OsString>,
        data: Option<PathBuf>,
    ) -> Result<Paths, String> {
        let home = crate::platform::valid_home(home)
            .ok_or("HOME is not set to an absolute path; refusing to touch relative paths")?;
        Ok(Paths {
            config_home: crate::platform::absolute(xdg_config)
                .unwrap_or_else(|| home.join(".config"))
                .join("openshell"),
            state: home.join(".local/state/openshell"),
            share: home.join(".local/share/openshell"),
            data: data.unwrap_or_else(|| home.join(".local/share/osh")),
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("osh")),
            home,
        })
    }

    fn plist(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{DOCKER_LABEL}.plist"))
    }
}

pub(crate) fn step(id: &'static str, title: &str, kind: StepKind) -> Step {
    Step {
        id,
        title: title.into(),
        kind,
        optional: false,
        after: None,
    }
}

pub(crate) fn cmd(prog: &str, args: &[&str]) -> StepKind {
    StepKind::Cmd {
        prog: prog.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
    }
}

/// `sh -c SCRIPT sh ARG...`: a fixed script with its inputs as positional parameters, never
/// spliced into the script text.
pub(crate) fn script(body: &str, args: &[&str]) -> StepKind {
    let mut a = vec!["-c", body, "sh"];
    a.extend_from_slice(args);
    cmd("sh", &a)
}

pub(crate) fn chain(mut steps: Vec<Step>, first_after: Option<&'static str>) -> Vec<Step> {
    let mut prev = first_after;
    for s in &mut steps {
        s.after = prev;
        prev = Some(s.id);
    }
    steps
}

/// Which embedded gateway config this host should run.
pub fn config_name(f: &Facts, wanted: Option<Runtime>) -> &'static str {
    let rt = f
        .runtime()
        .or(f.runtimes_installed.first().copied())
        .or(wanted);
    config_name_for(f.os, rt)
}

/// `rt` is the runtime in use or chosen; Docker when there is none.
pub fn config_name_for(os: Os, rt: Option<Runtime>) -> &'static str {
    if os == Os::MacOs {
        return "gateway.toml";
    }
    match rt.unwrap_or(Runtime::Docker) {
        Runtime::Docker => "gateway-linux.toml",
        Runtime::Podman => "gateway-podman.toml",
    }
}

/// The config to install: the data dir's copy (so edits there apply), else the embedded one.
fn wanted_config(name: &str, h: &dyn Host, p: &Paths) -> String {
    let text = h
        .read(&p.data.join(name))
        .unwrap_or_else(|| assets::embedded(name).unwrap_or_default().to_string());
    // The VM size set in the dashboard applies to a vm config only (`with_vm_size` checks).
    crate::gwops::with_vm_size(&text, crate::gwops::vm_size(h, p))
}

pub(crate) fn service_running(os: Os, h: &dyn Host) -> bool {
    match os {
        Os::MacOs => h.run("openshell", &["status"]).is_ok(),
        Os::Linux => h
            .run(
                "systemctl",
                &["--user", "is-active", "--quiet", "openshell-gateway"],
            )
            .is_ok(),
    }
}

/// Installs the gateway config and (re)starts the service. Empty when OpenShell is already
/// installed, the config is current, the service is running and `force` is off. A config that
/// is right but a service that is down still gets its restart steps, so a re-run resumes.
pub fn plan(f: &Facts, o: &Options, h: &dyn Host, p: &Paths, force: bool) -> Vec<Step> {
    let name = config_name(f, o.runtime);
    let wanted = wanted_config(name, h, p);
    let target = p.config_home.join("gateway.toml");
    let installing = !f.has_openshell;
    let installed = h.read(&target);
    let current = installed.as_deref() == Some(wanted.as_str());
    let (dropin_path, dropin_text) =
        crate::envfile::gateway_dropin(p, f.os, std::env::consts::ARCH);
    let dropin_current = f.os != Os::Linux || h.read(&dropin_path).as_deref() == Some(&dropin_text);
    if !force && !installing && current && dropin_current && service_running(f.os, h) {
        return Vec::new();
    }
    let mut steps = Vec::new();
    if !current {
        if let Some(old) = installed.filter(|t| !t.is_empty()) {
            steps.push(step(
                "gateway-backup",
                "Keep a copy of your gateway.toml before replacing it",
                StepKind::Write {
                    path: crate::gwops::free_backup_path(p, h),
                    content: old,
                },
            ));
        }
        steps.push(step(
            "gateway-config",
            &format!("Install the gateway config ({name})"),
            StepKind::Write {
                path: target,
                content: wanted,
            },
        ));
    }
    match f.os {
        Os::MacOs if f.pkg == PkgMgr::Brew => steps.push(step(
            "gateway-restart",
            "Restart the OpenShell gateway service",
            cmd("brew", &["services", "restart", "openshell"]),
        )),
        Os::MacOs => steps.push(step(
            "gateway-restart",
            "Restart the OpenShell gateway service",
            StepKind::Manual("brew services restart openshell".into()),
        )),
        Os::Linux => {
            if !dropin_current {
                steps.push(step(
                    "gateway-env",
                    "Point the gateway service at this machine's environment file",
                    StepKind::Write {
                        path: dropin_path,
                        content: dropin_text,
                    },
                ));
            }
            steps.push(step(
                "gateway-reload",
                "Reload systemd user units",
                cmd("systemctl", &["--user", "daemon-reload"]),
            ));
            steps.push(step(
                "gateway-enable",
                "Enable the gateway service",
                cmd("systemctl", &["--user", "enable", "openshell-gateway"]),
            ));
            steps.push(step(
                "gateway-restart",
                "Restart the OpenShell gateway service",
                cmd("systemctl", &["--user", "restart", "openshell-gateway"]),
            ));
        }
    }
    steps.push(step(
        "gateway-wait",
        "Wait for the gateway to answer",
        script(WAIT_SCRIPT, &["openshell"]),
    ));
    chain(steps, installing.then_some("openshell"))
}

/// Reinstalls OpenShell with its official installer, refreshes the config, restarts the
/// service, and restarts the Docker gateway agent when it exists.
pub fn upgrade_steps(f: &Facts, o: &Options, h: &dyn Host, p: &Paths) -> Vec<Step> {
    upgrade_steps_for(f, o, h, p, &crate::gwmodel::Registry::load(&p.data))
}

/// `upgrade_steps_for`, after repairing launchd agents whose program is gone (see
/// `gwops::stale_agent_steps`): their restarts would otherwise kick a gateway that cannot start.
pub fn upgrade_steps_for(
    f: &Facts,
    o: &Options,
    h: &dyn Host,
    p: &Paths,
    reg: &crate::gwmodel::Registry,
) -> Vec<Step> {
    let steps = upgrade_plan(f, o, h, p, reg);
    crate::gwops::with_agent_repairs(f, p, h, reg, steps)
}

/// `upgrade_steps` for a given registry. With a main osh created, the upgrade keeps that main's
/// own config and restarts it and its extras; the older single-gateway behaviour (the built-in
/// config for this OS) is only for machines osh's wizard never set up.
fn upgrade_plan(
    f: &Facts,
    o: &Options,
    h: &dyn Host,
    p: &Paths,
    reg: &crate::gwmodel::Registry,
) -> Vec<Step> {
    if let Some(main) = reg.main() {
        let mut steps = vec![step(
            "openshell",
            "Install the pinned OpenShell",
            cmd("sh", &["-c", crate::setup::OPENSHELL_INSTALL]),
        )];
        let mut g = crate::gwops::main_gateway_steps_forced(f, p, h, reg, main);
        if let Some(first) = g.first_mut() {
            first.after = Some("openshell");
        }
        let mut prev = g.last().map(|s| s.id);
        steps.extend(g);
        for extra in reg.gateways.iter().filter(|x| !x.main) {
            let mut r = crate::gwops::restart_extra_steps(f, extra);
            if let Some(first) = r.first_mut() {
                first.after = prev;
            }
            prev = r.last().map(|s| s.id);
            steps.extend(r);
        }
        return steps;
    }
    let mut f = f.clone();
    f.has_openshell = false;
    let mut steps = vec![step(
        "openshell",
        "Install the pinned OpenShell",
        cmd("sh", &["-c", crate::setup::OPENSHELL_INSTALL]),
    )];
    steps.extend(plan(&f, o, h, p, true));
    if f.os == Os::MacOs {
        let mut s = step(
            "upgrade-docker-gateway",
            "Restart the Docker gateway if it is set up",
            script(
                r#"if launchctl print "gui/$(id -u)/$1" >/dev/null 2>&1; then launchctl kickstart -k "gui/$(id -u)/$1"; fi"#,
                &[DOCKER_LABEL],
            ),
        );
        s.after = steps.last().map(|l| l.id);
        steps.push(s);
    }
    steps
}

/// The container runtime the installed gateway.toml drives, from its `compute_driver` line.
pub fn driver_runtime(config: &str) -> Option<Runtime> {
    let line = config
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("compute_driver"))?;
    match line.split('"').nth(1)? {
        "docker" => Some(Runtime::Docker),
        "podman" => Some(Runtime::Podman),
        _ => None,
    }
}

/// Typed confirmation for wiping a gateway: even `--yes` does not skip it.
pub fn confirm_reset(typed: &str) -> bool {
    typed.trim() == "reset"
}

/// The registry-shaped description of a gateway osh did not create but `osh gateway-reset` still
/// wipes: the installer's `openshell` (the VM gateway on macOS; on Linux the packaged service on
/// `driver`, Docker when unknown) and, on macOS, the `openshell-docker` agent of older osh versions.
pub fn legacy_spec(
    os: Os,
    gateway: &str,
    driver: Option<Runtime>,
) -> Result<crate::gwmodel::GatewaySpec, String> {
    use crate::gwmodel::GwKind;
    let kind = match (os, gateway) {
        (Os::MacOs, "openshell") => GwKind::Vm,
        (Os::MacOs, DOCKER_GATEWAY) => GwKind::Docker,
        (Os::Linux, "openshell") if driver == Some(Runtime::Podman) => GwKind::Podman,
        (Os::Linux, "openshell") => GwKind::Docker,
        (Os::MacOs, _) => return Err("usage: openshell or openshell-docker".into()),
        (Os::Linux, _) => {
            return Err("only the gateway openshell exists on Linux (no openshell-docker)".into())
        }
    };
    let main = gateway == "openshell";
    Ok(crate::gwmodel::GatewaySpec {
        name: gateway.into(),
        kind,
        port: if main { 17670 } else { 17671 },
        main,
    })
}

/// Removes `$1`, osh's data dir, but only when osh itself filled it (its manifest is there) and it
/// is not a development checkout, whose tracked files are the source of the embedded assets.
const REMOVE_DATA_SCRIPT: &str = r#"if [ -f "$1/.osh-manifest.json" ] && [ ! -e "$1/.git" ] && [ ! -f "$1/tui/Cargo.toml" ]; then rm -rf "$1"; else echo "$1 is not an osh-only folder: left in place"; fi"#;

/// Removes the osh binary `$1` the way it was installed: `brew uninstall` for Homebrew's, a plain
/// delete for the release installer's, nothing for a development build under `target/`.
const REMOVE_PACKAGES_APT: &str = r#"pkgs=$(dpkg-query -W -f '${Package}\n' 'openshell*' 2>/dev/null); if [ -z "$pkgs" ]; then echo "no OpenShell packages are installed"; else apt-get remove -y $pkgs; fi"#;
const REMOVE_PACKAGES_DNF: &str = r#"pkgs=$(rpm -qa 'openshell*' 2>/dev/null); if [ -z "$pkgs" ]; then echo "no OpenShell packages are installed"; else dnf remove -y $pkgs; fi"#;
const REMOVE_BINARY_SCRIPT: &str = r#"real=$(readlink "$1" 2>/dev/null || echo "$1"); case "$real" in */Cellar/*) brew uninstall Guilospanck/tap/oh-my-openshell || true ;; */target/*) echo "$1 is a development build: left in place" ;; *) rm -f "$1" ;; esac"#;

/// Removes OpenShell's files and services, then osh's own data and binary.
pub fn uninstall_steps(f: &Facts, p: &Paths) -> Vec<Step> {
    // First osh's own MCP server: its service, then one started by hand (`osh mcp serve`),
    // found by the pid in its state file while that process is alive and answers.
    let mut steps = crate::mcpsvc::remove_steps(f, p);
    if let Some(st) = osh_core::mcpserver::state::read(&p.data) {
        steps.push(step(
            "uninstall-mcp-serve",
            "Stop the MCP server started outside the service",
            script(r#"kill "$1" 2>/dev/null || true"#, &[&st.pid.to_string()]),
        ));
    }
    match f.os {
        Os::MacOs => {
            steps.push(step(
                "uninstall-agent",
                "Remove the launchd agent",
                script(
                    r#"launchctl bootout "gui/$(id -u)/$1" 2>/dev/null || true; rm -f "$2""#,
                    &[DOCKER_LABEL, &p.plist().to_string_lossy()],
                ),
            ));
            steps.push(step(
                "uninstall-brew",
                "Stop and uninstall the Homebrew formula",
                script(
                    "brew services stop openshell 2>/dev/null || true; brew uninstall openshell 2>/dev/null || true",
                    &[],
                ),
            ));
        }
        Os::Linux => {
            steps.push(step(
                "uninstall-service",
                "Stop and disable the systemd user service",
                script(
                    "systemctl --user disable --now openshell-gateway 2>/dev/null || true",
                    &[],
                ),
            ));
        }
    }
    // The gateways osh created: their services (extras), then osh's own record of them.
    let units = p
        .config_home
        .parent()
        .unwrap_or(&p.home)
        .join("systemd/user");
    match f.os {
        Os::Linux => steps.push(step(
            "uninstall-extras",
            "Remove the gateways osh created",
            script(
                r#"for u in "$1"/osh-gateway-*.service; do [ -e "$u" ] || continue; systemctl --user disable --now "$(basename "$u")" 2>/dev/null || true; rm -f "$u"; done; systemctl --user daemon-reload 2>/dev/null || true"#,
                &[&units.to_string_lossy()],
            ),
        )),
        Os::MacOs => steps.push(step(
            "uninstall-extras",
            "Remove the gateways osh created",
            script(
                r#"for a in "$1"/dev.guilospanck.openshell-*.plist; do [ -e "$a" ] || continue; launchctl bootout "gui/$(id -u)/$(basename "$a" .plist)" 2>/dev/null || true; rm -f "$a"; done"#,
                &[&p.home.join("Library/LaunchAgents").to_string_lossy()],
            ),
        )),
    }
    steps.push(step(
        "uninstall-registry",
        "Forget the gateways osh created",
        cmd(
            "rm",
            &[
                "-rf",
                &p.data.join("gateways").to_string_lossy(),
                &p.data.join("gateways.json").to_string_lossy(),
                &p.data.join("wizard.json").to_string_lossy(),
            ],
        ),
    ));
    steps.push(step(
        "uninstall-data",
        "Remove osh's data folder",
        script(REMOVE_DATA_SCRIPT, &[&p.data.to_string_lossy()]),
    ));
    // rm -rf does not follow symlinks, so linked config entries only lose the link.
    steps.push(step(
        "uninstall-files",
        "Remove OpenShell config, state and data",
        cmd(
            "rm",
            &[
                "-rf",
                &p.config_home.to_string_lossy(),
                &p.state.to_string_lossy(),
                &p.share.to_string_lossy(),
            ],
        ),
    ));
    // Last: the running binary goes away only after everything that needed it.
    steps.push(step(
        "uninstall-binary",
        "Remove the osh program",
        script(REMOVE_BINARY_SCRIPT, &[&p.exe.to_string_lossy()]),
    ));
    let mut steps = chain(steps, None);
    if f.os == Os::Linux {
        // The packages OpenShell's installer added, removed with the package manager (through
        // sudo, which asks for the password on this terminal).
        // Only packages that are installed are removed: `apt-get remove openshell*` fails when
        // nothing matches, and a machine OpenShell was not installed on by package is fine.
        let body: Option<&str> = match f.pkg {
            PkgMgr::Apt => Some(REMOVE_PACKAGES_APT),
            PkgMgr::Dnf => Some(REMOVE_PACKAGES_DNF),
            _ => None,
        };
        let kind = match body {
            Some(b) if f.is_root => script(b, &[]),
            Some(b) if f.has_sudo => cmd("sudo", &["sh", "-c", b]),
            Some(b) => StepKind::Manual(format!(
                "removing packages needs root, and sudo is not available to your user: as root, run sh -c '{b}'"
            )),
            None => StepKind::Manual(
                "remove the openshell packages with your package manager (osh knows apt and dnf only)"
                    .into(),
            ),
        };
        let mut s = step("uninstall-packages", "Remove the OpenShell packages", kind);
        // Optional, so a refusal does not make the run count as failed. It sits outside the
        // chain: a manual step never "succeeds", so chained in it would block removing the program.
        s.optional = true;
        s.after = steps.get(steps.len() - 2).map(|p| p.id);
        steps.insert(steps.len() - 1, s);
    }
    steps
}

/// `KEY=value` lines as `gateway.env` writes them: optional quotes, `${HOME}` expanded.
pub fn parse_env_file(text: &str, home: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            let v = v.trim().trim_matches('"').trim_matches('\'');
            let v = v.replace("${HOME}", home).replace("$HOME", home);
            Some((k.trim().to_string(), v))
        })
        .collect()
}

/// Runs the Docker-driver gateway in the foreground; the launchd agent calls this. Reuses the
/// TLS material the Homebrew service wrote, with its own database.
pub fn exec_docker_service(p: &Paths, data: &Path) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let home = p.home.to_string_lossy().into_owned();
    let mut c = std::process::Command::new(gateway_binary());
    c.arg("--config").arg(data.join("gateway-docker.toml"));
    if let Some(t) = crate::envfile::read(p) {
        for (k, v) in parse_env_file(&t, &home) {
            c.env(k, v);
        }
    }
    let dir = p.state.join("gateway-docker");
    let _ = std::fs::create_dir_all(&dir);
    if std::env::var_os("OPENSHELL_LOCAL_TLS_DIR").is_none() {
        c.env("OPENSHELL_LOCAL_TLS_DIR", p.state.join("homebrew/tls"));
    }
    c.env(
        "OPENSHELL_DB_URL",
        format!("sqlite:{}?mode=rwc", dir.join("openshell.db").display()),
    );
    c.exec()
}

/// The first executable file called `name` in the `path` list of folders.
fn find_in_path(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path).map(|d| d.join(name)).find(|c| {
        c.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// `openshell-gateway` from the Homebrew prefix, else from PATH or `~/.local/bin` as an absolute path. A bare name
/// would be looked up again by `exec` in the child's PATH, and `gateway.env` replaces that PATH
/// with Homebrew's folders, which hides a binary in `~/.local/bin`.
pub(crate) fn gateway_binary() -> PathBuf {
    std::process::Command::new("brew")
        .args(["--prefix", "openshell"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()).join("bin/openshell-gateway")
        })
        .filter(|p| p.is_file())
        .or_else(|| {
            // The service's own PATH is gateway.env's (Homebrew's folders), so also look where
            // osh's tarball install puts the binaries.
            let mut dirs: Vec<PathBuf> =
                std::env::split_paths(&std::env::var_os("PATH")?).collect();
            dirs.extend(std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin")));
            find_in_path("openshell-gateway", &std::env::join_paths(dirs).ok()?)
        })
        .unwrap_or_else(|| PathBuf::from("openshell-gateway"))
}

/// True when the installed gateway.toml is missing or differs from the embedded `name`.
pub fn stale(name: &str, h: &dyn Host, p: &Paths) -> bool {
    if assets::embedded(name).is_none() {
        return false;
    }
    h.read(&p.config_home.join("gateway.toml"))
        .is_none_or(|installed| installed != wanted_config(name, h, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{Kvm, PodmanMachine};
    use crate::setup::{execute, Answer, Outcome};

    #[test]
    fn find_in_path_returns_the_first_executable_and_skips_plain_files() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("osh-findpath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("tool"), "").unwrap(); // not executable
        std::fs::write(b.join("tool"), "").unwrap();
        std::fs::set_permissions(b.join("tool"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(find_in_path("tool", &path), Some(b.join("tool")));
        assert_eq!(find_in_path("missing", &path), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_wait_gives_a_first_start_time_and_reports_the_status_at_the_end() {
        assert!(WAIT_SCRIPT.contains("$(seq 90)") && WAIT_SCRIPT.contains("&& break"));
        assert!(WAIT_SCRIPT.ends_with(r#"openshell -g "$1" status"#));
    }

    fn facts(os: Os) -> Facts {
        Facts {
            os,
            pkg: if os == Os::MacOs {
                PkgMgr::Brew
            } else {
                PkgMgr::Apt
            },
            is_root: false,
            has_sudo: true,
            user: "ana".into(),
            wayland: false,
            has_openshell: true,
            has_deb_or_rpm: true,
            has_curl: true,
            has_tmux: true,
            has_ssh: true,
            has_gh: true,
            has_gitleaks: true,
            has_clipboard: true,
            runtimes_installed: vec![],
            runtimes_ready: vec![],
            runtime_paths: vec![],
            podman_needs_socket: false,
            docker_permission_denied: false,
            kvm: Kvm::Absent,
            colima: false,
            docker_desktop: false,
            podman_machine: PodmanMachine::None,
            has_e2fsprogs: false,
            debian: false,
            docker_version: None,
        }
    }

    fn paths() -> Paths {
        Paths {
            home: "/h".into(),
            config_home: "/h/.config/openshell".into(),
            state: "/h/.local/state/openshell".into(),
            share: "/h/.local/share/openshell".into(),
            data: "/h/.local/share/osh".into(),
            exe: "/usr/local/bin/osh".into(),
        }
    }

    fn texts(steps: &[Step]) -> String {
        steps.iter().map(|s| s.command_line() + "\n").collect()
    }

    #[test]
    fn config_for_linux_podman_is_podman_toml() {
        let mut f = facts(Os::Linux);
        f.runtimes_ready = vec![Runtime::Podman];
        f.runtimes_installed = vec![Runtime::Podman];
        assert_eq!(config_name(&f, None), "gateway-podman.toml");
        assert_eq!(config_name(&facts(Os::Linux), None), "gateway-linux.toml");
        assert_eq!(
            config_name(&facts(Os::Linux), Some(Runtime::Podman)),
            "gateway-podman.toml"
        );
        assert_eq!(
            config_name(&facts(Os::MacOs), Some(Runtime::Podman)),
            "gateway.toml"
        );
    }

    #[test]
    fn plan_writes_config_and_restarts_service_on_linux() {
        let h = FakeHost::default();
        let steps = plan(&facts(Os::Linux), &Options::default(), &h, &paths(), false);
        let t = texts(&steps);
        assert!(t.contains("write /h/.config/openshell/gateway.toml"));
        assert!(t.contains("systemctl --user restart openshell-gateway"));
        assert!(t.contains("systemctl --user enable openshell-gateway"));
    }

    #[test]
    fn plan_uses_brew_services_on_macos() {
        let h = FakeHost::default();
        let steps = plan(&facts(Os::MacOs), &Options::default(), &h, &paths(), false);
        assert!(texts(&steps).contains("brew services restart openshell"));
    }

    #[test]
    fn plan_is_empty_when_config_is_current() {
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            assets::embedded("gateway-linux.toml").unwrap().into(),
        );
        crate::envfile::with_dropin(&mut h, &paths());
        let f = facts(Os::Linux);
        assert!(plan(&f, &Options::default(), &h, &paths(), false).is_empty());
        // A missing drop-in alone is enough to plan work: it points the unit at the right file.
        let bare = FakeHost {
            files: h
                .files
                .iter()
                .filter(|(k, _)| !k.ends_with("osh-env.conf"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            ..FakeHost::default()
        };
        assert!(
            texts(&plan(&f, &Options::default(), &bare, &paths(), false)).contains("osh-env.conf")
        );
        assert!(!plan(&f, &Options::default(), &h, &paths(), true).is_empty());
        assert!(!stale("gateway-linux.toml", &h, &paths()));
        assert!(stale("gateway-podman.toml", &h, &paths()));
    }

    #[test]
    fn plan_restarts_the_service_when_the_config_is_current_but_it_is_not_running() {
        let wanted = assets::embedded("gateway-linux.toml").unwrap();
        let mut h = FakeHost::default();
        h.files
            .insert("/h/.config/openshell/gateway.toml".into(), wanted.into());
        crate::envfile::with_dropin(&mut h, &paths());
        h.failing.insert("systemctl".into());
        let steps = plan(&facts(Os::Linux), &Options::default(), &h, &paths(), false);
        let t = texts(&steps);
        assert!(t.contains("systemctl --user restart openshell-gateway"));
        assert!(!t.contains("write "), "the config is already right: {t}");
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            assets::embedded("gateway.toml").unwrap().into(),
        );
        h.failing.insert("openshell".into());
        let steps = plan(&facts(Os::MacOs), &Options::default(), &h, &paths(), false);
        assert!(texts(&steps).contains("brew services restart openshell"));
    }

    #[test]
    fn plan_prefers_the_data_dir_copy_of_the_config() {
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.local/share/osh/gateway-linux.toml".into(),
            "# mine\n".into(),
        );
        let steps = plan(&facts(Os::Linux), &Options::default(), &h, &paths(), false);
        let StepKind::Write { content, .. } = &steps[0].kind else {
            panic!("{:?}", steps[0])
        };
        assert_eq!(content, "# mine\n");
        assert!(stale("gateway-linux.toml", &h, &paths()));
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            "# mine\n".into(),
        );
        assert!(!stale("gateway-linux.toml", &h, &paths()));
    }

    #[test]
    fn plan_keeps_a_copy_of_a_hand_edited_installed_config() {
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            "# hand edit\n".into(),
        );
        let steps = plan(&facts(Os::Linux), &Options::default(), &h, &paths(), false);
        let StepKind::Write { path, content } = &steps[0].kind else {
            panic!("{:?}", steps[0])
        };
        assert_eq!(path, Path::new("/h/.config/openshell/gateway.toml.osh-bak"));
        assert_eq!(content, "# hand edit\n");
        assert!(
            matches!(&steps[1].kind, StepKind::Write { path, .. } if path.ends_with("gateway.toml"))
        );
    }

    #[test]
    fn plan_never_overwrites_an_earlier_backup() {
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            "# second edit\n".into(),
        );
        h.files.insert(
            "/h/.config/openshell/gateway.toml.osh-bak".into(),
            "# first edit\n".into(),
        );
        let steps = plan(&facts(Os::Linux), &Options::default(), &h, &paths(), false);
        let StepKind::Write { path, content } = &steps[0].kind else {
            panic!("{:?}", steps[0])
        };
        assert_eq!(
            path,
            Path::new("/h/.config/openshell/gateway.toml.osh-bak.1")
        );
        assert_eq!(content, "# second edit\n");
    }

    #[test]
    fn plan_waits_for_the_openshell_install_when_it_runs_in_the_same_plan() {
        let h = FakeHost::default();
        let mut f = facts(Os::Linux);
        f.has_openshell = false;
        let steps = plan(&f, &Options::default(), &h, &paths(), false);
        assert_eq!(steps[0].after, Some("openshell"));
        assert_eq!(steps[1].after, Some("gateway-config"));
    }

    #[test]
    fn plan_config_write_goes_through_host_write_not_a_symlink() {
        let h = FakeHost::default();
        let steps = plan(&facts(Os::Linux), &Options::default(), &h, &paths(), false);
        let r = execute(&steps, &h, &Options::default(), &mut |_| Answer::Yes);
        assert!(r.iter().all(|r| r.outcome == Outcome::Done));
        // The config and the drop-in that points the unit at this machine's environment file.
        assert_eq!(h.written.borrow().len(), 2);
    }

    fn reg_with(
        main: crate::gwmodel::GwKind,
        extra: Option<crate::gwmodel::GwKind>,
    ) -> crate::gwmodel::Registry {
        let mut r = crate::gwmodel::Registry::default();
        r.add(crate::gwmodel::GatewaySpec {
            name: main.name().into(),
            kind: main,
            port: 17670,
            main: true,
        });
        if let Some(k) = extra {
            r.add(crate::gwmodel::GatewaySpec {
                name: k.name().into(),
                kind: k,
                port: 17671,
                main: false,
            });
        }
        r
    }

    #[test]
    fn upgrade_keeps_a_wizard_made_mains_config_and_restarts_the_extras() {
        use crate::gwmodel::GwKind;
        let h = FakeHost::default();
        let reg = reg_with(GwKind::Podman, Some(GwKind::Docker));
        let steps = upgrade_steps_for(&facts(Os::Linux), &Options::default(), &h, &paths(), &reg);
        let t = texts(&steps);
        assert!(t.contains(crate::setup::OPENSHELL_INSTALL));
        let cfg = steps.iter().find_map(|s| match &s.kind {
            StepKind::Write { path, content } if path.ends_with("gateway.toml") => {
                Some(content.as_str())
            }
            _ => None,
        });
        assert!(
            cfg.is_some_and(|c| c.contains("name = \"openshell-podman\"")),
            "the main's own config, not gateway-linux.toml: {t}"
        );
        assert!(
            t.contains("systemctl --user restart osh-gateway-openshell-docker.service"),
            "{t}"
        );
    }

    #[test]
    fn upgrade_on_macos_with_a_docker_main_never_starts_the_homebrew_service() {
        use crate::gwmodel::GwKind;
        let h = FakeHost::default();
        let reg = reg_with(GwKind::Docker, None);
        let t = texts(&upgrade_steps_for(
            &facts(Os::MacOs),
            &Options::default(),
            &h,
            &paths(),
            &reg,
        ));
        assert!(!t.contains("brew services restart openshell"), "{t}");
        assert!(t.contains("dev.guilospanck.openshell-docker"), "{t}");
    }

    #[test]
    fn upgrade_without_a_registry_main_keeps_the_older_behaviour() {
        let h = FakeHost::default();
        let t = texts(&upgrade_steps_for(
            &facts(Os::MacOs),
            &Options::default(),
            &h,
            &paths(),
            &crate::gwmodel::Registry::default(),
        ));
        assert!(
            t.contains("brew services restart openshell") && t.contains("launchctl kickstart"),
            "{t}"
        );
    }

    #[test]
    fn upgrade_first_repairs_an_agent_left_on_the_deleted_gateway_docker_service() {
        let plist = "/h/Library/LaunchAgents/dev.guilospanck.openshell-docker.plist";
        let mut h = FakeHost::default();
        h.files.insert(
            plist.into(),
            "<plist><dict><key>ProgramArguments</key><array><string>/src/gateway-docker-service</string></array></dict></plist>".into(),
        );
        let steps = upgrade_steps(&facts(Os::MacOs), &Options::default(), &h, &paths());
        let write = steps
            .iter()
            .position(|s| s.command_line() == format!("write {plist}"))
            .expect("the agent is rewritten");
        let kick = steps
            .iter()
            .position(|s| s.id == "upgrade-docker-gateway")
            .unwrap();
        assert!(write < kick);
        assert_eq!(steps[write].after, None, "the repair waits for nothing");
        // With a registry main too, and never on Linux.
        let t = texts(&upgrade_steps_for(
            &facts(Os::MacOs),
            &Options::default(),
            &h,
            &paths(),
            &reg_with(crate::gwmodel::GwKind::Vm, None),
        ));
        assert!(t.contains(&format!("write {plist}")), "{t}");
        let linux = texts(&upgrade_steps(
            &facts(Os::Linux),
            &Options::default(),
            &h,
            &paths(),
        ));
        assert!(!linux.contains(plist));
    }

    #[test]
    fn upgrade_reinstalls_openshell_and_restarts_the_docker_gateway_on_macos() {
        let h = FakeHost::default();
        let steps = upgrade_steps(&facts(Os::MacOs), &Options::default(), &h, &paths());
        let t = texts(&steps);
        assert!(t.contains(crate::setup::OPENSHELL_INSTALL));
        assert!(t.contains("brew services restart openshell"));
        assert!(t.contains("launchctl kickstart"));
        assert_eq!(steps[1].after, Some("openshell"));
        let linux = upgrade_steps(&facts(Os::Linux), &Options::default(), &h, &paths());
        assert!(!texts(&linux).contains("launchctl"));
    }

    #[test]
    fn the_installed_config_decides_which_runtime_a_reset_sweeps() {
        assert_eq!(
            driver_runtime("[openshell.gateway]\ncompute_driver = \"podman\"\n"),
            Some(Runtime::Podman)
        );
        assert_eq!(
            driver_runtime("compute_driver = \"docker\""),
            Some(Runtime::Docker)
        );
        assert_eq!(driver_runtime("compute_driver = \"vm\""), None);
        assert_eq!(driver_runtime("# compute_driver = \"podman\"\n"), None);
    }

    #[test]
    fn paths_need_an_absolute_home() {
        assert!(Paths::from_env(None, None, None).is_err());
        assert!(Paths::from_env(Some("rel".into()), None, None).is_err());
        let p = Paths::from_env(Some("/h".into()), Some("relative".into()), None).unwrap();
        assert_eq!(p.config_home, PathBuf::from("/h/.config/openshell"));
        let p =
            Paths::from_env(Some("/h".into()), Some("/c".into()), Some("/d/osh".into())).unwrap();
        assert_eq!(p.config_home, PathBuf::from("/c/openshell"));
        assert_eq!(p.data, PathBuf::from("/d/osh"));
    }

    /// What `osh gateway-reset NAME` plans for a gateway osh did not create.
    fn reset_steps(
        f: &Facts,
        p: &Paths,
        gateway: &str,
        rt: Option<Runtime>,
        shared: bool,
    ) -> Result<Vec<Step>, String> {
        let spec = legacy_spec(f.os, gateway, rt)?;
        Ok(crate::gwops::reset_steps_for(f, p, &spec, shared))
    }

    /// The steps the older, separate legacy reset planned (removed in favour of `reset_steps_for`),
    /// as (title, command line): the same scripts with the same inputs, in the same order.
    fn older_reset(
        f: &Facts,
        p: &Paths,
        gateway: &str,
        rt: Option<Runtime>,
        shared: bool,
    ) -> Vec<(String, String)> {
        let (vm, db_dir) = match (f.os, gateway) {
            (Os::MacOs, "openshell") => (true, p.state.join("gateway")),
            (Os::MacOs, _) => (false, p.state.join("gateway-docker")),
            (Os::Linux, _) => (false, p.state.join("gateway")),
        };
        let state = p.state.to_string_lossy().into_owned();
        let config = crate::envfile::path(p).to_string_lossy().into_owned();
        let (stop, start) = match (f.os, gateway) {
            (Os::Linux, _) => (
                cmd("systemctl", &["--user", "stop", "openshell-gateway"]),
                cmd("systemctl", &["--user", "start", "openshell-gateway"]),
            ),
            (Os::MacOs, "openshell") => (
                cmd("brew", &["services", "stop", "openshell"]),
                cmd("brew", &["services", "start", "openshell"]),
            ),
            _ => (
                script(
                    &format!(
                        r#"launchctl bootout "gui/$(id -u)/{DOCKER_LABEL}" 2>/dev/null || true"#
                    ),
                    &[],
                ),
                script(
                    r#"launchctl bootstrap "gui/$(id -u)" "$1""#,
                    &[&p.plist().to_string_lossy()],
                ),
            ),
        };
        let sweep = if vm {
            script(SWEEP_VMS_SCRIPT, &[&state])
        } else {
            let rt = rt.unwrap_or(Runtime::Docker);
            script(
                SWEEP_CONTAINERS_SCRIPT,
                &[
                    &f.runtime_bin(rt),
                    &state,
                    &config,
                    if f.os == Os::MacOs { "darwin" } else { "linux" },
                    if shared { "shared" } else { "own" },
                    // The driver argument this change added: the older script had none.
                    if rt == Runtime::Podman {
                        "podman"
                    } else {
                        "docker"
                    },
                ],
            )
        };
        let db = |ext: &str| {
            db_dir
                .join(format!("openshell.db{ext}"))
                .to_string_lossy()
                .into_owned()
        };
        [
            (
                "Delete the sandboxes through the gateway",
                script(DELETE_SANDBOXES_SCRIPT, &[gateway]),
            ),
            ("Stop the gateway", stop),
            ("Let it settle", cmd("sleep", &["2"])),
            ("Remove leftover sandbox runtimes", sweep),
            (
                "Delete the database",
                cmd("rm", &["-f", &db(""), &db("-shm"), &db("-wal")]),
            ),
            ("Start the gateway", start),
            (
                "Wait for the gateway to answer",
                script(WAIT_SCRIPT, &[gateway]),
            ),
        ]
        .into_iter()
        .map(|(t, k)| (t.to_string(), step("x", "", k).command_line()))
        .collect()
    }

    #[test]
    fn legacy_reset_plans_what_the_older_separate_reset_did() {
        let cases = [
            (Os::Linux, "openshell", Some(Runtime::Docker)),
            (Os::Linux, "openshell", Some(Runtime::Podman)),
            (Os::Linux, "openshell", None),
            (Os::MacOs, "openshell", None),
            (Os::MacOs, DOCKER_GATEWAY, Some(Runtime::Docker)),
            (Os::MacOs, DOCKER_GATEWAY, None),
        ];
        for (os, name, rt) in cases {
            for shared in [false, true] {
                let mut f = facts(os);
                f.runtime_paths = vec![(Runtime::Podman, "/opt/podman/bin/podman".into())];
                let new = reset_steps(&f, &paths(), name, rt, shared).unwrap();
                let got: Vec<(String, String)> = new
                    .iter()
                    .map(|s| {
                        // The agent's bootout passes the label as $1 instead of splicing it into
                        // the script: the same command once the shell expands it.
                        let line = s.command_line().replace(
                            r#"launchctl bootout "gui/$(id -u)/$1" 2>/dev/null || true sh dev.guilospanck.openshell-docker"#,
                            &format!(
                                r#"launchctl bootout "gui/$(id -u)/{DOCKER_LABEL}" 2>/dev/null || true sh"#
                            ),
                        );
                        (s.title.clone(), line)
                    })
                    .collect();
                assert_eq!(
                    got,
                    older_reset(&f, &paths(), name, rt, shared),
                    "{os:?} {name} {rt:?} shared={shared}"
                );
                // Still one chain, each step after the one before it.
                assert_eq!(new[0].after, None);
                for w in new.windows(2) {
                    assert_eq!(w[1].after, Some(w[0].id));
                }
            }
        }
    }

    #[test]
    fn reset_requires_typed_confirmation() {
        assert!(confirm_reset("reset\n"));
        assert!(!confirm_reset("yes"));
        assert!(!confirm_reset(""));
    }

    #[test]
    fn reset_unknown_gateway_errors() {
        assert!(reset_steps(&facts(Os::Linux), &paths(), "openshell-docker", None, false).is_err());
        assert!(reset_steps(&facts(Os::MacOs), &paths(), "other", None, false).is_err());
    }

    #[test]
    fn reset_docker_gateway_on_macos_uses_its_own_database_and_agent() {
        let s = reset_steps(
            &facts(Os::MacOs),
            &paths(),
            "openshell-docker",
            Some(Runtime::Docker),
            false,
        )
        .unwrap();
        let t = texts(&s);
        assert!(t.contains("/h/.local/state/openshell/gateway-docker/openshell.db-wal"));
        assert!(t.contains("launchctl bootout"));
        assert!(!t.contains("brew services"));
    }

    #[test]
    fn reset_vm_gateway_kills_orphan_vms_not_containers() {
        let s = reset_steps(&facts(Os::MacOs), &paths(), "openshell", None, false).unwrap();
        let t = texts(&s);
        assert!(t.contains("vm-driver/sandboxes"));
        assert!(t.contains("brew services stop openshell"));
    }

    #[test]
    fn reset_linux_podman_sweeps_with_podman() {
        let s = reset_steps(
            &facts(Os::Linux),
            &paths(),
            "openshell",
            Some(Runtime::Podman),
            false,
        )
        .unwrap();
        assert!(texts(&s).contains(" podman /h/.local/state/openshell "));
    }

    #[test]
    fn reset_sweep_on_a_shared_runtime_only_takes_stopped_containers() {
        let sweep = |shared| {
            let s = reset_steps(
                &facts(Os::Linux),
                &paths(),
                "openshell",
                Some(Runtime::Docker),
                shared,
            )
            .unwrap();
            texts(&s)
        };
        assert!(sweep(true).contains(" linux shared"));
        assert!(sweep(false).contains(" linux own"));
        // The script itself: live containers and volumes are untouched when shared.
        assert!(SWEEP_CONTAINERS_SCRIPT.contains(r#"[ "$5" = shared ]"#));
        assert!(SWEEP_CONTAINERS_SCRIPT.contains("status=exited"));
        assert!(SWEEP_CONTAINERS_SCRIPT.contains(r#"[ "$5" != shared ]"#));
    }

    #[test]
    fn reset_sweep_names_the_located_runtime() {
        let mut f = facts(Os::MacOs);
        f.runtime_paths = vec![(Runtime::Docker, "/opt/docker/bin/docker".into())];
        let s = reset_steps(&f, &paths(), DOCKER_GATEWAY, Some(Runtime::Docker), false).unwrap();
        assert!(texts(&s).contains(" /opt/docker/bin/docker /h/.local/state/openshell "));
    }

    /// Runs the real sweep script: gateway.env replaces PATH with folders that lack the runtime,
    /// as Homebrew's do for a Podman installed elsewhere. It must still find and use it.
    #[test]
    fn the_sweep_finds_a_runtime_outside_gateway_envs_path() {
        let d = std::env::temp_dir().join(format!("osh-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (bin, config, state) = (d.join("bin"), d.join("config"), d.join("state"));
        for dir in [&bin, &config, &state] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            config.join("gateway.env"),
            "PATH=\"/nonexistent/homebrew/bin\"\n",
        )
        .unwrap();
        let log = d.join("log");
        let podman = bin.join("podman");
        std::fs::write(
            &podman,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1\" in ps) echo abc ;; volume) [ \"$2\" = ls ] && echo vol1 ;; esac\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&podman, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let run = |runtime: &str| {
            let _ = std::fs::remove_file(&log);
            let out = std::process::Command::new("/bin/sh")
                .args(["-c", SWEEP_CONTAINERS_SCRIPT, "sh", runtime])
                .arg(&state)
                .arg(&config)
                .args(["linux", "own", "podman"])
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .output()
                .unwrap();
            let calls = std::fs::read_to_string(&log).unwrap_or_default();
            (String::from_utf8_lossy(&out.stderr).into_owned(), calls)
        };
        // The full path osh located, and the bare name found on osh's own PATH kept behind.
        for runtime in [podman.to_string_lossy().into_owned(), "podman".into()] {
            let (err, calls) = run(&runtime);
            assert!(!err.contains("unreachable"), "{runtime}: {err}");
            assert!(calls.contains("rm -f abc"), "{runtime}: {calls}");
            assert!(calls.contains("volume rm vol1"), "{runtime}: {calls}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Runs the real sweep script: only a Docker gateway with the runtime to itself clears the
    /// sandbox tokens, which every Docker gateway keeps in one shared folder.
    #[test]
    fn the_sweep_keeps_other_gateways_sandbox_tokens() {
        let d = std::env::temp_dir().join(format!("osh-tokens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (bin, config, state) = (d.join("bin"), d.join("config"), d.join("state"));
        for dir in [&bin, &config, &state] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let docker = bin.join("docker");
        std::fs::write(&docker, "#!/bin/sh\nexit 0\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let token = state.join("docker-sandbox-tokens/default/sb1/sandbox.jwt");
        let run = |mode: &str, driver: &str| {
            std::fs::create_dir_all(token.parent().unwrap()).unwrap();
            std::fs::write(&token, "t\n").unwrap();
            let out = std::process::Command::new("/bin/sh")
                .args(["-c", SWEEP_CONTAINERS_SCRIPT, "sh"])
                .arg(&docker)
                .arg(&state)
                .arg(&config)
                .args(["linux", mode, driver])
                .env("PATH", "/usr/bin:/bin")
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            token.exists()
        };
        assert!(run("shared", "docker"), "a shared runtime keeps the tokens");
        assert!(
            run("own", "podman"),
            "a Podman gateway keeps the Docker gateway's tokens"
        );
        assert!(!run("own", "docker"), "a Docker gateway alone clears them");
        assert!(state.join("docker-sandbox-tokens").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn uninstall_plan_linux_lists_systemd_disable_and_dirs() {
        let t = texts(&uninstall_steps(&facts(Os::Linux), &paths()));
        assert!(t.contains("systemctl --user disable --now openshell-gateway"));
        assert!(t.contains(
            "rm -rf /h/.config/openshell /h/.local/state/openshell /h/.local/share/openshell"
        ));
        // osh removes the packages itself, through sudo (the facts have apt and sudo).
        assert!(t.contains("sudo sh -c"), "{t}");
        assert!(
            t.contains("dpkg-query") && t.contains("apt-get remove -y $pkgs"),
            "{t}"
        );
        let mut f = facts(Os::Linux);
        f.has_sudo = false;
        let t = texts(&uninstall_steps(&f, &paths()));
        assert!(t.contains("sudo is not available"), "{t}");
    }

    #[test]
    fn uninstall_removes_osh_managed_gateway_services_and_the_registry() {
        let linux = texts(&uninstall_steps(&facts(Os::Linux), &paths()));
        assert!(linux.contains("osh-gateway-*.service"), "{linux}");
        assert!(
            linux.contains("/h/.local/share/osh/gateways.json"),
            "{linux}"
        );
        assert!(linux.contains("/h/.local/share/osh/gateways"), "{linux}");
        let mac = texts(&uninstall_steps(&facts(Os::MacOs), &paths()));
        assert!(mac.contains("dev.guilospanck.openshell-"), "{mac}");
        assert!(mac.contains("/h/.local/share/osh/gateways.json"), "{mac}");
    }

    /// Found on a Linux laptop: after an uninstall the MCP server kept running from the
    /// deleted install, so a new osh read it as off and `osh mcp start` could not start it.
    #[test]
    fn uninstall_stops_and_removes_the_mcp_server_first() {
        let linux = uninstall_steps(&facts(Os::Linux), &paths());
        assert_eq!(linux[0].id, "mcp-stop");
        let t = texts(&linux);
        assert!(
            t.contains("systemctl --user disable --now \"$1\"") && t.contains("osh-mcp.service"),
            "{t}"
        );
        assert!(t.contains("/h/.config/systemd/user/osh-mcp.service"), "{t}");
        let mac = uninstall_steps(&facts(Os::MacOs), &paths());
        assert_eq!(mac[0].id, "mcp-stop");
        assert!(texts(&mac).contains("launchctl bootout"));
    }

    #[test]
    fn uninstall_manual_package_removal_does_not_fail_the_run() {
        let steps = uninstall_steps(&facts(Os::Linux), &paths());
        assert!(steps
            .iter()
            .filter(|s| matches!(s.kind, StepKind::Manual(_)))
            .all(|s| s.optional));
    }

    /// Found by the real Linux suite: the manual package step, chained in, blocked removing the
    /// program and made `osh uninstall` exit 1.
    #[test]
    fn uninstall_runs_every_automatic_step_and_counts_as_done_on_linux() {
        let h = FakeHost::default();
        let steps = uninstall_steps(&facts(Os::Linux), &paths());
        let r = execute(&steps, &h, &Options::default(), &mut |_| Answer::Yes);
        for (s, r) in steps.iter().zip(&r) {
            let want = if matches!(s.kind, StepKind::Manual(_)) {
                Outcome::Manual
            } else {
                Outcome::Done
            };
            assert_eq!(r.outcome, want, "{}", s.title);
        }
        assert_eq!(steps.last().unwrap().id, "uninstall-binary");
    }

    #[test]
    fn uninstall_plan_macos_removes_agent_formula_osh_data_and_binary() {
        let steps = uninstall_steps(&facts(Os::MacOs), &paths());
        let t = texts(&steps);
        assert!(t.contains("brew uninstall openshell"));
        assert!(t.contains("launchctl bootout"));
        assert!(t.contains(REMOVE_DATA_SCRIPT) && t.contains("/h/.local/share/osh"));
        assert_eq!(steps.last().unwrap().id, "uninstall-binary");
    }

    /// Runs `script` with `$1` = `arg` in a real shell.
    fn sh(script: &str, arg: &std::path::Path) -> bool {
        std::process::Command::new("sh")
            .args(["-c", script, "sh"])
            .arg(arg)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    fn tmpdir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("osh-un-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_data_folder_goes_unless_it_is_a_checkout_or_not_osh_s() {
        let own = tmpdir("own");
        std::fs::write(own.join(".osh-manifest.json"), "{}").unwrap();
        assert!(sh(REMOVE_DATA_SCRIPT, &own));
        assert!(!own.exists());
        let checkout = tmpdir("checkout");
        std::fs::write(checkout.join(".osh-manifest.json"), "{}").unwrap();
        std::fs::create_dir_all(checkout.join("tui")).unwrap();
        std::fs::write(checkout.join("tui/Cargo.toml"), "").unwrap();
        assert!(sh(REMOVE_DATA_SCRIPT, &checkout));
        assert!(checkout.join(".osh-manifest.json").exists());
        let foreign = tmpdir("foreign");
        assert!(sh(REMOVE_DATA_SCRIPT, &foreign));
        assert!(foreign.exists());
        for d in [checkout, foreign] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_binary_is_deleted_unless_it_is_a_development_build() {
        let d = tmpdir("bin");
        let installed = d.join("osh");
        std::fs::write(&installed, "").unwrap();
        assert!(sh(REMOVE_BINARY_SCRIPT, &installed));
        assert!(!installed.exists());
        std::fs::create_dir_all(d.join("target/release")).unwrap();
        let dev = d.join("target/release/osh-tui");
        std::fs::write(&dev, "").unwrap();
        assert!(sh(REMOVE_BINARY_SCRIPT, &dev));
        assert!(dev.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn env_file_expands_home_and_strips_quotes() {
        let v = parse_env_file(
            "DOCKER_HOST=\"unix://${HOME}/.colima/docker.sock\"\n# c\n\nPATH=\"/a:/b\"\n",
            "/h",
        );
        assert_eq!(
            v[0],
            ("DOCKER_HOST".into(), "unix:///h/.colima/docker.sock".into())
        );
        assert_eq!(v[1], ("PATH".into(), "/a:/b".into()));
    }
}
