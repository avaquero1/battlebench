//! The host's reads and writes inside a folder the model controls (a side's `work/` or `home/`) or inside a match
//! folder. A model can leave a symbolic link, a FIFO or a device where the host expects a plain file, and `fs::copy`,
//! `fs::write` and `read_to_string` follow a link: the host would then write its own files, or show a file the model
//! can't open. Everything that touches such a folder goes through this module instead.
//!
//! The rule: below `base`, every part of the path must be a real folder, and the last part a regular file or a real
//! folder. A link, a FIFO, a socket, a device, `..` or an absolute `rel` is refused with a reason that names the path.
//! `base` itself is the host's choice and may be a link (`matches/latest`). The check is an `lstat` of every part,
//! then the open uses `O_NOFOLLOW` and `O_NONBLOCK`, and the opened file's real path (`/proc/self/fd`) must be the
//! path asked for under `base`'s real path, so a folder swapped for a link between the check and the open is caught
//! (a write that was caught this way may have created an empty file in the folder the link points to). The box does not
//! run while the runner writes a round's records. It may still run while the runner copies a hand-in: at a cut the
//! runner copies tank.js first and then sends SIGINT (design 4.5), so `copy_out` reads at most a set number of bytes.
//! The viewer may read a match that is still being played.
//!
//! An error that `refuse` words (it has `REFUSED`) is what the side left in its folder: a link, a FIFO, a folder where a
//! file goes, a file it made read-only. Any other error (the host's disk is full, a read of the host's own file failed)
//! is the host's.

use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

#[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
const O_DIRECTORY: i32 = 0o40000;
#[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
const O_DIRECTORY: i32 = 0o200000;
const O_NONBLOCK: i32 = 0o4000;

#[derive(Clone, Copy, PartialEq)]
enum Want {
    File,
    Dir,
    /// A regular file that may not exist yet (the parts before it must be real folders, or missing).
    NewFile,
    /// A real folder that may not exist yet.
    NewDir,
}

fn what(m: &Metadata) -> &'static str {
    let t = m.file_type();
    if t.is_symlink() {
        "a symbolic link"
    } else if t.is_fifo() {
        "a FIFO"
    } else if t.is_socket() {
        "a socket"
    } else if t.is_block_device() || t.is_char_device() {
        "a device"
    } else if t.is_dir() {
        "a folder"
    } else {
        "a file"
    }
}

/// In every refusal's text: `is_refusal` finds it.
const REFUSED: &str = "(refused: the host takes only plain files and folders inside the folder)";

fn refuse(rel: &Path, why: &str) -> String {
    format!("{}: {why} {REFUSED}", rel.display())
}

/// An error from the system on `rel`: a refusal when what the side left there can cause it (no permission, a read-only
/// mount, a folder or a file in the wrong place, a link the open wouldn't follow, a FIFO with no reader), else the host's
/// own error (no space, an I/O error, anything else).
fn io_err(rel: &Path, e: &io::Error) -> String {
    // EPERM ENOENT ENXIO EACCES EEXIST ENOTDIR EISDIR ETXTBSY EROFS ENOTEMPTY ELOOP
    const SIDES: [i32; 11] = [1, 2, 6, 13, 17, 20, 21, 26, 30, 39, 40];
    if e.raw_os_error().is_some_and(|n| SIDES.contains(&n)) {
        refuse(rel, &e.to_string())
    } else {
        format!("{}: {e} (the host's error)", rel.display())
    }
}

/// True when `err` (from this module) is a refusal: the side's doing, not the host's.
pub fn is_refusal(err: &str) -> bool {
    err.contains(REFUSED)
}

