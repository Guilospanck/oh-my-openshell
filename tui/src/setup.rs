//! Turns facts about the host into an ordered list of install steps and runs them with consent.
//! Planning is pure (Facts in, steps out); only `execute` touches the host, through `Host`.
use crate::gwmodel::GwKind;
use crate::platform::{gather, Facts, Host, Kvm, Os, PkgMgr, PodmanMachine, RealHost, Runtime};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;

/// The OpenShell release osh installs and upgrades to, on purpose: OpenShell v0.1.13 publishes no
/// .deb or .rpm and none of the `openshell-driver-{vm,podman,docker}` tarballs its gateway still
/// needs, so its installer fails on Debian and Fedora and the Arch and macOS paths find no
/// drivers. Move the pin once a newer release ships them again (`just check-openshell-pin` says).
/// These are macros so `concat!` can build the scripts below; `scripts/` read the tag from here.
macro_rules! openshell_tag {
    () => {
        "v0.1.12"
    };
}
macro_rules! openshell_repo {
    () => {
        "ai-openshell/openshell"
    };
}
#[cfg(test)]
pub const OPENSHELL_TAG: &str = openshell_tag!();
#[cfg(test)]
pub const OPENSHELL_REPO: &str = openshell_repo!();

/// Downloads OpenShell's installer (of the pinned release) to a file and runs it for that release,
/// so a failed or cut-off download fails the step (a `curl | sh` pipe reports the status of `sh`,
/// which runs an empty script and succeeds), then checks that `openshell` can be found. The
/// installer's `OPENSHELL_VERSION` also picks the Homebrew formula (macOS) and the package.
pub const OPENSHELL_INSTALL: &str = concat!(
    "set -e\n",
    "t=\"$(mktemp)\"\n",
    "trap 'rm -f \"$t\"' EXIT\n",
    "curl -fLsS https://raw.githubusercontent.com/",
    openshell_repo!(),
    "/",
    openshell_tag!(),
    "/install.sh -o \"$t\"\n",
    "OPENSHELL_VERSION=",
    openshell_tag!(),
    " sh \"$t\"\n",
    "command -v openshell >/dev/null || { echo \"openshell is not on PATH after the installer ran\" >&2; exit 1; }"
);

/// OpenShell for a Linux host without dpkg or rpm: OpenShell's installer cannot run there, so
/// this takes the checksummed release tarballs of the pinned release instead (see the script's
/// own comments).
pub const OPENSHELL_TARBALL_INSTALL: &str = concat!(
    "OPENSHELL_REPO=",
    openshell_repo!(),
    "\nOPENSHELL_TAG=",
    openshell_tag!(),
    "\n",
    include_str!("openshell-tarball-install.sh")
);

