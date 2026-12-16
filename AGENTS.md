# AGENTS.md

Portable OpenShell config plus `osh`, a ratatui terminal dashboard for managing
sandboxes, providers, profiles, images and gateways. `README.md` is the user
manual; this file is what an agent needs to build, test and change the repo.
Also consumed as a submodule by the dotfiles repo: change it here, never in the
dotfiles checkout.

## Setup and verify

Building and testing work on macOS and Linux (see Platforms). Check prerequisites first (read-only):

```sh
just doctor      # cargo, just, gitleaks, Zig 0.15 required; openshell, docker, pngpaste optional
just install-hooks   # once per clone: pre-commit secret/PII scan
just check       # cargo fmt --check, clippy -D warnings, cargo test. Run before every commit
just check-gateway-limits   # read-only, network: osh's copies of the gateway limits vs the pinned OpenShell's source
just check-openshell-pin       # read-only, network, never fails: does the latest OpenShell ship drivers again (can the pin move)?
just mcp-serve   # osh mcp serve in the foreground; just mcp-claude-add connects Claude Code to it
```

- Build and tests need only `cargo` and Zig 0.15 (`brew install zig@0.15`).
  They do not need OpenShell, a gateway or Docker; the unit tests pass with
  `openshell` off PATH. `cargo test -p osh-core` (run in `tui/`) needs no Zig at all.
- Zig must be 0.15 exactly (libghostty-vt). Use `just build` / `just test` /
  `just check`: they source `dev-env`, which finds Zig 0.15 (on PATH, else
  Homebrew or Linuxbrew `zig@0.15`) and sets `LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseFast`.
  A bare `cargo` in `tui/` fails with the wrong Zig.
- A bare `just` only lists recipes. Run recipes as
  `just --justfile .justfile <recipe>` from any directory.

## Layout

