// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I90 — Shared utilities & data structures

//! The compiler's ONE way to reach the file system.
//!
//! **The rule:** compiler code (`src/`) never opens, lists, creates, removes or inspects a
//! file or directory from a string or a bare `Path` — it builds a [`PathText`] and calls
//! the operation here.  `guard` counts every direct access outside this module against a
//! baseline that may only shrink, so a new one fails the build and the old ones migrate.
//!
//! Why: loft programs reach files through the runtime, which is platform-neutral; the
//! COMPILER's own file handling kept attracting Windows defects, each a decision taken on
//! path text — a mixed `D:\a\loft/default\x` missing a `"/default/"` pattern, a verbatim
//! `\\?\D:\…` that never equals its plain twin, a `dir/` that is not `dir`, `pkg` claiming
//! `pkg2/x`, an error that says "No such file or directory" without saying which.  Here a
//! path is parsed once under an explicit flavor ([`path`]), so every Windows rule is a unit
//! test on any host, and every operation's error names its path.

// @PLN184 A1: this module IS the one way to the file system.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]
mod emulated;
pub mod path;

#[cfg(test)]
pub(crate) use path::on_emulated_windows;
pub use path::{EMULATED_DRIVE, Flavor, PathText};
/// The handle and the facts this module's operations answer (`open`, `metadata`), named
/// here so a caller that only passes them on need not reach into `std::fs` (@PLN184 B2).
pub use std::fs::{File, Metadata};

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

impl PathText {
    /// A host path the OS handed over (`current_exe`, a directory listing, a home dir).  A
    /// name that is not UTF-8 is shown with U+FFFD and kept in the OS's own spelling, so the
    /// path still reaches the file it came from (`@FR-Path-Utf8`).
    #[must_use]
    pub fn from_os(path: &Path) -> PathText {
        PathText::keeping_os_names(PathText::host(&path.to_string_lossy()), path)
    }

    /// The spelling the OS is handed.  A HOST path reaches the OS as it is, and under the
    /// emulated host (`LOFT_POISON_HOST`) a path in the program's Windows spelling reaches the
    /// place it names; any other path parsed under the other flavor (a test's Windows path on
    /// Linux) is not a file here.
    fn os(&self) -> io::Result<PathBuf> {
        if self.is_empty() {
            // As `std`: an empty path names no file, where `.` is the current directory.
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "an empty path names no file",
            ));
        }
        if self.flavor() == Flavor::HOST {
            Ok(self.os_spelling())
        } else if self.flavor() == Flavor::program_host() {
            emulated::os(self)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}: not a path on this platform", self.portable()),
            ))
        }
    }

    /// A host path the OS handed over, in the flavor of `asked` — the path whose operation
    /// answered it — so a listing or a resolution of an emulated path stays emulated.
    fn from_os_as(path: &Path, asked: &PathText) -> PathText {
        let real = PathText::from_os(path);
        if asked.flavor() == Flavor::HOST {
            real
        } else {
            real.for_program()
        }
    }
}

/// Name the path in an error: a bare `io::Error` says what failed, never where.
fn named<T>(path: &PathText, r: io::Result<T>) -> io::Result<T> {
    r.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.portable())))
}

fn run<T>(path: &PathText, op: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let os = path.os()?;
    named(path, op(&os))
}

/// What an operation here takes as its path: a [`PathText`], or a host path the compiler
/// holds (`&Path`, `&PathBuf`, `&str`, `&String`, `&OsStr`), parsed once, here, by the host's
/// rules — a name that is not text keeps the OS's own spelling (`@FR-Path-Utf8`).
pub trait HostPath {
    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText>;

    /// The path itself, when handing it to the OS unparsed reaches exactly the place its
    /// `PathText` would: see [`plain_host`].  The probes and plain reads take this route, so
    /// a project-root walk-up allocates nothing per directory level (loft#1772).
    fn plain_host(&self) -> Option<&Path> {
        None
    }
}

/// Is `p` already the spelling its [`PathText`] renders — a Unix host, no emulated platform,
/// valid text, and no empty, `.` or `..` name and no trailing separator — so the OS can be
/// handed `p` as it is?  Anything else takes the parsed route, with its rules.
fn plain_host(p: &Path) -> Option<&Path> {
    if Flavor::HOST != Flavor::Unix || Flavor::emulating() {
        return None;
    }
    let s = p.to_str()?;
    if s.is_empty() || (s.len() > 1 && s.ends_with('/')) {
        return None;
    }
    let body = s.strip_prefix('/').unwrap_or(s);
    (body.is_empty()
        || body
            .split('/')
            .all(|n| !n.is_empty() && n != "." && n != ".."))
    .then_some(p)
}

/// A plain path's text and its last name (`None` for the root), as `PathText` parses them.
fn plain_parts(p: &Path) -> (&str, Option<&str>) {
    let s = p.to_str().unwrap_or("");
    let last = if s == "/" { None } else { s.rsplit('/').next() };
    (s, last)
}

/// `PathText::extension`'s rule on one name: after the last dot, `None` for `.hidden`.
fn name_extension(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    (dot > 0).then(|| &name[dot + 1..])
}

/// An error from the plain route, naming its path as the parsed route does.
fn named_plain<T>(p: &Path, r: io::Result<T>) -> io::Result<T> {
    r.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display())))
}

impl HostPath for PathText {
    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        std::borrow::Cow::Borrowed(self)
    }
}

impl HostPath for Path {
    fn plain_host(&self) -> Option<&Path> {
        plain_host(self)
    }

    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        std::borrow::Cow::Owned(PathText::from_os(self))
    }
}

impl HostPath for PathBuf {
    fn plain_host(&self) -> Option<&Path> {
        plain_host(self)
    }

    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        self.as_path().to_path_text()
    }
}

impl HostPath for std::ffi::OsStr {
    fn plain_host(&self) -> Option<&Path> {
        plain_host(Path::new(self))
    }

    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        Path::new(self).to_path_text()
    }
}

impl HostPath for str {
    fn plain_host(&self) -> Option<&Path> {
        plain_host(Path::new(self))
    }

    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        Path::new(self).to_path_text()
    }
}

impl HostPath for String {
    fn plain_host(&self) -> Option<&Path> {
        plain_host(Path::new(self.as_str()))
    }

    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        Path::new(self.as_str()).to_path_text()
    }
}

