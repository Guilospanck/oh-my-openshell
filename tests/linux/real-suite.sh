#!/usr/bin/env bash
# Runs inside the machine tests/linux/real.sh boots, as user `tester` with sudo. Nothing is stubbed.
#   podman machine: one gateway, openshell-podman (main), plus the VM type reported unavailable.
#   docker machine: two gateways, openshell-docker (main) and openshell-podman (extra), then add,
#                   remove and reset of the extra.
#   vm machine:     one gateway, openshell-vm (main), on /dev/kvm passed in by real.sh: the user joins
#                   the kvm group, logs in again, then the VM gateway answers, resets, uninstalls.
set -uo pipefail

runtime="${1:-podman}"
phase="${2:-}"
fails="${PREV_FAILS:-0}"
pass() { echo "ok   $1"; }
fail() { echo "FAIL $1${2:+: $2}"; fails=$((fails + 1)); }
known=0
known_fail() { echo "KNOWN-FAIL $1 (OpenShell bug ai-openshell/openshell#4014: read /proc/self/status: Permission denied in the microVM guest)"; known=$((known + 1)); }
check() { local name="$1"; shift; if "$@" >/dev/null 2>&1; then pass "$name"; else fail "$name"; fi; }
show_gateway_log() { journalctl --user -u "${1:-openshell-gateway}" --no-pager 2>/dev/null | tail -25; }
connected() { openshell -g "$1" status 2>&1 | grep -q Connected; }
gateway_names() { openshell gateway list -o json 2>/dev/null | grep -oE '"name": ?"[^"]+"' | sed -E 's/.*"([^"]+)"$/\1/'; }
data="$HOME/.local/share/osh"

export PATH="$HOME/.local/bin:$PATH"
log="$HOME/out.log"

echo "== install osh from the local release"
OSH_VERSION=v0.0.0-real OSH_RELEASE_BASE=file:///dist OSH_NO_SETUP=1 sh /repo/install.sh >"$log" 2>&1 \
  && pass "install.sh installs the release" || { fail "install.sh" ; tail -10 "$log"; }
check "osh is on PATH" command -v osh

echo "== doctor before setup"
out="$(osh doctor 2>&1)"; rc=$?
[[ $rc -eq 1 ]] && pass "doctor exits 1 on a bare machine" || fail "doctor exits 1 on a bare machine" "rc=$rc"
grep -q 'MISSING  openshell' <<<"$out" && pass "doctor reports openshell missing" || fail "doctor reports openshell missing" "$out"

case "$runtime" in
  docker) gateways="docker,podman"; main=openshell-docker; extra=openshell-podman ;;
  vm) gateways="vm"; main=openshell-vm; extra="" ;;
  *) gateways="podman"; main=openshell-podman; extra="" ;;
esac
if [[ "$runtime" == vm && "$phase" != after-login ]]; then
  # real.sh only starts a vm run when the host has KVM; make sure it really reached the machine.
  check "/dev/kvm is in the machine" test -c /dev/kvm
  check "the user cannot use it yet (not in the kvm group)" bash -c '! test -w /dev/kvm'
fi

echo "== setup --dry-run plans without changing anything"
out="$(osh setup --gateways "$gateways" --dry-run </dev/null 2>&1)"; rc=$?
[[ $rc -eq 0 ]] && pass "dry-run exits 0" || fail "dry-run exits 0" "rc=$rc"
check "dry-run installed nothing" bash -c '! command -v openshell'
without_yes="$(osh setup --gateways "$gateways" </dev/null 2>&1)"; rc=$?
[[ $rc -ne 0 ]] && grep -q -- '--yes' <<<"$without_yes" && pass "without a terminal or --yes, nothing runs" || fail "setup refuses without a terminal" "rc=$rc"
check "refusing installed nothing" bash -c '! command -v openshell'
if [[ "$runtime" != vm ]]; then
out="$(osh setup --gateways vm --yes </dev/null 2>&1)"; rc=$?
[[ $rc -eq 2 ]] && grep -q '/dev/kvm' <<<"$out" && pass "the VM type is refused with the reason where there is no KVM" || fail "VM refused without KVM" "rc=$rc $out"
fi
out="$(osh setup --gateways lxc --yes </dev/null 2>&1)"; rc=$?
[[ $rc -eq 2 ]] && pass "an unknown gateway type is refused" || fail "unknown type refused" "rc=$rc $out"