| Path | What |
| --- | --- |
| `tui/src/` | Rust TUI (crate `osh-tui`). `main.rs` event loop and subcommands (`doctor`, `setup`, `upgrade`, `uninstall`, `gateway add|remove|restart|vm-size`, `runtime-start`, `install clipboard|gitleaks`, `gateway-docker`, `gateway-reset`, `gateway-service`, `sync-agents`, `repo-profile`, `sandbox`, `apply`, `config`, `mcp`), `app.rs` state and tabs, `ui.rs` drawing, `tui/core/src/cli.rs` wrappers around the `openshell` and container runtime CLIs, `term.rs` embedded shells (libghostty-vt + portable-pty), `tui/core/src/watch.rs` log watcher, `ports.rs` listening-port watcher and forward offers (`sandbox exec` reads `/proc/net/tcp*`; `forward start -d`), `usage.rs` CPU/memory/disk meter of the sandbox in view (one `sandbox exec sh -c` reading `/proc/stat`, `/proc/meminfo`, `df`), `logview.rs`, `clip.rs` clipboard, `palette.rs` the one table of dashboard actions (help screen and `:` command palette; actions with an empty key are palette-only), `editor.rs` built-in full-screen text editor (pure core driven by `on_key`; runs the file's own check before saving), `exted.rs` the user's own editor (`$VISUAL`, `$EDITOR`, `nvim`, `vim`, `nano`, `vi`) run in the embedded terminal on a private temp copy, validated and written back, with the built-in editor as fallback (`general.editor` in `<data>/osh.toml`), `alerts.rs` host-side alerts (risky shared folder, changed files in a read-write share), `tmuxpass.rs` host tmux keys passed into the sandbox shell, `settingsview.rs` the Settings screen (list, filter, edit; drawn by `ui.rs`), `configcmd.rs` `osh config`, `tui/core/src/ghrepo.rs` read/write access to one git repo (GitHub, GitLab, Bitbucket, Forgejo) |
| `tui/core/src/platform.rs` | `Os`, `PkgMgr`, `Runtime` (Docker/Podman), the `Host` trait (the only door to the host; `FakeHost` in tests) and `Facts` |
| `tui/src/setup.rs` | Pure planner (`plan`: Facts in, `Step`s out), `execute` with consent, `doctor`, `hint` |
| `tui/src/gateway.rs` | Gateway config install, service restart, macOS Docker gateway (launchd), reset, upgrade, uninstall: all as `Step`s |
| `tui/src/gwmodel.rs` | `GwKind` (vm/docker/podman, named `openshell-<kind>`), `GatewaySpec`, the registry `<data>/gateways.json` (what osh created), port allocation, `availability(Facts, kind)` (what each type needs on this machine), the wizard's pending selection |
| `tui/src/gwops.rs` | Per-gateway config text, systemd unit / launchd agent text, and the add / main / remove / reset steps for a gateway of any kind; `osh gateway-service NAME` |
| `tui/src/wizard.rs` | The set-up wizard: pure state machine (`Wizard::on_key`), `draw` (ratatui, measured columns; tested on `TestBackend`), and the runner that executes the plan on a thread with live progress |
| `tui/core/src/assets.rs` | Files embedded with `include_str!` (providers, Dockerfiles, gateway configs, `.gitleaks.toml`) and written to the data dir; user edits are kept |
| `tui/core/src/agents.rs` | The `sync-agents` logic (manifest, policy preflight, generated profile); golden fixture in `tui/core/fixtures/` |
| `tui/core/` | Crate `osh-core`, a library with no TUI and no Zig: `cli.rs` (the `openshell` and container CLI wrappers), `platform.rs`, `preload.rs`, `ghrepo.rs`, `assets.rs`, `agents.rs`, `watch.rs`, `text.rs` (all moved here from `tui/src/`; the `tui/src/` descriptions above of `cli.rs`, `watch.rs`, `ghrepo.rs`, `preload.rs` and `assets.rs` now live in the files named here), plus the headless layer: `sandbox.rs` (`SandboxSpec::from_json`, `plan_create`: the one create plan the dashboard and headless share), `ops.rs` (list, create, delete, exec, apply and the JSON envelope), `mcp.rs` (MCP protocol and tool schemas), `transfer.rs` (`sandbox_export` / `sandbox_import`: the strict pack and its proof; `transfer_remove`: one archive removed on this machine, `<data>/transfers/`, the per-sandbox lock), `jobs.rs` (background jobs: the index in `<data>/mcp-jobs/`, the fixed scripts that start, read, probe and cancel a job in a sandbox, and `exec` with `wait_secs`), `settings.rs` (the one registry of general settings, resolved env > `<data>/osh.toml` > default, the commented template, comment-keeping edits through `toml_edit`, migration of `editor-mode` and `.tmux-passthrough-off`; a new setting is one `Def` there plus a README `## Settings` row, which a test checks); `tests/fake-openshell.sh` is the stand-in `openshell` its tests run against. `publish = false`: `scripts/publish` bumps only `tui/Cargo.toml` |
| `tui/src/headless.rs`, `tui/src/mcpcmd.rs` | `osh sandbox list|create|delete|exec` and `osh apply` (argv to `osh_core::ops`, JSON on stdout, exit 0/1/2); `osh mcp serve|token|start|stop|status|remove` (the same server over HTTP with a bearer token, run as a systemd user unit or launchd agent; `tui/src/mcpsvc.rs` is the unit text and its `Step`s, `tui/core/src/mcpserver/` the hand-written HTTP, token file and the state file the MCP tab reads, `tui/core/src/gateways.rs` the gateways a client may name), `osh mcp` (stdio MCP server; `OSH_MCP_ALLOW_SHARE=1` lets specs mount host folders, only inside the roots in `mcp.share_roots` / `OSH_MCP_SHARE_ROOT` (never `/`), and `mcp.allow_share`, `mcp.share_roots`, `mcp.repo_vars` come from `osh.toml` with the `OSH_MCP_*` variables winning, and the risky-folder check still applies) |
| `osh`, `dev-env` | Developer launcher: rebuilds `tui/` when sources are newer than the binary, sets `OSH_DIR` to the checkout, execs the binary. `dev-env` is the shared Zig 0.15 lookup |
| `.justfile` | Developer entry points: checks and build, thin wrappers over `osh setup|upgrade|uninstall|gateway-docker`, hooks |
| `install.sh` | Release installer (`curl ... | sh`): downloads and checksums `osh-VERSION-OS-ARCH.tar.gz`, installs `osh`, runs `osh setup`; `OSH_VERSION`, `OSH_BIN_DIR`, `OSH_RELEASE_BASE`, `OSH_NO_SETUP` |
| `sandbox-policy.yaml`, `tests/sandbox/checks.sh` | Filesystem policy every osh-created sandbox gets (`--policy`; embedded, written to the data dir); `just test-sandbox` proves PTY, tmux and writes in a real sandbox inside the disposable test container |
| `tests/transfer/` | `just test-transfer-tar`: the scripts `transfer.rs` runs in a sandbox (`tui/core/src/transfer-{common,export,import}.sh`, embedded with `include_str!`) against real GNU tar in a throwaway debian container (root-owned files, read-only folders, stale stages, the lock in the sandbox, device files); the unit tests stub tar's compare, so run it after changing those scripts |
| `tests/e2e` | End-to-end suite: `driver.py` runs the real `osh` in a pseudo-terminal with a screen emulator (pyte), `scenarios.py` has one `@scenario` per action, `actions.txt` lists every key and command with its scenario. Runs inside the real Linux test machine, after the sandbox checks, on podman and docker |
| `tests/linux`, `tests/macos`, `tests/release` | The container, VM and stand-in suites behind the `just test-*` recipes (see Platforms) |
| `scripts/release` | Local release build (archives per platform); the GitHub workflow runs the same script |
| `scripts/publish`, `scripts/render-formula`, `scripts/brew-style`, `scripts/release-colima` | `just release`: check, bump, build, lint, tag, GitHub release, Homebrew tap push (`Guilospanck/homebrew-tap`, formula `oh-my-openshell`); `--dry-run` pushes nothing |
| `providers/*.yaml` | OpenShell provider profiles (network policy per service). Imported with `openshell provider profile import` |
| `images/Dockerfile-*` | Sandbox images built from the Images tab |
| `gateway.toml` (macOS vm), `gateway-linux.toml`, `gateway-podman.toml`, `gateway-docker.toml`, `gateway-linux.env`, `gateway-macos-arm64.env`, `gateway-macos-x86_64.env` | Gateway configs and environment files, embedded in the binary. `tui/src/envfile.rs` picks the env file by OS and architecture (a copy in `~/.config/openshell` wins over the data dir default) and writes the systemd drop-in `openshell-gateway.service.d/osh-env.conf` that resets the packaged unit's `EnvironmentFile=` (it reads `gateway.env` on every OS). On macOS osh also writes `~/.config/openshell/gateway.env` (the name OpenShell's Homebrew service reads) from the macOS file for the machine's architecture; the repo ships no `gateway.env` |
| `git-hooks/check-secrets`, `.githooks/`, `.gitleaks.toml` | Pre-commit secret/PII scan (Gitleaks) |

