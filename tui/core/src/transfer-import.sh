# sandbox_import: sh -c SCRIPT sh STAGE MANIFEST LOCK SECS.
# Check the uploaded archive STAGE (in the resolved home) has MANIFEST, unpack it over $HOME
# keeping the modes, and compare every member with what landed. Prints `osh-import SHA256 FILES`
# on success, `osh-fail REASON` otherwise. The stage is removed on every path the shell sees.
st=$1
m=$2
lk=$3
secs=$4
fail() { rm -f "$st"; unlock; echo "osh-fail $1"; exit 1; }
[ -f "$st" ] || fail missing
chmod 600 "$st" || fail missing
lock || { [ $? -eq 2 ] && fail busy; fail lock; }
h=$(sha256sum <"$st" | cut -c1-64)
[ "$h" = "$m" ] || fail differs
home=$(cd "$HOME" && pwd -P) || fail home
cd "$home" || fail home
# Stages of earlier runs are full copies of a home: only this run's stays, until the end.
for f in "$home"/.osh-transfer-in*.tar; do
  [ -e "$f" ] && ! [ "$f" -ef "$st" ] && { rm -f "$f" || fail stage; }
done
case "$st" in "$home"/*) rel="./${st#"$home"/}" ;; *) rel= ;; esac
if [ -n "$rel" ] && tar -tf "$st" 2>/dev/null | grep -qxF -e "$rel"; then fail inside; fi
# The compare is the proof, not tar's exit: a repeat over the same home cannot rewrite a file in
# a read-only folder the first run made (tar exit 2), yet that file already matches.
tar -xpf "$st" 2>/dev/null
u=$?
same "$st" || { c=$?; [ "$u" -ne 0 ] && fail "unpack $u"; fail "compare $c"; }
a=$(tar -tvf "$st" 2>/dev/null | grep -c '^-')
rm -f "$st" || fail stage
unlock
printf 'osh-import %s %s\n' "$h" "$a"