if [[ ( "$runtime" == docker || "$runtime" == vm ) && "$phase" != after-login ]]; then
  # Joining the docker (or kvm) group only reaches the user's systemd services after a new login,
  # and the gateway is one of them, so osh must stop and say so instead of installing OpenShell too early.
  echo "== $runtime: the first setup stops for a new login"
  osh setup --gateways "$gateways" --yes >"$log" 2>&1; rc=$?
  [[ $rc -ne 0 ]] && grep -q 'log out and back in' "$log" \
    && pass "the first setup asks for a new login" || { fail "the first setup asks for a new login" "rc=$rc"; tail -15 "$log"; }
  check "OpenShell was not installed before the new login" bash -c '! command -v openshell'
  # What a new login does for the user manager: restart it with the user's current groups.
  sudo systemctl restart "user@$(id -u).service"
  for _ in $(seq 20); do [[ -S "$XDG_RUNTIME_DIR/bus" ]] && break; sleep 1; done
  # And a new login is a new process tree with the new groups: carry on in one.
  exec sudo -u tester -H env "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" \
    "DBUS_SESSION_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS" "PATH=$PATH" "PREV_FAILS=$fails" \
    bash "$0" "$runtime" after-login
fi

if [[ "$runtime" == podman ]]; then
  # The wizard in a real pseudo-terminal: quitting installs nothing, then a full guided install.
  echo "== the wizard: quit, then a guided install of podman"
  python3 /repo/tests/linux/wizard-drive.py quit >"$log" 2>&1 && pass "the wizard opens and quits cleanly" || { fail "wizard quit"; tail -30 "$log"; }
  check "quitting the wizard installed nothing" bash -c '! command -v openshell'
  check "quitting the wizard left no pending selection" test ! -e "$data/wizard.json"
  python3 /repo/tests/linux/wizard-drive.py install >"$log" 2>&1; rc=$?
  [[ $rc -eq 0 ]] && pass "the wizard installs podman end to end" || { fail "the wizard installs podman end to end" "rc=$rc"; tail -40 "$log"; }
  check "the wizard cleared its pending selection" test ! -e "$data/wizard.json"
else
echo "== setup --gateways $gateways --yes (real packages, installer, systemd)"
osh setup --gateways "$gateways" --yes >"$log" 2>&1; rc=$?
fi
[[ $rc -eq 0 ]] && pass "setup exits 0" || {
  fail "setup exits 0" "rc=$rc"
  grep -E '^(\[[0-9]+/[0-9]+\]|failed:|skipped|do yourself|declined|openshell:|Failed|cp:|E:)' "$log" | head -70
}
check "openshell is installed" openshell --version
if [[ "$runtime" == vm ]]; then
  check "the user can use /dev/kvm after the new login" test -w /dev/kvm
  check "e2fsprogs is installed for the VM driver" command -v mke2fs
else
  check "the runtime is installed" command -v "$runtime"
fi
check "the gateway service is enabled" systemctl --user is-enabled openshell-gateway
check "the gateway service is active" systemctl --user is-active openshell-gateway
if [[ "$runtime" == podman ]]; then check "the podman socket is active" systemctl --user is-active podman.socket; fi

echo "== the main gateway is named after its type"
connected "$main" && pass "$main answers" || { fail "$main answers"; openshell -g "$main" status 2>&1 | head -5; show_gateway_log; }
names="$(gateway_names)"
grep -qx "$main" <<<"$names" && pass "the CLI lists $main" || fail "the CLI lists $main" "$names"
grep -qx "openshell" <<<"$names" && fail "the installer's own 'openshell' registration is replaced" "$names" || pass "the installer's own 'openshell' registration is replaced"
check "the main's config names it" grep -q "name = \"$main\"" "$HOME/.config/openshell/gateway.toml"
check "the main's config drives the right runtime" grep -q "compute_driver = \"$runtime\"" "$HOME/.config/openshell/gateway.toml"
real_validate="$(openshell-gateway config preflight --path "$HOME/.config/openshell/gateway.toml" 2>&1)"; rc=$?
[[ $rc -eq 0 ]] && pass "the real gateway accepts the installed config" || { fail "gateway config preflight"; echo "$real_validate" | head -20; }
check "the registry records the main on 17670" bash -c "grep -q '\"$main\"' '$data/gateways.json' && grep -q 17670 '$data/gateways.json'"
out="$(osh doctor 2>&1)"; rc=$?
[[ $rc -eq 0 ]] && pass "doctor is green after setup" || fail "doctor is green after setup" "$out"

