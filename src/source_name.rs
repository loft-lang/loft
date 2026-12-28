// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native generators: the name a source file is given in what a build writes

//! The name a source file is given in what a build writes and in what a program prints when
//! it faults: relative to the file's ROOT, never to where the checkout happens to be, so the
//! same program builds to the same bytes in any directory (@PLN229, reproducible builds).
//!
//! - a standard-library file is `default/<file>`;
//! - a file beneath the program's directory ([`program_dir`]: its project root, else the main
//!   file's directory) is named from that directory;
//! - any other file — a library found elsewhere — from its package's parent directory (the
//!   directory above the nearest `loft.toml`), and by its file name when it has none;
//! - a name that is already relative is kept: a built program's names arrive named.
//!
//! A file has ONE name, by whatever path it was reached: a dependency's `../lib/p` and a link
//! to it are resolved first ([`resolved`]).  The name is part of a function's C name and of a
//! stored header, which the next build looks up by the resolved path.
//!
//! The name is for PRINTING.  A source line shown under a fault is read from the file itself:
//! [`locate`] finds it again from a name.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// The two roots a program's files are named from: the main file's directory and the
/// standard library's directory.  Either may be empty when unknown.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Roots {
    pub main_dir: String,
    pub std_dir: String,
    /// A relative file is one this process read from its working directory, so it is named as
    /// the file it is: a per-file build's processes name one file alike, whichever of them
    /// found it there.  Unset, a relative name is one already given and is kept.
    pub reads: bool,
    pub found: Found,
}

/// The files [`absolute`] and [`resolved`] found by a path, held per path since a build asks once
/// per function.  The clones of one [`Roots`] share it, and it says nothing about which roots they
/// are, so any two are equal.
#[derive(Clone, Default, Debug)]
pub struct Found(std::sync::Arc<std::sync::Mutex<HashMap<String, Option<String>>>>);

impl PartialEq for Found {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Found {}

impl Roots {
    /// The roots of a program whose main file is `main_file` and whose standard library was
    /// read from the directory holding `std_file`.
    #[must_use]
    pub fn of(main_file: &str, std_file: &str) -> Self {
        let dir = |f: &str| {
            Path::new(f)
                .parent()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned())
        };
        Self {
            main_dir: dir(main_file),
            std_dir: dir(std_file),
            reads: false,
            found: Found::default(),
        }
    }
}

/// The roots of the program this process runs, once its driver has named them; a fault the
/// interpreter renders is named from them ([`crate::runtime_error::RuntimeError::render`]).
static PROGRAM_ROOTS: std::sync::RwLock<Option<Roots>> = std::sync::RwLock::new(None);

/// Name the roots of the program this process runs.
pub fn set_program_roots(roots: Roots) {
    *PROGRAM_ROOTS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(roots);
}

/// The roots [`set_program_roots`] named; `None` before it did, when a fault keeps the file as
/// its position holds it.
#[must_use]
pub fn program_roots() -> Option<Roots> {
    PROGRAM_ROOTS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The directory a program's files are named from: its project's root (the nearest directory
/// above the main file holding a `loft.toml`), else the main file's own directory — the base the
/// logger has always named a record's file from (LOGGER.md, `logger::source_base_for`), so a
/// `[levels]` path-prefix key (`sub/`) matches the names a fault prints.  Empty for no file.
#[must_use]
pub fn program_dir(main_file: &str) -> String {
    if main_file.is_empty() {
        return String::new();
    }
    if let Some(root) = crate::resolution_scope::project_root(main_file) {
        return root.to_string_lossy().into_owned();
    }
    Roots::of(main_file, "").main_dir
}

/// The program roots as the environment of a process this one starts carries them
/// (`LOFT_SOURCE_ROOTS`: the main directory, a newline, the standard library's), so a placed
/// library's worker names a file as the program does (`lib_placement::wire::serve`).
#[must_use]
pub fn roots_env() -> Option<String> {
    program_roots().map(|r| format!("{}\n{}", r.main_dir, r.std_dir))
}

/// Take the program roots a starting process was handed in `LOFT_SOURCE_ROOTS` ([`roots_env`]);
/// nothing when it was handed none.
pub fn adopt_roots_env() {
    if let Ok(v) = std::env::var("LOFT_SOURCE_ROOTS")
        && let Some((main_dir, std_dir)) = v.split_once('\n')
    {
        set_program_roots(Roots {
            main_dir: main_dir.to_string(),
            std_dir: std_dir.to_string(),
            reads: std::env::var_os("LOFT_UNIT_USE").is_some(),
            found: Found::default(),
        });
    }
}

/// `rest` when `file` lies beneath directory `dir`.  Both are compared in their `/` spelling: on
/// Windows a package directory arrives with the host's separator and a source position may hold
/// either, so a bare prefix test would miss and name the machine's path.
fn beneath<'a>(file: &'a str, dir: &str) -> Option<&'a str> {
    let dir = crate::file_access::portable_str(dir);
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        return None;
    }
    file.strip_prefix(dir)?.strip_prefix('/')
}