/// The script that installs OpenShell on this host.
fn openshell_install_script(f: &Facts) -> &'static str {
    if f.os == Os::Linux && !f.has_deb_or_rpm {
        OPENSHELL_TARBALL_INSTALL
    } else {
        OPENSHELL_INSTALL
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub yes: bool,
    pub dry_run: bool,
    /// Which runtime to install when none exists; `None` means the user has not picked yet.
    pub runtime: Option<Runtime>,
    /// The gateway types to set up; the first is the main one. Empty keeps the older behaviour
    /// of choosing from `runtime` alone.
    pub gateways: Vec<GwKind>,
    /// Run steps with their output streamed to `Event::Line` instead of sharing the terminal.
    pub capture: bool,
    /// Run `sudo` as `sudo -n`: it fails instead of prompting (for a full-screen view).
    pub sudo_noninteractive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// Run a program directly, with these arguments (never through a shell, bar fixed scripts).
    Cmd { prog: String, args: Vec<String> },
    /// Write a file in-process (config files), replacing any symlink there.
    Write { path: PathBuf, content: String },
    /// Something osh cannot or must not do itself: the text tells the user what to do.
    Manual(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: &'static str,
    pub title: String,
    pub kind: StepKind,
    /// Needed for osh itself to work (OpenShell, a runtime); the rest only enables a feature.
    pub optional: bool,
    /// Id of a step that must have succeeded first.
    pub after: Option<&'static str>,
}

impl Step {
    /// `command_line` for the screen: a multi-line `sh -c` script shows its first line only.
    pub fn display(&self) -> String {
        match &self.kind {
            StepKind::Cmd { prog, args }
                if prog == "sh" && args.first().is_some_and(|a| a == "-c") =>
            {
                let script = args.get(1).map(String::as_str).unwrap_or("");
                // Short scripts are shown whole (lines joined by `; `), long ones by their first
                // line and `...`; either way quoted so a short one can be pasted into a shell.
                if script.lines().count() <= 6 {
                    format!("sh -c {}", sh_quote(&one_line(script)))
                } else {
                    format!(
                        "sh -c {}",
                        sh_quote(&format!("{} ...", script.lines().next().unwrap_or("")))
                    )
                }
            }
            _ => self.command_line(),
        }
    }

    pub fn command_line(&self) -> String {
        match &self.kind {
            StepKind::Cmd { prog, args } => format!("{prog} {}", args.join(" ")),
            StepKind::Write { path, .. } => format!("write {}", path.display()),
            StepKind::Manual(t) => t.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Yes,
    No,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    DryRun,
    Declined,
    /// A step it depended on did not succeed.
    Blocked,
    Failed(String),
    /// The user has to do it.
    Manual,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StepResult {
    pub id: &'static str,
    pub outcome: Outcome,
}

/// Fingerprint of Docker's apt signing key (primary key 8D81803C0EBFCD88), as printed by
/// `gpg --show-keys --with-colons` on https://download.docker.com/linux/debian/gpg
/// (9DC8 5822 9FC7 DD38 854A E2D8 8D81 803C 0EBF CD88). Docker's install page does not print the
/// fingerprint: this value was computed with gpg from the key that URL served on 2026-11-05 and
/// matches Docker's long-known release key. Update it only after verifying a key rotation.
const DOCKER_GPG_FINGERPRINT: &str = "9DC858229FC7DD38854AE2D88D81803C0EBFCD88";

/// Downloads the key to a temporary file and installs it only when its fingerprint matches;
/// otherwise the destination is deleted and the step fails.
const DOCKER_KEY_SCRIPT: &str = r#"# fetch Docker's apt key and verify its fingerprint
set -e
key=/etc/apt/keyrings/docker.asc
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://download.docker.com/linux/debian/gpg -o "$tmp/docker.asc"
keys=$(GNUPGHOME="$tmp" gpg --batch --show-keys --with-colons "$tmp/docker.asc")
# Exactly one primary key: apt would trust every key in the file, not only the one checked.
pubs=$(printf '%s\n' "$keys" | awk -F: '$1=="pub"' | wc -l)
fpr=$(printf '%s\n' "$keys" | awk -F: '$1=="fpr"{print $10; exit}')
if [ "$pubs" -ne 1 ] || [ "$fpr" != "@FPR@" ]; then
  rm -f "$key"
  echo "Docker's apt key file has $pubs key(s), fingerprint '$fpr'; expected one key, @FPR@" >&2
  exit 1
fi
install -m 0644 "$tmp/docker.asc" "$key""#;

const DOCKER_SOURCE_SCRIPT: &str = r#"# write /etc/apt/sources.list.d/docker.sources
set -e
. /etc/os-release
[ -n "$VERSION_CODENAME" ] || { echo "no VERSION_CODENAME in /etc/os-release" >&2; exit 1; }
printf 'Types: deb\nURIs: https://download.docker.com/linux/debian\nSuites: %s\nComponents: stable\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/docker.asc\n' "$VERSION_CODENAME" "$(dpkg --print-architecture)" > /etc/apt/sources.list.d/docker.sources"#;

/// Package name of a tool for a package manager, where it differs.
fn pkg_name(tool: &'static str, pm: PkgMgr) -> &'static str {
    match (tool, pm) {
        ("gh", PkgMgr::Pacman) => "github-cli",
        ("docker", PkgMgr::Apt) => "docker.io",
        ("docker", PkgMgr::Dnf) => "moby-engine",
        ("ssh", PkgMgr::Apt) => "openssh-client",
        ("ssh", PkgMgr::Dnf | PkgMgr::Zypper) => "openssh-clients",
        ("ssh", PkgMgr::Pacman) => "openssh",
        _ => tool,
    }
}

/// Package manager install command, up to the package names.
fn install_prefix(pm: PkgMgr) -> Option<Vec<&'static str>> {
    Some(match pm {
        PkgMgr::Brew => vec!["brew", "install"],
        PkgMgr::Apt => vec!["apt-get", "install", "-y"],
        PkgMgr::Dnf => vec!["dnf", "install", "-y"],
        PkgMgr::Pacman => vec!["pacman", "-S", "--noconfirm", "--needed"],
        PkgMgr::Zypper => vec!["zypper", "install", "-y"],
        PkgMgr::None => return None,
    })
}

struct Planner {
    f: Facts,
    steps: Vec<Step>,
    apt_updated: bool,
    /// Suffix for the ids of a second (third...) gateway type's prerequisite steps, so two
    /// runtimes in one plan do not share `runtime`, `runtime-service`...
    sfx: String,
    kinds_planned: usize,
}

impl Planner {
    fn new(f: &Facts) -> Planner {
        Planner {
            f: f.clone(),
            steps: Vec::new(),
            apt_updated: false,
            sfx: String::new(),
            kinds_planned: 0,
        }
    }

    /// `base` with this gateway type's suffix, as a `&'static str` (a plan is built once per run).
    fn rid(&self, base: &'static str) -> &'static str {
        if self.sfx.is_empty() {
            base
        } else {
            Box::leak(format!("{base}{}", self.sfx).into_boxed_str())
        }
    }

    fn push(&mut self, id: &'static str, title: &str, kind: StepKind, optional: bool) {
        let id = self.rid(id);
        self.steps.push(Step {
            id,
            title: title.into(),
            kind,
            optional,
            after: None,
        });
    }

    /// A command that needs root: run as is for root, behind sudo otherwise, or left to the
    /// user when there is no sudo.
    fn privileged(&self, argv: Vec<String>) -> StepKind {
        if self.f.is_root {
            StepKind::Cmd {
                prog: argv[0].clone(),
                args: argv[1..].to_vec(),
            }
        } else if self.f.has_sudo {
            StepKind::Cmd {
                prog: "sudo".into(),
                args: argv,
            }
        } else {
            StepKind::Manual(format!(
                "this needs root, and sudo is not available to your user: as root, run {}",
                argv.join(" ")
            ))
        }
    }

    fn pkg(&mut self, id: &'static str, title: &str, tools: &[&'static str], optional: bool) {
        let pm = self.f.pkg;
        let Some(prefix) = install_prefix(pm) else {
            let names: Vec<_> = tools.iter().map(|t| pkg_name(t, pm)).collect();
            let text = format!("install with your package manager: {}", names.join(" "));
            return self.push(id, title, StepKind::Manual(text), optional);
        };
        if pm == PkgMgr::Apt && !self.apt_updated {
            self.apt_updated = true;
            let kind = self.privileged(vec!["apt-get".into(), "update".into()]);
            self.push(
                "apt-update",
                "Refresh the apt package index",
                kind,
                optional,
            );
        }
        let mut argv: Vec<String> = prefix.iter().map(|s| s.to_string()).collect();
        argv.extend(tools.iter().map(|t| pkg_name(t, pm).to_string()));
        let kind = if pm == PkgMgr::Brew {
            StepKind::Cmd {
                prog: argv[0].clone(),
                args: argv[1..].to_vec(),
            }
        } else {
            self.privileged(argv)
        };
        self.push(id, title, kind, optional);
    }

    /// Docker's official packages on Debian. Debian's `docker.io` (26.1) cannot `docker cp` into a
    /// container created with `--user UID:GID` ("unable to find entry in passwd database"), which
    /// is how OpenShell's Docker driver provisions every sandbox; Docker 27+ can. Follows
    /// https://docs.docker.com/engine/install/debian/ with the key's fingerprint checked.
    fn docker_ce_debian(&mut self) {
        self.pkg(
            "runtime-repo-deps",
            "Install the tools for Docker's apt repository",
            &["ca-certificates", "curl", "gnupg"],
            false,
        );
        let steps: [(&'static str, &str, &'static str, String); 4] = [
            (
                "runtime-repo-key",
                "Fetch Docker's apt signing key and check its fingerprint",
                "runtime-repo-deps",
                DOCKER_KEY_SCRIPT.replace("@FPR@", DOCKER_GPG_FINGERPRINT),
            ),
            (
                "runtime-repo-source",
                "Add Docker's apt repository",
                "runtime-repo-key",
                DOCKER_SOURCE_SCRIPT.to_string(),
            ),
            (
                "runtime-repo-update",
                "Refresh the apt package index",
                "runtime-repo-source",
                String::new(),
            ),
            (
                "runtime",
                "Install docker",
                "runtime-repo-update",
                String::new(),
            ),
        ];
        for (id, title, after, script) in steps {
            let argv: Vec<String> = match id {
                "runtime-repo-update" => ["apt-get", "update"].map(String::from).to_vec(),
                "runtime" => [
                    "apt-get",
                    "install",
                    "-y",
                    "docker-ce",
                    "docker-ce-cli",
                    "containerd.io",
                ]
                .map(String::from)
                .to_vec(),
                _ => vec!["sh".into(), "-c".into(), script],
            };
            let kind = self.privileged(argv);
            self.push(id, title, kind, false);
            let after = self.rid(after);
            self.steps.last_mut().unwrap().after = Some(after);
        }
    }

    fn manual_runtime_started(&self, rt: Runtime) -> String {
        match (self.f.os, rt) {
            (Os::Linux, Runtime::Docker) => {
                "docker is installed but not answering: sudo systemctl start docker".into()
            }
            (Os::Linux, Runtime::Podman) => {
                "podman is installed but not answering: systemctl --user start podman.socket".into()
            }
            (Os::MacOs, Runtime::Docker) => {
                "docker is installed but not answering: colima start (or start Docker Desktop)"
                    .into()
            }
            (Os::MacOs, Runtime::Podman) => {
                "podman is installed but not answering: podman machine start".into()
            }
        }
    }

    fn runtime(&mut self, o: &Options) {
        let f = self.f.clone();
        if !f.runtimes_ready.is_empty() {
            return;
        }
        if f.os == Os::Linux && f.podman_needs_socket {
            // Podman answers but its API socket is off; the gateway needs it. No sudo: a user unit.
            let kind = StepKind::Cmd {
                prog: "systemctl".into(),
                args: ["--user", "enable", "--now", "podman.socket"]
                    .map(String::from)
                    .to_vec(),
            };
            self.push("runtime", "Start the Podman API socket", kind, false);
            return;
        }
        if f.os == Os::Linux && f.docker_permission_denied && !f.is_root && !f.user.is_empty() {
            // The daemon is up; this user just cannot reach it yet.
            let kind = self.privileged(
                ["usermod", "-aG", "docker", f.user.as_str()]
                    .map(String::from)
                    .to_vec(),
            );
            self.push("runtime-group", "Let your user run docker", kind, false);
            self.push(
                "runtime-relogin",
                "Apply the new group",
                StepKind::Manual(
                    "log out and back in (or run `newgrp docker`) so your user gets the docker group, then start osh again: it carries on where it stopped".into(),
                ),
                false,
            );
            return;
        }
        if let Some(rt) = f.runtimes_installed.first().copied() {
            // The default macOS vm gateway needs no runtime, so a stopped one is not worth a step.
            if f.os == Os::Linux {
                // Started for the user instead of naming the command: the daemon through sudo,
                // the Podman API socket as the user's own unit.
                let kind = match rt {
                    Runtime::Docker if f.has_sudo || f.is_root => {
                        self.privileged(["systemctl", "start", "docker"].map(String::from).to_vec())
                    }
                    Runtime::Docker => StepKind::Manual(self.manual_runtime_started(rt)),
                    Runtime::Podman => StepKind::Cmd {
                        prog: "systemctl".into(),
                        args: ["--user", "start", "podman.socket"]
                            .map(String::from)
                            .to_vec(),
                    },
                };
                self.push("runtime", "Start the container runtime", kind, false);
            }
            return;
        }
        let Some(rt) = o.runtime else {
            if f.os == Os::Linux {
                self.push(
                    "runtime",
                    "Install a container runtime",
                    StepKind::Manual(
                        "no container runtime found: rerun with --gateways docker or --gateways podman"
                            .into(),
                    ),
                    false,
                );
            }
            return;
        };
        match (f.os, rt) {
            // The same steps the wizard runs: install, then start (Colima, the Podman machine).
            (Os::MacOs, rt) => self.mac_runtime(rt),
            (Os::Linux, _) => {
                let title = format!("Install {}", rt.bin());
                if rt == Runtime::Docker && f.debian && f.pkg == PkgMgr::Apt {
                    self.docker_ce_debian();
                } else {
                    self.pkg("runtime", &title, &[rt.bin()], false);
                }
                if matches!(
                    self.steps.last().map(|s| &s.kind),
                    Some(StepKind::Manual(_))
                ) {
                    return;
                }
                let (id, title, kind) = match rt {
                    Runtime::Docker => (
                        "runtime-service",
                        "Start the Docker daemon at boot",
                        self.privileged(vec![
                            "systemctl".into(),
                            "enable".into(),
                            "--now".into(),
                            "docker".into(),
                        ]),
                    ),
                    Runtime::Podman => (
                        "runtime-service",
                        "Start the Podman API socket",
                        StepKind::Cmd {
                            prog: "systemctl".into(),
                            args: ["--user", "enable", "--now", "podman.socket"]
                                .map(String::from)
                                .to_vec(),
                        },
                    ),
                };
                self.push(id, title, kind, false);
                let base = self.rid("runtime");
                self.steps.last_mut().unwrap().after = Some(base);
                if rt == Runtime::Docker && !f.is_root && !f.user.is_empty() {
                    let kind = self.privileged(
                        ["usermod", "-aG", "docker", f.user.as_str()]
                            .map(String::from)
                            .to_vec(),
                    );
                    self.push("runtime-group", "Let your user run docker", kind, false);
                    let base = self.rid("runtime");
                    self.steps.last_mut().unwrap().after = Some(base);
                    // The gateway runs as a user service, which keeps the groups it started with:
                    // OpenShell's installer would wait for a connection that cannot happen yet.
                    self.push(
                        "runtime-relogin",
                        "Apply the new group",
                        StepKind::Manual(
                            "log out and back in (or reboot) so the docker group reaches your user services, then start osh again: it carries on where it stopped"
                                .into(),
                        ),
                        false,
                    );
                    let group = self.rid("runtime-group");
                    self.steps.last_mut().unwrap().after = Some(group);
                }
            }
        }
    }
}

/// Steps one gateway type needs before its gateway can start. Returns the id the gateway should
/// wait for. `first_after` is a dependency of the first step added (curl, say).
impl Planner {
    fn kind_prereqs(
        &mut self,
        kind: GwKind,
        first_after: Option<&'static str>,
    ) -> Option<&'static str> {
        self.sfx = if self.kinds_planned == 0 {
            String::new()
        } else {
            format!("-{}", self.kinds_planned + 1)
        };
        let before = self.steps.len();
        let f = self.f.clone();
        match kind {
            GwKind::Docker | GwKind::Podman => {
                let rt = if kind == GwKind::Docker {
                    Runtime::Docker
                } else {
                    Runtime::Podman
                };
                if f.runtimes_ready.contains(&rt) {
                    // Nothing to do.
                } else if f.os == Os::MacOs {
                    self.mac_runtime(rt);
                } else {
                    // The existing single-runtime logic, on a view of the facts that only knows `rt`.
                    let mut view = f.clone();
                    view.runtimes_ready.retain(|r| *r == rt);
                    view.runtimes_installed.retain(|r| *r == rt);
                    view.podman_needs_socket &= rt == Runtime::Podman;
                    view.docker_permission_denied &= rt == Runtime::Docker;
                    let saved = std::mem::replace(&mut self.f, view);
                    self.runtime(&Options {
                        runtime: Some(rt),
                        ..Default::default()
                    });
                    self.f = saved;
                }
            }
            GwKind::Vm => self.vm_prereqs(),
        }
        let added = &mut self.steps[before..];
        if let Some(first) = added.first_mut() {
            first.after = first.after.or(first_after);
        }
        let sfx = self.sfx.clone();
        let find = |base: &str| {
            let want = format!("{base}{sfx}");
            added.iter().find(|s| s.id == want).map(|s| s.id)
        };
        let wait = [
            "kvm-relogin",
            "runtime-relogin",
            "colima-start",
            "docker-desktop",
            "pm-start",
            "runtime-service",
            "runtime",
            "kvm",
        ]
        .into_iter()
        .find_map(find);
        self.kinds_planned += 1;
        self.sfx = String::new();
        wait
    }

    fn mac_runtime(&mut self, rt: Runtime) {
        let f = self.f.clone();
        match rt {
            Runtime::Docker if f.docker_desktop => self.push(
                "docker-desktop",
                "Start Docker Desktop",
                StepKind::Manual(
                    "start Docker Desktop and wait until it says it is running, then run osh again"
                        .into(),
                ),
                false,
            ),
            Runtime::Docker => {
                if !f.colima {
                    self.pkg(
                        "colima",
                        "Install Colima and Docker",
                        &["colima", "docker"],
                        false,
                    );
                }
                let after = (!f.colima).then(|| self.rid("colima"));
                self.push(
                    "colima-start",
                    "Start Colima",
                    StepKind::Cmd {
                        prog: "colima".into(),
                        args: vec!["start".into()],
                    },
                    false,
                );
                self.steps.last_mut().unwrap().after = after;
            }
            Runtime::Podman => {
                let installed = f.runtimes_installed.contains(&Runtime::Podman);
                if !installed {
                    self.pkg("runtime", "Install Podman", &["podman"], false);
                }
                let mut after = (!installed).then(|| self.rid("runtime"));
                if f.podman_machine == PodmanMachine::None {
                    self.push(
                        "pm-init",
                        "Create the Podman machine",
                        StepKind::Cmd {
                            prog: "podman".into(),
                            args: vec!["machine".into(), "init".into()],
                        },
                        false,
                    );
                    self.steps.last_mut().unwrap().after = after;
                    after = Some(self.rid("pm-init"));
                }
                self.push(
                    "pm-start",
                    "Start the Podman machine",
                    StepKind::Cmd {
                        prog: "podman".into(),
                        args: vec!["machine".into(), "start".into()],
                    },
                    false,
                );
                self.steps.last_mut().unwrap().after = after;
            }
        }
    }

    fn vm_prereqs(&mut self) {
        let f = self.f.clone();
        if f.os == Os::Linux {
            match f.kvm {
                Kvm::Absent => self.push(
                    "kvm",
                    "VM gateway needs /dev/kvm",
                    StepKind::Manual(
                        "the VM gateway needs /dev/kvm, which is missing: virtualization is off or unsupported on this machine".into(),
                    ),
                    false,
                ),
                Kvm::NoAccess if !f.is_root && !f.user.is_empty() => {
                    let kind = self.privileged(["usermod", "-aG", "kvm", f.user.as_str()].map(String::from).to_vec());
                    self.push("kvm-group", "Let your user use KVM", kind, false);
                    self.push(
                        "kvm-relogin",
                        "Apply the new group",
                        StepKind::Manual("log out and back in (or reboot) so the kvm group applies, then start osh again: it carries on where it stopped".into()),
                        false,
                    );
                    let group = self.rid("kvm-group");
                    self.steps.last_mut().unwrap().after = Some(group);
                }
                _ => {}
            }
        }
        if !f.has_e2fsprogs && !self.steps.iter().any(|s| s.id == "e2fsprogs") {
            self.pkg(
                "e2fsprogs",
                "Install e2fsprogs (the VM driver builds sandbox disks with it)",
                &["e2fsprogs"],
                false,
            );
        }
    }
}

/// The plan when the wanted gateway types are known: each type's prerequisites (the main's before
/// OpenShell on Linux, where OpenShell's installer waits for a connected gateway; the others'
/// after it), OpenShell, and the optional tools. The gateways themselves are added by
/// `plan_gateways`.
fn plan_for_gateways(f: &Facts, o: &Options) -> (Vec<Step>, Vec<Option<&'static str>>) {
    let mut p = Planner::new(f);
    let mac_brew = f.os == Os::MacOs && f.pkg == PkgMgr::Brew;
    if f.os == Os::MacOs && f.pkg == PkgMgr::None {
        p.push(
            "homebrew",
            "Install Homebrew",
            StepKind::Manual("install Homebrew from https://brew.sh, then run osh again".into()),
            false,
        );
    }
    p.ssh_client();
    let main = o.gateways[0];
    let mut after = None;
    if !f.has_openshell {
        if !f.has_curl {
            p.pkg("curl", "Install curl", &["curl"], false);
            after = Some("curl");
        }
        if mac_brew && !f.has_e2fsprogs {
            p.pkg(
                "e2fsprogs",
                "Install e2fsprogs (OpenShell needs 1.43+)",
                &["e2fsprogs"],
                false,
            );
        }
    }
    let mut openshell_after = after;
    // The step each gateway type's own steps must wait for, in the order of `o.gateways`.
    let mut waits: Vec<Option<&'static str>> = Vec::new();
    if f.os == Os::Linux {
        let wait = p.kind_prereqs(main, after);
        openshell_after = wait.or(after);
        waits.push(wait);
    }
    if !f.has_openshell {
        p.push(
            "openshell",
            "Install OpenShell",
            StepKind::Cmd {
                prog: "sh".into(),
                args: vec!["-c".into(), openshell_install_script(f).into()],
            },
            false,
        );
        p.steps.last_mut().unwrap().after = openshell_after;
    }
    if f.os == Os::MacOs {
        let wait = p.kind_prereqs(main, (!f.has_openshell).then_some("openshell"));
        waits.push(wait);
    }
    for k in &o.gateways[1..] {
        let wait = p.kind_prereqs(*k, None);
        waits.push(wait);
    }
    p.optional_tools();
    (p.steps, waits)
}

impl Planner {
    /// Linux only: macOS ships `ssh`. `openshell sandbox upload` spawns it on this machine, so
    /// without it the tmux config, git config, pasted images and sync-agents files all fail.
    fn ssh_client(&mut self) {
        if self.f.os == Os::Linux && !self.f.has_ssh {
            self.pkg(
                "ssh",
                "Install the ssh client (uploads into sandboxes need it)",
                &["ssh"],
                false,
            );
        }
    }

    fn optional_tools(&mut self) {
        let f = self.f.clone();
        let mac_brew = f.os == Os::MacOs && f.pkg == PkgMgr::Brew;
        if f.os == Os::MacOs && !f.has_clipboard && mac_brew {
            self.pkg(
                "pngpaste",
                "Install pngpaste (paste host images with Ctrl-V)",
                &["pngpaste"],
                true,
            );
        }
        if f.os == Os::Linux && !f.has_clipboard {
            let tool = if f.wayland { "wl-clipboard" } else { "xclip" };
            self.pkg(
                "clipboard",
                "Install a clipboard tool (paste host images with Ctrl-V)",
                &[tool],
                true,
            );
        }
        if !f.has_tmux {
            self.pkg("tmux", "Install tmux", &["tmux"], true);
        }
        if !f.has_gh {
            self.pkg("gh", "Install the GitHub CLI", &["gh"], true);
        }
        if !f.has_gitleaks && f.pkg != PkgMgr::None {
            self.pkg(
                "gitleaks",
                "Install gitleaks (secret scan of files copied into sandboxes)",
                &["gitleaks"],
                true,
            );
        }
    }
}

/// Steps that bring an installed but stopped container runtime up (Colima, the Podman machine,
/// the Docker daemon, the Podman socket), without installing anything: what the dashboard offers
/// when an image build finds no runtime. Empty when none is installed or one is ready; a runtime
/// only the user can start (Docker Desktop) is a manual step that says so.
pub fn runtime_start_steps(f: &Facts) -> Vec<Step> {
    if !f.runtimes_ready.is_empty() {
        return Vec::new();
    }
    let mut p = Planner::new(f);
    for rt in f.runtimes_installed.clone() {
        let before = p.steps.len();
        let kind = match rt {
            Runtime::Docker => GwKind::Docker,
            Runtime::Podman => GwKind::Podman,
        };
        p.kind_prereqs(kind, None);
        // Only starts: an install step here would mean the runtime is not really installed.
        if p.steps[before..]
            .iter()
            .any(|s| s.title.starts_with("Install"))
        {
            p.steps.truncate(before);
        }
        if p.steps.len() > before {
            break;
        }
    }
    p.steps
}

/// The install step for one optional tool (`clipboard` or `gitleaks`), for the dashboard to offer
/// where the tool is missing. Empty when it is there or this machine has no package manager.
pub fn tool_steps(f: &Facts, tool: &str) -> Vec<Step> {
    let mut p = Planner::new(f);
    match tool {
        "clipboard" if !f.has_clipboard => match f.os {
            Os::MacOs if f.pkg == PkgMgr::Brew => p.pkg(
                "pngpaste",
                "Install pngpaste (paste host images with Ctrl-V)",
                &["pngpaste"],
                false,
            ),
            Os::Linux => {
                let t = if f.wayland { "wl-clipboard" } else { "xclip" };
                p.pkg(
                    "clipboard",
                    "Install a clipboard tool (paste host images with Ctrl-V)",
                    &[t],
                    false,
                )
            }
            Os::MacOs => {}
        },
        "gitleaks" if !f.has_gitleaks && f.pkg != PkgMgr::None => p.pkg(
            "gitleaks",
            "Install gitleaks (secret scan of files copied into sandboxes)",
            &["gitleaks"],
            false,
        ),
        _ => {}
    }
    p.steps
}

pub fn plan(f: &Facts, o: &Options) -> Vec<Step> {
    if !o.gateways.is_empty() {
        return plan_for_gateways(f, o).0;
    }
    let mut p = Planner::new(f);
    let mac_brew = f.os == Os::MacOs && f.pkg == PkgMgr::Brew;
    if f.os == Os::MacOs && f.pkg == PkgMgr::None {
        p.push(
            "homebrew",
            "Install Homebrew",
            StepKind::Manual("install Homebrew from https://brew.sh, then run osh again".into()),
            false,
        );
    }
    p.ssh_client();
    // OpenShell's installer waits for `openshell status` to report connected, and on Linux the
    // gateway cannot connect before a container runtime works, so the runtime goes first there.
    // (The macOS vm gateway needs none.)
    let mut runtime_planned = false;
    if !f.has_openshell {
        let mut after = None;
        if !f.has_curl {
            p.pkg("curl", "Install curl", &["curl"], false);
            after = Some("curl");
        }
        if mac_brew {
            p.pkg(
                "e2fsprogs",
                "Install e2fsprogs (OpenShell needs 1.43+)",
                &["e2fsprogs"],
                false,
            );
        }
        if f.os == Os::Linux {
            let before = p.steps.len();
            p.runtime(o);
            runtime_planned = true;
            let added = &mut p.steps[before..];
            if let Some(first) = added.first_mut() {
                first.after = first.after.or(after);
            }
            // What OpenShell waits for: the user's action, else the service, else the install.
            let wait = ["runtime-relogin", "runtime-service", "runtime"]
                .into_iter()
                .find(|id| added.iter().any(|s| s.id == *id));
            after = wait.or(after);
        }
        p.push(
            "openshell",
            "Install OpenShell",
            StepKind::Cmd {
                prog: "sh".into(),
                args: vec!["-c".into(), openshell_install_script(f).into()],
            },
            false,
        );
        p.steps.last_mut().unwrap().after = after;
    }
    if !runtime_planned {
        p.runtime(o);
    }
    if f.os == Os::MacOs && !f.has_clipboard && mac_brew {
        p.pkg(
            "pngpaste",
            "Install pngpaste (paste host images with Ctrl-V)",
            &["pngpaste"],
            true,
        );
    }
    if f.os == Os::Linux && !f.has_clipboard {
        let tool = if f.wayland { "wl-clipboard" } else { "xclip" };
        p.pkg(
            "clipboard",
            "Install a clipboard tool (paste host images with Ctrl-V)",
            &[tool],
            true,
        );
    }
    if !f.has_tmux {
        p.pkg("tmux", "Install tmux", &["tmux"], true);
    }
    if !f.has_gh {
        p.pkg("gh", "Install the GitHub CLI", &["gh"], true);
    }
    if !f.has_gitleaks && f.pkg != PkgMgr::None {
        p.pkg(
            "gitleaks",
            "Install gitleaks (secret scan of files copied into sandboxes)",
            &["gitleaks"],
            true,
        );
    }
    p.steps
}

/// `docker,podman` as a list of gateway types, first = main. Also accepts `openshell-docker` etc.
pub fn parse_gateways(text: &str) -> Result<Vec<GwKind>, String> {
    let mut kinds: Vec<GwKind> = Vec::new();
    for word in text.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        let k = GwKind::parse(word)
            .ok_or_else(|| format!("{word} is not a gateway type; use vm, docker or podman"))?;
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    }
    if kinds.is_empty() {
        return Err("name at least one gateway type: vm, docker or podman".into());
    }
    Ok(kinds)
}

/// The gateways the OpenShell CLI already knows, as (name, port), from `openshell gateway list`;
/// `None` when the listing cannot be read.
pub fn existing_gateways(h: &dyn Host) -> Option<Vec<(String, u16)>> {
    let text = h
        .run("openshell", &["gateway", "list", "-o", "json"])
        .ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    Some(
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| {
                let name = g["name"].as_str()?.to_string();
                let port = g["endpoint"]
                    .as_str()
                    .and_then(|e| e.rsplit(':').next())
                    .and_then(|p| p.trim_end_matches('/').parse().ok())
                    .unwrap_or(0);
                Some((name, port))
            })
            .collect(),
    )
}

/// The gateways the CLI knows, or an error when it cannot say. An unreadable listing must not be
/// taken for "no gateways": osh would then make a new main over the user's own gateway. Without
/// OpenShell there is nothing to list.
pub fn known_gateways(f: &Facts, h: &dyn Host) -> Result<Vec<(String, u16)>, String> {
    if !f.has_openshell {
        return Ok(Vec::new());
    }
    existing_gateways(h).ok_or_else(|| {
        "cannot read the list of gateways (`openshell gateway list -o json` failed); not changing anything"
            .to_string()
    })
}

/// The older single-gateway steps (the built-in config for this OS) only suit a machine where osh
/// has registered no gateway; otherwise they would overwrite a wizard-made main's config.
pub fn legacy_gateway_steps_allowed(reg: &crate::gwmodel::Registry) -> bool {
    reg.gateways.is_empty()
}

/// A remembered selection whose gateways all exist now has nothing left to resume.
pub fn pending_is_stale(
    pending: &crate::gwmodel::Pending,
    reg: &crate::gwmodel::Registry,
    known: &[(String, u16)],
) -> bool {
    pending
        .kinds
        .iter()
        .all(|k| reg.has_kind(*k) || known.iter().any(|(n, _)| n == k.name()))
}

/// The whole plan for the wanted gateway types: prerequisites, OpenShell, then each gateway's
/// config, service and registration. Types already registered by osh or known to the CLI are
/// skipped. The first wanted type becomes the main gateway only when no gateway exists yet;
/// otherwise every one is an extra. `Err` when a type cannot work on this machine.
pub fn plan_gateways(
    f: &Facts,
    o: &Options,
    h: &dyn Host,
    p: &crate::gateway::Paths,
    reg: &crate::gwmodel::Registry,
    existing: &[(String, u16)],
    is_bound: &dyn Fn(u16) -> bool,
) -> Result<Vec<Step>, String> {
    use crate::gwmodel::{availability, next_port, GatewaySpec, Registry, State};
    // Without OpenShell nothing can be running, so whatever the registry says is left over from a
    // run that stopped early (the registry is written before a service starts): start afresh.
    let empty = Registry::default();
    let reg = if f.has_openshell { reg } else { &empty };
    for k in &o.gateways {
        if let State::Unavailable(why) = availability(f, *k).state {
            return Err(format!("{}: {why}", k.label()));
        }
    }
    let wanted: Vec<GwKind> = o
        .gateways
        .iter()
        .copied()
        .filter(|k| !reg.has_kind(*k) && !existing.iter().any(|(n, _)| n == k.name()))
        .collect();
    // Gateways osh already made that were asked for again: make sure they work. A re-run resumes
    // a stopped or half-registered one (and first brings back its runtime, if that is down) and
    // leaves the healthy ones alone.
    let mut resume: Vec<Step> = Vec::new();
    let mut revive = Planner::new(f);
    for k in &o.gateways {
        let Some(spec) = reg.gateways.iter().find(|g| g.kind == *k) else {
            continue;
        };
        let known = existing.iter().any(|(n, _)| *n == spec.name);
        let runtime_down = availability(f, *k).state == State::NeedsInstall;
        // Whether osh's own service for it is up. Not knowing must not read as "stopped": that
        // would restart a healthy gateway and drop its sandboxes' connections.
        let running = if crate::gwops::packaged(spec, f.os) || (!spec.main && !known) {
            false
        } else {
            crate::gwops::extra_running(f.os, h, spec)?
        };
        let mut g = if spec.main {
            crate::gwops::main_gateway_steps(f, p, h, reg, spec, !known)
        } else if !known || !running {
            crate::gwops::add_gateway_steps(f, p, h, reg, spec)
        } else {
            Vec::new()
        };
        // Its service is up but its runtime is not (a stopped Podman machine or Colima): bring
        // the runtime back, then restart the gateway against it.
        if g.is_empty() && runtime_down && *k != GwKind::Vm {
            g = crate::gwops::restart_gateway_steps(f, spec);
        }
        if !g.is_empty() && runtime_down {
            let wait = revive.kind_prereqs(*k, None);
            if let Some(first) = g.first_mut() {
                first.after = first.after.or(wait);
            }
        }
        resume.extend(g);
    }
    let mut revived = revive.steps;
    revived.extend(resume);
    let mut resume = revived;
    if wanted.is_empty() {
        return Ok(crate::gwops::with_agent_repairs(f, p, h, reg, resume));
    }
    let mut o2 = o.clone();
    o2.gateways = wanted.clone();
    let (mut steps, waits) = plan_for_gateways(f, &o2);
    let no_main = reg.main().is_none() && existing.is_empty();
    let mut taken: Vec<u16> = reg
        .gateways
        .iter()
        .map(|g| g.port)
        .chain(existing.iter().map(|(_, p)| *p))
        .collect();
    let mut reg_now = reg.clone();
    let mut prev_last: Option<&'static str> = None;
    let mut install_first: Vec<&'static str> = Vec::new();
    for (i, kind) in wanted.iter().enumerate() {
        let is_main = i == 0 && no_main;
        let port = if is_main {
            // A fresh install has nothing of ours listening, so a busy main port, health port
            // or metrics port belongs to something else and the gateway would never come up.
            if !f.has_openshell {
                if let Some(busy) = [17670u16, 17680, 17690].into_iter().find(|p| is_bound(*p)) {
                    return Err(format!(
                        "port {busy} is already in use, which the main gateway needs (it uses 17670, 17680 and 17690); stop what listens there and retry"
                    ));
                }
            }
            17670
        } else {
            next_port(&taken, is_bound)
        };
        taken.push(port);
        let spec = GatewaySpec {
            name: kind.name().into(),
            kind: *kind,
            port,
            main: is_main,
        };
        let mut g = if is_main {
            let installing = !f.has_openshell || existing.is_empty();
            crate::gwops::main_gateway_steps(f, p, h, &reg_now, &spec, installing)
        } else {
            crate::gwops::add_gateway_steps(f, p, h, &reg_now, &spec)
        };
        // A gateway waits for the one before it (an extra needs the main's certificates and
        // service); the first waits for OpenShell, or for its own prerequisites.
        let dep = if is_main && !f.has_openshell && f.os == Os::MacOs {
            // On macOS the main's runtime is set up after OpenShell (the VM gateway needs none).
            waits.get(i).copied().flatten().or(Some("openshell"))
        } else if is_main && !f.has_openshell {
            Some("openshell")
        } else {
            prev_last.or(waits.get(i).copied().flatten())
        };
        if let Some(first) = g.first_mut() {
            first.after = first.after.or(dep);
        }
        if is_main && !f.has_openshell {
            // OpenShell's installer starts its gateway and waits for it, so the main's leading
            // writes (registry entry, config) go before it: the gateway starts with the right
            // driver, and a re-run after a failed install resumes this main instead of taking
            // the installer's `openshell` for someone else's gateway.
            install_first.extend(
                g.iter()
                    .take_while(|s| matches!(s.kind, StepKind::Write { .. }))
                    .map(|s| s.id),
            );
            if let Some(s) = crate::gwops::brew_service_config_step(f, p, h, &spec) {
                install_first.push(s.id);
                steps.push(s);
            }
        }
        prev_last = g.last().map(|s| s.id);
        reg_now.add(spec);
        steps.extend(g);
    }
    hoist_before_installer(&mut steps, &install_first);
    resume.extend(steps);
    Ok(crate::gwops::with_agent_repairs(f, p, h, reg, resume))
}

/// Moves the steps named `ids` (in plan order) to just before OpenShell's installer, which then
/// waits for them. Steps that waited for one of them wait for what the first of `ids` in the plan
/// waited for. Nothing changes when the plan has no installer.
fn hoist_before_installer(steps: &mut Vec<Step>, ids: &[&'static str]) {
    if ids.is_empty() || !steps.iter().any(|s| s.id == "openshell") {
        return;
    }
    let (mut first, mut rest): (Vec<Step>, Vec<Step>) = std::mem::take(steps)
        .into_iter()
        .partition(|s| ids.contains(&s.id));
    let dep = ids
        .iter()
        .find_map(|id| first.iter().find(|s| s.id == *id))
        .and_then(|s| s.after);
    for s in &mut rest {
        if s.after.is_some_and(|a| ids.contains(&a)) {
            s.after = dep;
        }
    }
    let at = rest.iter().position(|s| s.id == "openshell").unwrap_or(0);
    let mut prev = rest[at].after;
    for s in &mut first {
        s.after = prev;
        prev = Some(s.id);
    }
    rest[at].after = prev;
    rest.splice(at..at, first);
    *steps = rest;
}

/// Plans and runs the wanted gateway types on this machine (the `--gateways` and `gateway add`
/// path). Returns the process exit code.
pub fn run_gateways(o: &Options) -> i32 {
    let h = RealHost;
    let f = gather(&h);
    let p = crate::gateway::Paths::detect();
    let reg = crate::gwmodel::Registry::load(&p.data);
    let existing = match known_gateways(&f, &h) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("osh: {e}");
            return 2;
        }
    };
    let bound = |port: u16| std::net::TcpListener::bind(("127.0.0.1", port)).is_err();
    match plan_gateways(&f, o, &h, &p, &reg, &existing, &bound) {
        Err(e) => {
            eprintln!("osh: {e}");
            2
        }
        Ok(steps) if steps.is_empty() => {
            println!("Nothing to do: those gateways are already set up.");
            0
        }
        Ok(steps) => i32::from(!run_steps(
            &h,
            steps,
            o,
            !o.yes && io::stdin().is_terminal(),
        )),
    }
}