if [[ "$runtime" == vm ]]; then
  # The gateway answering proves little about KVM: boot real sandboxes and run commands in them.
  # A microVM has its own kernel, so its uname differs from this machine's.
  #
  # KNOWN OpenShell bug (https://github.com/ai-openshell/openshell/issues/4014, open; reproduced there on
  # bare-metal aarch64 and x86_64 hosts, without containers or nested virtualization): inside the
  # guest, openshell-sandbox drops to the sandbox user and then cannot read /proc/self/status
  # ("Permission denied"), so the VM exits 0 before the sandbox is ready. The microVM itself boots
  # on /dev/kvm (the guest console shows init running). Only when the guest console shows that
  # exact error is a failure here reported as KNOWN-FAIL instead of FAIL; any other failure fails.
  guest_bug() { grep -qs 'read /proc/self/status' "$HOME"/.local/state/openshell/vm-driver/sandboxes/*/rootfs-console.log; }
  vm_fail() { if [[ $guest_err -eq 1 ]]; then known_fail "$1"; else fail "$@"; fi; }
  echo "== a sandbox boots in a microVM on /dev/kvm"
  # osh's dashboard creates sandboxes detached and opens shells with `sandbox exec`. First, so its
  # guest console can still be read when it fails (a --no-keep sandbox is gone by then).
  timeout 1200 openshell -g "$main" sandbox create --name kvm-probe --detach >"$log" 2>&1; rc=$?
  if guest_bug; then guest_err=1; else guest_err=0; fi
  [[ $guest_err -eq 1 ]] && { echo "guest console of the failed microVM:"; tail -4 "$HOME"/.local/state/openshell/vm-driver/sandboxes/*/rootfs-console.log; }
  [[ $rc -eq 0 ]] && pass "a detached sandbox is created on the VM gateway" || { vm_fail "a detached sandbox on the VM gateway" "rc=$rc"; tail -5 "$log"; }
  out="$(timeout 300 openshell -g "$main" sandbox exec -n kvm-probe -- sh -c 'echo osh-microvm-ok' 2>&1)"; rc=$?
  [[ $rc -eq 0 && "$out" == *osh-microvm-ok* ]] && pass "sandbox exec runs a command in it" || vm_fail "sandbox exec runs a command in it" "rc=$rc $(tail -3 <<<"$out")"
  pgrep -f vm-driver/sandboxes >/dev/null && pass "its microVM process is running" || vm_fail "its microVM process is running"
  timeout 300 openshell -g "$main" sandbox delete kvm-probe >"$log" 2>&1 && pass "the sandbox is deleted" || { fail "sandbox delete"; tail -5 "$log"; }
  out="$(timeout 1200 openshell -g "$main" sandbox create --name kvm-once --no-keep -- sh -c 'echo osh-microvm-ok; uname -r' 2>&1)"; rc=$?
  if [[ $rc -eq 0 && "$out" == *osh-microvm-ok* ]]; then
    pass "a one-shot sandbox runs a command in a microVM"
    guest_kernel="$(grep -A1 -x 'osh-microvm-ok' <<<"$out" | tail -1 | tr -d '[:space:]')"
    [[ -n "$guest_kernel" && "$guest_kernel" != "$(uname -r)" ]] \
      && pass "it runs on its own kernel ($guest_kernel; machine $(uname -r))" || fail "it runs on its own kernel" "$out"
  else
    vm_fail "a one-shot sandbox runs a command in a microVM" "rc=$rc $(tail -5 <<<"$out")"
    [[ $guest_err -eq 1 ]] || show_gateway_log
  fi
fi

if [[ -n "$extra" ]]; then
  echo "== the second gateway runs next to the main one"
  connected "$extra" && pass "$extra answers" || { fail "$extra answers"; openshell -g "$extra" status 2>&1 | head -5; show_gateway_log "osh-gateway-$extra"; }
  grep -qx "$extra" <<<"$(gateway_names)" && pass "the CLI lists $extra" || fail "the CLI lists $extra"
  check "$extra runs as its own user service" systemctl --user is-active "osh-gateway-$extra.service"
  check "$extra has its own config" test -f "$data/gateways/$extra.toml"
  check "the registry records $extra as an extra on 17671" bash -c "grep -q '\"$extra\"' '$data/gateways.json' && grep -q 17671 '$data/gateways.json'"
  connected "$main" && pass "the main still answers" || fail "the main still answers"
  check "the real gateway accepts the extra's config" openshell-gateway config preflight --path "$data/gateways/$extra.toml"
fi