## Platforms

- macOS: vm gateway (Homebrew service, `gateway.toml`) plus an optional
  Docker gateway (launchd agent that runs `osh gateway-service docker`, Colima,
  `gateway-docker.toml`).
- Linux: the main gateway is the packaged `openshell-gateway` systemd user
  service, on the Docker driver (`gateway-linux.toml`), the Podman driver
  (`gateway-podman.toml`, untested on a real host) or the vm driver (needs
  `/dev/kvm`); extras run as `osh-gateway-NAME` units. Docker Desktop is untested. `osh setup` installs a
  runtime only when neither Docker nor Podman exists. Without `dpkg` or `rpm` (Arch), OpenShell's installer
  cannot run, so `osh setup` runs `tui/src/openshell-tarball-install.sh` instead: tarballs of the
  pinned release checked against its SHA-256 files, `openshell`, `openshell-gateway` and the vm, podman and docker drivers into
  `~/.local/bin`, and an `openshell-gateway.service` user unit that mirrors the packaged one. Linux needs Zig 0.15
  (PATH or Linuxbrew) to build and `wl-paste` or `xclip` for image paste.
- OpenShell is pinned to v0.1.12 on purpose (`OPENSHELL_TAG`, `OPENSHELL_REPO` in `tui/src/setup.rs`, the one place; scripts read it from there): v0.1.13 publishes no deb/rpm and no driver tarballs. Every install and upgrade path uses the tag, never `latest` or `main`. `tests/openshell-assets.txt` lists the tarballs v0.1.12 publishes; the Linux stub `curl` serves exactly that. Moving the pin: update the tag, that list, and the stub's tag check.
- New host-touching code goes through `Host` and returns `Step`s, so it is
  unit-tested with `FakeHost`. Gateways are named after their type
  (`openshell-vm|docker|podman`); the first one set up is the main (17670), the rest are
  extras. Never rename, restart or reconfigure a gateway that is not in the registry,
  except repairing a launchd agent whose program is gone (`gwops::stale_agent_steps`: the older
  `just gateway-docker` agent pointed at the deleted `gateway-docker-service`). Branch on `Os` / `PkgMgr` / `cfg!(target_os)`.