/// What happened while `execute_events` ran, so a screen can follow along.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Event {
    Start(usize),
    Line(usize, String),
    Done(usize, Outcome),
}

pub fn execute(
    steps: &[Step],
    h: &dyn Host,
    o: &Options,
    ask: &mut dyn FnMut(&Step) -> Answer,
) -> Vec<StepResult> {
    execute_events(steps, h, o, ask, &mut |_| {})
}

/// Runs the steps in order, reporting each step's start, its output lines (with `o.capture`) and
/// its outcome to `on_event`.
pub fn execute_events(
    steps: &[Step],
    h: &dyn Host,
    o: &Options,
    ask: &mut dyn FnMut(&Step) -> Answer,
    on_event: &mut dyn FnMut(Event),
) -> Vec<StepResult> {
    let mut results = Vec::new();
    let mut succeeded: Vec<&'static str> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        on_event(Event::Start(i));
        let mut outcome = Outcome::Done;
        if step.after.is_some_and(|a| !succeeded.contains(&a)) {
            outcome = Outcome::Blocked;
        } else if let StepKind::Manual(_) = step.kind {
            outcome = Outcome::Manual;
        } else if o.dry_run {
            outcome = Outcome::DryRun;
        } else if ask(step) == Answer::No {
            outcome = Outcome::Declined;
        } else {
            let done = match &step.kind {
                StepKind::Cmd { prog, args } => {
                    let mut argv: Vec<&str> = args.iter().map(String::as_str).collect();
                    let prog = prog.as_str();
                    if o.sudo_noninteractive && prog == "sudo" {
                        argv.insert(0, "-n");
                    }
                    if o.capture {
                        let mut sink = |l: &str| on_event(Event::Line(i, l.to_string()));
                        h.run_streaming(prog, &argv, &mut sink)
                    } else {
                        h.run_inherit(prog, &argv)
                    }
                }
                StepKind::Write { path, content } => h.write(path, content),
                StepKind::Manual(_) => Ok(()),
            };
            if let Err(e) = done {
                outcome = Outcome::Failed(e);
            }
        }
        if matches!(outcome, Outcome::Done | Outcome::DryRun) {
            succeeded.push(step.id);
        }
        on_event(Event::Done(i, outcome.clone()));
        results.push(StepResult {
            id: step.id,
            outcome,
        });
    }
    results
}

/// Whether this machine's gateways need a container runtime. Only on Linux, and not when every
/// gateway osh set up is a VM gateway (or, with none registered, when the installed
/// `gateway.toml` drives the vm driver).
pub fn runtime_needed(
    f: &Facts,
    reg: &crate::gwmodel::Registry,
    gateway_toml: Option<&str>,
) -> bool {
    if f.os != Os::Linux {
        return false;
    }
    if !reg.gateways.is_empty() {
        return reg.gateways.iter().any(|g| g.kind != GwKind::Vm);
    }
    let vm_config = gateway_toml.is_some_and(|t| {
        t.lines()
            .map(str::trim)
            .find(|l| l.starts_with("compute_driver"))
            .and_then(|l| l.split('"').nth(1))
            == Some("vm")
    });
    !vm_config
}

