<p align="center"><img src="assets/icon.png" alt="oh-my-openshell icon" width="128" height="128"></p>

<h1 align="center">oh-my-openshell</h1>

Portable [OpenShell](https://github.com/ai-openshell/openshell) config plus `osh`, a
terminal dashboard for managing gateways, sandboxes, providers, profiles and
images.

osh installs OpenShell **v0.1.12** on purpose (`osh setup`, `osh upgrade`): v0.1.13 publishes no
`.deb` or `.rpm` and none of the `openshell-driver-{vm,podman,docker}` tarballs its gateway still
needs, so its installer fails on Debian and Fedora and finds no drivers on Arch and macOS. The pin
(`OPENSHELL_TAG` in `tui/src/setup.rs`) moves once a newer release ships them again;
`just check-openshell-pin` says when.

Also consumed as a submodule by
[dotfiles](https://github.com/Guilospanck/dotfiles) at `openshell/`. Change it
here, not in the dotfiles checkout.

## osh

```sh
osh            # the dashboard; the first time, a guided screen sets up your gateways
osh doctor     # read-only: what is installed, what is missing
osh setup      # the guided screen again (needs a terminal); or, without one:
osh setup --gateways docker,podman --yes   # the first listed is the main gateway; --dry-run only prints the steps
osh gateway add vm|docker|podman [--yes] [--dry-run]   # one more gateway
osh gateway remove NAME [--delete-data]    # remove a gateway osh created (typed confirmation)
osh gateway restart NAME    # start or restart a gateway with its current config (Gateways tab: R)
osh gateway vm-size NAME VCPUS MEM_MIB     # the size of every sandbox on a VM gateway (Gateways tab: V)
osh runtime-start           # start an installed, stopped container runtime (offered by the Images tab)
osh install clipboard|gitleaks             # an optional tool (palette: Install ...)
osh upgrade    # reinstall OpenShell, refresh the gateway config, restart the main gateway and its extras
osh gateway-docker          # same as: osh gateway add docker
osh uninstall  # stop osh's MCP server and the gateways, then remove OpenShell, its services and folders, osh's own data and the osh program (asks first; sandboxes are lost)
osh gateway-reset NAME      # wipe a gateway's sandboxes and database (typed confirmation)
osh sync-agents --dry-run   # preview what a sandbox would get from your agent setup
```

Install with Homebrew (macOS or Linux):

```sh
brew install Guilospanck/tap/oh-my-openshell   # taps Guilospanck/homebrew-tap on first use
osh setup                                      # then install what osh needs (asks before each step)
```

Homebrew installs only the `osh` binary; it does not install OpenShell, a container runtime or a gateway until you
run `osh setup`. Upgrade with `brew upgrade oh-my-openshell`. To remove everything, run `osh uninstall` or `Uninstall osh and OpenShell` in the palette (it also runs `brew uninstall` for you); a bare `brew uninstall` removes only the binary and leaves OpenShell, its gateways and osh's data behind. After such a reinstall, the dashboard shows a one-time alert that it found that data and is using it. Releases ship
macOS and Linux archives for both aarch64 (Apple Silicon, arm64) and x86_64 (Intel, AMD).

Or install from a release, without Homebrew (Linux or macOS, aarch64 or x86_64; the way to go on Arch-based
distributions such as Omarchy):

```sh
curl -fsSL https://raw.githubusercontent.com/Guilospanck/oh-my-openshell/main/install.sh | sh
```

The script downloads
`osh-VERSION-OS-ARCH.tar.gz`, checks its `.sha256`, puts `osh` in `~/.local/bin` and runs `osh setup`
(asking before each step, on the terminal even when piped). Environment: `OSH_VERSION` (release tag; default the
latest), `OSH_BIN_DIR`, `OSH_RELEASE_BASE` (a directory or URL holding the archives; needs `OSH_VERSION`)
and `OSH_NO_SETUP=1` (binary only). Linux archives are built on Ubuntu 24.04 and need glibc 2.39 or newer.

`osh` is a single binary. The provider profiles, sandbox Dockerfiles and gateway
configs are embedded in it and written to `~/.local/share/osh` on first run
(your edits to those files are kept on upgrade, and the dashboard says so in an alert, naming the files whose
shipped default has changed since; a profile or Dockerfile you delete stays deleted, while a file osh needs, such as
`sandbox-policy.yaml` or a gateway config, is written again). `Data files` in the command palette lists every one
of them with its state (shipped default, edited by you, deleted, your own) and views, edits, compares with the
shipped default, restores it (your copy is kept as `.osh-bak`) or deletes it; `n` on the Profiles and Images tabs
starts a new profile or Dockerfile in your editor (or the built-in one when none is found; see [Editing files](#editing-files)). The first time you run `osh` (and with `osh setup`) a guided screen walks you
through it: **Machine** (what was found), **Gateways** (tick the types you want;
each says what it needs and what osh will install for it), **Review** (every
step, with `sudo` marked), **Install** (live progress; `Esc` stops after the step that is running, and the rest are left for the next `osh setup`) and **Done**. Setup
detects the OS and package manager (Homebrew, apt, dnf, pacman, zypper) and
installs OpenShell, the gateway configs and services, whatever each ticked type
needs (Docker Engine, Podman, Colima, a Podman machine, `e2fsprogs`, KVM access),
the `ssh` client on Linux (macOS ships it; `openshell sandbox upload` runs it on your machine, so without it nothing can be uploaded into a sandbox, and `osh doctor` reports it), and the optional tools: `tmux`, `gh`, a clipboard tool and `gitleaks` (the secret scan of files osh copies into sandboxes). `--runtime docker|podman`
is an alias for `--gateways docker|podman`. On Debian, setup installs Docker from Docker's own apt repository (`docker-ce`, after checking the signing key's fingerprint) instead of Debian's `docker.io`, because `docker.io` 26 cannot copy files into the `--user uid:gid` containers OpenShell creates, so every Docker sandbox would fail to provision; Ubuntu's `docker.io` is new enough and is kept. `osh doctor` reports a Docker server older than 27 as broken for sandboxes and says how to fix it (an existing `docker.io` is never replaced by setup). It never installs silently: each step is shown first, and what
it cannot do for you (no sudo, an unknown distro, Docker Desktop to start) is
printed as the one thing left to do, with the reason. A stopped Docker daemon or Podman socket is started
for you (the daemon through `sudo`), and on macOS `--runtime` installs and starts Colima or the Podman
machine as the wizard does. Without a terminal (a pipe, CI) nothing runs unless you pass `--yes`. Only OpenShell is required to open the
dashboard; image builds need a container runtime.

Release archives: `scripts/release vX.Y.Z [--linux amd64 arm64] [--macos amd64 arm64]` builds them into `dist/` with a `.sha256` each
and prints the `gh release create` command; it never uploads. Pushing a `v*` tag runs the same script in
`.github/workflows/release.yml` (one runner per platform, then publish), which has not yet run on GitHub.

Releasing from this machine, the same steps as the workflow plus the Homebrew formula: `just release-setup`
(read-only check of `gh` login, push access to the tap, Docker, Zig), then `just release-dry-run vX.Y.Z` (check,
`just check-gateway-limits`, `just release-gate`, version bump, archives, formula lint; pushes nothing, reverts the bump), then `just release vX.Y.Z ["notes"]`
(commits the `tui/Cargo.toml` bump, tags, pushes, `gh release create`, pushes `Formula/oh-my-openshell.rb` to
`Guilospanck/homebrew-tap`). It needs a clean `main` level with `origin`, and never runs `osh` or `osh setup`.
On Apple Silicon the Linux archives build in a separate Colima instance (`scripts/release-colima`; needs
`colima` and `lima`), created for the run and deleted after it (`--keep-vm` keeps it, `--host-docker` uses your own
Docker instead); your own Colima is not touched. Nothing is emulated (under QEMU the linker crashed): the container
runs at the engine's own architecture and cross-compiles the other Linux archive with Ubuntu's cross gcc, and the Mac
cross-compiles the other macOS one, which needs `rustup target add x86_64-apple-darwin` once (`just release-setup`
checks it). Users then run `brew install Guilospanck/tap/oh-my-openshell`; the formula installs only the binary, and
a platform without an archive gets no block.
`just release-gate` runs the container suites (distro build and setup, real Linux with podman and docker,
including the sandbox terminal and tmux checks) and `just release` stops if any of them fails; there is
no flag to skip it.

`just release-setup-ci-key` is the one-time deploy key (stored as the repo secret `HOMEBREW_TAP_DEPLOY_KEY`) the workflow uses to push the tap; once Actions run again, release by pushing the tag only, since `just release` also creates the GitHub release and would make the workflow fail. From a
checkout, `./osh` is a launcher that builds the TUI with cargo when its sources
change and sets `OSH_DIR` to the checkout, so edits to the repo's providers and
Dockerfiles apply with no copy. It also means osh's own writes (an edit saved in osh, `Save this choice as
the default`) change the tracked files, which are compiled into the binary and read by the tests: check
`git status` before committing. Build needs `cargo` and Zig 0.15.

The embedded sandbox shell uses libghostty-vt (Ghostty's terminal engine),
which builds only with Zig 0.15 (`brew install zig@0.15`). The launcher puts
`zig@0.15` on PATH for the build; building by hand needs
`PATH="$(brew --prefix zig@0.15)/bin:$PATH" LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseFast cargo build --release`.

The mouse works on the dashboard too: a click on a tab name switches to it, a click on a row of a list (sandboxes, providers, profiles, images, gateways, the MCP tab's clients and jobs) puts the cursor there, and the wheel moves the cursor three rows (or scrolls an open key reference, permissions popup, text viewer or log view). A popup's question is never answered by a click: `y` and `n` stay the only ways. With the mouse captured, select text on the dashboard with `Shift` held (in a sandbox shell a plain drag selects and copies).

Every list scrolls with `j`/`k` or the arrow keys, and a long one (sandboxes, providers, profiles, images, gateways, and the MCP tab's clients and jobs) shows `row/total` in its title. `/` searches the tab's list: type any part of a name, type, endpoint or state (case does not matter), `Enter` keeps the search, `Esc` clears it. Each tab keeps its own search, and an action such as `d` acts on the row the cursor is on among the matches.

Two keys help you find your way on any tab: `?` opens the key reference for the tab you are on, and
`:` (or `Ctrl-P`) opens the command palette, where you type a few letters of any action (`del`, `go to g`) and
press `Enter` to run it. The palette sends the action's own key, so it does exactly what the key does.
A few actions have no key and live only in the palette:

| Palette action | What it does |
| --- | --- |
| `Edit toolchains.toml` | opens the list of toolchain hosts and the defaults for all new sandboxes in your editor, or the built-in one (below) |
| `Editor: switch auto / your own / built-in` | which editor the edit actions use: `auto` (yours when one is found, else the built-in one), always yours, or always the built-in one (kept across runs as `general.editor` in `osh.toml`) |
| `Settings` | every osh setting with its value, source, the environment variable that overrides it and a description; change one, reset it, or open `osh.toml` (see [Settings](#settings)) |
| `Data files` | every file osh keeps in its data folder: view, edit, compare with the shipped default, restore it, delete; new profile or Dockerfile |
| `Sandbox policy` | the same actions for `sandbox-policy.yaml`, the filesystem policy every new sandbox gets (checked as YAML with a `version` on save) |
| `Resume or repair set-up` | the set-up wizard from its first screen: carries on a stopped install, installs what is missing |
| `Upgrade OpenShell` | `osh upgrade`: the pinned OpenShell (v0.1.12), fresh gateway configs, restarted gateways (each step asked) |
| `Check this machine` | `osh doctor` in a viewer |
| `Install gitleaks`, `Install the clipboard tool` | the optional tools: the secret scan of files copied into sandboxes, and image paste |
| `Host tmux keys in sandbox shells` | switches passing the host tmux's keys to a focused shell on or off (kept across runs) |
| `Git hosts: forget an answer` | drops a remembered "which git provider hosts HOST?" answer, `None / other` included, so osh asks again |
| `Uninstall osh and OpenShell` | `osh uninstall` (you type `uninstall` to confirm; osh closes afterwards) |

| Tab | What you can do |
| --- | --- |
| Sandboxes | create (`n`), open a shell inside osh (`Enter`; `Ctrl-]` for the menu, `●` marks a running one), delete (`d`), stop/start (`s`/`S`), attach/detach providers (`a`/`x`), live logs (`l`), settings and effective policy (`i`; the image and shared folder are fixed at creation), blocked requests (`p`), renew a repo token (`t`), install skills and plugins (`K`, below), transfer state to another sandbox (`T`: copies the home directory, workspace and tool caches through a temp folder on the host that only you can open (mode 0700); same-path files are overwritten; system packages cannot move, so put those in the image) |
| Providers | create from a `providers/*.yaml` profile, a custom provider (`n`, `Custom provider`: name it, edit a pre-filled profile with one credential, endpoint and program, then enter the credential), or a read/write repo token for GitHub, GitLab, Bitbucket or Forgejo (`n`), update credentials (`u`), delete (`d`) |
| Profiles | import or refresh a profile on the gateway (`u`; the file is linted first, and an update that reaches running sandboxes offers to restart them), the file's actions (`e`: view, edit, compare with the shipped default or the gateway's copy, restore, delete; save the gateway's copy as a file; delete the profile from the gateway), a new profile from a template (`n`), delete (`d`: the profile from the gateway, its file, or both; each asks first). `.yml` files count too |
| Images | build `images/Dockerfile-*` (`b`; with no runtime running, osh offers to start Colima, the Podman machine or the daemon); shows when a build is outdated (creating a sandbox from an outdated image asks whether to rebuild it first, since a sandbox keeps the image it was created from); the Dockerfile's actions (`e`), a new Dockerfile started from pi's (`n`), delete (`d`: the built image, its Dockerfile, or both; a Dockerfile that ships with osh is kept, and the runtime refuses an image a sandbox still runs from) |
| Gateways | switch (`g` / `Enter`), make one the OpenShell CLI default (`s`), add a gateway (`a`), start or restart it with its current config (`R`), follow its service log (`l`: the journal on Linux, the launchd or Homebrew log files on macOS; works while it is down), edit the config osh keeps for it (`e`; a restart is offered after saving), set the size of every sandbox on a VM gateway (`V`), remove one osh created (`x`), with its data too (`D` in that question), wipe and restart empty (`d`) |
| MCP | the long-running MCP server (`osh mcp serve`, kept up by a systemd user unit or a launchd agent): says whether it is on and its address, turns it on or off (`Enter`; the first time it installs the service, after a question), lists the clients that called it lately and the background jobs it started (`j`/`k` and the arrow keys walk the clients, then the jobs, and the lists scroll; `/` searches both, `Enter` keeps the search, `Esc` clears it), and copies its address (`t`) |

Credentials are prompted hidden (or, for a new provider, read from the environment when exported, which the
status line says); renewing them with `u` always asks. They never go through argv. The footer shows the keys for the current tab.

No text is cut off silently. The footer, the editor's key line, the log view's key line and the
set-up wizard's hints wrap onto as many rows as their keys need (a key is never parted from its
words), and the content above gets the rows that are left; a terminal too small for that says
`Terminal too small: enlarge it to see every key` instead. Status lines, notes, popup titles and
long values wrap too. A table too narrow for its columns leaves out the last ones and ends a cut
cell with `…`; the bottom of the panel then shows the selected row in full (on Sandboxes, the
details pane shows it), so moving the cursor shows any row whole. Lists longer than their box
show the position (`3/40`) or a `… N more` row.

### Editing files

Every "edit this file" action opens your own editor inside osh's terminal (the one sandbox shells
use), full screen above a status bar, so osh keeps running and its alerts still show. The editor is
`$VISUAL`, else `$EDITOR` (arguments and quotes are split as a shell would, without running one,
so `EDITOR="code --wait"` works), else the first of `nvim`, `vim`, `nano`, `vi` on `PATH`; a
variable naming a program that is not there is skipped. osh hands the editor a copy of the file in
a private temporary folder (mode 0700, the file 0600, with the real file name so the editor picks
the syntax), and when the editor exits it reads the copy back: unchanged, or an editor that exits
with an error, writes nothing; otherwise the file's check runs (the same checks as below) and only
a file that passes replaces the real one. When the check fails a box shows the first line of the
error; `Enter` or `r` reopens the editor on your edits, `d` discards them. The temporary folder is
removed afterwards in every case. When no editor is found, or it does not start, osh opens its
built-in editor instead and its status bar says why. The palette's `Editor: switch auto / your own
/ built-in` forces one or the other (with "your own" forced and none found, osh says so and opens
nothing).

### Built-in editor

The fallback editor runs inside the TUI with no outside program.
Edit actions open it (when your editor is not used) with `Edit toolchains.toml` from the command palette (`:`) or from the toolchain pickers
(new sandbox, and `Open the toolchain hosts` in the `Ctrl-]` menu; after either editor closes the picker comes
back with your marks kept, groups the edit added marked as their `enabled` says and removed ones gone), on any file under `Data files` or `Sandbox policy`, with `e` / `n` on the
Profiles and Images tabs, and with `e` on the Gateways tab. Saving checks the file first:
`toolchains.toml` must parse as TOML with exact host names, `sandbox-policy.yaml` must be YAML with a
`version`, a profile must be YAML with an `id` and pass OpenShell's `profile lint`, a Dockerfile must
start with `FROM`, other TOML and YAML files must parse; when it does not, nothing is written, the status bar shows the first line of the error and the
cursor jumps to the line it names, so you fix it and save again. Closing with unsaved changes asks
whether to save, discard or keep editing.

| Key | What it does |
| --- | --- |
| `Ctrl-S` | Save (the file is checked first; a broken file is not written) |
| `Esc` / `Ctrl-Q` | Close; asks to save or discard unsaved changes (`Esc` first clears a selection) |
| Arrows, `Home` / `End`, `Ctrl-A` / `Ctrl-E` | Move; `Home` goes to the first non-blank, then the line start |
| `Ctrl-Left` / `Ctrl-Right` (`Alt-b` / `Alt-f`) | Word left / right |
| `PgUp` / `PgDn`, `Ctrl-Home` / `Ctrl-End` | Page; file start and end |
| `Shift` + any move | Select; `Ctrl-Space` sets a mark so plain moves select; `Alt-a` selects all |
| `Ctrl-C` / `Ctrl-X` / `Ctrl-V` | Copy, cut, paste; with nothing selected they take the whole line |
| `Ctrl-Z` / `Ctrl-Y` | Undo / redo (a run of typing is one step) |
| `Ctrl-K` / `Ctrl-W` (`Alt-Backspace`), `Alt-d` | Cut to the line end; delete the word before / after |
| `Enter`, `Tab` / `Shift-Tab` | New line with the same indent; indent / outdent by two spaces (the selected lines too) |
| `Ctrl-F`, then `Ctrl-N` / `Ctrl-P` (or `F3` / `Shift-F3`) | Find as you type (a capital letter makes it case-sensitive); next and previous, wrapping |
| `Ctrl-G` | Go to a line, or `line:col` |

Copy also puts the text on your computer's clipboard (OSC 52 through the terminal, plus `pbcopy` on
macOS, as the shells do); `Ctrl-V` pastes the editor's own clipboard, and your terminal's paste
(`Cmd-V`) arrives as one paste. Wide and combined characters count as the columns they take.

### Embedded shells

Alerts (`!` lists them): osh warns, in a box at the top-right that goes away after 5 seconds (`Esc`
dismisses it), when you pick a risky folder to share (the whole disk, your home folder, `~/.ssh`, a system
folder) and, for read-write shares, when something appears or changes in the folder that would run on
this machine later: `.git/hooks`, `.git/config` keys that run programs, `.envrc`, `Makefile`, `justfile`,
`package.json` scripts, `.vscode/tasks.json`, shell startup files, symlinks that point outside the
folder, and setuid files. The folder is checked every few seconds; the first check is the baseline.
Every alert also stays in the list and in the shell menu (`Alerts (n)`). Alerts belong to the sandbox that mounts the folder: inside a shell you see only that sandbox's alerts and blocked-request prompts (other sandboxes' prompts wait until you open their shell); the dashboard shows all. Folders recorded by older osh versions have no sandbox and show on the dashboard only.

`Enter` on a sandbox opens `bash` in it, inside osh. When the image has `tmux`
(the Claude Code image does) the shell runs in a tmux session named `osh`, and opening the
shell again reattaches to it; this is what `workmux` and `/orchestrate` need. New sandboxes are
created with `sandbox-policy.yaml`: the whole filesystem is writable inside the sandbox (network,
credentials and the shared folder are what keep it from the host), which also lets tmux open a
terminal, something OpenShell's default policy denies. Sandboxes made before
this need to be recreated; until then the shell falls back to plain `bash`.
When `workmux` hooks run in the sandbox (`workmux set-window-status` in the sandbox's Claude
settings), osh mirrors the most urgent state of its shells (waiting, working, done) onto its own
tmux window with the host's `workmux set-window-status`. The shell's bar also shows the git branch of the
shell's current directory (read by the sandbox's tmux, so it follows `cd` and `git switch`, refreshed every 5 s); it needs osh itself to run in tmux with
`workmux` on the host. Every key goes to the
shell, host tmux shortcuts included: when osh runs in tmux, the host's prefix and root-table bindings
(`M-h`, new tab, ...) are wrapped as "if this window is an osh shell with focus, send the key to the
pane, else run the original", so they reach the tmux inside the sandbox only in that window and the rest
of the host session keeps its shortcuts (needs tmux 3.2+; `Ctrl-]` still leaves the shell). While osh runs, the host's global `prefix` is `None` and the
prefix key is a wrapped root binding; osh puts it back when it quits. `Host tmux keys in sandbox shells`
in the palette (`shell.tmux_keys` in `osh.toml`, or `OSH_TMUX_PASSTHROUGH=0`) turns this off. After a crash, the next start of osh gives the prefix back. A new sandbox gets your host `tmux.conf` automatically when its image has tmux (secret-scanned first when gitleaks is installed; the status line says when it was copied unscanned, and `Install gitleaks` is in the palette), and a filtered copy of your global git config (only aliases, colours and a few behaviour keys such as `init.defaultBranch`, `push.default`, `pull.rebase`; never credentials, URLs rewrites, signing, editor or hook settings) in `~/.config/osh/gitconfig`, included from the sandbox's `~/.gitconfig` (an existing one is kept; osh's own git identity and credentials still win); resend the tmux one later with `K` (sync agents); when the image has `workmux` it also gets your `~/.config/workmux/config.yaml` (`sandbox`, `remotes`, `bubblewrap` and `hook_shell` commented out; an agent pane, `agent: claude` and `nerdfont: false` added when missing, or just those when you have no config) at `~/.config/workmux/config.yaml`, so `workmux add -P` and `/orchestrate` work in the sandbox (also resent with `K`); `Ctrl-]` opens a menu: back to the session, the providers attached to the sandbox and what
each allows (credentials, hosts and access level, binaries; scroll with `j`/`k`), the blocked requests
seen in the sandbox (same list as `p`, below), dashboard (the shell keeps
running, marked `●`; `Enter` on it returns), or close it. Shells keep their
size when the window resizes, focused or not. `Shift-PgUp`/`PgDn` and the
mouse wheel scroll back on the main screen; programs that ask for the mouse
(vim, `less --mouse`) get it.

Under tmux, `Shift-Enter` reaches the shell when tmux has
`set -g extended-keys on` (or `always`) and `set -g extended-keys-format csi-u`:
tmux does not answer the kitty keyboard query, so while a shell has focus osh
asks tmux for modifyOtherKeys instead. The `xterm` format is not used (osh's
input library cannot read it); there `Shift-Enter` arrives as `Enter`.

`Alt` works as Meta (sent as an `Esc` prefix: `Alt-b`/`Alt-f` move by word in
bash). On macOS the host terminal must send it, e.g. "Use Option as Meta key"
in Terminal.app or "Esc+" for Option in iTerm2; that setting is outside osh.

### Blocked requests

While a sandbox has a shell open, osh follows its logs. When the network
policy blocks a program from reaching a host, a prompt opens (over the shell,
or the dashboard): `curl was blocked from reaching example.com:443`, with
allow read-only (GET/HEAD/OPTIONS) or all methods for that program to that `host:port` only, ignore this time,
ignore until the session ends, or never allow that `host:port` in this sandbox
(any program; saved in `~/.local/state/osh/never`, and `p` then Enter asks
again). When a profile in `providers/` (no credential needed) declares the
blocked host, the first choice is `Attach the <profile> provider (recommended)`:
the profile carries details a plain allow cannot, such as `npm`'s encoded
slashes for scoped packages. For other hosts, a request rejected for an encoded
`/` (`@scope%2fname`) opens a prompt to allow encoded slashes: osh replaces the
ad-hoc rule with a generated `slash-<host>` provider for that host and program.
Requests cut off by a policy reload (`policy generation is stale`) are
not shown. Allowing adds exactly that `host:port` for
exactly that binary to the running sandbox (`openshell policy update
--add-endpoint host:port:read-only:rest:enforce` or `host:port:full`); the
result shows in the status bar: a seconds counter while the sandbox loads the rule, then
`Allowed ...; it is live, ask again` (kept for 20 s). The request that was blocked is not retried;
ask the tool again once it shows. Denials that a host rule cannot fix (an L7
rule rejecting the request) show a notice with the reason instead. `p` on the
Sandboxes tab, or `Blocked requests` in the `Ctrl-]` menu of a shell, lists what was seen in
the sandbox and stays open, adding new denials as they arrive (the prompt does not cover it
meanwhile); `Enter` on an entry asks again with the choices above.

### Forwarding a server to your computer

While a shell is open, osh polls the sandbox's TCP listeners every 3 seconds. When a program
starts listening on a new port (a web server, a served page), a prompt asks
`Port 8000 started listening: forward it to this computer?` with `Forward to localhost:8000`,
`Forward to localhost:8000 and open the browser`, `Not now` (`Esc`; asks again if the port
closes and opens again) and `Ignore this port until the session ends`. Forwarding runs
`openshell forward start -d PORT SANDBOX`, so the page is at `http://localhost:PORT`; the host
port is the sandbox's port, and osh refuses when something on your computer already uses it.
Ports already listening when the shell opens, the policy proxy (3128) and listeners bound to one
other interface are not offered. osh stops its forwards when the port closes or the shell closes.

`Port forwards (n)` in the `Ctrl-]` menu of a shell works at any time, without waiting for a
prompt: it lists the forwards osh runs for the sandbox (`Stop forwarding localhost:N`), the ports
now listening there that are not forwarded (`Forward port N`), and `Forward another port...`,
which asks for a port number.
Prompts follow the same rule as blocked requests: a sandbox's offers wait until its shell has focus.

### CPU, memory and disk use

The status bar of a shell shows the sandbox's current use before `Ctrl-] menu`, as
`cpu 12%  mem 1.1/2.0 GiB  disk 3.2/20 GiB`; the `usage` line in the Sandboxes tab's details
shows the same for the selected sandbox while it is Ready. A figure turns yellow from 80% and
red from 95%. On a narrow screen the figures shrink to percentages, then the last ones are left
out. Nothing has to be installed in the sandbox: every 5 seconds osh runs one read-only
`sh -c` through `openshell sandbox exec` that reads `/proc/stat`, `/proc/meminfo` and
`df -Pk /sandbox /` (busybox images work too); whatever cannot be read is left out, and after
two failed reads the figures disappear and osh asks less often. Only the sandbox in view is
read, one read at a time, and nothing is read on the other tabs, in the log viewer, or for a
sandbox that is not Ready.

The totals are what the sandbox's kernel reports, not limits of that sandbox: on the vm gateway
every sandbox is a microVM of the gateway's one size (`V` on the Gateways tab); on docker and
podman they are the machine's (or its VM's), shared by all sandboxes. The details say which.

### Selection and copy

Drag with the left button to select text in a shell (hold `Shift` when the
program uses the mouse). Releasing copies it through the terminal (OSC 52;
under tmux that needs `set -g set-clipboard on`) and `pbcopy` on macOS, and
the status bar shows `copied N chars`. The selection stays on its text while
you scroll (wheel, `Shift-PgUp`) or new output arrives, so it can span more
than one screen; text dropped from the scrollback drops it. `Esc`, typing or a
click clears it.

### Clipboard between host and sandbox

**Sandbox to host.** When a program in the focused shell copies text (OSC 52,
as Claude Code does), osh puts it on the host clipboard the same way a drag
does and shows `sandbox copied N chars`. Only plain text up to 1 MiB from the
shell in front is taken; clipboard reads and background shells are ignored.
A program in the sandbox can overwrite your clipboard this way, so check what
you paste into a host terminal.

**Host to sandbox (images).** `Ctrl-V` in a shell with an image on the host
clipboard (a screenshot, say) uploads it as a PNG to `~/.osh-paste/` in the
sandbox and types its path, which Claude Code and other agents that take image
paths attach as an image. With no image on the clipboard, `Ctrl-V` goes to the
shell as usual. The clipboard is read only when you press it, images over
20 MiB are refused, the host copy lives in a private temp directory only for
the upload, and the sandbox copies are deleted when the last shell for that
sandbox closes. The host needs `pngpaste` (macOS; `osh setup` installs it),
`wl-paste` (Wayland) or `xclip` (X11).

## Gateways

A gateway is where sandboxes run, and each is named after its type: `openshell-vm`,
`openshell-docker`, `openshell-podman`. You can have several side by side, on
macOS and on Linux. The first one you create is the **main** gateway (port 17670, the
one the CLI uses by default); the others get the next free ports (17671 and up). Each gateway also uses the port +10 (health) and +20 (metrics).

| Type | What it is | Needs |
| --- | --- | --- |
| VM | each sandbox in its own microVM; strongest isolation, fixed size per VM | macOS: `e2fsprogs`. Linux: `/dev/kvm` usable by your user (osh adds you to the `kvm` group and asks for a new login) and `e2fsprogs`; unavailable, with the reason, where there is no KVM |
| Docker | sandboxes as containers; honours per-sandbox CPU/memory | Linux: Docker Engine, the `docker` service, your user in the `docker` group (new login). macOS: Colima (installed and started) or Docker Desktop (you start it; untested) |
| Podman | like Docker, daemonless and rootless | Linux: `podman` and its user `podman.socket`. macOS: `podman` and a Podman machine (created and started) |

The Gateways tab lists them with their type and port. `a` adds one (the same screen,
showing only the types you do not have), `x` removes one osh created, `d` wipes one.
The main gateway cannot be removed while others exist. A gateway you had before osh
managed it (for example `openshell` or `openshell-docker` from an older setup) is left
exactly as it is: it is listed, can be selected and wiped, but osh will not rename,
reconfigure or remove it. One repair is the exception: the `openshell-docker` launchd agent an
older `just gateway-docker` set up runs a script osh no longer ships, so `osh setup`, `osh upgrade`
and `osh gateway-docker` point it at `osh gateway-service docker` (same config, database and
logs) and start it again; any osh launchd agent whose program is gone is repaired the same way.

osh keeps each gateway's config in `~/.local/share/osh/gateways/NAME.toml` (edit it with `e` on
the Gateways tab; your changes are kept, and `R` restarts the gateway with them). The main gateway on Linux, and the VM main on macOS, use OpenShell's own
`gateway.toml` instead: osh rewrites it when it differs from what it would write and keeps the
previous copy next to it as `gateway.toml.osh-bak` (then `.osh-bak.1`, `.2`, never overwriting
an earlier one). osh remembers the ones it made in `gateways.json` there. Extras run as
a systemd user unit `osh-gateway-NAME` (Linux) or a launchd agent (macOS); the main runs as
OpenShell's own service (on macOS a Docker or Podman main runs as its own launchd agent
instead of the Homebrew service). `l` on the Gateways tab follows a gateway's service log inside
osh (the journal of `openshell-gateway` or `osh-gateway-NAME` on Linux; the launchd agent's or
Homebrew's log files on macOS), also while the gateway is down; the status line then names `R`
to start it. A VM gateway has no per-sandbox CPU or memory limits (the create flow says so instead
of asking): `V` sets the size of every microVM it starts (`vcpus` and `mem_mib` in its config,
default 2 vCPUs and 2048 MiB; kept in `vm-size.toml` in the data folder) and restarts it. Providers and
profiles are per gateway. The Podman and VM gateways have only been tested up to a
connected gateway on Linux, never booting a real microVM, and nothing here has run
on a real Linux desktop.

## Claude Code provider

1. In `osh`, Providers, `n`, pick `claude-code`, then `Generate a new token` (osh runs
   `claude setup-token` and asks you to paste what it prints) or `Paste an existing token`.
2. Create a sandbox with that provider and attach.

The real token stays outside the sandbox; only `api.anthropic.com` is
allowed. Tokens expire and are not refreshed: use `u` in Providers, which always asks for the
new token (an exported `CLAUDE_CODE_OAUTH_TOKEN` is not reused there).

## Skills and plugins in a sandbox

In `osh`, Sandboxes, select a sandbox and press `K`: pick the agent
(`claude-code`, `pi` or `both`), mark the items, and confirm. The TUI checks
the sandbox's network policy first and lists any missing access. Items are
reinstalled from their sources (`npx skills`, `claude plugin install`,
`pi install`, graphify from PyPI); only your own skills, `CLAUDE.md` and your host `tmux.conf`
(to `~/.tmux.conf` in the sandbox, so its tmux has your prefix and bindings) are
uploaded, after a secret scan (findings stop the upload: osh lists each file, rule and line, and
offers to go on without the flagged items). The OpenShell skills
and the language-server plugins are left out. Versions are pinned: the `skills`
CLI to `SKILLS_CLI` in `tui/core/src/agents.rs`, graphify to the host's version, and
superpowers for pi to the commit installed on the host.

If the sandbox's policy blocks an install, `K` offers to create (if needed) and attach the anonymous profiles that grant the access, then checks again. The profiles are: `npm`, `pypi`
(graphify) and `claude-marketplace` (read-only github.com for plugins, `npx
skills` and `pi install`). You can also create them from the Providers tab. Preview the list
with `osh sync-agents --dry-run`.

For scripts, `osh sync-agents --apply SANDBOX [--agent claude-code|pi|both] [--only ID,ID]
[--gateway NAME] [--home DIR]` runs the same installs without asking anything and prints one
JSON object on stdout. `--home` gives the sandbox's `$HOME` (otherwise the sandbox is asked). It
installs the default items (or `--only`), skips uploads the secret scan flagged, and stops at the
first failed step. The repo memory (`context:memory`, the notes of the checkout osh runs in) is
left out unless `--only` names it. A scan finding that belongs to no item fails the apply
(`failed_step` index 0, label `secret scan`) before anything is uploaded. It checks the policy first and, when access is missing,
changes nothing (no profile is attached or generated: use `--preflight` and `--gen-profile`).
Running it again is safe. Keys: `sandbox`, `status` (`applied`, `nothing`, `policy`, `failed`,
`no-sandbox`), `applied` (item ids), `skipped` (`[{"id","reason"}]`, reason `secret-scan` or
`host-only`), `missing`, `unfixed` (`[{"host","binary"}]`), `fixes` (profile ids),
`secret_fixes` (`[{"profile","keys"}]`), `failed_step` (`null` or `{"index","label","status",
"tail"}`; `index` counts from 1, and is 0 when the setup or the policy could not be read) and
`scan` (`clean`, `flagged`, or `skipped` when gitleaks is missing; the apply goes on). Exit
codes: 0 applied or nothing to do, 1 failed, 2 usage error, 3 policy blocks an install, 4 no such
sandbox.

Opt-in profiles, attached on purpose from the Providers tab (never by `K`):
`rust` (cargo and rustup: both the launcher in `~/.cargo/bin` and the real toolchain
binaries, crates.io, rust-lang.org, git dependencies), `go` (module proxy and checksum
database), `js` (npm, pnpm, yarn, bun; same registry shape as `npm`, so both attach
together). A blocked-request prompt offers
`rust` or `go` when the blocked host is one of theirs and no ordinary profile covers it.

Toolchain hosts: `toolchains.toml` in the data directory (edit it inside osh: `Edit toolchains.toml`
in the palette or in either toolchain picker, see [Editing files](#editing-files)) lists exact hosts, in groups, that every
new sandbox may read from its first command (GET/HEAD/OPTIONS by any program, so installs do not
fail once per host). `github`, `go`, `rust`, `zig`, `node` and `python` are on; `gitlab-codeberg`,
`java`, `ruby`, `php`, `dotnet`, `elixir` and `playwright` are off. Edit the file to switch a group
(`[java]` then `enabled = true`), add hosts, or move a git host to `git_hosts` (adds the `POST /**/git-upload-pack` that
clone and fetch need; pushes stay denied). osh keeps your edits. The list goes into the
`--policy` file given to `sandbox create`, inside the `network_policies` block of `sandbox-policy.yaml`
when you added one there (a one-line block cannot be added to: the create question says the hosts were
left out, and why). The file is global: its groups, hosts and
`enabled` flags are the list and the defaults for ALL new sandboxes. A picker's marks are per sandbox:
they change only the sandbox in its title. Creating a sandbox asks which groups it may read from
(`Toolchain hosts for the new sandbox only`; marks start at the file's defaults, which carry a `(default)` tag; the
line `Save this choice as the default for ALL new sandboxes` writes the marks back to the file, so
defaults can be switched without leaving `osh`; the line after it, `Edit the toolchain list and defaults`, opens the
file in your editor (or the built-in one) and brings the picker back; after a save the status line says
what the defaults for new sandboxes now are). Hosts that are not exact
names (wildcards, addresses) are refused by the file's check and named in the status line. When the file is not
valid TOML or has no group, both pickers say why and offer the editor (a new sandbox can also go on
without the list). For a running sandbox use `Open the toolchain
hosts` in the `Ctrl-]` menu (`Toolchain hosts for sandbox NAME only`): it asks which groups, opens the marked ones
and closes the unmarked ones that were open, with `policy update` (never `policy set`, which would
drop rules you allowed since). Every host gets its own rule, `osh_tc_HOST` (dots become `_`), at creation and
when opened later, so closing a host is `--remove-rule` of exactly that rule. Its marks start at what that sandbox already has, not at the defaults:
osh records the groups of each sandbox it creates and of every apply in `sandbox-toolchains.json` in the
data directory (keyed by gateway and sandbox; entries of sandboxes the gateway no longer has are dropped
when it is read), marks them and tags them `(open here)`. A sandbox with no record (made outside this osh,
or before the record) shows `open here: unknown` and nothing marked, so nothing is closed there. Unmarking
an open group tags it `(closes)`. On apply osh reads the sandbox's policy (`policy get --full -o json`,
read-only) and removes only rules it made (`osh_tc_*`; never a provider's `_provider_*` rule, your own rules, or
the `allow_HOST_443` rules an older osh added). A host that a group which stays marked also lists stays open.
The report names each host that closed, each that stays open and why (another marked group needs it; a
provider's or your own rule still allows it, which osh leaves alone), and each that failed; the record
drops only the groups that really closed. OpenShell's `--remove-endpoint` is not used: it takes the host
out of every rule of the sandbox, your own included. Sandboxes made by an older osh hold the hosts of all
their groups in one rule (`osh_toolchains`, and `osh_toolchains_git` for git hosts): osh removes that rule
only when every host in it closes (unmark every group), because removing it would close the groups that
stay; until then its groups show `(stays open: older osh rule)` once a close found them there. Some entries are wide on purpose: `storage.googleapis.com` reaches
any Google Cloud Storage bucket and the `githubusercontent.com` hosts serve anyone's files, but
Go modules and GitHub releases cannot be fetched without them. Where a provider profile defines
the same host, the list narrows it to read-only for that host. `registry.npmjs.org` carries the npm profile's `allow_encoded_slash` setting in the creation policy (a mismatch makes OpenShell reject the provider attach); `policy update` cannot set it, so `Open the toolchain hosts` skips that host: attach the `npm` or `js` profile, or answer the prompt.

For open-ended research ("any website") there is no profile, because OpenShell refuses `*`
hosts. Instead, when `curl` or Claude Code is blocked on a web host (ports 80/443), the prompt
offers "Allow web reads ... until the session ends, no more prompts". The same prompt offers
"by any program ... always": every program, HTTP ports 80/443, read-only, and the whole registrable domain of the blocked host with its subdomains at once (`dl.google.com` opens `google.com` and `**.google.com`; if OpenShell refuses that, osh allows the exact host), kept for that sandbox
only in `~/.local/state/osh/auto_any` (the prompt then offers "Stop auto-allowing" for it). From then on, until that
sandbox's shell closes, osh answers every such denial for those two programs with the same
read-only allow you would have picked (one `policy update` at a time, no popups). The first
request to each new host still fails once; the retry works. Reads can carry data out in a URL,
so use it only in a sandbox without secrets worth stealing. Other programs and write methods
still ask.

When access is missing, `K` offers either the built-in profiles above or a
generated one (from the command line: `osh sync-agents --gen-profile`): a profile that grants only
the hosts and programs still missing (no credential), shows you a summary,
asks for a name (default `install-<sandbox>`), then imports it, creates the
provider and attaches it. After the installs it offers to detach and delete
it, since the network is only needed while installing. This also avoids the
attach conflicts between built-in profiles; if an attach still fails, it is
removed again instead of left on the gateway.

Profiles that need a secret (for example `github`, for private skill sources)
are offered the same way. For a GitHub token, `osh` offers to read it from
`gh auth token` on the host (never shown, never on a command line), or you can
paste one (hidden; use a fine-grained, read-only token from
github.com/settings/personal-access-tokens/new). Tokens exported in the shell
that started `osh` are used without asking. As with Docker Sandboxes, the
real secret stays on the host. The gateway refuses to attach a provider whose
endpoints it cannot merge with those already attached: a credentialed endpoint
(`github` injects its token on `github.com` and `api.github.com`) next to a
profile that allows the same host uninspected, or two inspected (`rest`)
entries for one host that differ in `enforcement` or `allow_encoded_slash`.
`pypi` therefore gives `github.com` and `api.github.com` the same inspected
shape as `github`, so the two attach together (re-import `pypi` on gateways
that have the old one). When an attach is refused during `K`, osh lists the
attached providers and offers to detach one and try again.

The installs run in your terminal and stop at the first failing step. osh then
says which step failed and shows the end of its output (recorded with
`script`, so the steps keep a real terminal). When that output reads like
GitHub refusing access (a private repository: `Repository not found`,
`could not read Username`, `Authentication failed`), it offers to create or
attach the `github` provider and run the installs again from that step. The
policy check cannot predict this: it is not a network block.

### GitHub read/write access to a repo

When a new sandbox shares a folder (`n`, "Share a host folder?") whose `origin`
is a GitHub repository, the wizard asks about GitHub access to it: none,
read-only (the `github` provider), an existing repo provider, or read and
write with a new fine-grained token. For read/write osh shows the steps and
opens GitHub's token page with the owner, a 30 day expiry and the permissions
(Contents, Pull requests and Workflows: Read and write) filled in. GitHub cannot
preselect the repository, so the steps tell you to choose "Only select
repositories" and pick it (Workflows is needed to push
`.github/workflows`; an organization may have to approve the token first). Paste the token (hidden);
osh checks it can see the repo before using it.

osh then imports a profile `gh-<owner>-<repo>`: the `github` profile's read
access plus `POST .../<owner>/<repo>.git/git-receive-pack`, so pushes reach
that repo only. The token lives in a provider created from it: `github-<sandbox>-<repo>`
for one sandbox, or `github-<repo>` when you pick "shared by sandboxes" (also
`n` on the Providers tab, "Git repo, read/write"; attach it to other
sandboxes with `a` or pick it in the wizard). A sandbox's own provider is deleted
with the sandbox, and osh then offers to open GitHub's token list and names the token to delete there
(GitHub has no API for that); a shared one stays until you delete it. When a sandbox
is created through the MCP server and its own provider is already there (left over from a
sandbox deleted outside osh), osh renews that provider's token and reuses it instead of failing.

Tokens expire after 30 days. The Providers tab shows the repo and time left
(yellow in the last 7 days), and a yellow banner under the tabs names the
soonest token to expire (or already expired) on every tab. Renew with `u` on
the provider, or `t` on a sandbox: osh shows the steps again and swaps the new
token in, then offers to restart the running sandboxes that have the provider
attached (stop and start: running programs end and `/tmp` is cleared, files in
`/sandbox` are kept), since programs already running keep the old token. The expiry is
kept in `~/.local/state/osh/tokens`; the token itself never touches argv or
that file. Shells opened by osh set `GIT_CONFIG_*` variables: `git@github.com:`
remotes use HTTPS, because the provider only reaches `github.com:443`, and a
credential helper gives git the provider's token as `x-access-token:<token>`
(GitHub accepts Basic auth for git, not Bearer; the gateway swaps the real
secret in). Without the helper git sends no credentials and fails with `could
not read Username`. The repo's `.git/config` on the host is not changed, and
programs that did not start in an osh shell (for example another `exec`) do not
get this setup.

### Repo access per git provider

When the shared folder's `origin` is on another host than `github.com` (https,
ssh or `git@HOST:` form), the wizard asks once "Which git provider hosts
HOST?": GitHub, GitLab, Bitbucket, Forgejo, or "None / other (no repo
access)". The likely one is first (`gitlab.com` GitLab, `bitbucket.org`
Bitbucket, `codeberg.org` Forgejo, else GitHub). The answer, "none" included,
is kept per host in `~/.local/state/osh/git-hosts` (with the remote's ssh port,
when not 22), so it is never asked again; hosts an earlier osh remembered as
Forgejo in `forgejo-hosts` still count as Forgejo, and hosts answered "no"
there are asked again. Bitbucket on `bitbucket.org` is Bitbucket Cloud; on any
other host it is Bitbucket Data Center. GitHub is supported on `github.com`
only.

Then come the same choices as for GitHub: none, read-only where osh ships a
read-only profile (`github`, `forgejo`, with the host filled in; GitLab and
Bitbucket have none), an existing provider of the repo's profile, or read and
write with a token for this sandbox or one shared by sandboxes. On the
Providers tab, `n`, "Git repo, read/write" takes `OWNER/REPO` (GitHub) or
`HOST/PATH` as in the clone URL, and asks a new host's provider the same way.

| Provider | Token | Where osh sends you | Permissions | Expiry | Caveats |
| --- | --- | --- | --- | --- | --- |
| GitHub | fine-grained personal access token | prefilled `github.com/settings/personal-access-tokens/new` | Contents, Pull requests, Workflows: read and write; only the selected repo | 30 days, tracked | an organization may have to approve it |
| GitLab (any host) | project access token, role Developer | `https://HOST/GROUP/.../REPO/-/settings/access_tokens` (name and scopes in the URL; the steps do not rely on it) | `api` (merge requests need it) | 30 days, tracked | on gitlab.com project tokens need Premium or Ultimate; on Free use a personal access token with the same scope, which reaches every project your account can |
| Bitbucket Cloud | repository access token | `https://bitbucket.org/WS/REPO/admin/access-tokens` (Repository settings > Security > Access tokens) | Repositories: Read, Write | 30 days if the workspace lets you choose; tracked as 30 days | app passwords no longer work |
| Bitbucket Data Center | repository HTTP access token | `https://HOST/projects/PROJ/repos/REPO/settings`, then HTTP access tokens | Repository write | 30 days if offered; tracked as 30 days | https on port 443 with no context path only: `https://HOST/scm/PROJ/REPO` or `ssh://git@HOST:PORT/PROJ/REPO` |
| Forgejo | access token | `https://HOST/user/settings/applications/tokens/new` | Specific repositories: the repo; scope `write:repository` | none, not tracked | delete it yourself when no sandbox needs it |

osh checks a pasted token with a read-only GET before using it (GitLab
`/api/v4/projects/<encoded path>` with `PRIVATE-TOKEN`, Bitbucket Cloud
`api.bitbucket.org/2.0/repositories/WS/REPO`, Data Center
`/rest/api/1.0/projects/PROJ/repos/REPO`, Forgejo `/api/v1/repos/OWNER/REPO`,
all others as bearer; the token goes through a private header file, never
argv). Read/write imports a profile `gl-`, `bb-` or `fj-<host>-<owner>-<repo>`:
API reads (Bitbucket Cloud on `api.bitbucket.org`, read-only), git clone and
fetch, and `POST .../git-receive-pack` for that repo only (under `/scm/` on
Data Center), for `git` and `curl` only. On every forge the profile lets the sandbox (`git`, `curl`, and `gh` on GitHub) make every API
write under that repo's own API path, with any method: GitHub `/repos/O/R/`, Forgejo `/api/v1/repos/O/R/`,
GitLab `/api/v4/projects/<encoded path>/` (the endpoint sets `allow_encoded_slash`, which the proxy needs for `%2F`), Bitbucket Cloud `/2.0/repositories/WS/R/`, Data Center
`/rest/api/1.0/projects/P/repos/R/`, plus GraphQL on GitHub. The access token is the limit: the forge
refuses what its permissions do not cover (issues, with the prefilled GitHub ones), and no other repo is
reachable. `osh repo-profile URL [github|gitlab|bitbucket|forgejo]` prints
the profile a grant would import (read-only). A grant made before this existed keeps its old profile until it is
made again. Providers are `gitlab-`,
`bitbucket-` or `forgejo-<sandbox>-<repo>`, or `...-<repo>` when shared, with
the token in `GITLAB_TOKEN`, `BITBUCKET_TOKEN` or `FORGEJO_TOKEN`. GitLab and
Bitbucket tokens are tracked and renewed like GitHub's (`u`, `t`, banner).
Deleting a sandbox removes its own repo provider and names the token and the
page to delete it on.

Shells opened by osh also rewrite ssh remotes of every remembered GitLab,
Bitbucket and Forgejo host to https (Data Center `ssh://git@HOST:PORT/` to
`https://HOST/scm/`) and add a credential helper per host that gives git the
token placeholder with the username the provider expects (`oauth2` for GitLab
and Forgejo, `x-token-auth` for Bitbucket). Only GitHub's git-over-HTTPS path
has been tested through the gateway; GitLab, Bitbucket and Forgejo follow their
documentation and are untested against live services.

## Settings

Every general osh setting lives in one file, `osh.toml` in the data folder, and nothing is hidden: each setting is listed there with a description and its default, commented out. Change one by removing the `#` in front of it, or let osh edit it and keep your comments:

- `osh config` lists every setting with its value, where the value comes from (`default`, `file`, or `env`), the default, the environment variable that can override it, and what it does (`--json` for programs). `osh config get KEY`, `set KEY VALUE`, `unset KEY` (back to the default), `path` and `edit` (opens the file in your editor).
- `c` in the dashboard (or `Settings` in the command palette) shows the same list: `Enter` changes the selected setting (a switch flips, a choice cycles, a number or list asks for the value), `r` puts it back to its default, `e` opens `osh.toml` in your editor (or the built-in one, per `general.editor`), `/` filters by name or description. A setting that needs a restart says `applies after restart` until you restart osh.
- The first match wins: an environment variable (when the setting has one) over `osh.toml` over the default. A setting an environment variable is deciding right now cannot be changed from `osh config` or the screen; the message names the variable. The variables only push in one direction, as shown in the table: `OSH_TMUX_PASSTHROUGH=0` forces the tmux keys off and `OSH_MCP_ALLOW_SHARE=1` forces sharing on; any other value leaves the file in charge.
- A wrong value (a number out of range, the wrong type) is shown with its line and the setting keeps its default (a file that is not valid TOML also gets the column); a file that is not valid TOML keeps the last good values in a running dashboard. Saving `osh.toml` in the editor runs the same check.
- Lists are typed as one text: paths separated by `:` like `PATH` (so a path may contain a comma), names separated by `,`.
- Where osh keeps its files is not a setting (the file lives there): `OSH_DIR`, else `$XDG_DATA_HOME/osh`, else `~/.local/share/osh`.
- `editor-mode` and `.tmux-passthrough-off`, which older versions kept in the data folder, are moved into `osh.toml` the first time it is read.

Other configuration keeps its own file and editor: `toolchains.toml`, `sandbox-policy.yaml`, the gateway configs, provider profiles and Dockerfiles (see `Data files` in the palette; the Settings screen links to them).

| Setting | Type | Default | Takes effect | Environment variable | What it does |
| --- | --- | --- | --- | --- | --- |
| `general.editor` | `auto`, `own`, `builtin` | `"auto"` | live | none | Which editor the edit actions use: `auto` (yours when found, else the built-in one), `own` (always yours), `builtin`. |
| `shell.tmux_keys` | bool | `true` | live | `OSH_TMUX_PASSTHROUGH` | Pass the host tmux keys into sandbox shells. The variable set to `0` forces this off. |
| `refresh.gateway_secs` | 1 to 60 seconds | `2` | live | none | How often gateway, sandbox and provider state is read. |
| `refresh.ports_secs` | 1 to 60 seconds | `3` | live | none | How often the sandbox in view is asked for listening ports. |
| `refresh.usage_secs` | 1 to 300 seconds | `5` | live | none | How often the CPU, memory and disk meter reads. |
| `refresh.usage_max_backoff_secs` | 5 to 600 seconds | `40` | live | none | Longest wait after meter reads keep failing (never below `refresh.usage_secs`). |
| `refresh.alerts_secs` | 1 to 60 seconds | `4` | restart | none | How often shared folders are scanned for risky or changed files. |
| `alerts.settle_secs` | 0 to 3600 seconds | `60` | live | none | After an allow, repeats of the same denial within this time count as in flight, not a new request. |
| `ui.toast_secs` | 1 to 60 seconds | `5` | live | none | How long an alert toast stays on screen. |
| `ui.status_secs` | 1 to 120 seconds | `6` | live | none | How long a status message shows over a shell. |
| `ui.status_allowed_secs` | 1 to 300 seconds | `20` | live | none | How long an `Allowed ...` message shows (the cue to retry the blocked request). |
| `mcp.allow_share` | bool | `false` | next request (osh mcp over stdio: restart) | `OSH_MCP_ALLOW_SHARE` | Let agents mount host folders through `osh mcp`. The variable set to `1` forces this on. |
| `mcp.share_roots` | list of absolute paths | `[]` | next request (osh mcp over stdio: restart) | `OSH_MCP_SHARE_ROOT` | Folders agents may share from. The variable (separated like `PATH`) replaces the list. |
| `mcp.repo_vars` | list of variable names | `[]` | next request (osh mcp over stdio: restart) | `OSH_MCP_REPO_VARS` | Variables agents may name as a git credential. The variable (comma-separated) replaces the list. |
| `mcp.server_bind` | IP address | `"127.0.0.1"` | restart of osh mcp | none | The address `osh mcp serve` listens on. Anything but a loopback address (`127.0.0.1`, `::1`) can be reached from other machines: it is protected by the token and belongs behind a VPN or tunnel. |
| `mcp.server_port` | whole number, 1024 to 65535 | `17800` | restart of osh mcp | none | The port `osh mcp serve` listens on. |
| `mcp.server_gateway` | gateway name, or empty | `""` | next request (osh mcp over stdio: restart) | none | The gateway the MCP server uses when a call names none. Empty means OpenShell's active gateway. |
| `mcp.client_idle_secs` | seconds, 10 to 86400 | `600` | live | none | How long a client may stay silent before the MCP server stops listing it as connected. |
| `mcp.job_max_secs` | seconds, 0 to 604800 | `14400` | next request (osh mcp over stdio: restart) | none | The longest a background job may run before it is ended; `0` means no limit. A caller's `max_secs` can lower it, never raise it. |

## Development and agents

`AGENTS.md` (also `CLAUDE.md`, a symlink) tells coding agents how to build,
test and change the repo. For humans: `just doctor` checks the prerequisites,
`just check` runs format, clippy and tests (needs only `cargo` and Zig 0.15),
and a bare `just` lists the recipes. Both build on macOS and Linux (Zig 0.15 on
PATH, or `brew install zig@0.15` with Homebrew or Linuxbrew). The Linux
install, uninstall and gateway-reset paths follow OpenShell's packaged systemd
service. `just test-sandbox` runs the real-Linux machine below, which also drives the dashboard key by key in a
pseudo-terminal (`tests/e2e`: every key in the footer has a scenario, listed in `tests/e2e/actions.txt`), and, in it only, creates a sandbox and checks a
terminal, tmux and writes work. `just test-linux` checks them in Docker (Debian, Ubuntu, Fedora, Arch) with real
package installs and stubbed OpenShell and systemd, and `just test-linux-real
podman|docker|vm` in a systemd container with nothing stubbed (vm needs /dev/kvm
on the Docker host and is skipped without it); they have not run on a real Linux
host. `just test-macos` runs the macOS paths on a Mac against recording stand-ins
for Homebrew, launchd, Colima and Podman without changing the Mac, and
`just test-release` runs the release workflow's Linux jobs with act.
`just check-gateway-limits [vX.Y.Z]` (default: the pinned release) compares the gateway limits osh checks before a create or
an `exec` with OpenShell's source for that release (default: the latest). On a Mac,
with disposable VMs that are deleted afterwards: `just test-linux-kvm` runs the
VM gateway scenario on real KVM (a separate Colima instance with nested
virtualization, M3 or later; its sandbox checks show as KNOWN-FAIL while OpenShell
bug [#4014](https://github.com/ai-openshell/openshell/issues/4014) stops every microVM
sandbox at start), `just test-macos-vm` runs real Homebrew,
`brew services` and launchd in a Tart macOS VM clone, and
`just test-macos-runtimes` runs osh's real Colima and Podman machine steps in a
throwaway HOME, leaving your own Colima untouched. Docker Desktop is not tested.

## Headless use and MCP

Everything below runs without the dashboard, for scripts and agents. Each command prints one JSON line on stdout.

```
osh sandbox list [--gateway G]
osh sandbox create --spec FILE|- [--gateway G] [--dry-run] [--allow-share]
osh sandbox delete NAME [--gateway G]
osh sandbox exec NAME [--gateway G] -- CMD...
osh apply -f FILE|- [--gateway G] [--allow-share]
osh mcp [--gateway G]
```

`-` reads the spec from stdin. Without `--gateway`, the OpenShell CLI's active gateway is used.

### The sandbox spec

A spec is a JSON object; unknown fields and wrong types are refused. Only `name` is required.

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | string | 1 to 19 lowercase letters, digits or single `-` (no `--`), starting and ending with a letter or digit: the gateway refuses anything else |
| `image` | string | Sandbox image; a tag built from one of the Dockerfiles is built first when it does not exist yet (an outdated image is not rebuilt headless; rebuild it from the dashboard's Images tab), any other value is passed to `openshell` unchanged (`--from`) |
| `providers` | array of strings | Provider names to attach; at most 32, counting the one a `repo` grant adds |
| `cpu`, `memory` | string | For example `"2"` and `"4Gi"` |
| `command` | string | Run once, then the sandbox is deleted: the sandbox runs `sh -c COMMAND` and is removed when it exits (`--no-keep`). Its output is not returned, and a repo provider made for it is removed afterwards. Leave it out for a sandbox that stays up for `exec` |
| `toolchains` | array of strings | Toolchain groups whose hosts the policy opens (`[]` opens none); left out, the saved default applies |
| `share` | object `{path, rw}` | Host folder to mount; `path` must be an absolute path of an existing directory with a folder name, `rw` is a boolean, default false. Symlinks are resolved and the real folder is what gets mounted. Refused when the gateway's driver is not `vm`, `docker` or `podman` (or is unknown); see [Sharing a host folder](#sharing-a-host-folder) for risky folders |
| `repo` | object `{url, env_var}` | Read/write access to one git repo; `env_var` is the NAME of an environment variable that holds the access key, never the key itself. `url` must be on github.com, gitlab.com or bitbucket.org here (the dashboard also supports Forgejo) |

```json
{
  "name": "w1",
  "image": "osh-base:latest",
  "providers": ["npm"],
  "cpu": "2",
  "memory": "4Gi",
  "toolchains": ["rust"],
  "share": {"path": "/home/me/project", "rw": false},
  "repo": {"url": "https://github.com/o/r", "env_var": "FORGE_ACCESS"}
}
```

The `repo` variable must be set in the environment of the process that runs `osh` (or `osh mcp`); the variable named by `env_var` must be set and non-empty, also with `--dry-run`; a name containing `=` or NUL, or a value that is not valid UTF-8, is refused. It travels through the environment, never through argv, and `--dry-run` shows no secret. Over MCP, `env_var` must also be one of the names the operator lists in `OSH_MCP_REPO_VARS` (see [MCP server](#mcp-server)). Errors show `repo.url` without any user info, query or fragment.

### Output and exit codes

- Success: one JSON line on stdout, exit 0. `list` gives `[{"name","phase","created"}]`; `create` gives `{"name","phase"}` (plus `"note"` when the policy or a risky share needs one), or with `--dry-run` `{"name","steps":[{"prog","args"}]}` and nothing is created (the `--policy` path in those steps names a file that has already been removed again); `delete` gives `{"name","deleted":true}` and also removes the repo provider osh made for that sandbox, or `{"name","deleted":false,"already_gone":true}` when the sandbox is not listed any more (a one-shot `command` sandbox deletes itself), still removing its repo providers; `apply` gives `{"action":"created"|"unchanged","name"}` (plus the create's `"note"`).
- Failure: `{"ok":false,"error":"..."}` on stdout, exit 1.
- Usage errors (bad flags) print the usage on stderr, exit 2.
- `sandbox exec` prints `{"exit_code","stdout","stderr"}` and then exits with the same code. The code is that of the `openshell sandbox exec` process: normally the command's own, but a missing sandbox or an `openshell` error also gives `{"exit_code":N,...}` and exit N rather than `{"ok":false,...}`. Only a failure to start `openshell` (or a bad name, an empty command, a command over the gateway's limits or a gateway name starting with `-`) gives the `ok:false` form.

`apply` creates the sandbox when none of that name exists. An existing name returns `unchanged` and is left as it is: there is no reconcile of image, providers or any other field.

### Sharing a host folder

`share` mounts a host path, so it is off by default. On the command line, pass `--allow-share` to `create` or `apply`. Over MCP there is no flag and no tool argument: only the operator can enable it, by setting `OSH_MCP_ALLOW_SHARE=1` in the environment of the `osh mcp` process, and must also list the folders shares may come from in `OSH_MCP_SHARE_ROOT`: absolute paths of existing directories, separated by `:` like `PATH`. A share is accepted only when its resolved path is one of those roots or inside one (whole path components: a root `/work/proj` does not admit `/work/proj-evil`, and a symlink inside a root that points outside is refused). An entry that is not an absolute existing directory is ignored, with one line on stderr naming it; with no valid root, every share is refused, naming `OSH_MCP_SHARE_ROOT`. A spec with `share` is refused otherwise.

The path is resolved through symlinks first. A risky folder (the whole disk, your home folder or a folder that contains it, a secrets or settings folder in it such as `~/.ssh`, `~/.aws` or `~/.config`, or a system folder such as `/etc`, `/var` or `/private`, which on macOS includes `/tmp`) is refused over MCP, naming the folder and why, even inside a share root: this check stays as a second layer behind the roots. On macOS temp folders resolve under `/private`, so they count as system folders and cannot be shared over MCP. On the command line there are no roots, and a risky folder is shared with a `"note"` in the answer naming the risk.

### MCP server

`osh mcp` serves the Model Context Protocol over stdio (newline-delimited JSON-RPC; stdout carries protocol lines only). Tools: `sandbox_list`, `sandbox_create` (`spec`, optional `dry_run`), `sandbox_delete` (`name`), `sandbox_exec` (`name`, `argv` array; returns `exit_code`, `stdout`, `stderr`) and `sandbox_apply` (`spec`); `sandbox_options` (no arguments, read-only) tells an agent what a spec may name: the images, the providers (existing ones, and the shipped profiles that need no credential, which osh creates when a spec names them) and the toolchain groups. A provider that needs a credential (`github`, `claude-code`) is refused with the steps for you: where to get the credential, `osh mcp provider add NAME` (hidden prompt, run in a terminal of your own), and how to remove it (which, like a token, does not revoke it at the service). To replace the credential of a provider that already exists (an expired `claude-code` token, say), run `osh mcp provider update NAME`: it asks with a hidden prompt, or reads one line from stdin when that is not a terminal (`printf %s "$T" | osh mcp provider update claude-code`), passes the value to `openshell provider update` only in its environment, prints only `Updated credentials for NAME` and removes the value from any error. It refuses a provider that is not on the gateway and a profile that needs no credential. There is no MCP tool for it, since the request would carry the value. Claude processes already running keep the old credential until they are started again. Toolchain groups and providers only open network hosts; they install nothing, so a tool the image lacks needs either a user-level install inside the sandbox (no root there) or a new image. `image_guide` (read-only) tells the agent which needs fall on which side (apt packages, compilers and linkers, Rust, native-code builds, browsers and databases need an image; pip, npm, Go and prebuilt binaries at user level do not), how to write a Dockerfile (base `claude-code:latest`, `USER root` then back to `node`, pinned and checksummed downloads, no secrets) and the shipped Dockerfiles as examples. `image_build {name, dockerfile, verify, dry_run}` then builds the Dockerfile the agent wrote: it must paste the full text and the `verify` commands to you first (`dry_run`) and build only after you agree. The runtime's own parser and lint rules check the text first, and after the build each `verify` command runs in the new image with a clean environment, as in a sandbox, which does not apply the Dockerfile's `ENV`; if one fails the image is removed and the agent fixes the Dockerfile before you ever get a sandbox that cannot run its tool. The build runs in an empty folder (nothing of yours can be copied in), `--network=host` and `--security=insecure` are refused, osh's own base images are built first when missing, and an existing image is never overwritten (the one exception is a build cut short: the same name with exactly the same Dockerfile text and no built image builds again, and a second build of a name while one runs is refused); the Dockerfile lands in `images/` and shows in the Images tab. `image_delete {name, remove_dockerfile}` deletes one of those images (only the ones the Images tab lists; any other image is refused, an image a sandbox still runs from is not forced, and a Dockerfile that ships with osh is never removed); the agent is told to use it only when you ask. A kept sandbox with no `image` gets `claude-code:latest` (built on first use, which can take minutes); a throwaway one (`command`) keeps OpenShell's default. On connect the server also sends the agent standing instructions: work only inside sandboxes, call `sandbox_options` first and map a language or tool to a toolchain group, a provider or an image, put folders in `share` and repos in `repo`, and check each works before calling the sandbox ready. Add it to an agent's `.mcp.json`:

```json
{"mcpServers":{"osh":{"command":"osh","args":["mcp"]}}}
```

To move a sandbox's home into a new sandbox of the same name (to change its image, say), a client calls `sandbox_export {name, exec_secs}` and, once the new sandbox exists, `sandbox_import {name, archive, manifest, exec_secs, remove_archive}`. Both run on this machine and block until done; `exec_secs` (1 to 86400, default 600) limits each step in the sandbox. The export is strict, since its caller may delete the sandbox as soon as it answers: GNU tar packs the whole home, and any tar exit but 0 fails it (a file that changed while it was read is exit 1, one that could not be read exit 2); `tar --compare` then checks every packed file against the home and the number of regular files, and of all entries but folders, on both sides must agree, so a file changed or added after its folder was packed fails it too; a file name with a line break, and a device file (a sandbox user cannot make one again), are refused. Ownership is not part of the proof: a file owned by root or by another group in the old home lands as the new sandbox user's, and the new user may have another uid. The scripts ignore the profile's `TAR_OPTIONS` and run under `timeout` in the sandbox, and stage under names unique to each run. The archive is downloaded into `transfers/` in osh's data folder (folder mode 0700, file mode 0600), and its SHA-256, taken in the sandbox, must match the copy here; that SHA-256 is the `manifest`. It is synced to disk before the export answers. The answer's `workspace_in_home` is false when the workspace is outside the home, so it is not in the archive. On any failure no archive is kept, and the staged copy in the sandbox's workspace is removed on every path. The import takes only a file directly in `transfers/`, checks its SHA-256 here and again in the sandbox, unpacks it over the home keeping file modes, and runs `tar --compare` so that every file of the archive must be in the home with the same content; anything else fails with `manifest differs` and keeps the archive. The compare decides, not tar's exit: a repeat over the same home, which cannot rewrite files in the read-only folders the first run made (the Go module cache), still matches. Files only in the new home stay. Only with `remove_archive` and a match is the archive removed. `transfer_remove {name, archive, manifest}` removes one archive on this machine only, with no sandbox work, so it answers at once: `archive` is the file name alone (`NAME-...tar`; a path, a hidden entry, something other than a regular file, or another sandbox's archive is refused), its SHA-256 must equal `manifest` (else `manifest differs` and it is kept), it takes the same per-sandbox lock as the export and import, and the folder is synced after the removal. An archive already gone answers `removed: false` (`the archive is already gone`), so a caller can repeat it, for example after an import matched or after a move that stopped before the delete. One export or import of a sandbox runs at a time (`a transfer of NAME is running`, across `osh mcp` processes too), and a lock in the sandbox (`/tmp/osh-transfer.lock`, the holder's process group and start time) holds while any process of a run whose `osh` was killed still works there (`an earlier transfer is still running in the sandbox`), whatever its `timeout`; a process id reused by a new process does not count, and a lock that cannot be made fails as such. Replies and errors never name a file of the home. Sockets are not files and do not move; system packages do not either (the image carries them). Not kept either: extended attributes, ACLs (Access Control Lists) and file capabilities, mtimes finer than a second, and which files were hard links of one another (each is stored in full). A sparse file is stored in full, so a large one needs that much disk in the sandbox, here and in the new sandbox. The sandbox needs GNU tar, coreutils and findutils, which `claude-code:latest` has.

The operator controls two things through `osh.toml` (`mcp.allow_share`, `mcp.share_roots`, `mcp.repo_vars`; see [Settings](#settings)) or the environment of the `osh mcp` process, never through a tool argument. The environment variables win over the file: `OSH_MCP_ALLOW_SHARE=1` lets specs mount host folders inside the roots listed in `OSH_MCP_SHARE_ROOT` (see above), and `OSH_MCP_REPO_VARS` lists, comma-separated, the variables a spec's `repo.env_var` may name. With `OSH_MCP_REPO_VARS` unset or empty, every repo grant is refused over MCP, so an agent cannot have osh send some other secret of the server's environment to a forge.

`osh mcp serve` serves the same tools over HTTP for a client that is not started by the agent itself, such as a factory app on this machine or across a VPN: `POST /mcp` with a JSON-RPC body, a notification answered `202`. Every request needs `Authorization: Bearer <token>`: `osh mcp token` prints it, and the file it comes from (`mcp-token` in the data folder, owner-only) is read on every request, so replacing it takes effect at once. It listens on `127.0.0.1:17800` unless `mcp.server_bind` and `mcp.server_port` say otherwise; any other address can be reached from other machines, so keep it behind a VPN or a tunnel (osh does no TLS). A request carrying an `Origin` from any site other than this machine or the listening address is refused (a browser page cannot call it), and one address may hold 16 connections at a time. `osh mcp start` installs it as a systemd user unit (Linux) or a launchd agent (macOS) and turns it on, `osh mcp stop` turns it off for good (also after the next login), `osh mcp status` says which, and `osh mcp remove` deletes the service; the MCP tab of the dashboard does the same and lists the clients that called it. A server started by hand (`osh mcp serve` in a terminal) is shown as started outside the service: stop it where it runs. `sandbox_exec` over MCP waits `wait_secs` (default 30, at most 900) for the command. A command that finishes in time returns `exit_code`, `stdout` and `stderr` as before. A slower one returns `{"job": "<id>", "status": "running"}` and keeps running in the sandbox (`wait_secs` 0 returns a job at once, the right choice for long work such as a Claude run). A finished command's reply holds at most 1 MiB of each stream; a longer output comes with `"truncated": true`, the job id and a note to read the rest with `job_output`. Once a job has started, a failure on the way back (the state cannot be read, the output cannot be fetched) is reported with the job id and a `note`, never as an error without the id, so nobody runs the command twice. `job_status` says `running`, `exited` (with `exit_code`), `cancelled` or `lost`; `job_output` returns new `stdout` and `stderr` from byte offsets (the offsets it returned last time; at most 64 KiB of each per call, `more` says whether output remains); `job_cancel` ends the job and every process it started (each signalled by its own pid: a sandbox refuses group signals). A job's calls go to the gateway it was started on (the default gateway's name is recorded at the start, so a later change of the CLI's default does not move it); a `gateway` argument on a job tool is ignored. A job lives in the sandbox (`/tmp/.osh-jobs/<id>/`, started with `setsid`, else `nohup`) and osh keeps a small record of it in `mcp-jobs/` in the data folder, so a restarted server finds it by its id; the record holds the program's name and never its arguments, and is forgotten after a week once the job is finished. `max_secs` ends a job after that many seconds, and `mcp.job_max_secs` (default four hours, `0` for no limit) is the operator's cap that a caller can lower and never raise. Both need `timeout` in the sandbox image to be enforced there; without it the reply carries a note saying so. Job folders in the sandbox older than a week are removed when the next job starts. Every tool takes an optional `gateway` argument naming a gateway osh knows (its registry, as the Gateways tab shows it, plus the older names `openshell` and `openshell-docker` and the server's own default); without it the server uses `mcp.server_gateway`, else OpenShell's active gateway. The argument works over stdio too. The share and repo-variable limits above apply to the HTTP server as well, and are read again for every request.

What an agent reaches through it: `sandbox_exec` and `sandbox_delete` work on every sandbox of the gateway, including ones made in the dashboard, and a spec may attach any provider that exists on the gateway. Give the server a gateway that holds only what agents may use.

#### Give an agent a git token

An agent is never handed a token through a chat and cannot read one through the tools: a spec's `repo.env_var` names a token, and the server reads its value itself. To allow a name, store the token yourself, in a terminal of your own (not in the agent's session):

```sh
osh mcp secret set MILLHOUSE_TOKEN     # asks for the token with a hidden prompt
osh mcp secret list                    # the names stored (never the values)
osh mcp secret remove MILLHOUSE_TOKEN
```

For a sandbox that is already running, ask the agent for access to the repo: `sandbox_repo_grant {name, repo: {url, env_var}}` creates the repo provider from the stored token, attaches it to the running sandbox (no restart, no recreation) and, for GitHub, points the sandbox's git at it. With no stored token it answers with the steps for you, in order: the page that creates a fine-grained token for that repo, the `osh mcp secret set NAME` command to run in a terminal of your own, and how to take the access away again (`sandbox_repo_revoke`, then `osh mcp secret remove NAME`). `sandbox_repo_revoke {name, repo: {url}}` detaches and deletes the provider. **Removing the stored token does not revoke access**: `osh mcp secret remove` deletes only osh's own copy, while the gateway's provider keeps its copy (attached to the sandbox) and the token stays valid on the forge. To cut access fully: 1) `sandbox_repo_revoke` (or delete the sandbox, which drops the provider), 2) delete the token at github.com/settings/personal-access-tokens, 3) `osh mcp secret remove NAME`. The agent is told this, and so is the output of `osh mcp secret remove`.

A refused `share` is answered the same way: the agent gets the two commands to read to you, `osh config set mcp.allow_share true` and `osh config set mcp.share_roots FOLDER`, and that no restart is needed when osh runs as the service (`osh mcp start`); an agent never edits `osh.toml` for you. The token goes to `mcp-secrets/NAME` in the data folder (owner-only, like `mcp-token`; it is not committed and nothing is printed or logged), and storing a name is what allows it, with no restart and no `mcp.repo_vars` entry. A variable in the server's own environment with that name wins over the file, and `mcp.repo_vars` still allows names that come from the environment. Use a fine-grained token limited to the one repository (Contents read, and write if the sandbox must push): an agent that may name a token can attach it to any repository the token reaches. Name it for the repo (`ELYRIA_GITHUB_TOKEN`); any name works, and a bare `GITHUB_TOKEN` is replaced by a suggestion in the agent's steps. The token's expiry is yours to choose on the forge's page (30 days is only what the page pre-fills). A refused `sandbox_create` tells the agent to ask you to run this command; type it yourself rather than pasting a line an agent wrote. A name you stored takes its token from the store only, never from the server's environment, and a share of osh's data folder (or a folder around it) is refused over MCP, since it holds the tokens. The value can also be piped (`printf %s "$T" | osh mcp secret set NAME`), though a pipe from a shell variable is only as private as that variable.

#### Connect Claude Code

Start the server (`just mcp-serve`, or the service: `osh mcp start`), then register it once:

```sh
just mcp-claude-add     # claude mcp add-json osh ... with a headersHelper
```

No token is exported, stored in Claude's config or put on a command line: the entry holds a `headersHelper`, a command Claude Code runs on each connect that prints the `Authorization` header from `osh mcp token`. Claude Code runs a helper only in a folder whose trust dialog you accepted. By hand (with `osh` on the PATH):

```sh
claude mcp add-json osh '{"type":"http","url":"http://127.0.0.1:17800/mcp","headersHelper":"sh -c '\''printf \"{\\\"Authorization\\\":\\\"Bearer %s\\\"}\" \"$(osh mcp token)\"'\''"}'
```

`claude mcp list` shows `osh` as connected, and `/mcp` inside Claude Code lists the fourteen tools. The URL uses `mcp.server_port` (17800 by default). To check that everything works, ask Claude Code, in a throwaway sandbox (replace `mcp-try`):

1. "List the tools the osh MCP server gives you." (the connection and the fourteen tools)
2. "Using osh, create a sandbox named mcp-try, run `uname -a` in it and show me the output." (`sandbox_create`, then a quick `sandbox_exec` that returns its result)
3. "In mcp-try, start a job that prints a line every 2 seconds for 20 seconds and then exits with code 3. Do not wait for it: start it with wait_secs 0, then check on it every few seconds and tell me each new line and the final exit code." (`wait_secs`, `job_status`, `job_output` with offsets)
4. "Start `sleep 600` as a job in mcp-try, cancel it, and confirm it was cancelled." (`job_cancel`)
5. "Run `sleep 30` in mcp-try with max_secs 3 and tell me what happened." (`max_secs`: it ends, exit code 124)
6. While a long job runs, stop the server and start it again, then ask "check on job `<id>` again." (a job survives a restart)
7. "Delete the sandbox mcp-try."

Press `6` in the dashboard meanwhile: the server's address, Claude Code as a client, and the jobs with their state. Claude Code can create, delete and run commands in every sandbox on the server's gateway, so use a throwaway sandbox for a first try; sharing host folders and git credentials stay off unless you enable them (`mcp.allow_share`, `mcp.repo_vars`).

### Limits

- A headless create does not register the read-write share alert and does not upload config files; use the dashboard for those.
- `sandbox exec` has a fixed 600 second timeout.
- The gateway's own limits are checked before anything runs: `image` at most 1024 bytes, `command` at most 32 KiB, and an `exec` (or job) command line at most 1024 arguments of at most 32 KiB each.
- `exec` output is returned whole and not bounded.
- The logic lives in `osh-core` (`tui/core/`), a library crate with no TUI; `cargo test -p osh-core` in `tui/` does not need Zig.

## Setup without the dashboard

Everything above also runs from the dashboard (the wizard, the Gateways tab keys and the palette's
`Resume or repair set-up`, `Upgrade OpenShell`, `Check this machine` and `Uninstall`, which run the
same code after their own question), and from the shell (`osh setup`, `upgrade`, `uninstall`,
`gateway add|remove|restart|vm-size`, `gateway-docker`, `gateway-reset`, `runtime-start`, `install`). The justfile keeps thin developer wrappers for
them (`just install`, `upgrade`, `uninstall`, `gateway-docker`, `tui`) and
`just install-hooks` (below). Run recipes with `just --justfile .justfile <recipe>`.

## Secret and PII hook

`just install-hooks` (once per clone) enables a pre-commit hook that scans the
whole staged snapshot with [Gitleaks](https://github.com/gitleaks/gitleaks)
(`brew install gitleaks`) and refuses `.env` files. Rules live in
`.gitleaks.toml`. A missing scanner or scan error blocks the commit.

## License

[MIT](LICENSE).