impl<T: HostPath + ?Sized> HostPath for &T {
    fn to_path_text(&self) -> std::borrow::Cow<'_, PathText> {
        (**self).to_path_text()
    }

    fn plain_host(&self) -> Option<&Path> {
        (**self).plain_host()
    }
}

/// The file's text.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn read_to_string(path: impl HostPath) -> io::Result<String> {
    if let Some(p) = path.plain_host() {
        return named_plain(p, std::fs::read_to_string(p));
    }
    let path = &*path.to_path_text();
    run(path, |p| std::fs::read_to_string(p))
}

/// The file's bytes.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn read(path: impl HostPath) -> io::Result<Vec<u8>> {
    if let Some(p) = path.plain_host() {
        return named_plain(p, std::fs::read(p));
    }
    let path = &*path.to_path_text();
    run(path, |p| std::fs::read(p))
}

/// Replace the file's content (creating it).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn write(path: impl HostPath, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| {
        std::fs::write(p, contents)?;
        emulated::stream_base(path, p)
    })
}

/// Create the directory and every missing parent.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn create_dir_all(path: impl HostPath) -> io::Result<()> {
    let path = &*path.to_path_text();
    if path.is_empty() {
        // As `std`: there is nothing to create, which is not a failure.
        return Ok(());
    }
    run(path, |p| std::fs::create_dir_all(p))
}

///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn remove_file(path: impl HostPath) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::remove_file(p))
}

/// Create the directory; its parent must exist.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn create_dir(path: impl HostPath) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::create_dir(p))
}

/// Remove the EMPTY directory.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn remove_dir(path: impl HostPath) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::remove_dir(p))
}

/// Remove the directory and everything in it.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn remove_dir_all(path: impl HostPath) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::remove_dir_all(p))
}

///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn copy(from: impl HostPath, to: impl HostPath) -> io::Result<u64> {
    let (from, to) = (&*from.to_path_text(), &*to.to_path_text());
    let dest = to.os()?;
    run(from, |p| std::fs::copy(p, &dest))
}

///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn rename(from: impl HostPath, to: impl HostPath) -> io::Result<()> {
    let (from, to) = (&*from.to_path_text(), &*to.to_path_text());
    let dest = to.os()?;
    run(from, |p| std::fs::rename(p, &dest))
}

/// Open the file for reading.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn open(path: impl HostPath) -> io::Result<std::fs::File> {
    if let Some(p) = path.plain_host() {
        return named_plain(p, std::fs::File::open(p));
    }
    let path = &*path.to_path_text();
    run(path, |p| std::fs::File::open(p))
}

/// Create (or truncate) the file for writing.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn create(path: impl HostPath) -> io::Result<std::fs::File> {
    let path = &*path.to_path_text();
    run(path, |p| {
        let opened = std::fs::File::create(p)?;
        emulated::stream_base(path, p)?;
        Ok(opened)
    })
}

/// Open the file for appending, creating it when absent: a log several writers add lines to
/// (`crate::fault_log`).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn open_append(path: impl HostPath) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    open_with(path, &options)
}

/// Open an existing file for reading AND writing, neither creating nor truncating it.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn open_read_write(path: impl HostPath) -> io::Result<std::fs::File> {
    let path = &*path.to_path_text();
    run(path, |p| {
        std::fs::OpenOptions::new().read(true).write(true).open(p)
    })
}

/// Open the file for reading AND writing, creating it when absent and never truncating it: the
/// file a file-backed store maps (`crate::mmap_file`).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn open_or_create_read_write(path: impl HostPath) -> io::Result<std::fs::File> {
    let path = &*path.to_path_text();
    run(path, |p| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(p)
    })
}

/// Open the file for writing, creating it if absent and never truncating it: the handle a
/// process takes an exclusive `lock()` on to serialise a read-modify-write of a sibling file
/// (the test ledger's merge, `crate::ledger`).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn open_lock_file(path: impl HostPath) -> io::Result<std::fs::File> {
    let path = &*path.to_path_text();
    run(path, |p| {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(p)
    })
}

/// Take the lock of an [`open_lock_file`] handle without waiting: `false` when another handle
/// holds it.
///
/// # Errors
/// The OS's error where the file system keeps no locks.
pub fn try_lock_file(f: &std::fs::File) -> io::Result<bool> {
    match f.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Set the file's modification time.  The handle is opened for WRITE only on Windows, where
/// `SetFileTime` needs it; on Unix `futimens` works on a read-only descriptor, and the files
/// touched are cached executables and loaded cdylibs — a write handle on a Mach-O another
/// process is running is what macOS's code-signing checks act on (a cached native test
/// binary was killed by a signal on its first run after a write handle was taken everywhere).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn set_modified(path: impl HostPath, when: std::time::SystemTime) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(cfg!(windows))
            .open(p)?
            .set_modified(when)
    })
}

/// Open the file with `options` (append, create-new, …).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn open_with(path: impl HostPath, options: &std::fs::OpenOptions) -> io::Result<std::fs::File> {
    let path = &*path.to_path_text();
    run(path, |p| {
        let opened = options.open(p)?;
        emulated::stream_base(path, p)?;
        Ok(opened)
    })
}

///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn metadata(path: impl HostPath) -> io::Result<std::fs::Metadata> {
    if let Some(p) = path.plain_host() {
        return named_plain(p, std::fs::metadata(p));
    }
    let path = &*path.to_path_text();
    run(path, |p| std::fs::metadata(p))
}

/// The entries of a directory, SORTED: listing order is the file system's (hash order on
/// one, name order on another), and nothing the compiler derives from a listing may
/// depend on which machine produced it.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn read_dir(path: impl HostPath) -> io::Result<Vec<PathText>> {
    let path = &*path.to_path_text();
    run(path, |p| {
        let mut out = Vec::new();
        let mut unspellable = false;
        // An entry the OS cannot hand over is left out: one bad entry degrades itself, never
        // the listing.
        for entry in std::fs::read_dir(p)?.flatten() {
            let entry = entry.path();
            // `@FR-Path-Utf8` — listed, shown with U+FFFD, kept in the OS's own spelling.
            unspellable |= entry.file_name().and_then(|n| n.to_str()).is_none();
            if path.flavor() != Flavor::HOST && emulated::is_stream(&entry) {
                continue;
            }
            out.push(PathText::from_os_as(&entry, path));
        }
        // One rendering per entry: a cache directory lists tens of thousands of names, and a
        // key rendered per comparison made the sort the larger part of a run that prunes it.
        out.sort_by_cached_key(PathText::portable);
        if unspellable {
            log_once(
                &path.portable(),
                &format!(
                    "`{}` holds a name that is not valid text; it is listed with U+FFFD in \
                     its place, and no path can name it (formal/paths.md)",
                    path.portable()
                ),
            );
        }
        Ok(out)
    })
}