/// Read-only report: `(text, ok)`, `ok` false when a hard requirement is missing.
/// `runtime_needed` (see `runtime_needed`) makes a missing container runtime one of those.
pub fn doctor(f: &Facts, runtime_needed: bool) -> (String, bool) {
    let mut out = String::new();
    let mut ok = true;
    let mut line = |state: &str, name: &str, note: &str| {
        let note = if note.is_empty() {
            String::new()
        } else {
            format!("  ({note})")
        };
        out.push_str(&format!("{state:<8} {name}{note}\n"));
    };
    if f.has_openshell {
        line("ok", "openshell", "");
    } else {
        ok = false;
        line("MISSING", "openshell", "osh setup installs it");
    }
    if let Some(rt) = f.runtime() {
        line("ok", &format!("container runtime ({})", rt.bin()), "");
    } else {
        let note = if f.runtimes_installed.is_empty() {
            "osh setup --gateways docker or --gateways podman sets one up".to_string()
        } else if f.docker_permission_denied {
            "docker is running but this user is not allowed to use docker yet; log out and back in"
                .to_string()
        } else {
            "installed but not answering; start it".to_string()
        };
        if runtime_needed {
            ok = false;
            line("MISSING", "container runtime", &note);
        } else {
            line(
                "optional",
                "container runtime",
                &format!("image builds and the Docker or Podman gateway; {note}"),
            );
        }
    }
    if let Some(v) = &f.docker_version {
        // Unparseable: say nothing rather than fail doctor over it.
        if let Some(major) = v.split('.').next().and_then(|m| m.parse::<u32>().ok()) {
            if major < 27 {
                let fix = if f.debian {
                    "on Debian install docker-ce from Docker's apt repository (osh setup does \
                     on a fresh machine): https://docs.docker.com/engine/install/debian/"
                } else {
                    "upgrade Docker to 27 or newer: https://docs.docker.com/engine/install/"
                };
                let note = format!(
                    "Docker {v} cannot copy files into the containers OpenShell sandboxes use \
                     (docker cp into a --user uid:gid container fails); {fix}"
                );
                if runtime_needed {
                    ok = false;
                    line("BROKEN", "docker version", &note);
                } else {
                    line("optional", "docker version", &note);
                }
            } else {
                line("ok", &format!("docker version {v}"), "");
            }
        }
    }
    if f.has_ssh {
        line("ok", "ssh", "");
    } else {
        ok = false;
        let note = match f.os {
            Os::Linux => format!(
                "needed to upload files into sandboxes (osh setup installs it); {}",
                hint("ssh", f.os, f.pkg, f.wayland)
            ),
            Os::MacOs => "needed to upload files into sandboxes; it ships with macOS, so \
                          check your PATH"
                .to_string(),
        };
        line("MISSING", "ssh", &note);
    }
    for (have, name, why) in [
        (f.has_tmux, "tmux", "sandbox sessions in tmux"),
        (f.has_gh, "gh", "GitHub repo picker"),
        (
            f.has_gitleaks,
            "gitleaks",
            "secret scan of the tmux config and agent files copied into sandboxes",
        ),
        (
            f.has_clipboard,
            "clipboard tool",
            "paste host images with Ctrl-V",
        ),
    ] {
        if have {
            line("ok", name, "");
        } else {
            line("optional", name, why);
        }
    }
    (out, ok)
}

/// A short script on one line: lines are joined with `; `, except after a word that expects the
/// next line to continue the command (`then`, `else`, `do`, `{`, `&&`, `||`, `|`).
fn one_line(script: &str) -> String {
    let mut out = String::new();
    for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !out.is_empty() {
            let open = ["then", "else", "do", "{", "&&", "||", "|"]
                .iter()
                .any(|w| out.ends_with(w));
            out.push_str(if open { " " } else { "; " });
        }
        out.push_str(line);
    }
    out
}

/// `text` as one shell word: single quotes, with each embedded `'` written as `'\''`.
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// "tool X is missing" with the exact command that installs it, for features that degrade.
/// `tool` is a command name, or `clipboard` for the image-paste tool.
pub fn hint(tool: &'static str, os: Os, pkg: PkgMgr, wayland: bool) -> String {
    let (label, tool) = match (tool, os) {
        ("clipboard", Os::MacOs) => ("a clipboard tool", "pngpaste"),
        ("clipboard", Os::Linux) if wayland => ("a clipboard tool", "wl-clipboard"),
        ("clipboard", Os::Linux) => ("a clipboard tool", "xclip"),
        (t, _) => (t, t),
    };
    let name = pkg_name(tool, pkg);
    match install_prefix(pkg) {
        None => format!("{label} is not installed: install {name} with your package manager"),
        Some(prefix) => {
            let sudo = if pkg == PkgMgr::Brew { "" } else { "sudo " };
            format!(
                "{label} is not installed: {sudo}{} {name}",
                prefix.join(" ")
            )
        }
    }
}

/// What happened, for the end of a run: failures and the things left to the user.
pub fn summary(steps: &[Step], results: &[StepResult]) -> String {
    let mut out = String::new();
    for (s, r) in steps.iter().zip(results) {
        match &r.outcome {
            Outcome::Failed(e) => out.push_str(&format!("failed: {} ({e})\n", s.title)),
            Outcome::Manual => {
                out.push_str(&format!("do yourself: {}: {}\n", s.title, s.command_line()))
            }
            Outcome::Blocked => out.push_str(&format!(
                "skipped (an earlier step did not finish): {}\n",
                s.title
            )),
            Outcome::Declined => out.push_str(&format!("declined: {}\n", s.title)),
            Outcome::Done | Outcome::DryRun => {}
        }
    }
    out
}

fn prompt(text: &str) -> String {
    print!("{text}");
    let _ = io::stdout().flush();
    let mut a = String::new();
    let _ = io::stdin().lock().read_line(&mut a);
    a.trim().to_lowercase()
}