/// The names in `rel`, or why it isn't a path inside its base.
fn names(rel: &Path) -> Result<Vec<OsString>, String> {
    let mut v = vec![];
    for c in rel.components() {
        match c {
            Component::Normal(n) => v.push(n.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => return Err(refuse(rel, "leaves the folder (..)")),
            Component::RootDir | Component::Prefix(_) => return Err(refuse(rel, "is an absolute path")),
        }
    }
    Ok(v)
}

/// `base/rel` and what `lstat` said about its last part (None: it is not there, and `want` allowed that).
fn check(base: &Path, rel: &Path, want: Want) -> Result<(PathBuf, Option<Metadata>), String> {
    let parts = names(rel)?;
    let mut p = base.to_path_buf();
    let mut shown = PathBuf::new();
    for (i, n) in parts.iter().enumerate() {
        p.push(n);
        shown.push(n);
        let last = i + 1 == parts.len();
        match std::fs::symlink_metadata(&p) {
            Ok(m) if last => {
                let ok = match want {
                    Want::File | Want::NewFile => m.is_file(),
                    Want::Dir | Want::NewDir => m.is_dir(),
                };
                return if ok { Ok((p, Some(m))) } else { Err(refuse(&shown, &format!("is {}", what(&m)))) };
            }
            Ok(m) if m.is_dir() => {}
            Ok(m) => return Err(refuse(&shown, &format!("is {}, not a folder", what(&m)))),
            Err(e) if e.kind() == io::ErrorKind::NotFound && matches!(want, Want::NewFile | Want::NewDir) => {
                for n in &parts[i + 1..] {
                    p.push(n);
                }
                return Ok((p, None));
            }
            Err(e) => return Err(io_err(&shown, &e)),
        }
    }
    // rel is empty: the base itself
    match std::fs::metadata(base) {
        Ok(m) if m.is_dir() && matches!(want, Want::Dir | Want::NewDir) => Ok((p, None)),
        Ok(_) => Err(refuse(rel, "is not a file")),
        Err(e) => Err(refuse(rel, &e.to_string())),
    }
}

/// `base/rel` when it is a regular file inside `base`.
pub fn host_file(base: &Path, rel: impl AsRef<Path>) -> Result<PathBuf, String> {
    check(base, rel.as_ref(), Want::File).map(|c| c.0)
}

/// `base/rel` when it is a real folder inside `base` (an empty `rel` is `base`).
pub fn host_dir(base: &Path, rel: impl AsRef<Path>) -> Result<PathBuf, String> {
    check(base, rel.as_ref(), Want::Dir).map(|c| c.0)
}

/// Opens `base/rel` for reading: a regular file inside `base`, checked, never a link, never waiting on a FIFO.
pub fn open_host_file(base: &Path, rel: impl AsRef<Path>) -> Result<File, String> {
    let rel = rel.as_ref();
    let (p, m) = check(base, rel, Want::File)?;
    let m = m.expect("a file that exists");
    let f = OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_NONBLOCK).open(&p).map_err(|e| io_err(rel, &e))?;
    let o = f.metadata().map_err(|e| io_err(rel, &e))?;
    if !o.is_file() || (o.dev(), o.ino()) != (m.dev(), m.ino()) {
        return Err(refuse(rel, "changed while it was opened"));
    }
    opened_here(&f, base, rel)?;
    Ok(f)
}

/// The text of `base/rel`, at most `max` bytes of it (bytes that aren't UTF-8 become U+FFFD).
pub fn read_host_text(base: &Path, rel: impl AsRef<Path>, max: u64) -> Result<String, String> {
    let rel = rel.as_ref();
    let mut s = vec![];
    open_host_file(base, rel)?.take(max).read_to_end(&mut s).map_err(|e| io_err(rel, &e))?;
    Ok(String::from_utf8_lossy(&s).into_owned())
}

/// The most a reader of a match folder takes of one of its files (a replay record of a long battle is several MB).
pub const READ_MAX: u64 = 256 << 20;

/// The bytes of `base/rel`, at most `max + 1` of them (more than `max` means the file is bigger than the reader takes).
pub fn read_host_bytes(base: &Path, rel: impl AsRef<Path>, max: u64) -> Result<Vec<u8>, String> {
    let rel = rel.as_ref();
    let mut b = vec![];
    open_host_file(base, rel)?.take(max + 1).read_to_end(&mut b).map_err(|e| io_err(rel, &e))?;
    Ok(b)
}

/// The JSON file `base/rel` (at most `READ_MAX` bytes of it).
pub fn read_host_json(base: &Path, rel: impl AsRef<Path>) -> Result<serde_json::Value, String> {
    let rel = rel.as_ref();
    let t = read_host_text(base, rel, READ_MAX)?;
    serde_json::from_str(&t).map_err(|e| format!("{}: {e}", base.join(rel).display()))
}