/// When the file was last modified, at the resolution its platform keeps: under the emulated
/// Windows host (`LOFT_POISON_HOST`), NTFS's 100 ns, so a comparison against a time Windows
/// stored is not decided by digits Windows never had (@PLN184 W1.4).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn modified(path: impl HostPath) -> io::Result<std::time::SystemTime> {
    let path = &*path.to_path_text();
    let at = run(path, |p| std::fs::metadata(p)?.modified())?;
    if path.flavor() == Flavor::HOST {
        return Ok(at);
    }
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let ticks = since.as_nanos() / 100;
    Ok(std::time::UNIX_EPOCH
        + std::time::Duration::from_nanos(u64::try_from(ticks * 100).unwrap_or(u64::MAX)))
}

/// The entry's metadata without following a symbolic link (`std`: `fs::symlink_metadata`).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn symlink_metadata(path: impl HostPath) -> io::Result<std::fs::Metadata> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::symlink_metadata(p))
}

/// The metadata of a path that is itself a directory — not a link to one — from ONE look
/// (`lstat`), so a check of its owner and mode reads the entry that was tested; `None` for
/// anything else or an error.
#[must_use]
pub fn own_dir_metadata(path: impl HostPath) -> Option<std::fs::Metadata> {
    symlink_metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_dir)
}

/// Set the file's permissions.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn set_permissions(path: impl HostPath, perms: std::fs::Permissions) -> io::Result<()> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::set_permissions(p, perms))
}

/// The bytes the file system holds for the file — its blocks, not its length — on a Unix host,
/// so a caller can tell a sparse file from a filled one; `None` where that is not known (a
/// missing file, or a host whose metadata does not say).
#[must_use]
pub fn allocated_bytes(path: impl HostPath) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        metadata(path).ok().map(|m| m.blocks() * 512)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Make the file executable by everyone and writable by its owner (mode `0o755`): a script a
/// test or a build writes and then runs.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
#[cfg(unix)]
pub fn set_executable(path: impl HostPath) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Where a symbolic link points, as the OS spells it.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn read_link(path: impl HostPath) -> io::Result<PathBuf> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::read_link(p))
}

/// A second name `link` for the file `from` (`std`: `fs::hard_link`).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn hard_link(from: impl HostPath, link: impl HostPath) -> io::Result<()> {
    let (from, link) = (&*from.to_path_text(), &*link.to_path_text());
    let dest = link.os()?;
    run(from, |p| std::fs::hard_link(p, &dest))
}

/// [`symlink`], where this machine lets the process make one: `false` where Windows asks for a
/// privilege the process does not hold.
///
/// # Errors
/// Any other refusal of [`symlink`].
pub fn symlink_if_allowed(target: impl HostPath, link: impl HostPath) -> io::Result<bool> {
    // `ERROR_PRIVILEGE_NOT_HELD`; on Unix the number names no error.
    const PRIVILEGE_NOT_HELD: i32 = 1314;
    match symlink(target, link) {
        Err(e) if e.raw_os_error() == Some(PRIVILEGE_NOT_HELD) => Ok(false),
        made => made.map(|()| true),
    }
}

/// A symbolic link `link` naming `target`.  On Windows a link is a file link or a directory
/// link; it is the kind `target` is.
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn symlink(target: impl HostPath, link: impl HostPath) -> io::Result<()> {
    let (target, link) = (&*target.to_path_text(), &*link.to_path_text());
    let to = target.os()?;
    run(link, |p| {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&to, p)
        }
        #[cfg(windows)]
        {
            if to.is_dir() {
                std::os::windows::fs::symlink_dir(&to, p)
            } else {
                std::os::windows::fs::symlink_file(&to, p)
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (&to, p);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no symbolic links on this target",
            ))
        }
    })
}

/// Create the file, failing when it exists (`std`: `File::create_new`).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn create_new(path: impl HostPath) -> io::Result<std::fs::File> {
    let path = &*path.to_path_text();
    run(path, |p| std::fs::File::create_new(p))
}

/// Make `path` the process's current directory.  The first change records the directory
/// the process was launched in ([`launch_dir`]).
///
/// # Errors
/// The OS's error, naming the path; `InvalidInput` for a path of the other flavor.
pub fn set_current_dir(path: impl HostPath) -> io::Result<()> {
    let _ = launch_dir();
    let path = &*path.to_path_text();
    run(path, |p| std::env::set_current_dir(p))
}

/// The process's command line as text, its own name first.  An argument that is not UTF-8 has
/// U+FFFD for what is not (`@FR-Path-Utf8`), where `std::env::args` panics.
#[must_use]
pub fn command_line() -> Vec<String> {
    std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// Why loft cannot work with `path` as a file, a directory or a name: its bytes are not UTF-8,
/// so no loft text spells it (`@FR-Path-Utf8`).  `None` when they are.
#[must_use]
pub fn unspellable(path: &std::ffi::OsStr) -> Option<String> {
    if path.to_str().is_some() {
        return None;
    }
    // Each byte that is no text is shown as its number.
    let mut shown = String::new();
    for part in path.as_encoded_bytes().utf8_chunks() {
        shown.push_str(part.valid());
        for byte in part.invalid() {
            let _ = write!(shown, "\\x{byte:02X}");
        }
    }
    Some(format!(
        "\"{shown}\" is not valid UTF-8, so loft cannot name it: rename the file or directory"
    ))
}

/// The directory the process was launched in — its current directory before loft first
/// changed it (a program run anchors file access at its own directory).  What a path the
/// USER typed, outside any program (`LOFT_OP_CENSUS=out.tsv`), is relative to.
#[must_use]
pub fn launch_dir() -> Option<std::path::PathBuf> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| std::env::current_dir().ok()).clone()
}