/// Plans, shows, and (with consent per step) runs setup on this host. With `required_only`,
/// optional tools are left out. Returns true when no required step failed or was left undone.
pub fn run(o: &Options, required_only: bool) -> bool {
    let h = RealHost;
    let f = gather(&h);
    let mut o = o.clone();
    let interactive = !o.yes && io::stdin().is_terminal();
    if f.runtimes_installed.is_empty() && o.runtime.is_none() && interactive {
        let needed = f.os == Os::Linux;
        let ask = if needed {
            "No container runtime found. Install [d]ocker or [p]odman? [d/p/skip] "
        } else {
            ""
        };
        if needed {
            o.runtime = match prompt(ask).as_str() {
                "d" | "docker" => Some(Runtime::Docker),
                "p" | "podman" => Some(Runtime::Podman),
                _ => None,
            };
        }
    }
    let mut steps = plan(&f, &o);
    if required_only {
        steps.retain(|s| !s.optional);
    }
    let paths = crate::gateway::Paths::detect();
    let reg = crate::gwmodel::Registry::load(&paths.data);
    if legacy_gateway_steps_allowed(&reg) {
        steps.extend(crate::gateway::plan(&f, &o, &h, &paths, false));
        // The installer starts the gateway: its config must be there first.
        hoist_before_installer(&mut steps, &["gateway-backup", "gateway-config"]);
    }
    let steps = crate::gwops::with_agent_repairs(&f, &paths, &h, &reg, steps);
    run_steps(&h, steps, &o, interactive)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Consent {
    /// Ask before each step.
    Ask,
    /// Run every step: `--yes`, or a dry run that changes nothing.
    All,
    /// Not a terminal and no `--yes`: nobody can answer, so nothing runs.
    Refuse,
}

pub fn consent(o: &Options, interactive: bool) -> Consent {
    if o.yes || o.dry_run {
        Consent::All
    } else if interactive {
        Consent::Ask
    } else {
        Consent::Refuse
    }
}

/// Shows `steps`, runs them with consent per step, prints what is left. True when no required
/// step failed or was left undone.
pub fn run_steps(h: &dyn Host, steps: Vec<Step>, o: &Options, interactive: bool) -> bool {
    if steps.is_empty() {
        println!("Nothing to install: everything osh needs is present.");
        return true;
    }
    println!("osh will run {} steps:", steps.len());
    for (i, s) in steps.iter().enumerate() {
        println!(
            "  {}. {}{}\n       $ {}",
            i + 1,
            s.title,
            if s.optional { " (optional)" } else { "" },
            s.display()
        );
    }
    let mode = consent(o, interactive);
    if mode == Consent::Refuse {
        eprintln!(
            "\nnot a terminal, so nobody can approve these steps: rerun with --yes to run them"
        );
        return false;
    }
    let total = steps.len();
    let mut n = 0;
    let results = execute(&steps, h, o, &mut |s| {
        n += 1;
        println!("\n[{n}/{total}] {}\n    $ {}", s.title, s.display());
        if mode == Consent::All {
            return Answer::Yes;
        }
        match prompt("    Run it? [Y/n] ").as_str() {
            "n" | "no" => Answer::No,
            _ => Answer::Yes,
        }
    });
    let text = summary(&steps, &results);
    if !text.is_empty() {
        println!("\n{text}");
    }
    run_ok(&steps, &results, o)
}

/// True when no required step failed or was left undone. A dry run changes nothing, so listing
/// steps only the user can do is not a failure there.
pub fn run_ok(steps: &[Step], results: &[StepResult], o: &Options) -> bool {
    o.dry_run
        || steps
            .iter()
            .zip(results)
            .all(|(s, r)| s.optional || matches!(r.outcome, Outcome::Done | Outcome::DryRun))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gwmodel::GwKind;
    use crate::platform::testing::FakeHost;
    use crate::platform::{gather_for, Kvm, PkgMgr, PodmanMachine};

    fn facts(os: Os, pkg: PkgMgr) -> Facts {
        Facts {
            os,
            pkg,
            is_root: false,
            has_sudo: true,
            user: "ana".into(),
            wayland: false,
            has_openshell: false,
            has_deb_or_rpm: true,
            has_curl: true,
            has_tmux: false,
            has_ssh: true,
            has_gh: false,
            has_gitleaks: false,
            has_clipboard: false,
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

    fn lines(steps: &[Step]) -> Vec<String> {
        steps.iter().map(Step::command_line).collect()
    }

    fn has(steps: &[Step], needle: &str) -> bool {
        lines(steps).iter().any(|l| l.contains(needle))
    }

    fn ids(steps: &[Step]) -> Vec<&'static str> {
        steps.iter().map(|s| s.id).collect()
    }

    #[test]
    fn plan_macos_fresh_has_brew_and_openshell() {
        let steps = plan(&facts(Os::MacOs, PkgMgr::Brew), &Options::default());
        assert!(has(&steps, "brew install e2fsprogs"));
        assert!(has(&steps, "brew install pngpaste"));
        assert!(has(&steps, OPENSHELL_INSTALL));
        assert!(!has(&steps, "docker"), "vm gateway needs no runtime");
    }

    #[test]
    fn plan_macos_without_brew_asks_for_homebrew() {
        let steps = plan(&facts(Os::MacOs, PkgMgr::None), &Options::default());
        assert!(matches!(steps[0].kind, StepKind::Manual(ref t) if t.contains("brew.sh")));
        assert!(!ids(&steps).contains(&"e2fsprogs"));
    }

    #[test]
    fn plan_ubuntu_no_runtime_installs_chosen_runtime() {
        let o = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &o);
        assert!(has(&steps, "sudo apt-get install -y podman"));
        assert!(has(&steps, "systemctl --user enable --now podman.socket"));
        assert!(!has(&steps, "docker.io"));
        let docker = Options {
            runtime: Some(Runtime::Docker),
            ..Default::default()
        };
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &docker);
        assert!(has(&steps, "sudo apt-get install -y docker.io"));
        assert!(has(&steps, "sudo systemctl enable --now docker"));
        assert!(has(&steps, "sudo usermod -aG docker ana"));
    }

    fn docker_opts() -> Options {
        Options {
            runtime: Some(Runtime::Docker),
            ..Default::default()
        }
    }

    #[test]
    fn plan_debian_installs_docker_ce_from_dockers_repo() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.debian = true;
        let steps = plan(&f, &docker_opts());
        assert!(!has(&steps, "docker.io"));
        assert!(has(&steps, "install -y ca-certificates curl gnupg"));
        let key = steps
            .iter()
            .position(|s| s.id == "runtime-repo-key")
            .unwrap();
        let line = steps[key].command_line();
        assert!(line.starts_with("sudo sh -c"), "{line}");
        assert!(line.contains("https://download.docker.com/linux/debian/gpg"));
        assert!(line.contains(DOCKER_GPG_FINGERPRINT));
        assert!(
            line.contains("rm -f \"$key\""),
            "a bad fingerprint deletes the key"
        );
        assert!(!line.contains("| sh") && !line.contains("|sh"));
        let src = steps
            .iter()
            .position(|s| s.id == "runtime-repo-source")
            .unwrap();
        let l = steps[src].command_line();
        assert!(l.contains("VERSION_CODENAME") && l.contains("dpkg --print-architecture"));
        assert!(l.contains("Signed-By: /etc/apt/keyrings/docker.asc"));
        assert!(l.contains("/etc/apt/sources.list.d/docker.sources"));
        let install = steps.iter().position(|s| s.id == "runtime").unwrap();
        assert_eq!(
            steps[install].command_line(),
            "sudo apt-get install -y docker-ce docker-ce-cli containerd.io"
        );
        assert!(key < src && src < install);
        assert_eq!(steps[install].after, Some("runtime-repo-update"));
        assert_eq!(steps[src].after, Some("runtime-repo-key"));
        assert!(has(&steps, "sudo systemctl enable --now docker"));
    }

    #[test]
    fn plan_debian_leaves_podman_and_ubuntu_docker_alone() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.debian = true;
        let podman = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        assert!(has(&plan(&f, &podman), "apt-get install -y podman"));
        assert!(!has(&plan(&f, &podman), "docker.io"));
        f.debian = false;
        let steps = plan(&f, &docker_opts());
        assert!(has(&steps, "sudo apt-get install -y docker.io"));
        assert!(!has(&steps, "docker-ce"));
    }

    #[test]
    fn plan_debian_with_docker_io_installed_is_not_touched() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.debian = true;
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        f.docker_version = Some("26.1.5".into());
        let steps = plan(&f, &docker_opts());
        assert!(!has(&steps, "docker-ce") && !has(&steps, "docker.io"));
    }

    #[test]
    fn docker_repo_scripts_are_valid_shell() {
        for script in [
            DOCKER_KEY_SCRIPT.replace("@FPR@", DOCKER_GPG_FINGERPRINT),
            DOCKER_SOURCE_SCRIPT.to_string(),
        ] {
            let st = std::process::Command::new("sh")
                .args(["-n", "-c", &script])
                .status()
                .unwrap();
            assert!(st.success(), "{script}");
        }
    }

    fn doctor_with_docker(version: Option<&str>, debian: bool, needed: bool) -> (String, bool) {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        f.docker_version = version.map(String::from);
        f.debian = debian;
        doctor(&f, needed)
    }

    #[test]
    fn doctor_flags_docker_below_27() {
        let (out, ok) = doctor_with_docker(Some("26.1.5"), true, true);
        assert!(!ok);
        assert!(out.contains("BROKEN") && out.contains("26.1.5"), "{out}");
        assert!(
            out.contains("docs.docker.com/engine/install/debian"),
            "{out}"
        );
        let (out, ok) = doctor_with_docker(Some("26.1.5"), false, true);
        assert!(!ok && out.contains("upgrade Docker to 27"), "{out}");
        let (_, ok) = doctor_with_docker(Some("26.1.5"), true, false);
        assert!(ok, "an optional runtime does not fail doctor");
    }

    #[test]
    fn doctor_passes_new_docker_and_skips_unknown() {
        let (out, ok) = doctor_with_docker(Some("29.9.3"), true, true);
        assert!(ok && out.contains("docker version 29.9.3") && !out.contains("BROKEN"));
        for v in [None, Some("weird")] {
            let (out, ok) = doctor_with_docker(v, true, true);
            assert!(ok && !out.contains("docker version"), "{out}");
        }
    }

    #[test]
    fn plan_linux_without_a_pick_asks_for_one() {
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &Options::default());
        assert!(steps.iter().any(|s| s.id == "runtime"
            && matches!(s.kind, StepKind::Manual(ref t) if t.contains("--gateways"))));
    }

    #[test]
    fn plan_skips_runtime_when_podman_ready() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.runtimes_installed = vec![Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Podman];
        let o = Options {
            runtime: Some(Runtime::Docker),
            ..Default::default()
        };
        let steps = plan(&f, &o);
        assert!(!has(&steps, "docker"));
        assert!(!ids(&steps).contains(&"runtime"));
    }

    #[test]
    fn plan_installed_but_stopped_docker_is_started_for_the_user() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.runtimes_installed = vec![Runtime::Docker];
        f.has_sudo = true;
        let steps = plan(&f, &Options::default());
        let start = steps.iter().find(|s| s.id == "runtime").unwrap();
        assert!(!matches!(start.kind, StepKind::Manual(_)), "osh runs it");
        assert!(start.command_line().contains("systemctl start docker"));
        assert!(!has(&steps, "apt-get install -y docker"));
        // Without sudo only the user can, and the step says what to run.
        f.has_sudo = false;
        let steps = plan(&f, &Options::default());
        let hint = steps.iter().find(|s| s.id == "runtime").unwrap();
        assert!(matches!(&hint.kind, StepKind::Manual(t) if t.contains("systemctl start docker")));
        // A stopped Podman's socket is the user's own unit: started without sudo.
        f.runtimes_installed = vec![Runtime::Podman];
        let steps = plan(&f, &Options::default());
        let s = steps.iter().find(|s| s.id == "runtime").unwrap();
        assert!(s
            .command_line()
            .contains("systemctl --user start podman.socket"));
    }

    #[test]
    fn the_dashboard_offers_runtime_starts_and_tool_installs_without_installing_runtimes() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.runtimes_installed = vec![Runtime::Docker];
        f.colima = true;
        let steps = runtime_start_steps(&f);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].command_line(), "colima start");
        f.runtimes_installed = vec![Runtime::Podman];
        f.podman_machine = PodmanMachine::Stopped;
        let steps = runtime_start_steps(&f);
        assert!(has(&steps, "podman machine start") && !has(&steps, "brew install"));
        f.runtimes_installed.clear();
        assert!(
            runtime_start_steps(&f).is_empty(),
            "nothing installed: nothing to start"
        );
        f.runtimes_ready = vec![Runtime::Docker];
        assert!(runtime_start_steps(&f).is_empty());
        let f = facts(Os::Linux, PkgMgr::Apt);
        assert!(has(&tool_steps(&f, "gitleaks"), "gitleaks"));
        assert!(has(&tool_steps(&f, "clipboard"), "xclip"));
        let mut g = f.clone();
        g.has_gitleaks = true;
        assert!(tool_steps(&g, "gitleaks").is_empty());
        assert!(tool_steps(&f, "other").is_empty());
    }

    #[test]
    fn plan_unknown_distro_is_all_manual() {
        let o = Options {
            runtime: Some(Runtime::Docker),
            ..Default::default()
        };
        let steps = plan(&facts(Os::Linux, PkgMgr::None), &o);
        for s in steps.iter().filter(|s| s.id != "openshell") {
            assert!(
                matches!(s.kind, StepKind::Manual(_)),
                "{} should be manual",
                s.id
            );
        }
    }

    #[test]
    fn plan_without_sudo_marks_pkg_steps_manual() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_sudo = false;
        let o = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        let steps = plan(&f, &o);
        let pkg = steps.iter().find(|s| s.id == "runtime").unwrap();
        assert!(
            matches!(&pkg.kind, StepKind::Manual(t) if t.contains("apt-get install -y podman"))
        );
    }

    #[test]
    fn plan_as_root_runs_package_manager_without_sudo() {
        let mut f = facts(Os::Linux, PkgMgr::Dnf);
        f.is_root = true;
        f.has_sudo = false;
        let o = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        let steps = plan(&f, &o);
        assert!(has(&steps, "dnf install -y podman"));
        assert!(!has(&steps, "sudo"));
    }

    #[test]
    fn plan_installs_missing_optional_tools_and_marks_them_optional() {
        let steps = plan(&facts(Os::Linux, PkgMgr::Pacman), &Options::default());
        let gh = steps.iter().find(|s| s.id == "gh").unwrap();
        assert!(gh.optional && gh.command_line().contains("github-cli"));
        assert!(has(&steps, "xclip"));
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.wayland = true;
        assert!(has(&plan(&f, &Options::default()), "wl-clipboard"));
    }

    #[test]
    fn plan_apt_updates_the_index_before_installing() {
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &Options::default());
        let ids = ids(&steps);
        let update = ids.iter().position(|i| *i == "apt-update").unwrap();
        let tmux = ids.iter().position(|i| *i == "tmux").unwrap();
        assert!(update < tmux);
    }

    #[test]
    fn plan_is_empty_when_everything_present() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.has_tmux = true;
        f.has_gh = true;
        f.has_clipboard = true;
        f.has_gitleaks = true;
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        assert!(plan(&f, &Options::default()).is_empty());
        // gitleaks is offered while it is missing: the secret scan needs it.
        f.has_gitleaks = false;
        assert!(has(&plan(&f, &Options::default()), "gitleaks"));
    }

    #[test]
    fn plan_installs_curl_before_openshell_when_missing() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_curl = false;
        let steps = plan(&f, &Options::default());
        let ids = ids(&steps);
        assert!(
            ids.iter().position(|i| *i == "curl").unwrap()
                < ids.iter().position(|i| *i == "openshell").unwrap()
        );
        let openshell = steps.iter().find(|s| s.id == "openshell").unwrap();
        // No runtime was picked either, and that step sits between curl and OpenShell.
        assert_eq!(openshell.after, Some("runtime"));
        assert_eq!(
            steps.iter().find(|s| s.id == "runtime").unwrap().after,
            Some("curl")
        );
    }

    #[test]
    fn linux_installs_the_runtime_before_openshell_whose_installer_waits_for_the_gateway() {
        let o = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &o);
        let ids = ids(&steps);
        let pos = |id: &str| ids.iter().position(|i| *i == id).unwrap();
        assert!(pos("runtime") < pos("openshell"));
        assert!(pos("runtime-service") < pos("openshell"));
        let openshell = steps.iter().find(|s| s.id == "openshell").unwrap();
        assert_eq!(openshell.after, Some("runtime-service"));
    }

    #[test]
    fn a_fresh_docker_install_stops_for_a_new_login_before_openshell() {
        let o = Options {
            runtime: Some(Runtime::Docker),
            ..Default::default()
        };
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &o);
        let relogin = steps.iter().find(|s| s.id == "runtime-relogin").unwrap();
        assert!(matches!(&relogin.kind, StepKind::Manual(t) if t.contains("log out")));
        let openshell = steps.iter().find(|s| s.id == "openshell").unwrap();
        assert_eq!(openshell.after, Some("runtime-relogin"));
        // Root has no group to join, so nothing to wait for.
        let mut root = facts(Os::Linux, PkgMgr::Apt);
        root.is_root = true;
        let steps = plan(&root, &o);
        assert!(steps.iter().all(|s| s.id != "runtime-relogin"));
        // Podman's socket is a user unit started right away: no new login.
        let podman = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        assert!(plan(&facts(Os::Linux, PkgMgr::Apt), &podman)
            .iter()
            .all(|s| s.id != "runtime-relogin"));
    }

    #[test]
    fn macos_keeps_openshell_first_since_the_vm_gateway_needs_no_runtime() {
        let o = Options {
            runtime: Some(Runtime::Podman),
            ..Default::default()
        };
        let steps = plan(&facts(Os::MacOs, PkgMgr::Brew), &o);
        let ids = ids(&steps);
        assert!(
            ids.iter().position(|i| *i == "openshell") < ids.iter().position(|i| *i == "runtime")
        );
    }

    #[test]
    fn openshell_waits_for_a_runtime_that_needs_the_user_to_act() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.runtimes_installed = vec![Runtime::Docker];
        f.docker_permission_denied = true;
        let steps = plan(&f, &Options::default());
        let openshell = steps.iter().find(|s| s.id == "openshell").unwrap();
        assert_eq!(openshell.after, Some("runtime-relogin"));
    }

    fn gw_ids(steps: &[Step]) -> Vec<&'static str> {
        steps.iter().map(|s| s.id).collect()
    }

    fn with_gateways(kinds: &[GwKind]) -> Options {
        Options {
            gateways: kinds.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn linux_main_prereqs_come_before_openshell_and_extras_after() {
        let steps = plan(
            &facts(Os::Linux, PkgMgr::Apt),
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
        );
        let ids = gw_ids(&steps);
        let pos = |id: &str| {
            ids.iter()
                .position(|i| *i == id)
                .unwrap_or_else(|| panic!("{id} in {ids:?}"))
        };
        assert!(
            pos("runtime") < pos("openshell"),
            "the main's runtime first: {ids:?}"
        );
        assert!(
            pos("openshell") < pos("runtime-2"),
            "the extra's runtime after OpenShell: {ids:?}"
        );
        let docker = steps
            .iter()
            .find(|s| s.id == "runtime")
            .unwrap()
            .command_line();
        assert!(docker.contains("docker.io"), "{docker}");
        let podman = steps
            .iter()
            .find(|s| s.id == "runtime-2")
            .unwrap()
            .command_line();
        assert!(podman.contains("podman"), "{podman}");
    }

    #[test]
    fn every_step_id_is_unique_when_two_runtimes_are_planned() {
        let steps = plan(
            &facts(Os::Linux, PkgMgr::Apt),
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
        );
        let mut ids = gw_ids(&steps);
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n, "duplicate ids: {ids:?}");
        for s in &steps {
            if let Some(a) = s.after {
                assert!(
                    steps.iter().any(|x| x.id == a),
                    "{} waits for missing {a}",
                    s.id
                );
            }
        }
    }

    #[test]
    fn a_ready_type_adds_no_prerequisite_steps() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        let steps = plan(&f, &with_gateways(&[GwKind::Docker]));
        assert!(!has(&steps, "docker"), "{:?}", lines(&steps));
        assert!(steps.iter().all(|s| !s.id.starts_with("runtime")));
    }

    #[test]
    fn vm_on_linux_needs_the_kvm_group_then_a_new_login() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.kvm = Kvm::NoAccess;
        let steps = plan(&f, &with_gateways(&[GwKind::Vm]));
        assert!(has(&steps, "sudo usermod -aG kvm ana"));
        assert!(has(&steps, "apt-get install -y e2fsprogs"));
        let relogin = steps.iter().find(|s| s.id == "kvm-relogin").unwrap();
        assert!(matches!(&relogin.kind, StepKind::Manual(t) if t.contains("log out")));
        assert_eq!(relogin.after, Some("kvm-group"));
    }

    #[test]
    fn vm_without_kvm_is_a_manual_dead_end_with_the_reason() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        let steps = plan(&f, &with_gateways(&[GwKind::Vm]));
        let s = steps.iter().find(|s| s.id == "kvm").unwrap();
        assert!(matches!(&s.kind, StepKind::Manual(t) if t.contains("/dev/kvm")));
    }

    #[test]
    fn plan_installs_colima_and_starts_it_for_docker_on_macos() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        let steps = plan(&f, &with_gateways(&[GwKind::Docker]));
        assert!(has(&steps, "brew install colima docker"));
        let start = steps.iter().find(|s| s.id == "colima-start").unwrap();
        assert_eq!(start.command_line(), "colima start");
        assert_eq!(start.after, Some("colima"));
    }

    #[test]
    fn docker_desktop_on_macos_asks_the_user_to_start_it() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.docker_desktop = true;
        let steps = plan(&f, &with_gateways(&[GwKind::Docker]));
        let s = steps.iter().find(|s| s.id == "docker-desktop").unwrap();
        assert!(matches!(&s.kind, StepKind::Manual(t) if t.contains("Docker Desktop")));
        assert!(!has(&steps, "colima"));
    }

    #[test]
    fn plan_inits_and_starts_the_podman_machine_on_macos() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Podman];
        let steps = plan(&f, &with_gateways(&[GwKind::Podman]));
        assert!(has(&steps, "podman machine init"));
        assert!(has(&steps, "podman machine start"));
        f.podman_machine = PodmanMachine::Stopped;
        let steps = plan(&f, &with_gateways(&[GwKind::Podman]));
        assert!(!has(&steps, "podman machine init") && has(&steps, "podman machine start"));
    }

    #[test]
    fn vm_on_macos_installs_e2fsprogs_once_even_with_a_fresh_openshell() {
        let steps = plan(
            &facts(Os::MacOs, PkgMgr::Brew),
            &with_gateways(&[GwKind::Vm]),
        );
        let n = steps.iter().filter(|s| s.id == "e2fsprogs").count();
        assert_eq!(n, 1, "{:?}", lines(&steps));
    }

    #[test]
    fn gateway_plans_still_offer_the_optional_tools() {
        let steps = plan(
            &facts(Os::Linux, PkgMgr::Apt),
            &with_gateways(&[GwKind::Podman]),
        );
        assert!(steps.iter().any(|s| s.id == "tmux" && s.optional));
    }

    fn gw_paths() -> crate::gateway::Paths {
        crate::gateway::Paths {
            home: "/h".into(),
            config_home: "/h/.config/openshell".into(),
            state: "/h/.local/state/openshell".into(),
            share: "/h/.local/share/openshell".into(),
            data: "/h/.local/share/osh".into(),
            exe: "/usr/local/bin/osh".into(),
        }
    }

    fn gw_plan(
        f: &Facts,
        kinds: &[GwKind],
        reg: &crate::gwmodel::Registry,
        existing: &[(String, u16)],
    ) -> Result<Vec<Step>, String> {
        plan_gateways(
            f,
            &with_gateways(kinds),
            &FakeHost::default(),
            &gw_paths(),
            reg,
            existing,
            &|_| false,
        )
    }

    fn written_json(steps: &[Step]) -> Vec<String> {
        steps
            .iter()
            .filter_map(|s| match &s.kind {
                StepKind::Write { path, content } if path.ends_with("gateways.json") => {
                    Some(content.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn gateways_flag_orders_main_first_and_names_gateways_after_their_type() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Docker, Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Docker, Runtime::Podman];
        let steps = gw_plan(
            &f,
            &[GwKind::Podman, GwKind::Docker],
            &crate::gwmodel::Registry::default(),
            &[],
        )
        .unwrap();
        let main_cfg = steps
            .iter()
            .find_map(|s| match &s.kind {
                StepKind::Write { path, content } if path.ends_with("gateway.toml") => {
                    Some(content.clone())
                }
                _ => None,
            })
            .unwrap();
        assert!(
            main_cfg.contains("name = \"openshell-podman\""),
            "the first is main: {main_cfg}"
        );
        let t = lines(&steps).join("\n");
        assert!(t.contains("write /h/.local/share/osh/gateways/openshell-docker.toml"));
        let regs = written_json(&steps);
        assert!(
            regs.last().unwrap().contains("\"openshell-podman\"")
                && regs.last().unwrap().contains("17671")
        );
    }

    #[test]
    fn vm_without_kvm_is_refused_with_the_reason() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        let e = gw_plan(&f, &[GwKind::Vm], &crate::gwmodel::Registry::default(), &[]).unwrap_err();
        assert!(e.contains("VM") && e.contains("/dev/kvm"), "{e}");
    }

    #[test]
    fn an_existing_main_makes_every_ticked_type_an_extra_on_free_ports() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.kvm = Kvm::Usable;
        f.has_e2fsprogs = true;
        f.runtimes_installed = vec![Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Podman];
        let mut reg = crate::gwmodel::Registry::default();
        reg.add(crate::gwmodel::GatewaySpec {
            name: "openshell-docker".into(),
            kind: GwKind::Docker,
            port: 17670,
            main: true,
        });
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Podman, GwKind::Vm]),
            &FakeHost::default(),
            &gw_paths(),
            &reg,
            &[],
            &|p| p == 17671,
        )
        .unwrap();
        let t = lines(&steps).join("\n");
        assert!(
            !t.contains("write /h/.config/openshell/gateway.toml"),
            "no main steps: {t}"
        );
        let last = written_json(&steps).pop().unwrap();
        assert!(last.contains("\"openshell-docker\"") && last.contains("\"openshell-podman\""));
        assert!(
            last.contains("17672") && last.contains("17673"),
            "17671 is bound: {last}"
        );
    }

    #[test]
    fn a_fresh_install_refuses_a_busy_main_port_set() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = false;
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        for busy in [17670u16, 17680, 17690] {
            let r = plan_gateways(
                &f,
                &with_gateways(&[GwKind::Docker]),
                &FakeHost::default(),
                &gw_paths(),
                &crate::gwmodel::Registry::default(),
                &[],
                &|p| p == busy,
            );
            let e = r.unwrap_err();
            assert!(e.contains(&busy.to_string()), "{e}");
        }
        assert!(plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &FakeHost::default(),
            &gw_paths(),
            &crate::gwmodel::Registry::default(),
            &[],
            &|_| false,
        )
        .is_ok());
    }

    #[test]
    fn kinds_already_registered_or_known_to_the_cli_are_skipped() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Podman];
        let mut reg = crate::gwmodel::Registry::default();
        reg.add(crate::gwmodel::GatewaySpec {
            name: "openshell-podman".into(),
            kind: GwKind::Podman,
            port: 17670,
            main: true,
        });
        // The registered main is healthy: its config is current and its service runs.
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-podman").unwrap(), Os::Linux),
        );
        crate::envfile::with_dropin(&mut h, &gw_paths());
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Podman]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        assert!(steps.is_empty());
        let legacy = [("openshell-docker".to_string(), 17671u16)];
        assert!(gw_plan(
            &f,
            &[GwKind::Docker],
            &crate::gwmodel::Registry::default(),
            &legacy
        )
        .unwrap()
        .is_empty());
    }

    fn registered(kinds: &[(GwKind, u16, bool)]) -> crate::gwmodel::Registry {
        let mut reg = crate::gwmodel::Registry::default();
        for (k, port, main) in kinds {
            reg.add(crate::gwmodel::GatewaySpec {
                name: k.name().into(),
                kind: *k,
                port: *port,
                main: *main,
            });
        }
        reg
    }

    /// What `openshell gateway list` shows once the registered gateways are set up.
    fn known_of(reg: &crate::gwmodel::Registry) -> Vec<(String, u16)> {
        reg.gateways
            .iter()
            .map(|g| (g.name.clone(), g.port))
            .collect()
    }

    fn running_facts() -> Facts {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Docker, Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Docker, Runtime::Podman];
        f
    }

    #[test]
    fn healthy_registered_gateways_need_nothing() {
        let f = running_facts();
        let reg = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-docker").unwrap(), Os::Linux),
        );
        crate::envfile::with_dropin(&mut h, &gw_paths());
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        assert!(steps.is_empty(), "{:?}", lines(&steps));
    }

    #[test]
    fn a_registered_main_whose_service_is_down_gets_its_restart_steps() {
        let f = running_facts();
        let reg = registered(&[(GwKind::Docker, 17670, true)]);
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-docker").unwrap(), Os::Linux),
        );
        crate::envfile::with_dropin(&mut h, &gw_paths());
        h.failing.insert("systemctl".into());
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        assert!(lines(&steps)
            .join("\n")
            .contains("systemctl --user restart openshell-gateway"));
    }

    #[test]
    fn a_fresh_macos_docker_main_waits_for_colima_to_be_started() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = false;
        f.has_e2fsprogs = true;
        let steps = gw_plan(
            &f,
            &[GwKind::Docker],
            &crate::gwmodel::Registry::default(),
            &[],
        )
        .unwrap();
        // The registry entry is written before the installer; the first step that needs Docker
        // (stopping the Homebrew service, then the agent) waits for Colima.
        let stop = steps
            .iter()
            .find(|s| s.id == "gw-docker-stop-brew")
            .unwrap();
        assert_eq!(
            stop.after,
            Some("colima-start"),
            "{:?}",
            steps.iter().map(|s| s.id).collect::<Vec<_>>()
        );
        let ids: Vec<_> = steps.iter().map(|s| s.id).collect();
        let pos = |id: &str| ids.iter().position(|i| *i == id).unwrap();
        assert!(pos("gw-docker-registry") < pos("openshell"));
        assert!(
            pos("openshell") < pos("colima") && pos("colima-start") < pos("gw-docker-stop-brew")
        );
    }

    fn pos_of(steps: &[Step], id: &str) -> usize {
        steps.iter().position(|s| s.id == id).unwrap_or_else(|| {
            panic!(
                "no {id} in {:?}",
                steps.iter().map(|s| s.id).collect::<Vec<_>>()
            )
        })
    }

    fn get<'a>(steps: &'a [Step], id: &str) -> &'a Step {
        &steps[pos_of(steps, id)]
    }

    #[test]
    fn a_fresh_vm_main_has_its_config_and_registry_before_the_installer_starts_the_gateway() {
        for os in [Os::Linux, Os::MacOs] {
            let mut f = facts(
                os,
                if os == Os::Linux {
                    PkgMgr::Apt
                } else {
                    PkgMgr::Brew
                },
            );
            f.has_openshell = false;
            f.kvm = Kvm::Usable;
            f.has_e2fsprogs = true;
            let steps =
                gw_plan(&f, &[GwKind::Vm], &crate::gwmodel::Registry::default(), &[]).unwrap();
            let install = pos_of(&steps, "openshell");
            let cfg = get(&steps, "gw-vm-config");
            assert!(pos_of(&steps, "gw-vm-config") < install, "{os:?}");
            assert!(pos_of(&steps, "gw-vm-registry") < install, "{os:?}");
            match &cfg.kind {
                StepKind::Write { path, content } => {
                    assert!(path.ends_with(".config/openshell/gateway.toml"));
                    assert!(content.contains("compute_driver = \"vm\""), "{content}");
                }
                k => panic!("{k:?}"),
            }
            assert_eq!(
                get(&steps, "openshell").after,
                // On Linux the config is followed by the drop-in that points the unit at its
                // environment file; macOS has no systemd unit.
                Some(if os == Os::Linux {
                    "gw-vm-env"
                } else {
                    "gw-vm-config"
                }),
                "{os:?}"
            );
            // What runs after the installer still waits for it, not just for the config.
            let restart = pos_of(&steps, "gw-vm-restart");
            assert!(restart > install);
            let first_after = steps[install + 1..]
                .iter()
                .find(|s| s.id.starts_with("gw-vm-"))
                .unwrap();
            assert_eq!(first_after.after, Some("openshell"), "{os:?}");
        }
    }

    #[test]
    fn when_the_installer_fails_the_gateway_is_not_restarted() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = false;
        f.kvm = Kvm::Usable;
        f.has_e2fsprogs = true;
        let steps = gw_plan(&f, &[GwKind::Vm], &crate::gwmodel::Registry::default(), &[]).unwrap();
        let mut h = FakeHost::default();
        h.failing.insert("sh".into());
        let r = execute(&steps, &h, &Options::default(), &mut yes);
        let out = |id: &str| r.iter().find(|x| x.id == id).unwrap().outcome.clone();
        assert_eq!(out("gw-vm-config"), Outcome::Done);
        assert!(matches!(out("openshell"), Outcome::Failed(_)));
        assert_eq!(out("gw-vm-reload"), Outcome::Blocked);
    }

    #[test]
    fn a_fresh_macos_docker_main_gives_the_homebrew_service_a_vm_config_first() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = false;
        f.has_e2fsprogs = true;
        let steps = gw_plan(
            &f,
            &[GwKind::Docker],
            &crate::gwmodel::Registry::default(),
            &[],
        )
        .unwrap();
        let install = pos_of(&steps, "openshell");
        assert!(pos_of(&steps, "gw-docker-brew-config") < install);
        match &get(&steps, "gw-docker-brew-config").kind {
            StepKind::Write { path, content } => {
                assert!(path.ends_with(".config/openshell/gateway.toml"));
                assert!(content.contains("compute_driver = \"vm\""), "{content}");
            }
            k => panic!("{k:?}"),
        }
        // A config of the user's own is left alone.
        let mut h = FakeHost::default();
        h.files
            .insert("/h/.config/openshell/gateway.toml".into(), "mine".into());
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &crate::gwmodel::Registry::default(),
            &[],
            &|_| false,
        )
        .unwrap();
        assert!(!steps.iter().any(|s| s.id == "gw-docker-brew-config"));
    }

    #[test]
    fn a_rerun_after_a_failed_install_resumes_the_main_instead_of_adding_an_extra() {
        // The first run wrote the registry and the config, then the installer failed after
        // installing OpenShell and registering its own `openshell` gateway.
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.has_e2fsprogs = true;
        let reg = registered(&[(GwKind::Vm, 17670, true)]);
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-vm").unwrap(), Os::MacOs),
        );
        h.failing.insert("openshell".into()); // the Homebrew service is in error
        let known = [("openshell".to_string(), 17670u16)];
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Vm]),
            &h,
            &gw_paths(),
            &reg,
            &known,
            &|_| false,
        )
        .unwrap();
        let t = lines(&steps).join("\n");
        assert!(t.contains("brew services restart openshell"), "{t}");
        assert!(steps.iter().any(|s| s.id == "gw-vm-register"), "{t}");
        assert!(!t.contains("17671"), "{t}");
        let regs = written_json(&steps);
        assert!(
            regs.iter()
                .all(|r| r.contains("17670") && !r.contains("17671")),
            "{regs:?}"
        );
    }

    #[test]
    fn a_stopped_podman_machine_is_started_even_while_its_gateway_agent_is_loaded() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.has_e2fsprogs = true;
        f.colima = true;
        f.runtimes_installed = vec![Runtime::Docker, Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Docker];
        f.podman_machine = PodmanMachine::Stopped;
        let reg = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        let p = gw_paths();
        let mut h = FakeHost::default();
        h.outputs.insert("id -u".into(), "501\n".into());
        // Both agents are loaded (launchctl print succeeds) and current.
        for spec in &reg.gateways {
            let logs = crate::gwops::db_dir_for(&p, Os::MacOs, spec);
            h.files.insert(
                crate::gwops::agent_plist_path(&p, &spec.name)
                    .to_string_lossy()
                    .into_owned(),
                crate::gwops::launchd_plist(spec, &p, &logs),
            );
            h.files.insert(
                crate::gwops::config_path(&p, &spec.name)
                    .to_string_lossy()
                    .into_owned(),
                "x".into(),
            );
        }
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &p,
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        let t = lines(&steps).join("\n");
        assert!(t.contains("podman machine start"), "{t}");
        assert!(!t.contains("podman machine init"), "{t}");
        assert!(!t.contains("colima"), "Docker answers: {t}");
        let restart = get(&steps, "gw-podman-restart");
        assert!(restart.command_line().contains("kickstart -k"), "{t}");
        assert_eq!(restart.after, Some("pm-start"));
        // With the machine running again, nothing is left to do.
        f.runtimes_ready.push(Runtime::Podman);
        f.podman_machine = PodmanMachine::Running;
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &p,
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        assert!(steps.is_empty(), "{:?}", lines(&steps));
    }

    #[test]
    fn the_older_setup_writes_the_gateway_config_before_the_installer() {
        let f = facts(Os::MacOs, PkgMgr::Brew);
        let mut f = f;
        f.has_openshell = false;
        let h = FakeHost::default();
        let mut steps = plan(&f, &Options::default());
        steps.extend(crate::gateway::plan(
            &f,
            &Options::default(),
            &h,
            &gw_paths(),
            false,
        ));
        hoist_before_installer(&mut steps, &["gateway-backup", "gateway-config"]);
        assert!(pos_of(&steps, "gateway-config") < pos_of(&steps, "openshell"));
        assert_eq!(get(&steps, "openshell").after, Some("gateway-config"));
        assert_eq!(get(&steps, "gateway-restart").after, Some("openshell"));
    }

    #[test]
    fn a_gateway_agent_whose_state_cannot_be_told_stops_the_plan() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        let reg = registered(&[(GwKind::Vm, 17670, true), (GwKind::Docker, 17671, false)]);
        let mut h = FakeHost::default();
        h.failing.insert("id".into());
        let e = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap_err();
        assert!(e.contains("openshell-docker") && e.contains("id -u"), "{e}");
    }

    /// `osh gateway-docker` on a Mac whose Docker gateway the older `just gateway-docker` set up:
    /// the CLI knows `openshell-docker`, so there is no gateway to add, but its agent still runs
    /// the deleted `gateway-docker-service`.
    #[test]
    fn gateway_docker_repairs_an_agent_left_on_the_deleted_script() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![Runtime::Docker];
        f.colima = true;
        let plist = "/h/Library/LaunchAgents/dev.guilospanck.openshell-docker.plist";
        let mut h = FakeHost::default();
        h.files.insert(
            plist.into(),
            "<plist><dict><key>ProgramArguments</key><array><string>/src/gateway-docker-service</string></array></dict></plist>".into(),
        );
        let known = vec![
            ("openshell".to_string(), 17670),
            ("openshell-docker".to_string(), 17671),
        ];
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &crate::gwmodel::Registry::default(),
            &known,
            &|_| false,
        )
        .unwrap();
        assert!(
            has(&steps, &format!("write {plist}")),
            "{:?}",
            lines(&steps)
        );
        assert!(has(&steps, "launchctl bootstrap"), "{:?}", lines(&steps));
        let StepKind::Write { content, .. } = &steps[0].kind else {
            panic!("{:?}", steps[0])
        };
        assert!(content.contains("<string>gateway-service</string><string>docker</string>"));
        // Repaired, it is "nothing to do" again.
        h.files
            .insert(plist.into(), crate::gwops::legacy_docker_plist(&gw_paths()));
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &crate::gwmodel::Registry::default(),
            &known,
            &|_| false,
        )
        .unwrap();
        assert!(steps.is_empty(), "{:?}", lines(&steps));
    }

    #[test]
    fn a_resumed_macos_docker_main_gets_its_runtime_started_first() {
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_openshell = true;
        f.colima = true; // installed, not running: docker does not answer
        let reg = registered(&[(GwKind::Docker, 17670, true)]);
        let mut h = FakeHost::default();
        h.outputs.insert("id -u".into(), "501\n".into());
        h.failing.insert("launchctl".into());
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        let ids: Vec<_> = steps.iter().map(|s| s.id).collect();
        assert!(ids.contains(&"colima-start"), "{ids:?}");
        let first_gw = steps.iter().find(|s| s.id == "gw-docker-registry").unwrap();
        assert_eq!(first_gw.after, Some("colima-start"), "{ids:?}");
    }

    #[test]
    fn an_extra_the_cli_does_not_list_is_registered_again_even_if_its_service_runs() {
        let f = running_facts();
        let reg = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-docker").unwrap(), Os::Linux),
        );
        crate::envfile::with_dropin(&mut h, &gw_paths());
        // The main is known to the CLI, the extra is not; the extra's unit is active.
        let known = [("openshell-docker".to_string(), 17670u16)];
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &gw_paths(),
            &reg,
            &known,
            &|_| false,
        )
        .unwrap();
        assert!(
            steps.iter().any(|s| s.id == "gw-podman-register"),
            "{:?}",
            lines(&steps)
        );
    }

    #[test]
    fn an_unreadable_gateway_listing_is_an_error_not_an_empty_list() {
        let mut h = FakeHost::default();
        h.failing.insert("openshell".into());
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        assert!(known_gateways(&f, &h).unwrap_err().contains("gateway list"));
        f.has_openshell = false;
        assert!(
            known_gateways(&f, &h).unwrap().is_empty(),
            "no OpenShell, so no gateways"
        );
        let mut ok = FakeHost::default();
        ok.outputs
            .insert("openshell gateway list -o json".into(), "[]".into());
        f.has_openshell = true;
        assert!(known_gateways(&f, &ok).unwrap().is_empty());
    }

    #[test]
    fn the_older_single_gateway_steps_are_for_machines_without_registered_gateways() {
        assert!(legacy_gateway_steps_allowed(
            &crate::gwmodel::Registry::default()
        ));
        assert!(!legacy_gateway_steps_allowed(&registered(&[(
            GwKind::Podman,
            17670,
            true
        )])));
    }

    #[test]
    fn a_pending_selection_is_stale_once_every_kind_exists() {
        let pending = crate::gwmodel::Pending {
            kinds: vec![GwKind::Docker, GwKind::Podman],
        };
        let reg = registered(&[(GwKind::Docker, 17670, true)]);
        assert!(!pending_is_stale(&pending, &reg, &[]));
        let reg2 = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        assert!(pending_is_stale(&pending, &reg2, &[]));
        let known = [("openshell-podman".to_string(), 17671u16)];
        assert!(pending_is_stale(&pending, &reg, &known));
    }

    #[test]
    fn resuming_the_main_keeps_the_extras_in_the_registry() {
        let f = running_facts();
        let reg = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-docker").unwrap(), Os::Linux),
        );
        crate::envfile::with_dropin(&mut h, &gw_paths());
        h.failing
            .insert("systemctl --user is-active --quiet openshell-gateway".into());
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        let written = written_json(&steps);
        assert!(
            !written.is_empty(),
            "the main's steps write the registry: {:?}",
            lines(&steps)
        );
        for w in written {
            assert!(
                w.contains("openshell-docker") && w.contains("openshell-podman"),
                "an extra was dropped: {w}"
            );
        }
    }

    #[test]
    fn a_registered_main_the_cli_does_not_know_yet_is_registered_on_the_next_run() {
        // The registry is written before the service starts; a run that stopped in between
        // leaves an entry the CLI never heard of.
        let f = running_facts();
        let reg = registered(&[(GwKind::Docker, 17670, true)]);
        let h = FakeHost::default();
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &reg,
            &[],
            &|_| false,
        )
        .unwrap();
        let t = lines(&steps).join("\n");
        assert!(t.contains("sh -c"), "{t}");
        assert!(steps.iter().any(|s| s.id.contains("register")), "{t}");
        let known = [("openshell-docker".to_string(), 17670u16)];
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker]),
            &h,
            &gw_paths(),
            &reg,
            &known,
            &|_| false,
        )
        .unwrap();
        assert!(
            steps.iter().all(|s| !s.id.contains("register")),
            "known to the CLI already"
        );
    }

    #[test]
    fn extras_wait_for_the_main_gatewarys_last_step() {
        // If the main stops (a new login is needed, say), an extra must not be registered and
        // started without it: its certificates come from the main.
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = false;
        // Docker is installed but this user cannot use it yet; Podman is not installed at all,
        // so the extra has prerequisite steps of its own that must not outrank the main.
        f.runtimes_installed = vec![Runtime::Docker];
        f.runtimes_ready = vec![];
        f.docker_permission_denied = true;
        let steps = gw_plan(
            &f,
            &[GwKind::Docker, GwKind::Podman],
            &crate::gwmodel::Registry::default(),
            &[],
        )
        .unwrap();
        let ids: Vec<_> = steps.iter().map(|s| s.id).collect();
        let main_last = steps
            .iter()
            .rev()
            .find(|s| s.id.starts_with("gw-docker"))
            .unwrap()
            .id;
        let extra_first = steps
            .iter()
            .find(|s| s.id == "gw-podman-registry")
            .unwrap_or_else(|| panic!("{ids:?}"));
        assert_eq!(extra_first.after, Some(main_last), "{ids:?}");
    }

    #[test]
    fn when_the_main_fails_nothing_of_an_extra_runs() {
        // Reproduced by the final review: the extra's own registry write was Blocked, but its
        // service steps ran because a shared id had already succeeded for the main.
        let f = running_facts();
        let mut h = FakeHost::default();
        h.failing
            .insert("systemctl --user restart openshell-gateway".into());
        let reg = crate::gwmodel::Registry::default();
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &gw_paths(),
            &reg,
            &[],
            &|_| false,
        )
        .unwrap();
        let o = Options {
            yes: true,
            ..Default::default()
        };
        let results = execute(&steps, &h, &o, &mut |_| Answer::Yes);
        let podman: Vec<_> = steps
            .iter()
            .zip(&results)
            .filter(|(s, _)| s.id.starts_with("gw-podman"))
            .collect();
        assert!(!podman.is_empty());
        for (s, r) in podman {
            assert_eq!(
                r.outcome,
                Outcome::Blocked,
                "{} ran although the main failed",
                s.id
            );
        }
    }

    #[test]
    fn a_stale_registry_is_ignored_when_openshell_is_not_installed() {
        // A first run that stopped early can leave entries behind; with no OpenShell nothing runs,
        // so the whole plan is needed, and the first type is the main again.
        let mut f = running_facts();
        f.has_openshell = false;
        let stale = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &FakeHost::default(),
            &gw_paths(),
            &stale,
            &[],
            &|_| false,
        )
        .unwrap();
        assert!(
            steps.iter().any(|s| s.id == "openshell"),
            "{:?}",
            lines(&steps)
        );
        let t = lines(&steps).join("\n");
        assert!(
            t.contains("write /h/.config/openshell/gateway.toml"),
            "the main is set up again: {t}"
        );
    }

    #[test]
    fn a_registered_extra_that_is_not_running_is_started_again() {
        let f = running_facts();
        let reg = registered(&[
            (GwKind::Docker, 17670, true),
            (GwKind::Podman, 17671, false),
        ]);
        let mut h = FakeHost::default();
        h.files.insert(
            "/h/.config/openshell/gateway.toml".into(),
            crate::gwops::gateway_toml(reg.get("openshell-docker").unwrap(), Os::Linux),
        );
        crate::envfile::with_dropin(&mut h, &gw_paths());
        h.failing.insert(
            "systemctl --user is-active --quiet osh-gateway-openshell-podman.service".into(),
        );
        let steps = plan_gateways(
            &f,
            &with_gateways(&[GwKind::Docker, GwKind::Podman]),
            &h,
            &gw_paths(),
            &reg,
            &known_of(&reg),
            &|_| false,
        )
        .unwrap();
        let t = lines(&steps).join("\n");
        assert!(
            t.contains("enable --now osh-gateway-openshell-podman.service"),
            "{t}"
        );
        assert!(
            !t.contains("openshell-gateway"),
            "the healthy main is left alone: {t}"
        );
    }

    #[test]
    fn a_legacy_openshell_gateway_counts_as_an_existing_main() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Podman];
        f.runtimes_ready = vec![Runtime::Podman];
        let legacy = [("openshell".to_string(), 17670u16)];
        let steps = gw_plan(
            &f,
            &[GwKind::Podman],
            &crate::gwmodel::Registry::default(),
            &legacy,
        )
        .unwrap();
        let t = lines(&steps).join("\n");
        assert!(
            t.contains("osh-gateway-openshell-podman.service"),
            "an extra, the legacy main is untouched: {t}"
        );
        assert!(!t.contains("write /h/.config/openshell/gateway.toml"));
        assert!(written_json(&steps).last().unwrap().contains("17671"));
    }

    #[test]
    fn gateway_steps_wait_for_openshell_and_for_their_prerequisites() {
        let f = facts(Os::Linux, PkgMgr::Apt);
        let steps = gw_plan(
            &f,
            &[GwKind::Podman],
            &crate::gwmodel::Registry::default(),
            &[],
        )
        .unwrap();
        let ids: Vec<_> = steps.iter().map(|s| s.id).collect();
        // The registry entry and config go before the installer; the rest waits for it.
        assert!(pos_of(&steps, "gw-podman-config") < pos_of(&steps, "openshell"));
        assert_eq!(get(&steps, "gw-podman-reload").after, Some("openshell"));
        for s in &steps {
            if let Some(a) = s.after {
                assert!(ids.contains(&a), "{} waits for missing {a}", s.id);
            }
        }
    }

    #[test]
    fn parse_gateways_accepts_a_list_of_types_in_order() {
        assert_eq!(
            parse_gateways("docker,podman").unwrap(),
            vec![GwKind::Docker, GwKind::Podman]
        );
        assert_eq!(parse_gateways("openshell-vm").unwrap(), vec![GwKind::Vm]);
        assert_eq!(
            parse_gateways("docker,docker").unwrap(),
            vec![GwKind::Docker]
        );
        assert!(parse_gateways("docker,lxc").unwrap_err().contains("lxc"));
        assert!(parse_gateways("").is_err());
    }

    #[test]
    fn existing_gateways_are_read_from_the_cli_listing() {
        let mut h = FakeHost::default();
        h.outputs.insert(
            "openshell gateway list -o json".into(),
            r#"[{"name":"openshell","endpoint":"https://127.0.0.1:17670","active":true},{"name":"openshell-docker","endpoint":"https://localhost:17671"}]"#.into(),
        );
        assert_eq!(
            existing_gateways(&h).unwrap(),
            vec![
                ("openshell".to_string(), 17670),
                ("openshell-docker".to_string(), 17671)
            ]
        );
        let mut failing = FakeHost::default();
        failing.failing.insert("openshell".into());
        assert!(existing_gateways(&failing).is_none());
    }

    #[test]
    fn execute_events_reports_start_lines_and_done() {
        let mut h = FakeHost::default();
        h.stream_lines.insert(
            "sudo apt-get install -y tmux".into(),
            vec!["Reading lists".into(), "Done".into()],
        );
        let f = facts(Os::Linux, PkgMgr::Apt);
        let steps: Vec<Step> = plan(&f, &Options::default())
            .into_iter()
            .filter(|s| s.id == "tmux")
            .collect();
        let o = Options {
            capture: true,
            ..Default::default()
        };
        let mut events = Vec::new();
        let r = execute_events(&steps, &h, &o, &mut yes, &mut |e| events.push(e));
        assert_eq!(r[0].outcome, Outcome::Done);
        assert_eq!(
            events,
            vec![
                Event::Start(0),
                Event::Line(0, "Reading lists".into()),
                Event::Line(0, "Done".into()),
                Event::Done(0, Outcome::Done),
            ]
        );
    }

    #[test]
    fn execute_events_reports_blocked_and_manual_steps_too() {
        let h = FakeHost::default();
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &Options::default());
        let mut events = Vec::new();
        execute_events(&steps, &h, &Options::default(), &mut yes, &mut |e| {
            events.push(e)
        });
        let done: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, Event::Done(..)))
            .collect();
        assert_eq!(done.len(), steps.len(), "every step ends with a Done event");
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::Done(_, Outcome::Manual))));
    }

    #[test]
    fn sudo_noninteractive_rewrites_sudo_to_sudo_n() {
        let h = FakeHost::default();
        let f = facts(Os::Linux, PkgMgr::Apt);
        let steps: Vec<Step> = plan(&f, &Options::default())
            .into_iter()
            .filter(|s| s.id == "tmux")
            .collect();
        let o = Options {
            capture: true,
            sudo_noninteractive: true,
            ..Default::default()
        };
        execute_events(&steps, &h, &o, &mut yes, &mut |_| {});
        assert!(
            h.calls
                .borrow()
                .iter()
                .any(|c| c == "sudo -n apt-get install -y tmux"),
            "{:?}",
            h.calls.borrow()
        );
    }

    fn yes(_: &Step) -> Answer {
        Answer::Yes
    }

    #[test]
    fn execute_continues_after_failed_independent_step() {
        let mut h = FakeHost::default();
        h.failing.insert("sudo apt-get install -y tmux".into());
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &Options::default());
        let r = execute(&steps, &h, &Options::default(), &mut yes);
        let tmux = r.iter().find(|r| r.id == "tmux").unwrap();
        assert!(matches!(tmux.outcome, Outcome::Failed(_)));
        let gh = r.iter().find(|r| r.id == "gh").unwrap();
        assert_eq!(gh.outcome, Outcome::Done);
    }

    #[test]
    fn execute_blocks_steps_whose_dependency_failed() {
        let mut h = FakeHost::default();
        h.failing.insert("curl".into());
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_curl = false;
        f.has_tmux = true;
        f.has_gh = true;
        f.has_clipboard = true;
        h.failing.insert("sudo apt-get install -y curl".into());
        let r = execute(
            &plan(&f, &Options::default()),
            &h,
            &Options::default(),
            &mut yes,
        );
        assert_eq!(
            r.iter().find(|r| r.id == "openshell").unwrap().outcome,
            Outcome::Blocked
        );
    }

    #[test]
    fn execute_dry_run_runs_nothing() {
        let h = FakeHost::default();
        let o = Options {
            dry_run: true,
            ..Default::default()
        };
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &o);
        let r = execute(&steps, &h, &o, &mut yes);
        assert!(h.calls.borrow().is_empty());
        assert!(r.iter().any(|r| r.outcome == Outcome::DryRun));
    }

    #[test]
    fn declined_step_is_not_run() {
        let h = FakeHost::default();
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &Options::default());
        let r = execute(&steps, &h, &Options::default(), &mut |_| Answer::No);
        assert!(h.calls.borrow().is_empty());
        // Steps behind the unresolved runtime choice are Blocked, not Declined.
        assert!(r.iter().all(|r| matches!(
            r.outcome,
            Outcome::Declined | Outcome::Manual | Outcome::Blocked
        )));
    }

    #[test]
    fn manual_steps_are_reported_not_run() {
        let h = FakeHost::default();
        let steps = plan(&facts(Os::MacOs, PkgMgr::None), &Options::default());
        let r = execute(&steps, &h, &Options::default(), &mut yes);
        assert_eq!(r[0].outcome, Outcome::Manual);
    }

    #[test]
    fn hint_names_the_install_command_for_the_package_manager() {
        assert_eq!(
            hint("tmux", Os::Linux, PkgMgr::Apt, false),
            "tmux is not installed: sudo apt-get install -y tmux"
        );
        assert_eq!(
            hint("gh", Os::Linux, PkgMgr::Pacman, false),
            "gh is not installed: sudo pacman -S --noconfirm --needed github-cli"
        );
        assert_eq!(
            hint("tmux", Os::MacOs, PkgMgr::Brew, false),
            "tmux is not installed: brew install tmux"
        );
        assert!(hint("tmux", Os::Linux, PkgMgr::None, false).contains("your package manager"));
    }

    #[test]
    fn clipboard_hint_names_the_tool_for_the_os() {
        assert!(hint("clipboard", Os::MacOs, PkgMgr::Brew, false).contains("brew install pngpaste"));
        assert!(hint("clipboard", Os::Linux, PkgMgr::Apt, false).contains("xclip"));
        assert!(hint("clipboard", Os::Linux, PkgMgr::Apt, true).contains("wl-clipboard"));
    }

    #[test]
    fn display_quotes_so_the_line_can_be_pasted_into_a_shell() {
        let sh = |script: &str| Step {
            id: "a",
            title: "t".into(),
            kind: StepKind::Cmd {
                prog: "sh".into(),
                args: vec!["-c".into(), script.into()],
            },
            optional: false,
            after: None,
        };
        assert_eq!(sh("echo hi").display(), "sh -c 'echo hi'");
        // A single quote inside the script is closed, escaped and reopened.
        assert_eq!(
            sh("trap 'rm -f x' EXIT").display(),
            r#"sh -c 'trap '\''rm -f x'\'' EXIT'"#
        );
        assert_eq!(sh("set -e\nrm -rf x").display(), "sh -c 'set -e; rm -rf x'");
        // After `then`, `else`, `do`, `{`, `&&`, `||` the next line continues the same command.
        let branchy = sh("if a; then\n  b\nelse\n  c\nfi");
        assert_eq!(branchy.display(), "sh -c 'if a; then b; else c; fi'");
        let shown = branchy.display();
        let word = shown.strip_prefix("sh -c ").unwrap();
        let parsed = std::process::Command::new("sh")
            .args(["-n", "-c", &format!("sh -c {word}")])
            .status()
            .unwrap();
        assert!(parsed.success(), "the shown line must parse as shell");
        let long = sh("1\n2\n3\n4\n5\n6\nrm -rf x");
        assert_eq!(long.display(), "sh -c '1 ...'");
        assert!(long.command_line().contains("rm -rf x"));
    }

    #[test]
    fn sh_quote_round_trips_through_a_real_shell() {
        for text in ["plain", "it's", "a b", "$(x) `y` \"z\"", "", "'"] {
            let out = std::process::Command::new("sh")
                .args(["-c", &format!("printf %s {}", sh_quote(text))])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), text, "{text:?}");
        }
    }

    /// Runs the OpenShell install script with a fake `curl` (and optionally a fake `openshell`).
    fn run_install_script(curl_body: &str, with_openshell: bool) -> std::process::Output {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!(
            "osh-install-{}-{}",
            std::process::id(),
            curl_body.len() + usize::from(with_openshell)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let put = |name: &str, body: &str| {
            let p = d.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        put("curl", curl_body);
        if with_openshell {
            put("openshell", "exit 0");
        }
        let out = std::process::Command::new("sh")
            .args(["-c", OPENSHELL_INSTALL])
            .env("PATH", format!("{}:/usr/bin:/bin", d.display()))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&d);
        out
    }

    #[test]
    fn openshell_install_fails_when_the_download_fails() {
        let out = run_install_script("exit 22", true);
        assert!(!out.status.success(), "a failed curl must fail the step");
    }

    #[test]
    fn openshell_install_fails_when_openshell_is_still_missing_afterwards() {
        // curl writes a script that does nothing, so the installer "succeeds" without installing.
        let out = run_install_script(
            "while [ $# -gt 0 ]; do [ \"$1\" = -o ] && echo : > \"$2\"; shift; done",
            false,
        );
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("openshell"));
    }

    #[test]
    fn openshell_install_passes_when_the_installer_ran_and_openshell_exists() {
        let out = run_install_script(
            "while [ $# -gt 0 ]; do [ \"$1\" = -o ] && echo : > \"$2\"; shift; done",
            true,
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn openshell_script(f: &Facts) -> String {
        let steps = plan(f, &Options::default());
        match &steps.iter().find(|s| s.id == "openshell").unwrap().kind {
            StepKind::Cmd { args, .. } => args[1].clone(),
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn a_linux_host_without_dpkg_or_rpm_installs_openshell_from_the_tarballs() {
        let mut f = facts(Os::Linux, PkgMgr::Pacman);
        f.has_openshell = false;
        f.has_deb_or_rpm = false;
        assert_eq!(openshell_script(&f), OPENSHELL_TARBALL_INSTALL);
        f.has_deb_or_rpm = true;
        assert_eq!(openshell_script(&f), OPENSHELL_INSTALL);
        // macOS has neither tool and uses OpenShell's installer (Homebrew).
        let mut mac = facts(Os::MacOs, PkgMgr::Brew);
        mac.has_openshell = false;
        mac.has_deb_or_rpm = false;
        assert_eq!(openshell_script(&mac), OPENSHELL_INSTALL);
    }

    /// Runs the tarball installer in a throwaway HOME with a fake `curl` that serves real
    /// tarballs and checksum files from a directory. `corrupt` flips the CLI tarball after the
    /// checksums were made.
    fn run_tarball_install(tag: &str, corrupt: bool) -> (std::process::Output, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("osh-tarball-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (srv, bin, home) = (d.join("srv"), d.join("stubs"), d.join("home"));
        for p in [&srv, &bin, &home] {
            std::fs::create_dir_all(p).unwrap();
        }
        let arch = match std::env::consts::ARCH {
            "aarch64" => "aarch64",
            _ => "x86_64",
        };
        // macOS ships `shasum`, not `sha256sum`; the installer is Linux-only but the test runs
        // on both, so stub the GNU name when the host lacks it.
        let has_sha256sum = ["/usr/bin", "/bin"]
            .iter()
            .any(|dir| std::path::Path::new(dir).join("sha256sum").exists());
        if !has_sha256sum {
            let shim = bin.join("sha256sum");
            std::fs::write(&shim, "#!/bin/sh\nexec shasum -a 256 \"$@\"\n").unwrap();
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let stub_path = format!("{}:/usr/bin:/bin", bin.display());
        let sh = |script: &str| {
            let out = std::process::Command::new("sh")
                .args(["-c", script])
                .env("PATH", &stub_path)
                .current_dir(&srv)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let cli = format!("openshell-{arch}-unknown-linux-musl.tar.gz");
        let gw = format!("openshell-gateway-{arch}-unknown-linux-gnu.tar.gz");
        let drivers: Vec<String> = ["vm", "podman", "docker"]
            .iter()
            .map(|d| format!("openshell-driver-{d}-{arch}-unknown-linux-gnu.tar.gz"))
            .collect();
        let mut script = String::from("printf '#!/bin/sh\\n' > stub; ");
        let mut sums = vec![cli.clone()];
        sums.extend(drivers.iter().cloned());
        for f in sums.iter().chain([&gw]) {
            let bin = f.split(&format!("-{arch}-")).next().unwrap();
            script += &format!("cp stub {bin}; tar czf {f} {bin}; rm {bin}; ");
        }
        script += &format!(
            "sha256sum {} > openshell-checksums-sha256.txt; sha256sum {gw} > openshell-gateway-checksums-sha256.txt",
            sums.join(" ")
        );
        sh(&script);
        if corrupt {
            sh(&format!("echo tampered >> {cli}"));
        }
        let curl = bin.join("curl");
        std::fs::write(
            &curl,
            format!(
                "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) o=\"$2\"; shift;; http*) u=\"$1\";; esac; shift; done\necho \"$u\" >> \"{}/urls\"\ncp \"{}/${{u##*/}}\" \"$o\"\n",
                d.display(),
                srv.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let local_bin = home.join(".local/bin");
        let out = std::process::Command::new("sh")
            .args(["-c", OPENSHELL_TARBALL_INSTALL])
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .env(
                "PATH",
                format!("{}:{}:/usr/bin:/bin", bin.display(), local_bin.display()),
            )
            .output()
            .unwrap();
        (out, d)
    }

    #[test]
    fn the_tarball_install_puts_both_binaries_and_the_user_unit_in_place() {
        let (out, d) = run_tarball_install("ok", false);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{err}");
        let home = d.join("home");
        assert!(home.join(".local/bin/openshell").is_file());
        assert!(home.join(".local/bin/openshell-gateway").is_file());
        for d in ["vm", "podman", "docker"] {
            assert!(home
                .join(format!(".local/bin/openshell-driver-{d}"))
                .is_file());
        }
        let unit =
            std::fs::read_to_string(home.join(".config/systemd/user/openshell-gateway.service"))
                .unwrap();
        assert!(unit.contains("ExecStart=%h/.local/bin/openshell-gateway\n"));
        assert!(unit.contains("WantedBy=default.target"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_install_scripts_use_the_pinned_release_and_never_latest_or_main() {
        for (name, script) in [
            ("installer", OPENSHELL_INSTALL),
            ("tarball", OPENSHELL_TARBALL_INSTALL),
        ] {
            assert!(!script.contains("latest"), "{name} script mentions latest");
            assert!(!script.contains("/main/"), "{name} script mentions main");
            assert!(!script.contains("NVIDIA/OpenShell"), "{name}: old repo");
        }
        assert!(OPENSHELL_INSTALL.contains(&format!(
            "https://raw.githubusercontent.com/{OPENSHELL_REPO}/{OPENSHELL_TAG}/install.sh"
        )));
        assert!(OPENSHELL_INSTALL.contains(&format!("OPENSHELL_VERSION={OPENSHELL_TAG} sh ")));
        assert!(OPENSHELL_TARBALL_INSTALL.starts_with(&format!(
            "OPENSHELL_REPO={OPENSHELL_REPO}\nOPENSHELL_TAG={OPENSHELL_TAG}\n"
        )));
        assert!(OPENSHELL_TARBALL_INSTALL.contains("releases/download/$OPENSHELL_TAG"));
        assert_eq!(OPENSHELL_TAG, "v0.1.12");
    }

    #[test]
    fn the_tarball_install_asks_only_for_assets_the_pinned_release_publishes() {
        // tests/openshell-assets.txt is the list of Linux tarballs and checksum files that
        // OpenShell v0.1.12 publishes; the Linux suite's fake curl serves exactly that list.
        let published: Vec<&str> = include_str!("../../tests/openshell-assets.txt")
            .lines()
            .collect();
        let (out, d) = run_tarball_install("assets", false);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let urls = std::fs::read_to_string(d.join("urls")).unwrap();
        assert!(urls.lines().count() == 7, "{urls}");
        for u in urls.lines() {
            assert!(
                u.starts_with(&format!(
                    "https://github.com/{OPENSHELL_REPO}/releases/download/{OPENSHELL_TAG}/"
                )),
                "{u}"
            );
            let name = u.rsplit('/').next().unwrap();
            assert!(
                published.contains(&name),
                "{name} is not published at {OPENSHELL_TAG}"
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_tarball_install_refuses_a_download_that_does_not_match_its_checksum() {
        let (out, d) = run_tarball_install("bad", true);
        assert!(!out.status.success());
        assert!(!d.join("home/.local/bin/openshell").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn consent_is_asked_with_a_terminal_and_refused_without_one_unless_yes() {
        let ask = Options::default();
        let yes = Options {
            yes: true,
            ..Default::default()
        };
        let dry = Options {
            dry_run: true,
            ..Default::default()
        };
        assert_eq!(consent(&ask, true), Consent::Ask);
        assert_eq!(consent(&ask, false), Consent::Refuse);
        assert_eq!(consent(&yes, false), Consent::All);
        assert_eq!(consent(&yes, true), Consent::All);
        assert_eq!(
            consent(&dry, false),
            Consent::All,
            "a dry run changes nothing"
        );
    }

    #[test]
    fn plan_enables_the_podman_socket_when_podman_answers_without_it() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Podman];
        f.podman_needs_socket = true;
        let steps = plan(&f, &Options::default());
        let s = steps.iter().find(|s| s.id == "runtime").unwrap();
        assert_eq!(
            s.command_line(),
            "systemctl --user enable --now podman.socket"
        );
        assert!(!has(&steps, "apt-get install -y podman"));
    }

    #[test]
    fn plan_adds_the_user_to_the_docker_group_on_permission_denied() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_openshell = true;
        f.runtimes_installed = vec![Runtime::Docker];
        f.docker_permission_denied = true;
        let steps = plan(&f, &Options::default());
        assert!(has(&steps, "sudo usermod -aG docker ana"));
        let relogin = steps.iter().find(|s| s.id == "runtime-relogin").unwrap();
        assert!(matches!(&relogin.kind, StepKind::Manual(t) if t.contains("log out")));
        assert!(
            !has(&steps, "systemctl start docker"),
            "the daemon is already running"
        );
    }

    #[test]
    fn summary_lists_failures_and_manual_steps() {
        let steps = plan(&facts(Os::MacOs, PkgMgr::None), &Options::default());
        let r = vec![
            StepResult {
                id: "homebrew",
                outcome: Outcome::Manual,
            },
            StepResult {
                id: "openshell",
                outcome: Outcome::Failed("boom".into()),
            },
        ];
        let text = summary(&steps[..2], &r);
        assert!(text.contains("do yourself: Install Homebrew"));
        assert!(text.contains("failed: Install OpenShell (boom)"));
    }

    #[test]
    fn doctor_flags_missing_openshell_and_runtime() {
        let f = gather_for(&FakeHost::default(), Os::Linux);
        let (text, ok) = doctor(&f, true);
        assert!(!ok);
        assert!(text.contains("MISSING  openshell"));
        assert!(text.contains("MISSING  container runtime"));
        assert!(text.contains("optional tmux"));
    }

    #[test]
    fn plan_installs_the_ssh_client_per_package_manager_when_missing() {
        for (pm, pkg) in [
            (PkgMgr::Apt, "openssh-client"),
            (PkgMgr::Dnf, "openssh-clients"),
            (PkgMgr::Pacman, "openssh"),
            (PkgMgr::Zypper, "openssh-clients"),
        ] {
            let mut f = facts(Os::Linux, pm);
            f.has_ssh = false;
            let steps = plan(&f, &Options::default());
            let s = steps.iter().find(|s| s.id == "ssh").expect("ssh planned");
            assert!(!s.optional);
            let text = format!("{:?}", s.kind);
            assert!(text.contains(pkg), "{pm:?}: {text}");
        }
        let mut f = facts(Os::Linux, PkgMgr::None);
        f.has_ssh = false;
        let steps = plan(&f, &Options::default());
        let s = steps.iter().find(|s| s.id == "ssh").unwrap();
        assert!(matches!(s.kind, StepKind::Manual(_)));
        // Also with explicit gateways, and before the first upload-capable step.
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.has_ssh = false;
        let o = Options {
            gateways: vec![GwKind::Docker],
            ..Options::default()
        };
        assert!(plan(&f, &o).iter().any(|s| s.id == "ssh"));
    }

    #[test]
    fn plan_skips_ssh_when_present_and_on_macos() {
        let f = facts(Os::Linux, PkgMgr::Apt);
        assert!(!plan(&f, &Options::default()).iter().any(|s| s.id == "ssh"));
        let mut f = facts(Os::MacOs, PkgMgr::Brew);
        f.has_ssh = false;
        assert!(!plan(&f, &Options::default()).iter().any(|s| s.id == "ssh"));
        assert!(!plan(
            &f,
            &Options {
                gateways: vec![GwKind::Vm],
                ..Options::default()
            }
        )
        .iter()
        .any(|s| s.id == "ssh"));
    }

    #[test]
    fn doctor_reports_ssh() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        assert!(doctor(&f, false).0.contains("ok       ssh"));
        f.has_ssh = false;
        let (text, ok) = doctor(&f, false);
        assert!(!ok);
        assert!(
            text.contains("MISSING  ssh") && text.contains("openssh-client"),
            "{text}"
        );
        let mut m = facts(Os::MacOs, PkgMgr::Brew);
        m.has_ssh = false;
        assert!(doctor(&m, false).0.contains("MISSING  ssh"));
    }

    #[test]
    fn doctor_tells_a_permission_problem_from_a_stopped_daemon() {
        let mut f = facts(Os::Linux, PkgMgr::Apt);
        f.runtimes_installed = vec![Runtime::Docker];
        f.docker_permission_denied = true;
        let (text, ok) = doctor(&f, true);
        assert!(!ok);
        assert!(
            text.contains("not allowed to use docker") && text.contains("log out"),
            "{text}"
        );
        f.docker_permission_denied = false;
        assert!(doctor(&f, true).0.contains("not answering"));
    }

    #[test]
    fn a_dry_run_succeeds_even_when_it_lists_steps_only_the_user_can_do() {
        let steps = plan(&facts(Os::Linux, PkgMgr::Apt), &Options::default());
        let results: Vec<StepResult> = steps
            .iter()
            .map(|s| StepResult {
                id: s.id,
                outcome: Outcome::DryRun,
            })
            .collect();
        let dry = Options {
            dry_run: true,
            ..Default::default()
        };
        assert!(run_ok(&steps, &results, &dry));
        // A real run with the runtime choice still open did not finish.
        let manual: Vec<StepResult> = steps
            .iter()
            .map(|s| StepResult {
                id: s.id,
                outcome: if matches!(s.kind, StepKind::Manual(_)) {
                    Outcome::Manual
                } else {
                    Outcome::Done
                },
            })
            .collect();
        assert!(!run_ok(&steps, &manual, &Options::default()));
    }

    #[test]
    fn a_vm_only_linux_machine_does_not_need_a_container_runtime() {
        let f = facts(Os::Linux, PkgMgr::Apt);
        let vm = registered(&[(GwKind::Vm, 17670, true)]);
        assert!(!runtime_needed(&f, &vm, None));
        let both = registered(&[(GwKind::Vm, 17670, true), (GwKind::Podman, 17671, false)]);
        assert!(runtime_needed(&f, &both, None));
        let none = crate::gwmodel::Registry::default();
        assert!(runtime_needed(&f, &none, None));
        assert!(!runtime_needed(
            &f,
            &none,
            Some("[openshell.gateway]\ncompute_driver = \"vm\"\n")
        ));
        assert!(!runtime_needed(
            &facts(Os::MacOs, PkgMgr::Brew),
            &none,
            None
        ));
        let mut f = f;
        f.has_openshell = true;
        let (text, ok) = doctor(&f, runtime_needed(&f, &vm, None));
        assert!(ok, "{text}");
        assert!(
            text.contains("optional container runtime") && !text.contains("|vm"),
            "{text}"
        );
    }

    #[test]
    fn doctor_is_ok_with_openshell_and_a_ready_runtime() {
        let h = FakeHost::with_bins(&["openshell", "podman", "ssh"]);
        let (text, ok) = doctor(&gather_for(&h, Os::Linux), true);
        assert!(ok, "{text}");
        assert!(text.contains("ok       container runtime (podman)"));
    }
}