/// The name `file` is printed and written under (the module documentation's rule), always in
/// its `/` spelling: on Windows one file reaches here as `lib\b.loft` from one route and
/// `lib/b.loft` from another, and a function's per-file name hashes this text, so two
/// spellings would give one function two names.
#[must_use]
pub fn name(file: &str, roots: &Roots) -> String {
    let portable = crate::file_access::portable_str(file);
    let file = portable.as_str();
    if !Path::new(file).is_absolute() {
        return match roots.reads.then(|| absolute(file, &roots.found)).flatten() {
            Some(read) => name(&read, roots),
            None => portable,
        };
    }
    let there = resolved(file, &roots.found);
    let file = there.as_str();
    if let Some(rest) = beneath(file, &resolved(&roots.std_dir, &roots.found)) {
        return format!("default/{rest}");
    }
    if let Some(rest) = beneath(file, &resolved(&roots.main_dir, &roots.found)) {
        return rest.to_string();
    }
    let path = Path::new(file);
    let package_parent = path
        .ancestors()
        .skip(1)
        .find(|d| crate::file_access::exists(d.join("loft.toml")))
        .and_then(Path::parent);
    if let Some(parent) = package_parent
        && let Ok(rest) = path.strip_prefix(parent)
    {
        return crate::file_access::portable_str(&rest.to_string_lossy());
    }
    crate::file_access::file_name(path).unwrap_or_else(|| file.to_string())
}

/// The file `file` reads, a relative name from the working directory, by its canonical path; `None` when
/// there is none.
fn absolute(file: &str, found: &Found) -> Option<String> {
    found
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(file.to_string())
        .or_insert_with(|| {
            crate::file_access::try_plain_canonical(file)
                .filter(|p| p.is_absolute())
                .map(|p| p.to_string_lossy().into_owned())
        })
        .clone()
}

/// The absolute `path` without `.`, `..` or a link in it, in its `/` spelling; as given where it
/// is empty or relative.  Where nothing lies there its `..` steps are taken by the text, and the
/// nearest directory above it that is there is resolved: a root and a missing file beneath it are
/// then still spelled alike (a link, or a short name on Windows, above both).
fn resolved(path: &str, found: &Found) -> String {
    if path.is_empty() || !Path::new(path).is_absolute() {
        return path.to_string();
    }
    absolute(path, found).map_or_else(
        || {
            let mut out = PathBuf::new();
            for part in Path::new(path).components() {
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        out.pop();
                    }
                    _ => out.push(part),
                }
            }
            let there = out.ancestors().skip(1).find_map(|dir| {
                let real = PathBuf::from(absolute(&dir.to_string_lossy(), found)?);
                Some(real.join(out.strip_prefix(dir).ok()?))
            });
            crate::file_access::portable_str(&there.unwrap_or(out).to_string_lossy())
        },
        |p| crate::file_access::portable_str(&p),
    )
}

/// The file a printed `name` stands for, to show its source line: the name itself when it can
/// be read as given (an absolute path, or one relative to the working directory), else beneath
/// `LOFT_SOURCE_ROOT`, else beneath the roots.  `None` when none of them holds it.
#[must_use]
pub fn locate(name: &str, roots: &Roots) -> Option<PathBuf> {
    let given = PathBuf::from(name);
    if crate::file_access::exists(&given) {
        return Some(given);
    }
    if given.is_absolute() {
        return None;
    }
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Ok(root) = std::env::var("LOFT_SOURCE_ROOT")
        && !root.is_empty()
    {
        bases.push(PathBuf::from(root));
    }
    if let Some(rest) = name.strip_prefix("default/")
        && !roots.std_dir.is_empty()
    {
        let p = Path::new(&roots.std_dir).join(rest);
        if crate::file_access::exists(&p) {
            return Some(p);
        }
    }
    if !roots.main_dir.is_empty() {
        bases.push(PathBuf::from(&roots.main_dir));
    }
    bases
        .into_iter()
        .map(|b| b.join(name))
        .find(|p| crate::file_access::exists(p))
}