/// Creates (or empties) the regular file `base/rel` and opens it for writing. Missing folders on the way are made.
pub fn create_host_file(base: &Path, rel: impl AsRef<Path>) -> Result<File, String> {
    let rel = rel.as_ref();
    let (p, m) = check(base, rel, Want::NewFile)?;
    if m.is_none() {
        make_dirs(base, rel.parent().unwrap_or(Path::new("")))?;
    }
    let f = OpenOptions::new().write(true).create(true).truncate(false).custom_flags(O_NOFOLLOW | O_NONBLOCK).open(&p).map_err(|e| io_err(rel, &e))?;
    let o = f.metadata().map_err(|e| io_err(rel, &e))?;
    if !o.is_file() {
        return Err(refuse(rel, "changed while it was opened"));
    }
    opened_here(&f, base, rel)?;
    f.set_len(0).map_err(|e| io_err(rel, &e))?;
    Ok(f)
}

/// The open file really is `rel` under `base`'s real path: no folder on the way turned into a link since the check.
fn opened_here(f: &File, base: &Path, rel: &Path) -> Result<(), String> {
    use std::os::unix::io::AsRawFd;
    let real = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|e| io_err(rel, &e))?;
    let mut want = std::fs::canonicalize(base).map_err(|e| io_err(rel, &e))?;
    want.extend(names(rel)?);
    if real == want {
        Ok(())
    } else {
        Err(refuse(rel, "changed while it was opened"))
    }
}

/// Writes `bytes` to the regular file `base/rel`.
pub fn write_host_file(base: &Path, rel: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> Result<(), String> {
    use std::io::Write;
    let rel = rel.as_ref();
    create_host_file(base, rel)?.write_all(bytes.as_ref()).map_err(|e| io_err(rel, &e))
}

/// Makes the folder `base/rel` and the ones before it. A part that exists must be a real folder.
pub fn make_dirs(base: &Path, rel: impl AsRef<Path>) -> Result<PathBuf, String> {
    let rel = rel.as_ref();
    let (p, m) = check(base, rel, Want::NewDir)?;
    if m.is_none() {
        let mut at = base.to_path_buf();
        for n in names(rel)? {
            at.push(&n);
            match std::fs::create_dir(&at) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    check(base, at.strip_prefix(base).unwrap(), Want::Dir)?;
                }
                Err(e) => return Err(io_err(rel, &e)),
            }
        }
    }
    Ok(p)
}

/// Copies the host's file `from` to `base/rel`. `from` is the host's own (a pack file, a round's record).
pub fn copy_into(from: &Path, base: &Path, rel: impl AsRef<Path>) -> Result<(), String> {
    let rel = rel.as_ref();
    let mut src = File::open(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let mut dst = create_host_file(base, rel)?;
    io::copy(&mut src, &mut dst).map_err(|e| io_err(rel, &e))?;
    Ok(())
}

/// What `copy_out` did.
#[derive(Debug, PartialEq)]
pub enum Copied {
    /// The whole file.
    All,
    /// The file is over the limit, at least this many bytes: what was copied is only a part of it.
    TooBig(u64),
}

/// Copies the host's file `base/rel` (a model's file) to `to`, a path of the host's own, reading at most `max + 1` bytes
/// of it (the box may still be writing it).
pub fn copy_out(base: &Path, rel: impl AsRef<Path>, to: &Path, max: u64) -> Result<Copied, String> {
    let src = open_host_file(base, rel)?;
    let len = src.metadata().map(|m| m.len()).unwrap_or(0);
    let mut dst = File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let n = io::copy(&mut src.take(max + 1), &mut dst).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(if n > max || len > max { Copied::TooBig(n.max(len)) } else { Copied::All })
}

/// Copies the host's folder `from` to `base/rel`. A part of the source that is not a plain file or folder is refused too.
pub fn copy_tree_into(from: &Path, base: &Path, rel: impl AsRef<Path>) -> Result<(), String> {
    let rel = rel.as_ref();
    make_dirs(base, rel)?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let t = e.file_type().map_err(|e| e.to_string())?;
        let to = rel.join(e.file_name());
        if t.is_dir() {
            copy_tree_into(&e.path(), base, to)?;
        } else if t.is_file() {
            copy_into(&e.path(), base, to)?;
        } else {
            return Err(format!("{}: not a plain file or folder (refused)", e.path().display()));
        }
    }
    Ok(())
}

