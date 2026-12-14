//! `sandbox_export` and `sandbox_import`: move a sandbox's home through an archive on this
//! machine, strictly. The dashboard's `T` (`cli::transfer_state`) is lenient on purpose; these
//! are for a caller (millhouse) that deletes the sandbox once the export answers, so an answer
//! of success must be proven: every file of the home is in the archive with the same content,
//! the copy on this machine is byte for byte the one packed, and after an import every file of
//! the archive is in the new home with the same content.
//!
//! The manifest is the SHA-256 of the archive. The export proves the archive against the home
//! (GNU `tar --compare` over every member, plus the number of regular files on both sides, so a
//! file the archive lacks is caught too); the import proves the uploaded copy has that SHA-256
//! and then compares every member with what landed in the new home. The proof is in the
//! sandbox's own tools (GNU tar, coreutils, findutils); an image without them fails loudly.
//! Replies and errors never name a file of the home.

use crate::ops::{self, Ctx};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// How long each step in the sandbox may take when the caller does not say.
pub const DEFAULT_EXEC_SECS: u64 = 600;
/// The most a caller may ask for one step.
pub const MAX_EXEC_SECS: u64 = 86_400;

/// Name of the archive an export stages in the sandbox's workspace. The dashboard's `T` uses the
/// same name, so a stage either one left behind is cleared before the next pack.
const STAGE_OUT: &str = ".osh-transfer.tar";
/// Name of the archive an import stages in the new sandbox's home.
const STAGE_IN: &str = ".osh-transfer-in.tar";

