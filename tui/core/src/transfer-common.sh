# Shared head of transfer-export.sh and transfer-import.sh (osh joins them; this runs first).
# The profile's tar options and locale must not change what is packed or how tar words a
# difference, and every file made here is for this user only.
unset TAR_OPTIONS
LC_ALL=C
export LC_ALL
umask 077
own=
# "PGID START" of process $1: its process group and its start time (a reused id has another
# one), from /proc, else from ps; fails when the process is gone or neither can tell.
pinfo() {
  if [ -r "/proc/$1/stat" ]; then
    Ls=$(cat "/proc/$1/stat" 2>/dev/null) || return 1
    Ls=${Ls##*) }
    set -- $Ls
    [ $# -ge 20 ] || return 1
    printf '%s %s\n' "$3" "${20}"
  else
    Ls=$(ps -o pgid= -o lstart= -p "$1" 2>/dev/null) || return 1
    set -- $Ls
    [ $# -ge 2 ] || return 1
    Lg=$1
    shift
    printf '%s %s\n' "$Lg" "$(printf '%s' "$*" | tr -d ' ')"
  fi
}
# Whether the holder "PGID START" ($1) still runs: any process of its group is alive (the
# `timeout` osh runs under leads the group, and a tar may outlive it and its sh), and the group's
# leader, when there is one, is the same process that took the lock (START `-`: unknown).
held() {
  Lg=${1%% *}
  Lst=${1#* }
  case "$Lg" in '' | *[!0-9]*) return 1 ;; esac
  kill -0 "-$Lg" 2>/dev/null || kill -0 "$Lg" 2>/dev/null || return 1
  [ "$Lst" = - ] && return 0
  Li=$(pinfo "$Lg") || return 0
  [ "${Li#* }" = "$Lst" ]
}
# The lock in the sandbox: the symlink $lk, whose target is the holder "PGID START" (made in one
# step, so it is never seen half written). osh's own lock is on the host and goes with its
# process; this one holds while a run osh lost track of still works here, with no deadline: a
# holder is taken over only once its whole process group is gone. Returns 2 when a live run
# holds it, 1 when it cannot be made (the folder is not writable).
lock() {
  Lme=$(pinfo $$) || Lme="$$ -"
  Lg=${Lme%% *}
  Li=$(pinfo "$Lg") && Lst=${Li#* } || Lst=-
  own="$Lg $Lst"
  ln -s "$own" "$lk" 2>/dev/null && return 0
  if [ -L "$lk" ]; then
    Lo=$(readlink "$lk" 2>/dev/null) || Lo=
  elif [ -e "$lk" ]; then
    Lo= # the lock folder of an older osh
  else
    own=
    return 1
  fi
  if [ -n "$Lo" ] && held "$Lo"; then
    own=
    return 2
  fi
  if [ -L "$lk" ] && [ "$(readlink "$lk" 2>/dev/null)" != "$Lo" ]; then
    own=
    return 2
  fi
  rm -rf "$lk"
  ln -s "$own" "$lk" 2>/dev/null && return 0
  own=
  if [ -L "$lk" ] || [ -e "$lk" ]; then return 2; fi
  return 1
}
unlock() {
  if [ -n "$own" ] && [ "$(readlink "$lk" 2>/dev/null)" = "$own" ]; then rm -f "$lk"; fi
  own=
}
# GNU tar's compare of the archive $1 with the current folder. Ownership is not part of the
# proof: a tar that is not root cannot give a file back to root or to another group, so a file
# owned so in the old home lands as this user's. Every other difference counts. Returns 0 on a
# match, else tar's exit code (1: a difference).
same() {
  d=$(tar -df "$1" 2>&1)
  c=$?
  # Only a difference tar names, and only ownership: silence or a blank line is no proof.
  if [ "$c" -eq 1 ] && [ -n "$d" ] && ! printf '%s\n' "$d" | grep -qv -e ': Uid differs$' -e ': Gid differs$'; then c=0; fi
  return "$c"
}