/// Load the dynamic library `name`.  A name with a separator is a FILE (relative to the
/// current directory, so it is made absolute: the parsed path drops a leading `./`, and
/// `dlopen` would then search for it); a bare name asks the dynamic linker's search path.
///
/// # Safety
/// Loading runs the library's initialisers: the caller vouches for what it loads, as with
/// `libloading::Library::new`.
///
/// # Errors
/// The loader's own text, unprefixed: the callers name the library, and a diagnostic that
/// reads the missing dependency from the start of that text keeps working.
#[cfg(feature = "native-extensions")]
pub unsafe fn load_library(name: impl AsRef<Path>) -> Result<libloading::Library, String> {
    let given = name.as_ref();
    let at = if given.to_string_lossy().contains(std::path::is_separator) {
        let os = PathText::from_os(given).os().map_err(|e| e.to_string())?;
        std::path::absolute(&os).unwrap_or(os)
    } else {
        given.to_path_buf()
    };
    // Windows looks for a library's own imports beside the program, not beside the library,
    // so a hosted unit that imports its package's `[c] shim` from the same `native-auto/`
    // did not load unless something had loaded the shim first.  A FILE is loaded with
    // `LOAD_WITH_ALTERED_SEARCH_PATH`: its directory takes the program directory's place in
    // the search, as a run path does elsewhere.
    #[cfg(windows)]
    let loaded = if at.is_absolute() {
        // SAFETY: the caller's contract, stated above.
        unsafe {
            libloading::os::windows::Library::load_with_flags(
                &at,
                libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        }
        .map(libloading::Library::from)
    } else {
        // SAFETY: the caller's contract, stated above.
        unsafe { libloading::Library::new(&at) }
    };
    #[cfg(not(windows))]
    // SAFETY: the caller's contract, stated above.
    let loaded = unsafe { libloading::Library::new(&at) };
    // The loader's reason is the error's SOURCE on Windows (`LoadLibraryExW failed` alone
    // named none): the whole chain, in order.
    loaded.map_err(|e| {
        let mut text = e.to_string();
        let mut cause: Option<&dyn std::error::Error> = std::error::Error::source(&e);
        while let Some(s) = cause {
            text.push_str(": ");
            text.push_str(&s.to_string());
            cause = s.source();
        }
        text
    })
}

#[must_use]
pub fn exists(path: impl HostPath) -> bool {
    if let Some(p) = path.plain_host() {
        return p.exists();
    }
    let path = &*path.to_path_text();
    path.os().is_ok_and(|p| p.exists())
}

#[must_use]
pub fn is_file(path: impl HostPath) -> bool {
    if let Some(p) = path.plain_host() {
        return p.is_file();
    }
    let path = &*path.to_path_text();
    path.os().is_ok_and(|p| p.is_file())
}

#[must_use]
pub fn is_dir(path: impl HostPath) -> bool {
    if let Some(p) = path.plain_host() {
        return p.is_dir();
    }
    let path = &*path.to_path_text();
    path.os().is_ok_and(|p| p.is_dir())
}

/// Is the path itself a symbolic link (the link, not what it names)?
#[must_use]
pub fn is_symlink(path: impl HostPath) -> bool {
    if let Some(p) = path.plain_host() {
        return std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    }
    let path = &*path.to_path_text();
    path.os()
        .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
}

/// The resolved path, in the plain spelling every other path in the process uses (never
/// Windows's verbatim `\\?\D:\…`) — `None` when it does not exist.
#[must_use]
pub fn canonical(path: impl HostPath) -> Option<PathText> {
    let path = &*path.to_path_text();
    let os = path.os().ok()?;
    std::fs::canonicalize(os)
        .ok()
        .map(|abs| PathText::from_os_as(&abs, path))
}

/// Do two spellings name the same file on disk?  `false` when either does not exist.
#[must_use]
pub fn same_file(a: impl HostPath, b: impl HostPath) -> bool {
    let (a, b) = (&*a.to_path_text(), &*b.to_path_text());
    match (canonical(a), canonical(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Are `a` and `b` one FILE on disk, a hard link included?  [`same_file`] compares canonical
/// paths, which differ for two links to one inode: cargo's per-unit layout uplifts
/// `<profile>/libloft.rlib` as a hard link to `build/loft/<hash>/out/libloft.rlib`.  Unix
/// compares device and inode; elsewhere the paths, or else size and modification time.
#[must_use]
pub fn same_file_identity(a: impl HostPath, b: impl HostPath) -> bool {
    let (a, b) = (&*a.to_path_text(), &*b.to_path_text());
    if same_file(a, b) {
        return true;
    }
    let (Ok(x), Ok(y)) = (metadata(a), metadata(b)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        x.dev() == y.dev() && x.ino() == y.ino()
    }
    #[cfg(not(unix))]
    {
        x.len() == y.len() && x.modified().is_ok_and(|m| y.modified().ok() == Some(m))
    }
}

/// Does `path` on disk live inside `dir` on disk?  `false` when either does not exist.
#[must_use]
pub fn is_under_canonical(path: impl HostPath, dir: impl HostPath) -> bool {
    let (path, dir) = (&*path.to_path_text(), &*dir.to_path_text());
    match (canonical(path), canonical(dir)) {
        (Some(p), Some(d)) => p.starts_with(&d),
        _ => false,
    }
}

/// A path a loft PROGRAM handed the runtime, as the host spelling to open — or the refusal
/// to log (`@FR-Path-Refuse`).  [`PathText::program`] is the rule; this renders it.  An empty
/// path is passed through: there is no name to judge, and it names nothing.
///
/// # Errors
/// The refused name and why.
pub fn program_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    PathText::program(raw).map(|p| p.native())
}

/// `@FR-Path-Refuse` — the one log line for a refused path, once per path per process: one
/// program operation resolves its path more than once (`file(p).write(..)` does twice), and a
/// refusal said three times reads as three problems.
pub fn log_refusal_once(raw: &str, why: &str) {
    log_once(raw, &format!("the path `{raw}` is refused: {why}"));
}

/// One log line per `key` per process.
fn log_once(key: &str, line: &str) {
    static SAID: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
        std::sync::Mutex::new(None);
    let first = SAID.lock().map_or(true, |mut said| {
        said.get_or_insert_with(Default::default)
            .insert(key.to_string())
    });
    if first {
        crate::loft_eprintln!("loft: {line}");
    }
}

/// Open a resolved path for reading; a refused one (`None`) opens with [`path_refused`].
///
/// # Errors
/// The OS's error, or the refusal.
pub fn open_resolved(path: Option<&str>) -> std::io::Result<std::fs::File> {
    path.ok_or_else(path_refused).and_then(|p| open(at(p)))
}

/// `@FR-Path-Refuse` — the error a refused path opens with, so an open site's existing error
/// branch answers for it; the refusal itself was logged by `Stores::resolve_path`.
#[must_use]
pub fn path_refused() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the path is refused (formal/paths.md)",
    )
}

/// Does the program's host answer one file to two spellings that differ in case alone?
#[must_use]
pub fn folds_case() -> bool {
    cfg!(any(windows, target_os = "macos")) || Flavor::emulating()
}

/// `@FR-Path-Case` — a name means exactly its spelling.  `Err` when a name on `full`'s way
/// matches an entry of its directory only when case is ignored: on a case-folding file
/// system (Windows, macOS) the OS would answer for that other entry, and on Linux the two
/// would be two files where Windows holds one.
///
/// Cost: on Linux one `stat` when the path exists, one directory read when it does not; on
/// a case-folding system one `canonicalize` (which answers the on-disk spelling).
///
/// # Errors
/// The clash, naming both spellings.
pub fn case_clash(full: &str) -> Result<(), String> {
    let want = PathText::parse(full, Flavor::program_host());
    // The longest prefix that exists, and the first name below it that does not.
    let mut existing = want.clone();
    let mut missing: Option<String> = None;
    while !exists(&existing) {
        match existing.parent() {
            Some(up) => {
                missing = existing.file_name().map(str::to_string);
                // A bare name is an entry of the working directory (`#cwd`).
                existing = if up.is_empty() {
                    PathText::parse(".", up.flavor())
                } else {
                    up
                };
            }
            None => return Ok(()),
        }
    }
    if folds_case()
        && let Some(on_disk) = canonical(&existing)
    {
        // Compare the trailing names: a pair equal without case but not with it is a clash.
        for (asked, real) in existing
            .parts()
            .iter()
            .rev()
            .zip(on_disk.parts().iter().rev())
        {
            if asked != real && asked.to_lowercase() == real.to_lowercase() {
                return Err(format!("`{asked}` is spelled `{real}` on disk"));
            }
        }
    }
    if let Some(name) = missing
        && let Ok(entries) = read_dir(&existing)
    {
        // `@FR-Path-Utf8` — the name does not exist as spelled, so an entry that SHOWS as it
        // is one whose real name is not text: the spelling reaches no file, and a write would
        // add a second entry that lists the same.
        if entries
            .iter()
            .any(|e| e.last_is_unspellable() && e.file_name() == Some(name.as_str()))
        {
            return Err(format!(
                "`{name}` is how loft shows a name that is not valid text, and names no file"
            ));
        }
        let lower = name.to_lowercase();
        if let Some(other) = entries
            .iter()
            .filter_map(PathText::file_name)
            .find(|e| *e != name && e.to_lowercase() == lower)
        {
            return Err(format!("`{name}` would be a second spelling of `{other}`"));
        }
    }
    Ok(())
}

/// `@FR-Path-Sep` — a host path in the form loft GIVES a program: `/` only and no trailing
/// separator (`C:/Users/x/Temp`, `/tmp`), so a program joining `"{dir}/{name}"` builds one
/// spelling on every platform.  Under the emulated host it is that host's spelling
/// (`L:/tmp`).  Empty stays empty (no directory to give).
#[must_use]
pub fn given(path: &str) -> String {
    if path.is_empty() {
        String::new()
    } else {
        at(path).for_program().portable()
    }
}

/// A path the runtime resolved for a program (`Stores::resolve_path`), or one the OS handed
/// it, read under the program's host — the form every operation here takes.  A host path
/// reads the same under the emulated host: `/a/b` is `\a\b` on the current drive.
#[must_use]
pub fn at(resolved: &str) -> PathText {
    PathText::parse(resolved, Flavor::program_host())
}

/// Is a source `file` in the shipped standard library — any directory named `default`
/// on its way?  See [`path::is_stdlib_source`].
#[must_use]
pub fn is_stdlib_source(file: &str) -> bool {
    path::is_stdlib_source(file, Flavor::HOST)
}

/// Is `file` `dir` or inside it, by components (`pkg` does not claim `pkg2/x.loft`).
#[must_use]
pub fn is_under(file: &str, dir: &str) -> bool {
    PathText::host(file).starts_with(&PathText::host(dir))
}

// The name operations the compiler asks of a host path, shaped like `std::path`'s so a call
// site keeps its types, and answered by `PathText` under the host's flavor — so each answer
// is the one the Windows rules give when the compiler runs there, and those rules are unit
// tests on every host.  Paths here are host paths the OS or the user gave; a loft PROGRAM's
// paths go through `PathText::program` instead.

/// The last name (`std`: `Path::file_name`).
#[must_use]
pub fn file_name(path: impl HostPath) -> Option<String> {
    if let Some(p) = path.plain_host() {
        return plain_parts(p).1.map(str::to_string);
    }
    path.to_path_text().file_name().map(str::to_string)
}

/// The last name without its extension (`std`: `Path::file_stem`).
#[must_use]
pub fn file_stem(path: impl HostPath) -> Option<String> {
    if let Some(p) = path.plain_host() {
        return plain_parts(p).1.map(|name| match name.rfind('.') {
            Some(dot) if dot > 0 => name[..dot].to_string(),
            _ => name.to_string(),
        });
    }
    path.to_path_text().file_stem().map(str::to_string)
}

/// The last name's extension, without its dot (`std`: `Path::extension`).
#[must_use]
pub fn extension(path: impl HostPath) -> Option<String> {
    if let Some(p) = path.plain_host() {
        return plain_parts(p)
            .1
            .and_then(name_extension)
            .map(str::to_string);
    }
    path.to_path_text().extension().map(str::to_string)
}

/// Does the last name carry extension `ext` — compared under the flavor's case rule, so
/// `x.DLL` is a `dll` on Windows?
#[must_use]
pub fn has_extension(path: impl HostPath, ext: &str) -> bool {
    if let Some(p) = path.plain_host() {
        // The plain route is a Unix host's: names compare exactly.
        return plain_parts(p).1.and_then(name_extension) == Some(ext);
    }
    let p = path.to_path_text();
    p.extension().is_some_and(|e| match p.flavor() {
        Flavor::Unix => e == ext,
        Flavor::Windows => e.eq_ignore_ascii_case(ext),
    })
}

/// The path without its last name (`std`: `Path::parent`), `None` at a root.
#[must_use]
pub fn parent(path: impl HostPath) -> Option<PathBuf> {
    if let Some(p) = path.plain_host() {
        let (s, last) = plain_parts(p);
        last?;
        return Some(PathBuf::from(match s.rsplit_once('/') {
            Some(("", _)) => "/",
            Some((up, _)) => up,
            None => "",
        }));
    }
    path.to_path_text()
        .parent()
        .map(|p| PathBuf::from(p.native_or_empty()))
}

/// `path` below `base` as a relative path (`std`: `Path::strip_prefix`), `None` when it
/// is not inside — by component, under the flavor's case rule.
#[must_use]
pub fn relative(path: impl HostPath, base: impl HostPath) -> Option<PathBuf> {
    path.to_path_text()
        .relative_to(&base.to_path_text())
        .map(|p| PathBuf::from(p.native_or_empty()))
}

/// The part of a temporary file's name that no other writer uses at the same time: the
/// process id and a count of the tags this process made.  A file written apart and renamed
/// into place is named with it, so two threads of one process writing the same target (two
/// parsers saving one standard-library image) stage in two files, and each rename installs a
/// whole one.
#[must_use]
pub fn scratch_tag() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}-{n}", std::process::id())
}