/// Pack `$HOME` into the workspace (`openshell sandbox download` reads only there) and prove it.
/// Prints `osh-export SHA256 FILES BYTES WORKSPACE` on success, `osh-fail REASON` otherwise;
/// every tool's own output is dropped, since it names files of the home. The stage is excluded
/// by its exact path when the workspace is inside the home.
const EXPORT_SCRIPT: &str = r#"S=.osh-transfer.tar
ws=$(pwd -P) || { echo "osh-fail home"; exit 1; }
st="$ws/$S"
fail() { rm -f "$st"; echo "osh-fail $1"; exit 1; }
home=$(cd "$HOME" && pwd -P) || fail home
rm -f "$st" || fail stage
case "$ws" in
"$home") ex="./$S" ;;
"$home"/*) ex="./${ws#"$home"/}/$S" ;;
*) ex= ;;
esac
cd "$home" || fail home
nl='
'
[ -z "$(find . -name "*$nl*" 2>/dev/null | head -c 1)" ] || fail newline
if [ -n "$ex" ]; then
  tar --hard-dereference --anchored --no-wildcards --exclude="$ex" -cf "$st" . 2>/dev/null || fail "pack $?"
else
  tar --hard-dereference -cf "$st" . 2>/dev/null || fail "pack $?"
fi
tar -df "$st" >/dev/null 2>&1 || fail "compare $?"
n=$(find . -type f 2>/dev/null | grep -cvxF -e "$ex")
a=$(tar -tvf "$st" 2>/dev/null | grep -c '^-')
[ "$n" = "$a" ] || fail "count $n $a"
h=$(sha256sum <"$st" | cut -c1-64)
[ ${#h} -eq 64 ] || fail hash
b=$(wc -c <"$st" | tr -d ' ')
printf 'osh-export %s %s %s %s\n' "$h" "$n" "$b" "$ws"
"#;

/// Check the uploaded archive (`$1`) has the manifest `$2`, unpack it over `$HOME` keeping the
/// modes, and compare every member with what landed. Prints `osh-import SHA256 FILES` on
/// success, `osh-fail REASON` otherwise. The stage is removed on every path the shell sees.
const IMPORT_SCRIPT: &str = r#"st=$1
m=$2
fail() { rm -f "$st"; echo "osh-fail $1"; exit 1; }
[ -f "$st" ] || fail missing
h=$(sha256sum <"$st" | cut -c1-64)
[ "$h" = "$m" ] || fail differs
home=$(cd "$HOME" && pwd -P) || fail home
cd "$home" || fail home
case "$st" in "$home"/*) rel="./${st#"$home"/}" ;; *) rel= ;; esac
if [ -n "$rel" ] && tar -tf "$st" 2>/dev/null | grep -qxF -e "$rel"; then fail stage; fi
tar -xpf "$st" 2>/dev/null || fail "unpack $?"
tar -df "$st" >/dev/null 2>&1 || fail "compare $?"
a=$(tar -tvf "$st" 2>/dev/null | grep -c '^-')
rm -f "$st" || fail stage
printf 'osh-import %s %s\n' "$h" "$a"
"#;

/// How long the small helper steps (finding the home, clearing a stage) may take.
const SHORT_SECS: u64 = 60;

/// Make `path` as a new folder only this user can open. An existing one is refused: the caller
/// picks a fresh name, so whatever is there is not its own.
pub fn private_dir(path: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // The umask may have taken more than asked; the folder must still be usable.
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `dir` as a folder of this user's only: made when missing, its mode set to 0700 when not. A
/// symlink or a file in its place is refused rather than followed.
fn own_dir(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", dir.display())),
        Ok(_) => Err(format!(
            "{} is not a folder (a symlink or a file is in its place)",
            dir.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => private_dir(dir),
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// `<data>/transfers`, mode 0700 (repaired when it exists with another mode), as a canonical
/// path. A symlink or a file in its place is refused.
pub fn transfers_dir(data: &Path) -> Result<PathBuf, String> {
    let dir = data.join("transfers");
    own_dir(&dir)?;
    dir.canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// Held while one export or import of a sandbox runs; the lock goes with the process, so a
/// crash leaves none behind. Keyed by the sandbox name alone, whatever the gateway: a second
/// transfer of a name waits for none, it is refused.
pub struct TransferLock {
    _file: File,
}

/// Take the transfer lock of `name`, or refuse at once when another call holds it, in this
/// process (another MCP connection) or another one (a second `osh mcp`).
pub fn lock(transfers: &Path, name: &str) -> Result<TransferLock, String> {
    crate::sandbox::validate_name(name)?;
    let dir = transfers.join(".locks");
    own_dir(&dir)?;
    let path = dir.join(format!("{name}.lock"));
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(TransferLock { _file: file }),
        Err(fs::TryLockError::WouldBlock) => Err(format!("a transfer of {name} is running")),
        Err(fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

fn check_secs(secs: u64) -> Result<(), String> {
    if (1..=MAX_EXEC_SECS).contains(&secs) {
        Ok(())
    } else {
        Err(format!("`exec_secs` must be 1 to {MAX_EXEC_SECS}"))
    }
}

fn stamp() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos}-{}", std::process::id())
}

/// Run `script` in the sandbox as `sh -c script sh ARGS...` (arguments are never spliced into the
/// text): its exit code, stdout and stderr.
fn run(
    ctx: &Ctx,
    name: &str,
    script: &str,
    args: &[&str],
    secs: u64,
) -> Result<(i32, String, String), String> {
    let mut argv: Vec<String> = ["sh", "-c", script, "sh"].map(String::from).to_vec();
    argv.extend(args.iter().map(|a| a.to_string()));
    let (code, out, err) = ops::run_in_sandbox(ctx, name, &argv, secs, false)?;
    Ok((
        code,
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    ))
}

/// An `openshell` call that moves a file (download, upload), given at most `secs` (plus the
/// connection's margin, as `run_in_sandbox` gives).
fn move_file(args: Vec<String>, secs: u64) -> Result<(), String> {
    let mut cmd = std::process::Command::new("openshell");
    cmd.args(crate::cli::with_gateway(args));
    let out = ops::output_within(cmd, std::time::Duration::from_secs(secs.saturating_add(15)))?;
    if out.status.success() {
        Ok(())
    } else {
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        Err(crate::text::error_summary(&text))
    }
}

/// The rest of the line after the first `tag` in `out`.
fn tagged<'a>(out: &'a str, tag: &str) -> Option<&'a str> {
    out.lines().find_map(|l| l.trim_end().strip_prefix(tag))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What went wrong, without the script's own words or any file name.
fn no_result(code: i32, err: &str) -> String {
    let err = err.trim();
    if err.is_empty() {
        format!("the step in the sandbox gave no result (exit {code})")
    } else {
        format!(
            "the step in the sandbox gave no result (exit {code}): {}",
            crate::text::error_summary(err)
        )
    }
}

fn export_failure(reason: &str) -> String {
    let mut w = reason.split(' ');
    match (w.next(), w.next(), w.next()) {
        (Some("pack"), Some("1"), _) => "a file changed while it was read (tar exit 1): stop what runs in the sandbox and export again".into(),
        (Some("pack"), Some(c), _) => format!("a file in the home could not be read, or the archive could not be written (tar exit {c})"),
        (Some("compare"), Some("1"), _) => "the home changed after it was packed (tar --compare found a difference): stop what runs in the sandbox and export again".into(),
        (Some("compare"), Some(c), _) => format!("the archive could not be compared with the home (tar --compare exit {c}; the sandbox needs GNU tar)"),
        (Some("count"), Some(n), Some(a)) => format!("the home holds {n} files but the archive {a}: the home changed while it was packed"),
        (Some("newline"), _, _) => "a file name in the home holds a line break, which the export cannot count; rename it and export again".into(),
        (Some("home"), _, _) => "the sandbox's home folder could not be found".into(),
        (Some("stage"), _, _) => "the staged archive of an earlier transfer could not be removed".into(),
        (Some("hash"), _, _) => "the archive could not be hashed (sha256sum)".into(),
        _ => format!("the export in the sandbox failed ({reason})"),
    }
}

fn import_failure(reason: &str) -> String {
    let mut w = reason.split(' ');
    match (w.next(), w.next()) {
        (Some("missing"), _) => "the archive did not arrive in the sandbox's home".into(),
        (Some("differs"), _) => "manifest differs: the archive that reached the sandbox is not the one exported".into(),
        (Some("home"), _) => "the sandbox's home folder could not be found".into(),
        (Some("stage"), _) => "the archive holds a file at osh's staging path, or the stage could not be removed".into(),
        (Some("unpack"), Some(c)) => format!("unpacking failed (tar exit {c})"),
        (Some("compare"), Some("1")) => "manifest differs: after unpacking, the home does not match the archive (tar --compare found a difference)".into(),
        (Some("compare"), Some(c)) => format!("the home could not be compared with the archive (tar --compare exit {c}; the sandbox needs GNU tar)"),
        _ => format!("the import in the sandbox failed ({reason})"),
    }
}

/// What the export script proved: the archive's SHA-256, its regular files, its size and the
/// workspace it was staged in.
fn export_result(code: i32, out: &str, err: &str) -> Result<(String, u64, u64, String), String> {
    if let Some(r) = tagged(out, "osh-fail ") {
        return Err(export_failure(r));
    }
    let line = tagged(out, "osh-export ").filter(|_| code == 0);
    let Some(line) = line else {
        return Err(no_result(code, err));
    };
    let mut w = line.splitn(4, ' ');
    let (h, n, b, ws) = (w.next(), w.next(), w.next(), w.next());
    match (
        h,
        n.and_then(|n| n.parse().ok()),
        b.and_then(|b| b.parse().ok()),
        ws,
    ) {
        (Some(h), Some(n), Some(b), Some(ws)) if is_sha256(h) && ws.starts_with('/') => {
            Ok((h.to_string(), n, b, ws.to_string()))
        }
        _ => Err("the export in the sandbox gave a result osh cannot read".into()),
    }
}

/// The only regular file under `dir` (where a download landed), and nothing else beside it.
fn only_file(dir: &Path) -> Result<PathBuf, String> {
    fn walk(d: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for e in fs::read_dir(d)? {
            let e = e?;
            let t = e.file_type()?;
            if t.is_dir() {
                walk(&e.path(), found)?;
            } else {
                found.push(e.path());
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(dir, &mut found).map_err(|e| format!("reading the download: {e}"))?;
    match found.as_slice() {
        [one] if fs::symlink_metadata(one).is_ok_and(|m| m.is_file()) => Ok(one.clone()),
        [] => Err("the archive did not arrive on this computer".into()),
        _ => Err("the download holds something other than one archive".into()),
    }
}

/// Pack the home of sandbox `name` into an archive under `<data>/transfers/` and prove it (see
/// the module doc). Answers `{name, archive, manifest, files, bytes}`: `files` counts the
/// regular files of the home, `bytes` is the archive's size. On any failure no archive is left
/// on this machine, and the stage in the sandbox is removed on every path.
pub fn export(ctx: &Ctx, name: &str, exec_secs: u64) -> Result<Value, String> {
    ops::check_name(name)?;
    check_secs(exec_secs)?;
    ops::target(ctx)?;
    let transfers = transfers_dir(&ctx.dir)?;
    let _held = lock(&transfers, name)?;
    let stamp = stamp();
    let part = transfers.join(format!(".part-{name}-{stamp}"));
    let result = export_held(ctx, name, exec_secs, &transfers, &part, &stamp);
    let _ = fs::remove_dir_all(&part);
    // The stage is a full copy of the home: it must not stay behind, whatever happened above.
    let clear = format!("rm -f \"$(pwd -P)/{STAGE_OUT}\"");
    let cleared = matches!(run(ctx, name, &clear, &[], SHORT_SECS), Ok((0, _, _)));
    let mut v = result.map_err(|e| format!("export of {name} failed: {e}"))?;
    if !cleared {
        v["note"] = json!(format!(
            "the staged copy {STAGE_OUT} in the sandbox's workspace could not be removed"
        ));
    }
    Ok(v)
}

fn export_held(
    ctx: &Ctx,
    name: &str,
    secs: u64,
    transfers: &Path,
    part: &Path,
    stamp: &str,
) -> Result<Value, String> {
    let (code, out, err) = run(ctx, name, EXPORT_SCRIPT, &[], secs)?;
    let (manifest, files, bytes, ws) = export_result(code, &out, &err)?;
    private_dir(part)?;
    let remote = format!("{}/{STAGE_OUT}", ws.trim_end_matches('/'));
    let args = [
        "sandbox",
        "download",
        name,
        &remote,
        &part.to_string_lossy(),
    ]
    .map(String::from)
    .to_vec();
    move_file(args, secs).map_err(|e| format!("the download of the archive failed: {e}"))?;
    let got = only_file(part)?;
    let size = fs::metadata(&got).map(|m| m.len()).unwrap_or(u64::MAX);
    if size != bytes || sha256_file(&got)? != manifest {
        return Err(
            "the archive on this computer does not match the one packed in the sandbox (size or SHA-256)"
                .into(),
        );
    }
    fs::set_permissions(&got, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", got.display()))?;
    let archive = transfers.join(format!("{name}-{stamp}.tar"));
    fs::rename(&got, &archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    Ok(json!({
        "name": name,
        "archive": archive.to_string_lossy(),
        "manifest": manifest,
        "files": files,
        "bytes": bytes,
    }))
}

/// `archive` as a regular file directly in `transfers` (after symlinks are resolved), not one of
/// osh's own hidden entries there.
fn archive_in(transfers: &Path, archive: &str) -> Result<PathBuf, String> {
    let refuse = || {
        format!(
            "`archive` must be the path sandbox_export gave: a file directly in {}",
            transfers.display()
        )
    };
    let p = Path::new(archive);
    if !p.is_absolute() {
        return Err(refuse());
    }
    let c = p.canonicalize().map_err(|_| refuse())?;
    let hidden = c
        .file_name()
        .is_none_or(|n| n.to_string_lossy().starts_with('.'));
    let file = fs::symlink_metadata(&c).is_ok_and(|m| m.is_file());
    if c.parent() != Some(transfers) || hidden || !file {
        return Err(refuse());
    }
    Ok(c)
}

/// The sandbox user's home, or an error: a guess would send the archive somewhere else.
fn sandbox_home(ctx: &Ctx, name: &str) -> Result<String, String> {
    let (code, out, err) = run(
        ctx,
        name,
        "printf 'osh-home %s\\n' \"$HOME\"",
        &[],
        SHORT_SECS,
    )?;
    match tagged(&out, "osh-home ") {
        Some(h) if code == 0 && h.starts_with('/') => Ok(h.trim_end_matches('/').to_string()),
        _ => Err(format!(
            "the sandbox's home folder could not be found: {}",
            no_result(code, &err)
        )),
    }
}

/// Unpack `archive` (a file directly under `<data>/transfers/`) over the home of sandbox `name`
/// and prove it matches `manifest`. Answers `{name, manifest, matched: true, files,
/// archive_removed}`; the archive is removed only on a match and only with `remove_archive`.
/// Files of the new home that the archive does not hold are left as they are.
pub fn import(
    ctx: &Ctx,
    name: &str,
    archive: &str,
    manifest: &str,
    exec_secs: u64,
    remove_archive: bool,
) -> Result<Value, String> {
    ops::check_name(name)?;
    check_secs(exec_secs)?;
    if !is_sha256(manifest) {
        return Err(
            "`manifest` must be the 64 lowercase hex characters sandbox_export gave".into(),
        );
    }
    ops::target(ctx)?;
    let transfers = transfers_dir(&ctx.dir)?;
    let _held = lock(&transfers, name)?;
    let file = archive_in(&transfers, archive)?;
    let kept = |e: String| {
        format!(
            "import into {name} failed: {e}; the archive is kept at {}",
            file.display()
        )
    };
    if sha256_file(&file).map_err(kept)? != manifest {
        return Err(kept(
            "manifest differs: the archive on this computer is not the one exported".into(),
        ));
    }
    let home = sandbox_home(ctx, name).map_err(kept)?;
    let stage = format!("{home}/{STAGE_IN}");
    let up = transfers.join(format!(".up-{name}-{}", stamp()));
    let result = import_held(ctx, name, &file, &up, &home, &stage, manifest, exec_secs);
    let _ = fs::remove_dir_all(&up);
    // The stage is a full copy of the old home: it must not stay in the new one.
    let _ = run(ctx, name, "rm -f \"$1\"", &[&stage], SHORT_SECS);
    let files = result.map_err(kept)?;
    let removed = remove_archive && fs::remove_file(&file).is_ok();
    let mut v = json!({
        "name": name,
        "manifest": manifest,
        "matched": true,
        "files": files,
        "archive_removed": removed,
    });
    if remove_archive && !removed {
        v["note"] = json!(format!(
            "the archive could not be removed: {}",
            file.display()
        ));
    }
    Ok(v)
}

#[allow(clippy::too_many_arguments)]
fn import_held(
    ctx: &Ctx,
    name: &str,
    file: &Path,
    up: &Path,
    home: &str,
    stage: &str,
    manifest: &str,
    secs: u64,
) -> Result<u64, String> {
    private_dir(up)?;
    // The upload keeps the file's own name, so it goes up under the stage's name.
    let staged = up.join(STAGE_IN);
    if fs::hard_link(file, &staged).is_err() {
        fs::copy(file, &staged).map_err(|e| format!("staging the archive: {e}"))?;
    }
    let args = [
        "sandbox",
        "upload",
        name,
        &staged.to_string_lossy(),
        &format!("{home}/"),
        "--no-git-ignore",
    ]
    .map(String::from)
    .to_vec();
    move_file(args, secs).map_err(|e| format!("the upload of the archive failed: {e}"))?;
    let (code, out, err) = run(ctx, name, IMPORT_SCRIPT, &[stage, manifest], secs)?;
    if let Some(r) = tagged(&out, "osh-fail ") {
        return Err(import_failure(r));
    }
    let line = tagged(&out, "osh-import ").filter(|_| code == 0);
    let Some(line) = line else {
        return Err(no_result(code, &err));
    };
    match line.split_once(' ') {
        Some((h, n)) if h == manifest => n
            .parse()
            .map_err(|_| "the import in the sandbox gave a result osh cannot read".into()),
        _ => Err("manifest differs: the sandbox reported another archive".into()),
    }
}

/// The SHA-256 of a file on this machine, in lowercase hex.
fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::tests::Fake;
    use std::os::unix::fs::PermissionsExt;

    /// A fake gateway whose sandbox is a folder on this machine (`home`, with the workspace
    /// `ws` beside it), and stand-ins for GNU tar and `sha256sum` in front of the system's.
    struct Sandbox {
        f: Fake,
        root: PathBuf,
        home: PathBuf,
        ws: PathBuf,
    }

    /// GNU tar over the system tar (bsdtar on macOS): GNU-only flags are dropped, `--compare`
    /// (`-df`) only lists the archive and then exits `OSH_FAKE_TAR_COMPARE` (default 0),
    /// `OSH_FAKE_TAR_PACK` is the exit code of a create after it wrote the archive (tar's exit 1
    /// is "a file changed while it was read"), and `OSH_FAKE_TAR_ADD` names a file a create
    /// writes after it is done, like a process still running in the sandbox.
    const TAR_STUB: &str = r#"#!/bin/sh
real=/usr/bin/tar
[ -x "$real" ] || real=/bin/tar
n=$#; d=; c=
while [ "$n" -gt 0 ]; do
  a=$1; shift; n=$((n-1))
  case "$a" in
  --hard-dereference|--anchored|--no-wildcards) ;;
  -df) d=1; set -- "$@" -tf ;;
  -cf) c=1; set -- "$@" "$a" ;;
  *) set -- "$@" "$a" ;;
  esac
done
if [ -n "$d" ]; then "$real" "$@" >/dev/null || exit 2; exit "${OSH_FAKE_TAR_COMPARE:-0}"; fi
"$real" "$@" || exit $?
if [ -n "$c" ] && [ -n "${OSH_FAKE_TAR_ADD:-}" ]; then printf 'late' >"$OSH_FAKE_TAR_ADD"; fi
if [ -n "$c" ] && [ -n "${OSH_FAKE_TAR_PACK:-}" ]; then exit "$OSH_FAKE_TAR_PACK"; fi
exit 0
"#;

    const SHA_STUB: &str = r#"#!/bin/sh
for c in /usr/bin/sha256sum /bin/sha256sum /sbin/sha256sum /opt/homebrew/bin/gsha256sum; do
  [ -x "$c" ] && exec "$c" "$@"
done
exec shasum -a 256 "$@"
"#;

    const TAR_VARS: &[&str] = &[
        "OSH_FAKE_TAR_COMPARE",
        "OSH_FAKE_TAR_PACK",
        "OSH_FAKE_TAR_ADD",
    ];

    impl Drop for Sandbox {
        fn drop(&mut self) {
            for v in TAR_VARS {
                std::env::remove_var(v);
            }
        }
    }

    fn sandbox(tag: &str) -> Sandbox {
        let f = Fake::new(tag);
        let root = f.dir.parent().unwrap().to_path_buf();
        for (name, body) in [("tar", TAR_STUB), ("sha256sum", SHA_STUB)] {
            let p = root.join("bin").join(name);
            fs::write(&p, body).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for v in TAR_VARS {
            std::env::remove_var(v);
        }
        let (home, ws) = (root.join("home"), root.join("ws"));
        fs::create_dir_all(home.join("notes/deep")).unwrap();
        fs::create_dir_all(&ws).unwrap();
        fs::write(home.join("top.txt"), "top").unwrap();
        fs::write(home.join("notes/deep/a file.md"), "deep content").unwrap();
        fs::write(home.join("notes/empty"), "").unwrap();
        std::env::set_var("OSH_FAKE_EXEC_RUN", "1");
        point_at(&home, &ws);
        Sandbox { f, root, home, ws }
    }

    /// Aim the fake gateway's sandbox at another home and workspace.
    fn point_at(home: &Path, ws: &Path) {
        std::env::set_var("OSH_FAKE_SANDBOX_HOME", home);
        std::env::set_var("OSH_FAKE_SANDBOX_WS", ws);
    }

    fn mode(p: &Path) -> u32 {
        fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn sha(p: &Path) -> String {
        sha256_file(p).unwrap()
    }

    /// Files in the transfers folder other than the lock folder.
    fn archives(s: &Sandbox) -> Vec<String> {
        fs::read_dir(s.f.dir.join("transfers"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n != ".locks")
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn export_packs_every_file_into_a_private_archive_and_clears_the_stage() {
        let s = sandbox("tr-export");
        let v = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap();
        let archive = PathBuf::from(v["archive"].as_str().unwrap());
        let transfers = s.f.dir.join("transfers");
        assert_eq!(archive.parent().unwrap(), transfers.canonicalize().unwrap());
        assert_eq!(mode(&transfers), 0o700);
        assert_eq!(mode(&archive), 0o600);
        assert_eq!(v["name"], "sb1");
        assert_eq!(v["manifest"], sha(&archive));
        assert_eq!(v["files"], 3, "every file, not only the top-level entries");
        assert_eq!(v["bytes"], fs::metadata(&archive).unwrap().len());
        assert!(!s.ws.join(STAGE_OUT).exists(), "the stage is removed");
        let text = v.to_string();
        assert!(
            !text.contains("top.txt") && !text.contains("a file.md"),
            "{text}"
        );
        assert!(s.f.calls().contains("--timeout 600"), "{}", s.f.calls());
        assert_eq!(archives(&s).len(), 1);
    }

    #[test]
    fn exec_secs_is_the_limit_of_each_step() {
        let s = sandbox("tr-secs");
        export(&s.f.ctx(), "sb1", 3600).unwrap();
        assert!(s.f.calls().contains("--timeout 3600"), "{}", s.f.calls());
        assert!(!s.f.calls().contains("--timeout 600 "), "{}", s.f.calls());
    }

    #[test]
    fn a_file_changed_while_read_fails_the_export_and_leaves_no_archive() {
        let s = sandbox("tr-changed");
        std::env::set_var("OSH_FAKE_TAR_PACK", "1");
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert!(e.contains("changed while it was read"), "{e}");
        assert!(archives(&s).is_empty(), "{:?}", archives(&s));
        assert!(!s.ws.join(STAGE_OUT).exists());
        assert!(
            !s.f.calls().contains("sandbox download"),
            "nothing downloaded"
        );
    }

    #[test]
    fn any_other_tar_failure_fails_the_export() {
        let s = sandbox("tr-unreadable");
        std::env::set_var("OSH_FAKE_TAR_PACK", "2");
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert!(e.contains("could not be read"), "{e}");
        assert!(archives(&s).is_empty());
    }

    #[test]
    fn a_difference_found_by_the_compare_fails_the_export() {
        let s = sandbox("tr-compare");
        std::env::set_var("OSH_FAKE_TAR_COMPARE", "1");
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert!(e.contains("changed after it was packed"), "{e}");
        assert!(archives(&s).is_empty());
        assert!(!s.ws.join(STAGE_OUT).exists());
    }

    #[test]
    fn a_file_the_archive_lacks_fails_the_export_even_deep_in_the_tree() {
        let s = sandbox("tr-count");
        std::env::set_var("OSH_FAKE_TAR_ADD", s.home.join("notes/deep/late"));
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert!(e.contains("holds 4 files but the archive 3"), "{e}");
        assert!(archives(&s).is_empty());
    }

    #[test]
    fn a_copy_damaged_on_the_way_fails_the_export_and_is_removed() {
        let s = sandbox("tr-damaged");
        std::env::set_var("OSH_FAKE_DOWNLOAD_EXTRA", "x");
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert!(e.contains("does not match"), "{e}");
        assert!(archives(&s).is_empty(), "{:?}", archives(&s));
        assert!(!s.ws.join(STAGE_OUT).exists());
    }

    #[test]
    fn a_failed_download_fails_the_export_and_still_clears_the_stage() {
        let s = sandbox("tr-dlfail");
        std::env::set_var("OSH_FAKE_FAIL", "sandbox download");
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert!(e.contains("download"), "{e}");
        assert!(archives(&s).is_empty());
        assert!(!s.ws.join(STAGE_OUT).exists());
    }

    #[test]
    fn the_stage_is_left_out_when_the_workspace_is_the_home() {
        let s = sandbox("tr-wshome");
        point_at(&s.home, &s.home);
        let v = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap();
        assert_eq!(v["files"], 3);
        assert!(!s.home.join(STAGE_OUT).exists());
    }

    /// Export from the sandbox's home, then aim the sandbox at a new, different home.
    fn exported(s: &Sandbox) -> (Value, PathBuf) {
        let v = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap();
        let home2 = s.root.join("home2");
        fs::create_dir_all(&home2).unwrap();
        fs::write(home2.join("already-there"), "keep").unwrap();
        fs::write(home2.join("top.txt"), "older").unwrap();
        point_at(&home2, &home2);
        (v, home2)
    }

    #[test]
    fn import_unpacks_matches_and_keeps_the_archive_unless_asked() {
        let s = sandbox("tr-import");
        let (v, home2) = exported(&s);
        let archive = v["archive"].as_str().unwrap().to_string();
        let m = v["manifest"].as_str().unwrap().to_string();
        let r = import(&s.f.ctx(), "sb1", &archive, &m, DEFAULT_EXEC_SECS, false).unwrap();
        assert_eq!(r["matched"], true);
        assert_eq!(r["manifest"], m.as_str());
        assert_eq!(r["files"], 3);
        assert_eq!(r["archive_removed"], false);
        assert_eq!(fs::read_to_string(home2.join("top.txt")).unwrap(), "top");
        assert_eq!(
            fs::read_to_string(home2.join("notes/deep/a file.md")).unwrap(),
            "deep content"
        );
        assert!(
            home2.join("already-there").exists(),
            "files only in the new home stay"
        );
        assert!(!home2.join(STAGE_IN).exists(), "the stage is removed");
        assert!(Path::new(&archive).exists());
        let text = r.to_string();
        assert!(!text.contains("top.txt"), "{text}");
        // Again over the same home (a repeat after a cut-short import), now removing it.
        let r = import(&s.f.ctx(), "sb1", &archive, &m, DEFAULT_EXEC_SECS, true).unwrap();
        assert_eq!(r["archive_removed"], true);
        assert!(!Path::new(&archive).exists());
    }

    #[test]
    fn a_wrong_manifest_is_refused_before_anything_is_uploaded() {
        let s = sandbox("tr-wrongman");
        let (v, _) = exported(&s);
        let archive = v["archive"].as_str().unwrap();
        fs::write(&s.f.log, "").unwrap();
        let e = import(
            &s.f.ctx(),
            "sb1",
            archive,
            &"0".repeat(64),
            DEFAULT_EXEC_SECS,
            true,
        )
        .unwrap_err();
        assert!(e.contains("manifest differs"), "{e}");
        assert!(Path::new(archive).exists(), "the archive is kept");
        assert!(!s.f.calls().contains("sandbox upload"), "{}", s.f.calls());
    }

    #[test]
    fn a_difference_after_unpacking_fails_the_import_and_keeps_the_archive() {
        let s = sandbox("tr-impdiff");
        let (v, home2) = exported(&s);
        let archive = v["archive"].as_str().unwrap();
        std::env::set_var("OSH_FAKE_TAR_COMPARE", "1");
        let m = v["manifest"].as_str().unwrap();
        let e = import(&s.f.ctx(), "sb1", archive, m, DEFAULT_EXEC_SECS, true).unwrap_err();
        assert!(e.contains("manifest differs"), "{e}");
        assert!(Path::new(archive).exists(), "the archive is kept");
        assert!(!home2.join(STAGE_IN).exists(), "the stage is removed");
    }

    #[test]
    fn an_archive_outside_the_transfers_folder_is_refused_and_nothing_runs() {
        let s = sandbox("tr-outside");
        let (v, _) = exported(&s);
        let good = PathBuf::from(v["archive"].as_str().unwrap());
        let m = v["manifest"].as_str().unwrap().to_string();
        let transfers = s.f.dir.join("transfers");
        let outside = s.root.join("elsewhere.tar");
        fs::copy(&good, &outside).unwrap();
        let link = transfers.join("link.tar");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        fs::create_dir_all(transfers.join("sub")).unwrap();
        let nested = transfers.join("sub/x.tar");
        fs::copy(&good, &nested).unwrap();
        let hidden = transfers.join(".hidden.tar");
        fs::copy(&good, &hidden).unwrap();
        let sneaky = format!("{}/../elsewhere.tar", transfers.display());
        fs::write(&s.f.log, "").unwrap();
        for bad in [
            outside.to_string_lossy().into_owned(),
            link.to_string_lossy().into_owned(),
            nested.to_string_lossy().into_owned(),
            hidden.to_string_lossy().into_owned(),
            sneaky,
            transfers.to_string_lossy().into_owned(),
            transfers.join("missing.tar").to_string_lossy().into_owned(),
            "relative.tar".into(),
            String::new(),
        ] {
            let e = import(&s.f.ctx(), "sb1", &bad, &m, DEFAULT_EXEC_SECS, true).unwrap_err();
            assert!(e.contains("transfers"), "{bad}: {e}");
        }
        assert_eq!(s.f.calls(), "", "nothing reached openshell");
        assert!(outside.exists());
    }

    #[test]
    fn a_manifest_must_be_a_sha256() {
        let s = sandbox("tr-manfmt");
        let (v, _) = exported(&s);
        let archive = v["archive"].as_str().unwrap();
        for bad in ["", "abc", &"G".repeat(64), &"A".repeat(64)] {
            let e = import(&s.f.ctx(), "sb1", archive, bad, DEFAULT_EXEC_SECS, true).unwrap_err();
            assert!(e.contains("manifest"), "{bad}: {e}");
        }
    }

    #[test]
    fn a_second_transfer_of_the_same_sandbox_is_refused_while_one_runs() {
        let s = sandbox("tr-lock");
        let transfers = transfers_dir(&s.f.dir).unwrap();
        let held = lock(&transfers, "sb1").unwrap();
        let e = export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).unwrap_err();
        assert_eq!(e, "a transfer of sb1 is running");
        let e = import(&s.f.ctx(), "sb1", "x", &"0".repeat(64), 600, false).unwrap_err();
        assert_eq!(e, "a transfer of sb1 is running");
        assert!(
            lock(&transfers, "sb2").is_ok(),
            "another sandbox is not held up"
        );
        drop(held);
        assert!(export(&s.f.ctx(), "sb1", DEFAULT_EXEC_SECS).is_ok());
    }

    #[test]
    fn exec_secs_and_names_are_checked_before_anything_runs() {
        let s = sandbox("tr-args");
        for secs in [0, MAX_EXEC_SECS + 1] {
            assert!(export(&s.f.ctx(), "sb1", secs)
                .unwrap_err()
                .contains("exec_secs"));
        }
        assert!(export(&s.f.ctx(), "Bad Name", 600).is_err());
        assert_eq!(s.f.calls(), "");
    }

    #[test]
    fn the_scripts_are_strict() {
        assert!(
            !EXPORT_SCRIPT.contains("$? -eq 1"),
            "tar's exit 1 is a failure"
        );
        assert!(EXPORT_SCRIPT.contains("|| fail \"pack $?\""));
        assert!(
            EXPORT_SCRIPT.contains("tar -df \"$st\""),
            "compared with the home"
        );
        assert!(EXPORT_SCRIPT.contains("--hard-dereference"));
        assert!(IMPORT_SCRIPT.contains("tar -xpf") && IMPORT_SCRIPT.contains("tar -df"));
        for s in [EXPORT_SCRIPT, IMPORT_SCRIPT] {
            // Every tar and find speaks only to /dev/null or a pipe that counts: no file names.
            for l in s
                .lines()
                .filter(|l| l.contains("tar -") || l.contains("find ."))
            {
                assert!(l.contains("2>/dev/null") || l.contains("2>&1"), "{l}");
            }
        }
    }

    #[test]
    fn private_dir_is_0700_and_never_reuses_a_folder() {
        let s = sandbox("tr-private");
        let d = s.root.join("private");
        private_dir(&d).unwrap();
        assert_eq!(mode(&d), 0o700);
        assert!(
            private_dir(&d).is_err(),
            "an existing folder is not taken over"
        );
    }

    #[test]
    fn transfers_dir_repairs_its_mode_and_refuses_a_symlink() {
        let s = sandbox("tr-tdir");
        let t = s.f.dir.join("transfers");
        fs::create_dir_all(&t).unwrap();
        fs::set_permissions(&t, fs::Permissions::from_mode(0o755)).unwrap();
        transfers_dir(&s.f.dir).unwrap();
        assert_eq!(mode(&t), 0o700);
        fs::remove_dir_all(&t).unwrap();
        std::os::unix::fs::symlink(&s.root, &t).unwrap();
        assert!(transfers_dir(&s.f.dir).is_err());
    }
}
