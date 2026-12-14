# Shared head of transfer-export.sh and transfer-import.sh (osh joins them; this runs first).
# The profile's tar options and locale must not change what is packed or how tar words a
# difference, and every file made here is for this user only.
unset TAR_OPTIONS
LC_ALL=C
export LC_ALL
umask 077
own=
# The lock in the sandbox: the folder $lk holding "PID DEADLINE". osh's own lock is on the host
# and goes with its process; this one holds while a run osh lost track of still works here. A
# holder that is gone or past its deadline (its `timeout` has ended it) is taken over.
# Returns 2 when a live run holds it.
lock() {
  t=$(date +%s) || return 1
  if ! mkdir "$lk" 2>/dev/null; then
    o=$(cat "$lk/owner" 2>/dev/null) || o=
    p=${o%% *}
    d=${o#* }
    case "$p$d" in
    '' | *[!0-9]*) ;;
    *) if [ "$d" -gt "$t" ] && kill -0 "$p" 2>/dev/null; then return 2; fi ;;
    esac
    rm -rf "$lk"
    mkdir "$lk" 2>/dev/null || return 2
  fi
  own="$$ $((t + secs + 10))"
  printf '%s\n' "$own" >"$lk/owner" || return 1
}
unlock() {
  if [ -n "$own" ] && [ "$(cat "$lk/owner" 2>/dev/null)" = "$own" ]; then rm -rf "$lk"; fi
  own=
}
# GNU tar's compare of the archive $1 with the current folder. Ownership is not part of the
# proof: a tar that is not root cannot give a file back to root or to another group, so a file
# owned so in the old home lands as this user's. Every other difference counts. Returns 0 on a
# match, else tar's exit code (1: a difference).
same() {
  d=$(tar -df "$1" 2>&1)
  c=$?
  if [ "$c" -eq 1 ] && [ -z "$(printf '%s\n' "$d" | grep -v -e ': Uid differs$' -e ': Gid differs$')" ]; then c=0; fi
  return "$c"
}