if [[ "$runtime" != vm ]]; then
  source /repo/tests/sandbox/checks.sh
  sandbox_checks
  source /repo/tests/e2e/run.sh
  e2e_run
  # Development of the e2e scenarios: OSH_REAL_STOP=e2e OSH_REAL_KEEP=1 stops here, machine kept.
  [[ "$(cat "$HOME/.osh-real-stop" 2>/dev/null)" == e2e ]] && { echo "stopped after e2e"; exit "$((fails > 0))"; }
fi

echo "== setup again does nothing"
out="$(osh setup --gateways "$gateways" --yes 2>&1)"; rc=$?
[[ $rc -eq 0 && "$out" == *"Nothing to do"* ]] && pass "a second setup is a no-op" || fail "a second setup is a no-op" "rc=$rc $out"

echo "== a stopped gateway is brought back by setup"
systemctl --user stop openshell-gateway
osh setup --gateways "$gateways" --yes >"$log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "setup resumes after the service was stopped" || { fail "setup resumes" "rc=$rc"; tail -20 "$log"; }
check "the service is active again" systemctl --user is-active openshell-gateway
connected "$main" && pass "the main answers again" || fail "the main answers again"

echo "== adding a type that cannot work, and one that already exists"
if [[ "$runtime" != vm ]]; then
out="$(osh gateway add vm --yes </dev/null 2>&1)"; rc=$?
[[ $rc -eq 2 ]] && grep -q '/dev/kvm' <<<"$out" && pass "gateway add vm is refused with the reason" || fail "gateway add vm refused" "rc=$rc $out"
fi
out="$(osh gateway add "$runtime" --yes </dev/null 2>&1)"; rc=$?
[[ $rc -eq 0 && "$out" == *"Nothing to do"* ]] && pass "adding an existing type is a no-op" || fail "adding an existing type is a no-op" "rc=$rc $out"

echo "== gateway-reset"
printf 'no\n' | osh gateway-reset "$main" >/dev/null 2>&1 && fail "reset aborts on a wrong answer" || pass "reset aborts on a wrong answer"
printf 'reset\n' | osh gateway-reset "$main" >"$log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "gateway-reset exits 0" || { fail "gateway-reset exits 0" "rc=$rc"; tail -30 "$log"; }
connected "$main" && pass "the main answers after a reset" || { fail "the main answers after a reset"; show_gateway_log; }

if [[ -n "$extra" ]]; then
  printf 'reset\n' | osh gateway-reset "$extra" >"$log" 2>&1; rc=$?
  [[ $rc -eq 0 ]] && pass "an extra can be reset too" || { fail "an extra can be reset too" "rc=$rc"; tail -30 "$log"; }
  connected "$extra" && pass "the extra answers after its reset" || fail "the extra answers after its reset"
  connected "$main" && pass "the main is untouched by the extra's reset" || fail "the main is untouched by the extra's reset"

  echo "== removing gateways"
  out="$(printf 'remove\n' | osh gateway remove "$main" 2>&1)"; rc=$?
  [[ $rc -ne 0 ]] && grep -q "remove $extra first" <<<"$out" && pass "the main cannot be removed while an extra exists" || fail "main removal refused" "rc=$rc $out"
  connected "$main" && pass "the refused removal changed nothing" || fail "the refused removal changed nothing"
  printf 'remove\n' | osh gateway remove "$extra" >"$log" 2>&1; rc=$?
  [[ $rc -eq 0 ]] && pass "removing an extra exits 0" || { fail "removing an extra exits 0" "rc=$rc"; tail -20 "$log"; }
  check "the extra's service is gone" bash -c "! systemctl --user is-enabled osh-gateway-$extra.service"
  grep -qx "$extra" <<<"$(gateway_names)" && fail "the CLI forgot $extra" || pass "the CLI forgot $extra"
  check "the registry forgot $extra" bash -c "! grep -q '$extra' '$data/gateways.json'"
  check "its data was kept" test -d "$HOME/.local/state/openshell/gateway-podman"
  connected "$main" && pass "the main still answers after the removal" || fail "the main still answers after the removal"
  echo "== adding it back"
  osh gateway add podman --yes >"$log" 2>&1; rc=$?
  [[ $rc -eq 0 ]] && pass "gateway add podman exits 0" || { fail "gateway add podman exits 0" "rc=$rc"; tail -20 "$log"; }
  connected "$extra" && pass "the re-added extra answers" || fail "the re-added extra answers"
fi