/// How a per-file build's stored state names a source file (loft#3009): from the directory
/// the state's headers lie in, so the state reads the same in any checkout and from any working
/// directory.  A standard-library file is `default/<file>`, since the running loft brings its
/// own; every other file is spelled relative to that directory (`./x`, `../../x`), with `/`.
/// A file [`name`] gives cannot be found again — one outside every package keeps its file name
/// alone — so the state does not use it.  A stored name answers one file and is looked for
/// nowhere else: where that file does not exist, what was stored for it is old.
pub struct Places {
    home: String,
    std_dir: String,
}

impl Places {
    /// The names of the state whose headers lie in `home`, read by a loft whose standard
    /// library is in `std_dir` (empty when unknown: a `default/` name is then left as it is).
    #[must_use]
    pub fn new(home: &Path, std_dir: &str) -> Places {
        let home = crate::file_access::plain_canonical(home);
        Places {
            home: crate::file_access::portable_str(&home.to_string_lossy()),
            std_dir: std_dir.to_string(),
        }
    }

    /// The name `file` is stored under.  A file on another drive has no relative name and
    /// keeps its path; a name that is no file (`<probe>`, an empty one) is kept.
    #[must_use]
    pub fn stored(&self, file: &str) -> String {
        if file.is_empty() {
            return String::new();
        }
        let file = crate::file_access::portable_str(&crate::file_access::plain_canonical_str(file));
        if !Path::new(&file).is_absolute() {
            return file;
        }
        let std_dir = crate::file_access::plain_canonical_str(&self.std_dir);
        if let Some(rest) = beneath(&file, &std_dir) {
            return format!("default/{rest}");
        }
        let (home, path): (Vec<&str>, Vec<&str>) = (
            self.home.trim_end_matches('/').split('/').collect(),
            file.split('/').collect(),
        );
        let same = home.iter().zip(&path).take_while(|(a, b)| a == b).count();
        if same == 0 {
            return file;
        }
        let up = home.len() - same;
        let start = if up == 0 {
            "./".to_string()
        } else {
            "../".repeat(up)
        };
        format!("{start}{}", path[same..].join("/"))
    }

