#!/usr/bin/env bash
# Runs as root inside the container that tests/transfer/run.sh starts. Each case builds an old
# home, runs /osh/export.sh as the sandbox user the way osh does (`sh -c SCRIPT sh ARGS` in the
# workspace, HOME set, under `timeout`), copies the stage out as the download would, and runs
# /osh/import.sh over a new home. Prints PASS/FAIL per check and exits 1 on any FAIL.
set -euo pipefail

EXPORT="$(cat /osh/common.sh /osh/export.sh)"
IMPORT="$(cat /osh/common.sh /osh/import.sh)"
useradd -m -u 1000 a >/dev/null 2>&1
useradd -m -u 1001 b >/dev/null 2>&1
mkdir -p /h /out
fails=0
pass() { echo "PASS $1"; }
fail() {
  echo "FAIL $1"
  [ -n "${2:-}" ] && printf '     %s\n' "$2"
  fails=$((fails + 1))
}

# run_as USER HOME DIR CMD...: CMD as USER (with its groups), HOME set, in DIR.
run_as() {
  local u=$1 h=$2 d=$3
  shift 3
  setpriv --reuid="$u" --regid="$u" --init-groups env -C "$d" HOME="$h" "$@"
}

# A fresh home owned by USER.
home_of() {
  rm -rf "$2"
  mkdir -p "$2"
  chown "$1:$1" "$2"
}

# do_export USER HOME WS [VAR=VALUE...]: OUT is the script's output, ARCH the downloaded copy,
# STMODE the stage's mode before it was removed.
n=0
do_export() {
  local u=$1 h=$2 ws=$3
  shift 3
  n=$((n + 1))
  local stage=".osh-transfer-t$n.tar" got
  OUT=$(run_as "$u" "$h" "$ws" env "$@" timeout -k 5 120 sh -c "$EXPORT" sh "$stage" "$LOCK" 120 2>&1) || true
  ARCH=/out/a$n.tar
  STMODE=
  rm -f "$ARCH"
  for got in "$ws/$stage" "$ws/.osh-transfer.tar"; do
    if [ -f "$got" ]; then
      STMODE=$(stat -c %a "$got")
      cp "$got" "$ARCH"
      rm -f "$got"
      break
    fi
  done
}

# do_import USER HOME: OUT is the output of importing ARCH with the manifest of the last export.
do_import() {
  local u=$1 h=$2 m
  m=$(sha256sum <"$ARCH" | cut -c1-64)
  n=$((n + 1))
  local st="$h/.osh-transfer-in-t$n.tar"
  cp "$ARCH" "$st"
  chown "$u:$u" "$st"
  OUT=$(run_as "$u" "$h" "$h" timeout -k 5 120 sh -c "$IMPORT" sh "$st" "$m" "$LOCK" 120 2>&1) || true
  rm -f "$st"
}

expect() { # LABEL PREFIX: OUT must start with PREFIX
  case "$OUT" in "$2"*) pass "$1" ;; *) fail "$1" "$OUT" ;; esac
}

# A home with a bit of everything a normal user can make.
fill() {
  run_as "$1" "$2" "$2" sh -c 'mkdir -p deep/er work && printf one >deep/er/"f 1" && printf two >top && ln -s top link && mkfifo pipe && chmod 640 deep/er/"f 1"'
}

LOCK=/tmp/lock-basic
echo "== basic: export and import into a fresh home"
home_of a /h/old
fill a /h/old
do_export a /h/old /h/old/work
expect "export answers" "osh-export "
[ "$(echo "$OUT" | cut -d' ' -f5)" = 1 ] && pass "the workspace is reported inside the home" || fail "the workspace is reported inside the home" "$OUT"
[ "$STMODE" = 600 ] && pass "the stage is 0600 (umask 077)" || fail "the stage is 0600 (umask 077)" "mode $STMODE"
home_of a /h/new
do_import a /h/new
expect "import matches" "osh-import "
[ "$(cat "/h/new/deep/er/f 1")" = one ] && [ -p /h/new/pipe ] && [ -L /h/new/link ] \
  && pass "content, fifo and symlink arrive" || fail "content, fifo and symlink arrive" "$(ls -la /h/new)"
mkdir -p /h/ws-out && chown a:a /h/ws-out
do_export a /h/old /h/ws-out
expect "export with the workspace outside the home" "osh-export "
[ "$(echo "$OUT" | cut -d' ' -f5)" = 0 ] && pass "the workspace is reported outside the home" || fail "the workspace is reported outside the home" "$OUT"
do_export a /h/old /h/old
expect "export with the workspace being the home" "osh-export "