/// Calls `each` with the metadata of every entry below the real folder `base/rel` (files, links and the rest, never
/// following a link), at most `max` entries. Each folder is opened by name inside the folder opened before it
/// (`/proc/self/fd/<parent>/<name>`, with `O_NOFOLLOW`), so a folder the side swaps for a link while the walk runs is
/// not entered: the walk never leaves `base/rel`, even while the box runs.
/// Gives how many things the walk could not read: a folder it could not open or list, an entry it could not stat (a
/// side can make a folder of mode 0300, which can be written to and not listed). Those entries are missing from what
/// `each` saw, so a count of 0 is what says the walk was complete. An entry that went away or was swapped for a file or
/// a link while the walk ran is not one of them: it holds nothing the walk would have entered.
pub fn walk_tree(base: &Path, rel: impl AsRef<Path>, max: u32, each: &mut dyn FnMut(&Metadata)) -> Result<u32, String> {
    use std::os::unix::io::AsRawFd;
    fn open_dir(p: &Path) -> io::Result<File> {
        OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_DIRECTORY | O_NONBLOCK).open(p)
    }
    /// ENOENT ENOTDIR ELOOP: what a racing side leaves behind, not a folder that can't be read.
    fn gone(e: &io::Error) -> bool {
        e.raw_os_error().is_some_and(|n| [2, 20, 40].contains(&n))
    }
    fn walk(d: &File, n: &mut u32, unread: &mut u32, max: u32, each: &mut dyn FnMut(&Metadata)) {
        let at = PathBuf::from(format!("/proc/self/fd/{}", d.as_raw_fd()));
        let rd = match std::fs::read_dir(&at) {
            Ok(rd) => rd,
            Err(_) => {
                *unread += 1;
                return;
            }
        };
        for e in rd {
            let Ok(e) = e else {
                *unread += 1;
                continue;
            };
            *n += 1;
            if *n > max {
                return;
            }
            let m = match e.metadata() {
                Ok(m) => m,
                Err(e) => {
                    *unread += u32::from(!gone(&e));
                    continue;
                }
            };
            each(&m);
            if m.is_dir() {
                match open_dir(&at.join(e.file_name())) {
                    Ok(sub) => walk(&sub, n, unread, max, each),
                    Err(e) => *unread += u32::from(!gone(&e)),
                }
            }
        }
    }
    let rel = rel.as_ref();
    let p = host_dir(base, rel)?;
    let d = open_dir(&p).map_err(|e| io_err(rel, &e))?;
    opened_here(&d, base, rel)?;
    let (mut n, mut unread) = (0, 0);
    walk(&d, &mut n, &mut unread, max, each);
    Ok(unread)
}