/// The path with its extension replaced (`std`: `Path::with_extension`).
#[must_use]
pub fn with_extension(path: impl HostPath, ext: &str) -> PathBuf {
    PathBuf::from(path.to_path_text().with_extension(ext).native())
}

/// Does the path start at a root (`std`: `Path::is_absolute`)?
#[must_use]
pub fn is_absolute(path: impl HostPath) -> bool {
    if let Some(p) = path.plain_host() {
        return plain_parts(p).0.starts_with('/');
    }
    path.to_path_text().is_absolute()
}

/// Do two spellings of a host path name the same place — by components, a trailing
/// separator meaning nothing and, on Windows, `/` and `\` and case agreeing?  Text only: the
/// file system is not asked (see [`same_file`] for that).
#[must_use]
pub fn same_path(a: &str, b: &str) -> bool {
    PathText::host(a) == PathText::host(b)
}

/// The last name of a host path — `server` for `C:\libs\server` and for `/libs/server/` —
/// or the text itself when it has none.
#[must_use]
pub fn name_of(path: &str) -> String {
    PathText::host(path)
        .file_name()
        .map_or_else(|| path.to_string(), str::to_string)
}

/// Render a host path with `/` separators, and otherwise exactly as given — a display
/// spelling, not a parse: `./x` stays `./x`.  On Unix a `\` is a filename character and
/// is left alone; only the host's own separator is replaced.
#[must_use]
pub fn portable(path: &Path) -> String {
    portable_str(&path.to_string_lossy())
}