LOCK=/tmp/lock-owner
echo "== I1: files owned by root or another group, and a new user with another uid"
home_of a /h/old
fill a /h/old
echo r >/h/old/rootfile && chown root:root /h/old/rootfile
echo g >/h/old/grpfile && chown a:users /h/old/grpfile
mkdir -p /h/old/.npm-global/lib && echo m >/h/old/.npm-global/lib/mod && chown -R root:root /h/old/.npm-global
do_export a /h/old /h/old/work
expect "export of a home with foreign owners answers" "osh-export "
home_of a /h/new
do_import a /h/new
expect "and imports for the same user" "osh-import "
[ "$(cat /h/new/.npm-global/lib/mod)" = m ] && pass "the root-owned file arrives" || fail "the root-owned file arrives"
home_of b /h/newb
do_import b /h/newb
expect "and imports for a user with another uid" "osh-import "

LOCK=/tmp/lock-ro
echo "== I2: a read-only folder, imported twice over the same home"
home_of a /h/old
run_as a /h/old /h/old sh -c 'mkdir -p ro/sub work && echo 2 >ro/g && echo 3 >ro/sub/h && chmod 0555 ro/sub ro'
do_export a /h/old /h/old/work
expect "export answers" "osh-export "
home_of a /h/new
do_import a /h/new
expect "first import matches" "osh-import "
do_import a /h/new
expect "a repeat over the same home matches" "osh-import "
# Not lenient: a read-only folder already in the home holding other content still fails.
home_of a /h/new2
run_as a /h/new2 /h/new2 sh -c 'mkdir ro && echo other >ro/g && chmod 0555 ro'
do_import a /h/new2
expect "a read-only folder with other content fails the import" "osh-fail unpack"

LOCK=/tmp/lock-stale
echo "== I3: an import stage left in the home is not exported"
home_of a /h/old
fill a /h/old
for s in .osh-transfer-in.tar .osh-transfer-in-123-4.tar; do
  run_as a /h/old /h/old sh -c 'printf stale >"$1"' sh "$s"
done
do_export a /h/old /h/old/work
expect "export answers" "osh-export "
home_of a /h/new
do_import a /h/new
expect "its import matches" "osh-import "
[ ! -e /h/new/.osh-transfer-in.tar ] && [ ! -e /h/new/.osh-transfer-in-123-4.tar ] \
  && pass "the stale stages did not travel" || fail "the stale stages did not travel" "$(ls -A /h/new)"

echo "== I4: a transfer still running in the sandbox holds it"
home_of a /h/old
fill a /h/old
LOCK=/tmp/lock-run
rm -rf "$LOCK"
# exec, so $! is the sleep itself, owned by the user (kill -0 from the user sees it alive).
(exec setpriv --reuid=a --regid=a --init-groups sleep 60) &
sp=$!
pid=$sp
run_as a /h/old /h/old sh -c 'mkdir "$1" && echo "$2 $(($(date +%s) + 600))" >"$1/owner"' sh "$LOCK" "$pid"
do_export a /h/old /h/old/work
expect "a live holder refuses the export" "osh-fail busy"
home_of a /h/new
ARCH=/out/busy.tar
tar -C /h/old -cf "$ARCH" .
do_import a /h/new
expect "and the import" "osh-fail busy"
[ ! -e /h/new/top ] && pass "nothing was unpacked" || fail "nothing was unpacked"
run_as a /h/old /h/old sh -c 'echo "$2 $(($(date +%s) - 1))" >"$1/owner"' sh "$LOCK" "$pid"
do_export a /h/old /h/old/work
expect "a holder past its deadline is taken over" "osh-export "
kill "$sp" 2>/dev/null || true
wait "$sp" 2>/dev/null || true
run_as a /h/old /h/old sh -c 'mkdir -p "$1" && echo "999999 $(($(date +%s) + 600))" >"$1/owner"' sh "$LOCK"
do_export a /h/old /h/old/work
expect "a dead holder is taken over" "osh-export "
[ ! -e "$LOCK" ] && pass "the lock is released at the end" || fail "the lock is released at the end" "$(cat "$LOCK/owner" 2>&1)"

LOCK=/tmp/lock-env
echo "== M1: the profile's TAR_OPTIONS cannot weaken the pack"
home_of a /h/old
fill a /h/old
run_as a /h/old /h/old sh -c 'mkdir -p closed && echo s >closed/s && chmod 000 closed'
do_export a /h/old /h/old/work TAR_OPTIONS=--ignore-failed-read
expect "an unreadable folder fails the export" "osh-fail pack"

LOCK=/tmp/lock-dev
echo "== M3: a device file is refused at export"
home_of a /h/old
fill a /h/old
mknod /h/old/null c 1 3
do_export a /h/old /h/old/work
expect "a device file fails the export" "osh-fail device"

echo "== a socket is skipped, not a failure"
home_of a /h/old
fill a /h/old
if run_as a /h/old /h/old perl -MIO::Socket::UNIX -e 'IO::Socket::UNIX->new(Type=>SOCK_STREAM(), Local=>"sock", Listen=>1) or die' 2>/dev/null && [ -S /h/old/sock ]; then
  do_export a /h/old /h/old/work
  expect "a home with a socket exports" "osh-export "
else
  echo "SKIP no perl socket support in this image"
fi

echo
if [ "$fails" -gt 0 ]; then
  echo "$fails check(s) FAILED"
  exit 1
fi
echo "all checks passed"