- `just test-linux` (Docker; `tests/linux/`) runs the real build, clippy and
  tests on Debian, Ubuntu, Fedora and Arch, and `osh setup` with real package installs
  (OpenShell installer, systemd and the container runtime daemons stubbed); `just test-linux-real
  podman|docker|vm` boots a systemd machine with nothing stubbed and runs the two-gateway
  scenarios (add, remove, reset, uninstall); the podman run also drives the wizard in a real
  pseudo-terminal. `just test-linux-real vm` does the same for the VM gateway with `--device
  /dev/kvm`; without KVM on the Docker host (Colima needs `--nested-virtualization`) it prints
  SKIPPED and exits 77, which is not a pass. `just test-linux` also parses the launchd plists with
  Python's `plistlib` and lints the release workflow with actionlint. It
  proves our commands are right for each distro, not that OpenShell's packages
  and systemd unit behave as assumed; a real Linux host is still untested.
- macOS paths are picked by `cfg!(target_os)` at run time, so containers cannot run them.
  `just test-macos` (on a Mac; `tests/macos/`) runs the macOS build in a throwaway HOME under
  `sandbox-exec` (no writes outside it, the real launchctl, sudo, curl and Homebrew cannot start)
  against recording stand-ins for brew, launchctl, colima, docker, podman and openshell, and checks
  command order, launchd's rules (`plutil -lint`, label, no double bootstrap) and the registry
  through setup, add, reset, remove and uninstall. The real thing, each in disposable resources
  that are deleted at the end (pass or fail; `--keep` keeps them): `just test-linux-kvm` runs
  `test-linux-real vm` on its own Colima instance with nested virtualization (M3+, own
  `COLIMA_HOME` in `~/.cache/osh-kvm`), so microVMs boot on real KVM (its sandbox checks
  report KNOWN-FAIL, not FAIL, only while the guest console shows OpenShell bug
  ai-openshell/openshell#4014, `read /proc/self/status: Permission denied`); `just test-macos-vm`
  boots a Tart clone of a Cirrus Labs macOS image (`tests/macos/vm.sh`; 26 GB pulled once into
  `~/.tart`) and runs real Homebrew, OpenShell's installer, `brew services` and launchd through
  setup, KeepAlive, reset, remove, add and uninstall, with Docker from a separate host Colima
  forwarded over SSH; `just test-macos-runtimes` runs osh's real `colima start` and `podman
  machine init/start` in a throwaway HOME and checks the user's Colima, containers and Lima
  instances are byte-identical afterwards. A macOS guest has no hypervisor, so microVMs, Colima
  and Podman machines are checked to fail there. Docker Desktop stays untested: its
  engine needs a hypervisor (none in a macOS guest), on the host it would take over the user's
  Docker setup, and its licence needs a paid subscription for larger companies. `just test-release` runs the release
  workflow's Linux build and publish jobs with act (recording `gh`); the macOS entries need GitHub.
- Keep new code portable: no BSD-only or GNU-only flags without a branch on
  `uname` / `cfg!(target_os)`, no hard-coded `/opt/homebrew` outside the macOS
  code paths.

## Rules

- Always: add or update a unit test (in the file's `mod tests`) for TUI
  behavior you change; keep `just check` green; keep README tables and key
  lists in step with code changes (the footer keys and the README tab table
  must agree).
- Every key in a tab footer or the global footer must be in `tests/e2e/actions.txt` with an end-to-end
  scenario (or a stated reason it cannot run here); a unit test fails `just check` otherwise. Write the
  scenario in `tests/e2e/scenarios.py` and watch it pass on a real screen: develop against a kept
  machine with `OSH_REAL_STOP=e2e OSH_REAL_KEEP=1 OSH_E2E_ONLY=<id> tests/linux/real.sh podman`,
  then `docker exec -u tester` into it (see the head of `tests/linux/real.sh`).
- Anything that runs a new program, device or path inside a sandbox (a shell wrapper, an image
  tool, a policy change) needs a check in a real sandbox, not only a unit test: unit tests passed
  while tmux could not start anywhere, because OpenShell's default policy denies opening a
  terminal. Add the check to `tests/sandbox/checks.sh` (`just test-sandbox`) and run it (ask first:
  it boots the disposable test container and creates a sandbox only inside it, never on the host) before calling the feature done. A change that can leave
  the shell unable to start must fall back to plain `bash`.
- Never pass credentials in argv or print them; credentials come from the
  environment or a hidden prompt (see `tui/core/src/cli.rs`). Never commit `.env` files or
  tokens: the pre-commit hook blocks them, and a missing `gitleaks` blocks the
  commit too. Do not bypass with `--no-verify`.
- Ask first before running anything that changes the host or running
  OpenShell state: `osh setup|upgrade|uninstall|gateway-docker|gateway add|gateway remove` (and the `just`
  wrappers), `just release` (runs `just check-gateway-limits` and then `just release-gate` first, the gate in containers, and stops on any failure; never skip or edit the gate; pushes a commit, a tag, a GitHub release and the Homebrew tap; `release-dry-run` is fine), `osh gateway-reset` (wipes a gateway's sandboxes and providers), `osh` itself
  (it is interactive and talks to the live gateway), and any
  `openshell sandbox|provider|policy` write command. Read-only ones
  (`openshell status`, `... list`, `provider profile lint`) are fine.
- Dev builds land in `tui/target/` (git-ignored). Do not commit it.
- `./osh` runs with `OSH_DIR` = the checkout, so the app's own writes (editor saves, `Save this choice as
  the default` in the toolchain picker, Data files restore) edit tracked files that `assets.rs` embeds and
  the tests read (`toolchains.toml`, `sandbox-policy.yaml`, `providers/`, ...). Before `just check` or a
  commit, look at `git status`: an uncommitted change there may be the user's, made through osh. Do not
  commit it and do not discard it; copy it aside, check and commit with the shipped file, put it back.
  The data dir stays the checkout on purpose: gateway registries, launchd agents and systemd units
  pin `OSH_DIR` to it, and `main.rs` skips the asset refresh for it.

## Conventions

- Rust 2021, `cargo fmt` default style, no clippy warnings. Doc comments
  explain why, not what; follow the surrounding density.
- Shell scripts: `bash`, `set -euo pipefail`, quote everything.
- Commit subjects are lowercase, scoped by area: `tui: ...`, `providers: ...`,
  `justfile: ...`, `gateways, tui: ...`. One logical change per commit.
- Provider profiles: grant the narrowest host, port, method and binary
  needed; keep the header comment explaining what is and is not allowed, as in
  `providers/npm.yaml`. Lint with
  `openshell provider profile lint -f providers/<name>.yaml` (needs openshell).
