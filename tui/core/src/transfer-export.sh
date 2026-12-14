# sandbox_export, in the sandbox's workspace: sh -c SCRIPT sh STAGE LOCK SECS.
# Pack $HOME into the workspace (osh's download reads only there) as STAGE and
# prove it. Prints `osh-export SHA256 FILES BYTES IN_HOME WORKSPACE` on success (IN_HOME is 1
# when the workspace is inside the home, so it travelled too), `osh-fail REASON` otherwise;
# every tool's own output is dropped, since it names files of the home. The stage is excluded by
# its exact path when the workspace is inside the home.
S=$1
lk=$2
secs=$3
ws=$(pwd -P) || { echo "osh-fail home"; exit 1; }
st="$ws/$S"
fail() { rm -f "$st"; unlock; echo "osh-fail $1"; exit 1; }
lock || { [ $? -eq 2 ] && fail busy; fail lock; }
home=$(cd "$HOME" && pwd -P) || fail home
# Stages of earlier runs (both full copies of a home, osh's own files) neither stay nor travel.
rm -f "$ws"/.osh-transfer*.tar "$home"/.osh-transfer-in*.tar || fail stage
case "$ws" in
"$home") ex="./$S" inh=1 ;;
"$home"/*) ex="./${ws#"$home"/}/$S" inh=1 ;;
*) ex= inh=0 ;;
esac
cd "$home" || fail home
nl='
'
[ -z "$(find . -name "*$nl*" 2>/dev/null | head -c 1)" ] || fail newline
# A user who is not root cannot make a device file, so an import of one always fails.
[ -z "$(find . \( -type b -o -type c \) 2>/dev/null | head -c 1)" ] || fail device
if [ -n "$ex" ]; then
  tar --hard-dereference --anchored --no-wildcards --exclude="$ex" -cf "$st" . 2>/dev/null || fail "pack $?"
else
  tar --hard-dereference -cf "$st" . 2>/dev/null || fail "pack $?"
fi
same "$st" || fail "compare $?"
# Regular files, then everything but folders (tar skips sockets, so they are not counted).
n=$(find . -type f 2>/dev/null | grep -cvxF -e "$ex")
a=$(tar -tvf "$st" 2>/dev/null | grep -c '^-')
[ "$n" = "$a" ] || fail "count $n $a"
o=$(find . ! -type d ! -type s 2>/dev/null | grep -cvxF -e "$ex")
oa=$(tar -tvf "$st" 2>/dev/null | grep -vc '^d')
[ "$o" = "$oa" ] || fail "count $o $oa"
h=$(sha256sum <"$st" | cut -c1-64)
[ ${#h} -eq 64 ] || fail hash
b=$(wc -c <"$st" | tr -d ' ')
unlock
printf 'osh-export %s %s %s %s %s\n' "$h" "$n" "$b" "$inh" "$ws"