/// [`portable`] for a path already held as text.
#[must_use]
pub fn portable_str(path: &str) -> String {
    if std::path::MAIN_SEPARATOR == '/' {
        path.to_string()
    } else {
        path.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

/// Render `path` for a format in which a backslash is ILLEGAL — a `file://` URI, where
/// `\U` is an invalid JSON escape that corrupts the LSP message carrying it (#639).  The
/// input may come from an editor on another platform, so every backslash goes wherever
/// this runs: the format wins over an exotic Unix file name.  Text otherwise untouched —
/// an editor matches the URI it sent.
#[must_use]
pub fn for_uri(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Shed a Windows verbatim prefix from text (`\\?\D:\…` → `D:\…`,
/// `\\?\UNC\srv\share\…` → `\\srv\share\…`); anything else is answered unchanged.
#[must_use]
pub fn strip_verbatim(text: &str) -> String {
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        rest.to_string()
    } else {
        text.to_string()
    }
}

/// [`canonical`] for a host `Path`, answered as given when it does not resolve.
#[must_use]
pub fn plain_canonical(path: &Path) -> PathBuf {
    try_plain_canonical(path).unwrap_or_else(|| path.to_path_buf())
}

/// [`canonical`] for a host `Path`; `None` when it does not exist.
#[must_use]
pub fn try_plain_canonical(path: impl HostPath) -> Option<PathBuf> {
    canonical(path).map(|p| PathBuf::from(p.native()))
}

/// [`plain_canonical`] for a path held as text.
#[must_use]
pub fn plain_canonical_str(path: &str) -> String {
    plain_canonical(Path::new(path))
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
pub(crate) mod guard;

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathText {
        let dir = PathText::from_os(&std::env::temp_dir())
            .join(&format!("loft_file_access_{tag}_{}", std::process::id()));
        let _ = remove_dir_all(&dir);
        create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn operations_round_trip_on_the_host() {
        let dir = scratch("ops");
        let f = dir.join("a.txt");
        write(&f, "x").unwrap();
        assert_eq!(read_to_string(&f).unwrap(), "x");
        assert!(exists(&f) && is_file(&f) && !is_dir(&f) && is_dir(&dir));
        let g = dir.join("b.txt");
        copy(&f, &g).unwrap();
        rename(&g, dir.join("c.txt")).unwrap();
        let names: Vec<String> = read_dir(&dir)
            .unwrap()
            .iter()
            .filter_map(|p| p.file_name().map(str::to_string))
            .collect();
        assert_eq!(names, ["a.txt", "c.txt"], "a listing is sorted");
        remove_dir_all(&dir).unwrap();
        assert!(!exists(&dir));
    }

    #[test]
    fn an_error_names_its_path() {
        let missing = scratch("err").join("no-such-file.loft");
        let e = read_to_string(&missing).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(e.to_string().contains("no-such-file.loft"), "{e}");
    }

    #[test]
    fn a_foreign_flavor_never_reaches_the_os() {
        let other = if Flavor::HOST == Flavor::Unix {
            Flavor::Windows
        } else {
            Flavor::Unix
        };
        let p = PathText::parse("C:/x/y.loft", other);
        assert_eq!(read(&p).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(!exists(&p));
    }

    #[test]
    fn canonical_is_plain_and_answers_none_for_what_does_not_exist() {
        let dir = scratch("canon");
        let c = canonical(&dir).expect("exists");
        assert!(c.is_absolute());
        assert!(!c.native().starts_with(r"\\?\"), "{}", c.native());
        assert!(same_file(&dir, &c));
        assert_eq!(canonical(dir.join("missing")), None);
        assert!(is_under_canonical(&dir, &dir));
    }

    #[test]
    fn a_program_path_reads_both_separators_and_refuses_what_no_platform_takes() {
        let host = |t: &str| PathText::host(t).native();
        assert_eq!(program_path(r"data\x.txt").unwrap(), host("data/x.txt"));
        assert_eq!(program_path("/tmp/a/../b.txt").unwrap(), host("/tmp/b.txt"));
        assert!(program_path("./x").is_ok());
        // An absolute path is the host's: a drive is a Windows host's, and `:` refuses it
        // as a name on Unix.
        assert_eq!(
            program_path(r"C:\data\x.txt").is_ok(),
            Flavor::HOST == Flavor::Windows
        );
        for bad in [
            "a:b.txt",
            "q?.txt",
            "x*",
            "a<b",
            "p|q",
            "say\"hi\"",
            "trail.",
            "space ",
            "aux.txt",
            "CON",
            "nul.tar.gz",
            "com1",
            "LPT9.log",
            "d/C:x",
            "tab\there",
            "x/C:/y",
        ] {
            assert!(program_path(bad).is_err(), "{bad} must be refused");
        }
        for good in [
            "com0",
            "console.txt",
            "auxiliary",
            "a.b.c",
            ".hidden",
            "..",
            "a/./b",
            "",
        ] {
            assert!(program_path(good).is_ok(), "{good} must be accepted");
        }
    }

    #[test]
    fn a_name_that_differs_only_in_case_clashes() {
        let dir = scratch("case");
        write(dir.join("b.txt"), "b").unwrap();
        create_dir_all(dir.join("sub")).unwrap();
        let at = |rel: &str| dir.join(rel).native();
        assert!(case_clash(&at("b.txt")).is_ok(), "the exact spelling");
        assert!(case_clash(&at("c.txt")).is_ok(), "a new name");
        assert!(
            case_clash(&at("B.txt")).is_err(),
            "a second spelling of b.txt"
        );
        assert!(
            case_clash(&at("SUB/x.txt")).is_err(),
            "a directory's second spelling"
        );
        assert!(
            case_clash(&at("sub/new/deeper.txt")).is_ok(),
            "missing below an exact name"
        );
        remove_dir_all(&dir).unwrap();
    }

    /// The answers the compiler's package and library sites now take from here instead of
    /// text `starts_with` / `==` / `rsplit('/')`.
    #[test]
    fn package_questions_are_answered_by_component() {
        assert!(is_under("/libs/server/src/a.loft", "/libs/server"));
        assert!(is_under("/libs/server/src/a.loft", "/libs/server/"));
        assert!(
            !is_under("/libs/server2/src/a.loft", "/libs/server"),
            "pkg does not claim pkg2"
        );
        assert!(same_path("/libs/server/", "/libs/server"));
        assert!(same_path("/libs/./server", "/libs/server"));
        assert!(!same_path("/libs/server", "/libs/server2"));
        assert_eq!(name_of("/libs/server/"), "server");
        assert_eq!(name_of("server"), "server");
        assert_eq!(name_of(""), "");
        // The Windows spellings, through the same component model.
        let w = |t: &str| PathText::parse(t, Flavor::Windows);
        assert!(w(r"C:\libs\server\src\a.loft").starts_with(&w("c:/LIBS/server")));
        assert_eq!(w(r"C:\libs\server\").file_name(), Some("server"));
    }

    /// @PLN184 W0.1 — under the emulated host a program's `\` separates; off it, a Unix
    /// host reads it as a name character.
    #[test]
    fn the_program_host_follows_the_switch() {
        let parts = |f: Flavor| PathText::parse(r"a\b", f).parts().len();
        if on_emulated_windows(
            concat!(module_path!(), "::the_program_host_follows_the_switch"),
            || {
                assert_eq!(parts(Flavor::program_host()), 2);
                assert_eq!(Flavor::emulating(), Flavor::HOST == Flavor::Unix);
            },
        ) {
            return;
        }
        assert_eq!(
            parts(Flavor::program_host()),
            if Flavor::HOST == Flavor::Windows {
                2
            } else {
                1
            }
        );
    }

    /// @PLN184 W0.2 — a host path seen by a program and handed back reaches the same place:
    /// real → program spelling → real is the identity, over generated paths.
    #[test]
    fn the_emulated_spelling_round_trips() {
        let mut seed: u64 = 0x5eed_1984;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        let names = ["a", "B.txt", "src", "Ünï", "x y", ".hidden", "d.e.f", "tmp"];
        let _ = on_emulated_windows(
            concat!(module_path!(), "::the_emulated_spelling_round_trips"),
            || {
                for _ in 0..200 {
                    let rooted = next(2) == 0;
                    let depth = next(5);
                    let mut text = String::from(if rooted { "/" } else { "" });
                    for i in 0..depth {
                        if i > 0 {
                            text.push('/');
                        }
                        text.push_str(names[usize::try_from(next(names.len() as u64)).unwrap()]);
                    }
                    let real = PathText::host(&text);
                    let program = real.for_program();
                    assert_eq!(program.flavor(), Flavor::program_host(), "{text}");
                    // The empty text names nothing on either side (`os` refuses both).
                    assert_eq!(program.os().ok(), real.os().ok(), "{text}");
                }
                if Flavor::emulating() {
                    assert_eq!(given("/tmp/x/"), "L:/tmp/x");
                    assert_eq!(PathText::host("/a/b").for_program().native(), r"L:\a\b");
                    let other = PathText::parse(r"C:\a", Flavor::Windows);
                    assert_eq!(read(&other).unwrap_err().kind(), io::ErrorKind::NotFound);
                }
            },
        );
    }

    /// @PLN184 W0.2 — the emulated host's operations, verbatim twin included: a listing and a
    /// resolution answer in the program's spelling, and reach the real files.
    #[test]
    fn operations_reach_the_disk_through_the_emulated_spelling() {
        let _ = on_emulated_windows(
            concat!(
                module_path!(),
                "::operations_reach_the_disk_through_the_emulated_spelling"
            ),
            reach_the_disk_through_the_emulated_spelling,
        );
    }

    /// The body of [`operations_reach_the_disk_through_the_emulated_spelling`], under the
    /// emulated host.
    fn reach_the_disk_through_the_emulated_spelling() {
        let dir = scratch("emul");
        {
            let d = dir.for_program();
            let f = d.join("a.txt");
            write(&f, "x").unwrap();
            assert_eq!(read_to_string(&f).unwrap(), "x");
            let listed = read_dir(&d).unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].flavor(), Flavor::program_host());
            assert!(same_file(&listed[0], &f));
            let c = canonical(&f).expect("exists");
            assert_eq!(c.flavor(), Flavor::program_host());
            if Flavor::emulating() {
                let verbatim = PathText::parse(&format!(r"\\?\{}", f.native()), Flavor::Windows);
                assert!(same_file(&verbatim, &f), "{}", verbatim.native());
            }
        }
        assert_eq!(read_to_string(dir.join("a.txt")).unwrap(), "x");
        remove_dir_all(&dir).unwrap();
    }

    /// `@FR-Path-Utf8` — a host path the OS handed over reaches its file even through a name
    /// that is not text: the name shows with U+FFFD and keeps the OS's own spelling through
    /// `join`, `parent` and a listing.  Two such names that show alike stay two paths.
    #[test]
    fn a_host_path_through_a_name_that_is_not_text_still_reaches_its_files() {
        let dir = scratch("not_text");
        let real = dir.os_spelling();
        let odd = real.join(crate::platform::name_that_is_not_text("d", ""));
        if std::fs::create_dir(&odd).is_err() {
            return; // the file system holds only text names (APFS): nothing to keep
        }
        let p = PathText::from_os(&odd);
        assert!(p.last_is_unspellable());
        assert_eq!(p.file_name(), Some("d\u{FFFD}"));
        let f = p.join("x.txt");
        write(&f, "inside").unwrap();
        assert_eq!(read_to_string(&f).unwrap(), "inside");
        assert!(same_file(f.parent().unwrap(), &p));
        let listed = read_dir(&dir).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].last_is_unspellable() && listed[0] == p);
        let twin =
            PathText::from_os(&real.join(crate::platform::another_name_that_is_not_text("d", "")));
        assert_eq!(twin.portable(), p.portable(), "they show alike");
        assert!(twin != p, "and are two names");
        assert!(!exists(&twin));
        remove_dir_all(&dir).unwrap();
    }

    /// As `std`: an empty path names nothing, and `.` is the current directory.  The parent of
    /// a lone relative name is the empty path, so a probe built from it finds nothing.
    #[test]
    fn an_empty_path_names_nothing_and_dot_is_here() {
        assert!(!exists(""), "an empty path");
        assert!(
            create_dir_all("").is_ok(),
            "nothing to create, as std answers"
        );
        assert!(!is_dir("") && metadata("").is_err());
        assert!(exists(".") && is_dir("."));
        let lone = PathText::host("a.loft").parent().unwrap();
        assert!(lone.is_empty() && lone.native_or_empty().is_empty() && !exists(&lone));
        assert_eq!(lone.join("b.loft").native(), "b.loft");
        assert!(!PathText::host("x/").join("").is_empty());
    }

    /// loft#1772 — a plain host path takes the unparsed route only when it IS its rendering;
    /// every other spelling keeps the parsed route's rules.
    #[test]
    fn a_plain_host_path_is_its_own_rendering() {
        if Flavor::HOST == Flavor::Windows {
            return; // the plain route is a Unix host's
        }
        if on_emulated_windows(
            concat!(module_path!(), "::a_plain_host_path_is_its_own_rendering"),
            || assert!(plain_host(Path::new("/a")).is_none()),
        ) {
            return;
        }
        for plain in ["/a/b", "a/b.loft", "/", "x"] {
            assert!(plain_host(Path::new(plain)).is_some(), "{plain}");
            assert_eq!(
                PathText::from_os(Path::new(plain)).os_spelling(),
                Path::new(plain)
            );
        }
        for parsed in ["", "a/", "a//b", "./a", "a/../b", "a/./b", ".."] {
            assert!(plain_host(Path::new(parsed)).is_none(), "{parsed}");
        }
        // The name operations answer on the plain route exactly what the parsed route does.
        for t in [
            "/a/b.tar.gz",
            "a/.hidden",
            "x",
            "/",
            "/a",
            "dir/b.",
            "a/b.c/d",
        ] {
            let pt = PathText::host(t);
            assert_eq!(file_name(t), pt.file_name().map(str::to_string), "{t}");
            assert_eq!(file_stem(t), pt.file_stem().map(str::to_string), "{t}");
            assert_eq!(extension(t), pt.extension().map(str::to_string), "{t}");
            assert_eq!(is_absolute(t), pt.is_absolute(), "{t}");
            assert_eq!(
                parent(t),
                pt.parent().map(|q| PathBuf::from(q.native_or_empty())),
                "{t}"
            );
        }
    }

    #[test]
    fn uri_rendering_is_not_platform_rendering() {
        assert_eq!(for_uri(Path::new(r"C:\a\b.loft")), "C:/a/b.loft");
    }

    #[test]
    fn a_verbatim_prefix_is_shed_and_nothing_else_is_touched() {
        assert_eq!(strip_verbatim(r"\\?\C:\work\a.loft"), r"C:\work\a.loft");
        assert_eq!(
            strip_verbatim(r"\\?\UNC\srv\share\a.loft"),
            r"\\srv\share\a.loft"
        );
        assert_eq!(strip_verbatim("/home/u/a.loft"), "/home/u/a.loft");
    }
}