echo "== the MCP server as a systemd user service"
mcp_port=17855
osh config set mcp.server_port "$mcp_port" >/dev/null 2>&1 && pass "the server port is set in osh.toml" || fail "the server port is set in osh.toml"
out="$(osh mcp status 2>&1)"
[[ "$out" == *"not installed"* ]] && pass "status says not installed first" || fail "status says not installed first" "$out"
osh mcp start --yes >"$log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "osh mcp start installs and starts the service" || { fail "osh mcp start" "rc=$rc"; tail -20 "$log"; }
check "the unit file is written" test -f "$HOME/.config/systemd/user/osh-mcp.service"
check "the service is active" systemctl --user is-active osh-mcp.service
up=0
for _ in $(seq 1 30); do
  [[ "$(osh mcp status 2>&1)" == *"on, listening on 127.0.0.1:$mcp_port"* ]] && { up=1; break; }
  sleep 1
done
[[ $up -eq 1 ]] && pass "status says on, with the address" || { fail "status says on"; journalctl --user -u osh-mcp.service --no-pager 2>/dev/null | tail -20; }
[[ "$(stat -c %a "$data/mcp-token" 2>/dev/null)" == 600 ]] && pass "the token file is owner-only" || fail "the token file is owner-only"
# The token goes into a header file, never into argv.
auth="$HOME/mcp-auth.hdr"
printf 'Authorization: Bearer %s\n' "$(osh mcp token)" >"$auth"; chmod 600 "$auth"
init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"real-suite","version":"1"}}}'
code="$(curl -s -o "$HOME/mcp-init.json" -w '%{http_code}' -m 10 -H "@$auth" -X POST -d "$init" "http://127.0.0.1:$mcp_port/mcp")"
[[ "$code" == 200 ]] && grep -q serverInfo "$HOME/mcp-init.json" && pass "initialize with the token is answered" || fail "initialize with the token" "code=$code"
code="$(curl -s -o /dev/null -w '%{http_code}' -m 10 -X POST -d "$init" "http://127.0.0.1:$mcp_port/mcp")"
[[ "$code" == 401 ]] && pass "a request without the token is refused" || fail "a request without the token is refused" "code=$code"
sleep 2
grep -q real-suite "$data/mcp-server.json" && pass "the client is listed in the state file" || fail "the client is listed in the state file"
# The token is the pattern file (a process substitution), so it is never on a command line.
check "the token is not in the state file" bash -c "! grep -qFf <(osh mcp token) '$data/mcp-server.json'"
osh mcp stop --yes >"$log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "osh mcp stop exits 0" || { fail "osh mcp stop" "rc=$rc"; tail -20 "$log"; }
check "the service is inactive" bash -c '! systemctl --user is-active --quiet osh-mcp.service'
check "the service stays off after a login (disabled)" bash -c '! systemctl --user is-enabled --quiet osh-mcp.service'
check "the port is closed" bash -c "! curl -s -m 3 -o /dev/null 'http://127.0.0.1:$mcp_port/mcp'"
out="$(osh mcp status 2>&1)"
[[ "$out" == *"off"* ]] && pass "status says off after the stop" || fail "status says off after the stop" "$out"
osh mcp remove --yes >"$log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "osh mcp remove exits 0" || { fail "osh mcp remove" "rc=$rc"; tail -20 "$log"; }
check "the unit file is gone" test ! -e "$HOME/.config/systemd/user/osh-mcp.service"
osh config unset mcp.server_port >/dev/null 2>&1 || true
rm -f "$auth" "$HOME/mcp-init.json"

echo "== uninstall"
printf 'uninstall\n' | osh uninstall >"$log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "uninstall exits 0" || { fail "uninstall exits 0" "rc=$rc"; tail -30 "$log"; }
check "the service is disabled" bash -c '! systemctl --user is-enabled openshell-gateway'
check "no osh gateway units are left" bash -c "! ls $HOME/.config/systemd/user/osh-gateway-*.service"
check "the config dir is gone" test ! -e "$HOME/.config/openshell"
check "the state dir is gone" test ! -e "$HOME/.local/state/openshell"
check "the registry is gone" test ! -e "$data/gateways.json"

echo
if [[ $known -gt 0 ]]; then
  echo "$known check(s) KNOWN-FAIL on OpenShell bug ai-openshell/openshell#4014 (not osh's; see the KNOWN-FAIL lines): no microVM sandbox could be tested"
fi
if [[ $fails -eq 0 ]]; then echo "all real Linux tests passed ($runtime)$([[ $known -eq 0 ]] || echo ", except $known KNOWN-FAIL")"; else echo "$fails real Linux test(s) failed ($runtime)"; exit 1; fi