/// Removes every regular file of `min_bytes` or more on disk (allocated blocks) in the tree `base/rel`, looking at no more
/// than `max` entries, the way `walk_tree` walks it: no link is followed and a link itself is never removed. Each file
/// is removed through its folder's open descriptor, so a folder swapped for a link meanwhile removes nothing outside.
/// Gives how many files were removed and their bytes. For a side that filled its disk (the runner's `free_disk`).
pub fn remove_big_files(base: &Path, rel: impl AsRef<Path>, min_bytes: u64, max: u32) -> Result<(u32, u64), String> {
    use std::os::unix::io::AsRawFd;
    fn open_dir(p: &Path) -> io::Result<File> {
        OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_DIRECTORY | O_NONBLOCK).open(p)
    }
    fn walk(d: &File, n: &mut u32, max: u32, min_bytes: u64, out: &mut (u32, u64)) {
        let at = PathBuf::from(format!("/proc/self/fd/{}", d.as_raw_fd()));
        let Ok(rd) = std::fs::read_dir(&at) else { return };
        for e in rd.flatten() {
            *n += 1;
            if *n > max {
                return;
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if let Ok(sub) = open_dir(&at.join(e.file_name())) {
                    walk(&sub, n, max, min_bytes, out);
                }
            } else if m.is_file() && m.blocks().saturating_mul(512) >= min_bytes && std::fs::remove_file(at.join(e.file_name())).is_ok() {
                out.0 += 1;
                out.1 += m.blocks() * 512;
            }
        }
    }
    let rel = rel.as_ref();
    let p = host_dir(base, rel)?;
    let d = open_dir(&p).map_err(|e| io_err(rel, &e))?;
    opened_here(&d, base, rel)?;
    let (mut n, mut out) = (0, (0, 0));
    walk(&d, &mut n, max, min_bytes, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bb-hostfile-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn remove_big_files_removes_only_big_plain_files_and_follows_no_link() {
        let d = tmp("big");
        let base = d.join("side");
        let outside = d.join("outside");
        std::fs::create_dir_all(base.join("work/deep")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let mib = |n: usize| vec![7u8; n << 20];
        std::fs::write(base.join("work/fill"), mib(3)).unwrap();
        std::fs::write(base.join("work/deep/fill"), mib(2)).unwrap();
        std::fs::write(base.join("work/tank.js"), "function tick(view) { return {}; }\n").unwrap();
        // sparse: 1 GiB long, nothing on disk
        std::fs::File::create(base.join("work/sparse")).unwrap().set_len(1 << 30).unwrap();
        std::fs::write(outside.join("host-big"), mib(2)).unwrap();
        symlink(outside.join("host-big"), base.join("work/link-to-big")).unwrap();
        symlink(&outside, base.join("work/link-dir")).unwrap();
        let (n, bytes) = remove_big_files(&base, "work", 1 << 20, 1000).unwrap();
        assert_eq!(n, 2);
        assert!(bytes >= 5 << 20, "{bytes}");
        assert!(!base.join("work/fill").exists() && !base.join("work/deep/fill").exists());
        assert!(base.join("work/tank.js").exists() && base.join("work/sparse").exists());
        assert!(std::fs::symlink_metadata(base.join("work/link-to-big")).unwrap().file_type().is_symlink(), "a link is never removed");
        assert_eq!(std::fs::metadata(outside.join("host-big")).unwrap().len(), 2 << 20, "nothing outside is touched");
        // work/ itself a link: refused, nothing removed
        std::fs::remove_dir_all(base.join("work")).unwrap();
        symlink(&outside, base.join("work")).unwrap();
        assert!(remove_big_files(&base, "work", 1 << 20, 1000).is_err());
        assert!(outside.join("host-big").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn mkfifo(p: &Path) {
        let ok = std::process::Command::new("mkfifo").arg(p).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "mkfifo");
    }

    #[test]
    fn plain_files_and_folders_pass() {
        let b = tmp("plain");
        std::fs::create_dir_all(b.join("a/b")).unwrap();
        std::fs::write(b.join("a/b/f.txt"), "hello").unwrap();
        assert_eq!(read_host_text(&b, "a/b/f.txt", 100).unwrap(), "hello");
        assert_eq!(read_host_text(&b, "./a/./b/f.txt", 3).unwrap(), "hel");
        assert_eq!(host_dir(&b, "a/b").unwrap(), b.join("a/b"));
        assert_eq!(host_dir(&b, "").unwrap(), b);
        write_host_file(&b, "x/y/z.txt", "new").unwrap();
        assert_eq!(std::fs::read_to_string(b.join("x/y/z.txt")).unwrap(), "new");
        write_host_file(&b, "x/y/z.txt", "again").unwrap();
        assert_eq!(std::fs::read_to_string(b.join("x/y/z.txt")).unwrap(), "again");
        assert!(host_file(&b, "a/b").is_err(), "a folder is not a file");
        assert!(host_file(&b, "nope").unwrap_err().contains("nope"));
    }

    #[test]
    fn the_tree_walk_never_follows_a_link_out() {
        let b = tmp("walk");
        let outside = tmp("walk-outside");
        for i in 0..5 {
            std::fs::write(outside.join(format!("o{i}")), "outside").unwrap();
        }
        std::fs::create_dir_all(b.join("work/sub")).unwrap();
        std::fs::write(b.join("work/a"), "12345").unwrap();
        std::fs::write(b.join("work/sub/b"), "1234567").unwrap();
        symlink(&outside, b.join("work/sub/linked")).unwrap();
        mkfifo(&b.join("work/fifo"));
        let (mut n, mut bytes) = (0, 0);
        walk_tree(&b, "work", 100, &mut |m| {
            n += 1;
            if m.is_file() {
                bytes += m.len();
            }
        })
        .unwrap();
        // a, sub, sub/b, the link itself and the FIFO: nothing of what the link points to
        assert_eq!((n, bytes), (5, 12));
        let mut n = 0;
        walk_tree(&b, "work", 2, &mut |_| n += 1).unwrap();
        assert_eq!(n, 2, "at most max entries");
        assert!(walk_tree(&b, "work/sub/linked", 100, &mut |_| ()).unwrap_err().contains("symbolic link"), "a linked start is refused");
    }

    /// Whether this user is held to a folder's mode: root lists a folder of mode 0300 and opens one of mode 0000, so a test of
    /// a folder the walk can't read has nothing to show when it runs as root (a stranger's container).
    fn modes_hold(b: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let d = b.join("modes-probe");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o300)).unwrap();
        let held = std::fs::read_dir(&d).is_err();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        held
    }

    #[test]
    fn the_tree_walk_says_what_it_could_not_read() {
        use std::os::unix::fs::PermissionsExt;
        let b = tmp("walk-unread");
        std::fs::create_dir_all(b.join("work/hide")).unwrap();
        std::fs::create_dir_all(b.join("work/open")).unwrap();
        std::fs::write(b.join("work/open/a"), "12345").unwrap();
        std::fs::write(b.join("work/hide/big"), "1234567").unwrap();
        let mut seen = 0;
        assert_eq!(walk_tree(&b, "work", 100, &mut |_| seen += 1).unwrap(), 0, "a complete walk reads everything");
        assert_eq!(seen, 4);
        if !modes_hold(&b) {
            eprintln!("the_tree_walk_says_what_it_could_not_read: the rest is skipped, this user can list a folder of mode 0300 (it is root)");
            return;
        }
        // mode 0300: the owner can write into it and can't list it (a side can do this to its own folder)
        std::fs::set_permissions(b.join("work/hide"), std::fs::Permissions::from_mode(0o300)).unwrap();
        let mut seen = 0;
        let unread = walk_tree(&b, "work", 100, &mut |_| seen += 1);
        std::fs::set_permissions(b.join("work/hide"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(unread.unwrap(), 1, "the folder it could not list is counted");
        assert_eq!(seen, 3, "and what it holds is not seen: hide, open, open/a");
        // the start itself unreadable: the walk can't begin, which is an error
        std::fs::set_permissions(b.join("work"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let r = walk_tree(&b, "work", 100, &mut |_| ());
        std::fs::set_permissions(b.join("work"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(r.is_err(), "a start that can't be opened is an error");
    }

    #[test]
    fn a_base_that_is_itself_a_link_is_the_hosts_choice() {
        let b = tmp("baselink");
        std::fs::create_dir_all(b.join("real")).unwrap();
        std::fs::write(b.join("real/f"), "x").unwrap();
        symlink(b.join("real"), b.join("latest")).unwrap();
        assert_eq!(read_host_text(&b.join("latest"), "f", 10).unwrap(), "x");
    }

    #[test]
    fn links_fifos_and_paths_out_of_the_base_are_refused() {
        let b = tmp("refuse");
        let outside = tmp("refuse-outside");
        std::fs::write(outside.join("secret.txt"), "SECRET").unwrap();
        std::fs::create_dir_all(outside.join("dir")).unwrap();
        std::fs::create_dir_all(b.join("work")).unwrap();
        symlink(outside.join("secret.txt"), b.join("work/f.js")).unwrap();
        symlink(outside.join("dir"), b.join("work/d")).unwrap();
        symlink("f.js", b.join("work/in-box.js")).unwrap();
        mkfifo(&b.join("work/fifo.js"));
        let e = read_host_text(&b, "work/f.js", 100).unwrap_err();
        assert!(e.contains("work/f.js") && e.contains("symbolic link"), "{e}");
        assert!(read_host_text(&b, "work/in-box.js", 100).unwrap_err().contains("symbolic link"), "a link inside the base is refused too");
        assert!(read_host_text(&b, "work/d/anything", 100).unwrap_err().contains("work/d: is a symbolic link, not a folder"));
        assert!(host_dir(&b, "work/d").unwrap_err().contains("symbolic link"));
        assert!(read_host_text(&b, "work/fifo.js", 100).unwrap_err().contains("FIFO"), "a FIFO is refused, not waited on");
        assert!(open_host_file(&b, "../refuse-outside/secret.txt").unwrap_err().contains("leaves the folder"));
        assert!(open_host_file(&b, "/etc/passwd").unwrap_err().contains("absolute"));
        assert!(open_host_file(&b, "work/../../x").unwrap_err().contains("leaves the folder"));
        assert!(open_host_file(&b, "/dev/null").is_err());
    }

    #[test]
    fn a_write_never_goes_through_a_link() {
        let b = tmp("write");
        let outside = tmp("write-outside");
        std::fs::write(outside.join("target.txt"), "ORIGINAL").unwrap();
        std::fs::create_dir_all(outside.join("dir")).unwrap();
        std::fs::create_dir_all(b.join("work")).unwrap();
        symlink(outside.join("target.txt"), b.join("work/s.js")).unwrap();
        symlink(outside.join("dir"), b.join("work/rounds")).unwrap();
        assert!(write_host_file(&b, "work/s.js", "EVIL").unwrap_err().contains("symbolic link"));
        assert!(write_host_file(&b, "work/rounds/1/a.txt", "EVIL").unwrap_err().contains("work/rounds"));
        let src = b.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), "A").unwrap();
        assert!(copy_tree_into(&src, &b, "work/rounds").unwrap_err().contains("symbolic link"));
        assert!(make_dirs(&b, "work/rounds/1").is_err());
        assert_eq!(std::fs::read_to_string(outside.join("target.txt")).unwrap(), "ORIGINAL");
        assert_eq!(std::fs::read_dir(outside.join("dir")).unwrap().count(), 0, "nothing was written into the linked folder");
    }

    #[test]
    fn copy_out_reads_at_most_the_limit() {
        let b = tmp("copyout");
        std::fs::write(b.join("small.js"), "12345").unwrap();
        std::fs::write(b.join("big.js"), vec![b'x'; 5000]).unwrap();
        assert_eq!(copy_out(&b, "small.js", &b.join("s.out"), 5).unwrap(), Copied::All);
        assert_eq!(std::fs::read(b.join("s.out")).unwrap(), b"12345");
        assert_eq!(copy_out(&b, "big.js", &b.join("b.out"), 100).unwrap(), Copied::TooBig(5000));
        assert!(std::fs::metadata(b.join("b.out")).unwrap().len() <= 101, "no more than the limit and one byte was copied");
    }

    #[test]
    fn a_refusal_is_told_from_the_hosts_own_error() {
        let b = tmp("whose");
        std::fs::create_dir_all(b.join("work")).unwrap();
        symlink("/tmp", b.join("work/l")).unwrap();
        assert!(is_refusal(&write_host_file(&b, "work/l/x", "x").unwrap_err()), "a link is the side's");
        std::fs::write(b.join("work/ro.txt"), "x").unwrap();
        std::fs::set_permissions(b.join("work/ro.txt"), std::os::unix::fs::PermissionsExt::from_mode(0o444)).unwrap();
        assert!(is_refusal(&write_host_file(&b, "work/ro.txt", "y").unwrap_err()), "a read-only file is the side's");
        let host = io_err(Path::new("work/a"), &io::Error::from_raw_os_error(28));
        assert!(!is_refusal(&host) && host.contains("the host's error"), "a full disk is the host's: {host}");
        assert!(!is_refusal(&io_err(Path::new("work/a"), &io::Error::from_raw_os_error(5))), "EIO is the host's");
    }

    #[test]
    fn copy_tree_copies_a_plain_tree_and_refuses_a_link_in_the_source() {
        let b = tmp("tree");
        let src = b.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.txt"), "A").unwrap();
        std::fs::write(src.join("sub/b.txt"), "B").unwrap();
        copy_tree_into(&src, &b, "out/copy").unwrap();
        assert_eq!(std::fs::read_to_string(b.join("out/copy/sub/b.txt")).unwrap(), "B");
        symlink("a.txt", src.join("l")).unwrap();
        assert!(copy_tree_into(&src, &b, "out/copy2").unwrap_err().contains("not a plain file"));
    }
}