    /// The file a stored `name` stands for in this checkout, by its canonical path.
    #[must_use]
    pub fn found(&self, name: &str) -> String {
        if let Some(rest) = name.strip_prefix("default/")
            && !self.std_dir.is_empty()
        {
            return Path::new(&self.std_dir)
                .join(rest)
                .to_string_lossy()
                .into_owned();
        }
        if Path::new(name).is_absolute() {
            // A file on another drive than the state's keeps its path, stored with `/`; a parse
            // names the file by the host's spelling.
            return crate::file_access::plain_canonical_str(name);
        }
        if !name.starts_with("./") && !name.starts_with("../") {
            return name.to_string();
        }
        let mut parts: Vec<&str> = self.home.trim_end_matches('/').split('/').collect();
        for part in name.split('/') {
            match part {
                "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        crate::file_access::plain_canonical_str(&parts.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @falsified-at f5beacaad9 — a header held the path itself
    #[test]
    fn a_stored_name_reads_back_in_another_checkout() {
        let at = |checkout: &str| {
            Places::new(
                Path::new(&abs(&format!("{checkout}/prog/.loft/per-file/a/hdr"))),
                &abs("/opt/loft/default"),
            )
        };
        let (one, two) = (at("/one"), at("/two/deeper"));
        for (file, name, there) in [
            (
                "/one/prog/b.loft",
                "../../../../b.loft",
                "/two/deeper/prog/b.loft",
            ),
            (
                "/one/lib/p/src/p.loft",
                "../../../../../lib/p/src/p.loft",
                "/two/deeper/lib/p/src/p.loft",
            ),
            (
                "/opt/loft/default/01_code.loft",
                "default/01_code.loft",
                "/opt/loft/default/01_code.loft",
            ),
        ] {
            assert_eq!(one.stored(&abs(file)), name);
            assert_eq!(
                crate::file_access::portable_str(&one.found(name)),
                abs(file)
            );
            assert_eq!(
                crate::file_access::portable_str(&two.found(name)),
                abs(there)
            );
        }
        assert_eq!(one.stored("<probe>"), "<probe>");
        assert_eq!(one.found("<probe>"), "<probe>");
    }

    /// A file on another drive than the state's is stored by its whole path, with `/`, and is
    /// found by the path a parse names it by.  One drive has no such name of its own, so the
    /// second half asks for a whole path in another spelling than the canonical one.
    /// @falsified-at f167ddd8a9 — the name came back as it was stored
    #[test]
    fn a_whole_path_reads_back_as_the_hosts_path() {
        let dir = std::env::temp_dir().join(format!("loft_places_{}", std::process::id()));
        crate::file_access::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("x.loft");
        crate::file_access::write(&file, "").expect("a source");
        let parsed = crate::file_access::plain_canonical(&file)
            .to_string_lossy()
            .into_owned();
        if crate::platform::is_windows_fs() {
            let elsewhere = Places::new(Path::new("Q:/state/hdr"), "");
            let stored = elsewhere.stored(&parsed);
            assert_eq!(stored, crate::file_access::portable_str(&parsed));
            assert_eq!(elsewhere.found(&stored), parsed);
        }
        let dir_name = crate::file_access::portable_str(
            &crate::file_access::plain_canonical(&dir).to_string_lossy(),
        );
        let state = Places::new(&dir, "");
        assert_eq!(state.found(&format!("{dir_name}/./x.loft")), parsed);
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_climbs_past_the_root_nowhere() {
        // More `..` than the directory has parts is no file, never one found elsewhere.
        let p = Places::new(Path::new(&abs("/a")), "");
        assert!(!crate::file_access::exists(p.found("../../../x.loft")));
    }

    /// `p` as an absolute path on this host: a path with no drive is relative on Windows, and
    /// `name` keeps a relative path as written.
    fn abs(p: &str) -> String {
        if crate::platform::is_windows_fs() {
            format!("C:{p}")
        } else {
            p.to_string()
        }
    }

    fn roots() -> Roots {
        Roots {
            main_dir: abs("/work/app"),
            std_dir: abs("/opt/loft/default"),
            reads: false,
            found: Found::default(),
        }
    }

    #[test]
    fn a_standard_library_file_is_named_from_default() {
        assert_eq!(
            name(&abs("/opt/loft/default/02_files.loft"), &roots()),
            "default/02_files.loft"
        );
    }

    #[test]
    fn a_program_file_is_named_from_the_main_directory() {
        assert_eq!(name(&abs("/work/app/main.loft"), &roots()), "main.loft");
        assert_eq!(
            name(&abs("/work/app/lib/shapes.loft"), &roots()),
            "lib/shapes.loft"
        );
    }

    /// @falsified-at e055b490ed — `../lib/p/src/p.loft` and `q/src/p.loft`; 235648869f — a missing
    /// file below the link, and on Windows every missing file (a temporary directory's short name)
    #[test]
    fn a_file_has_one_name_by_whatever_path_it_was_reached() {
        let top = std::env::temp_dir().join(format!("loft_one_name_{}", std::process::id()));
        let _ = crate::file_access::remove_dir_all(&top);
        for d in ["app/bench", "lib/p/src"] {
            crate::file_access::create_dir_all(top.join(d)).expect("scratch dir");
        }
        for f in ["app/loft.toml", "lib/p/loft.toml", "lib/p/src/p.loft"] {
            crate::file_access::write(top.join(f), "").expect("a file");
        }
        let at = |p: &str| top.join(p).to_string_lossy().into_owned();
        let roots = Roots {
            main_dir: at("app"),
            ..Roots::default()
        };
        for path in ["lib/p/src/p.loft", "app/../lib/p/src/p.loft"] {
            assert_eq!(name(&at(path), &roots), "p/src/p.loft", "by {path}");
        }
        if crate::file_access::symlink_if_allowed(top.join("lib/p"), top.join("app/q"))
            .expect("a link")
        {
            assert_eq!(name(&at("app/q/src/p.loft"), &roots), "p/src/p.loft");
            // A missing file is reached through the link as well as one that is there.
            assert_eq!(name(&at("app/q/src/gone.loft"), &roots), "p/src/gone.loft");
        }
        // Where nothing lies there, the steps are taken by the text.
        assert_eq!(name(&at("app/x/../gone.loft"), &roots), "gone.loft");
        let _ = crate::file_access::remove_dir_all(&top);
    }

    #[test]
    fn a_relative_name_is_kept() {
        assert_eq!(name("lib/shapes.loft", &roots()), "lib/shapes.loft");
    }

    #[test]
    fn a_file_outside_every_root_without_a_package_is_its_file_name() {
        assert_eq!(name(&abs("/elsewhere/odd/x.loft"), &roots()), "x.loft");
    }

    #[test]
    fn a_directory_prefix_is_not_a_root() {
        // `/work/application` is not beneath `/work/app`.
        assert_eq!(name(&abs("/work/application/m.loft"), &roots()), "m.loft");
    }
}
