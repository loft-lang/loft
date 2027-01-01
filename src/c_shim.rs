// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I74 — CDylib extension loader: the ANSI-C shim `#c` libraries compile.

//! Build the ANSI-C shim a `#c` library ships.
//!
//! Loft-core stays a generic linking tool and every
//! signature the fixed trampolines cannot express — a `double` argument, a
//! struct by value, varargs, an out-parameter, a caller-frees `char *` return —
//! is wrapped by a few lines of C the library ships. That trade only holds if
//! loft can BUILD those lines: a shim loft cannot compile is a claim, not an
//! escape hatch, and the author's alternative would be a full rustc toolchain.
//!
//! **A built shim IS a `[c] libs` entry.** It is compiled to a shared library
//! and then registered exactly like a declared one, so the interpreter's
//! `dlopen`, the `--native` link line, and the symbol resolver all keep one
//! code path. Nothing downstream can tell a shim from any other C library,
//! which keeps the shim from becoming a second mechanism to maintain in sync.
//!
//! `cc`, never rustc. That is the whole point.

use crate::platform::process::{Program, Spawn};

/// Where a built shim lands, beside the package that declared it.
///
/// The same directory the auto-built Rust cdylibs use, so one `.gitignore` and
/// one "delete this to force a rebuild" answer covers both.
const OUT_DIR: &str = "native-auto";

/// `loft_width.h`: the build's width for C that meets loft (`loft_int`,
/// `loft_float`), put beside every shim loft compiles.
pub const LOFT_WIDTH_H: &str = include_str!("c/loft_width.h");

/// Write `loft_width.h` into `dir`, so a shim's `#include "loft_width.h"` finds it there; a
/// 32-bit build (`--width 32`) also defines `LOFT_WIDTH32` for it.
///
/// # Errors
/// When the header cannot be written.
pub fn put_width_header(dir: &std::path::Path) -> Result<(), String> {
    crate::file_access::write(dir.join("loft_width.h"), LOFT_WIDTH_H)
        .map_err(|e| format!("cannot write loft_width.h: {e}"))
}

/// `@PLN242` L0 — the runtime C headers embedded in this binary that `selfhost/crt/shim/crt.c`
/// includes directly or transitively when `"loft_crt.h"` is named, staged beside `loft_width.h`
/// so `crt` builds cleanly from any package directory without relative `../../../src/c/` paths.
const CRT_RUNTIME_HEADER: &str = "loft_crt.h";
const CRT_RUNTIME_HEADERS: &[(&str, &str)] = &[
    ("loft_btree.h", include_str!("c/loft_btree.h")),
    ("loft_cc.h", include_str!("c/loft_cc.h")),
    ("loft_crt.h", include_str!("c/loft_crt.h")),
    ("loft_cx.h", include_str!("c/loft_cx.h")),
    ("loft_engine.h", include_str!("c/loft_engine.h")),
    ("loft_ffi.h", include_str!("../loft-ffi/include/loft_ffi.h")),
    ("loft_ffi_host.h", include_str!("c/loft_ffi_host.h")),
    ("loft_hash.h", include_str!("c/loft_hash.h")),
    ("loft_host_io.h", include_str!("c/loft_host_io.h")),
    ("loft_https.h", include_str!("c/loft_https.h")),
    ("loft_image.h", include_str!("c/loft_image.h")),
    ("loft_io.h", include_str!("c/loft_io.h")),
    ("loft_json.h", include_str!("c/loft_json.h")),
    ("loft_keyed.h", include_str!("c/loft_keyed.h")),
    ("loft_keys.h", include_str!("c/loft_keys.h")),
    ("loft_lex.h", include_str!("c/loft_lex.h")),
    ("loft_lazy.h", include_str!("c/loft_lazy.h")),
    ("loft_log.h", include_str!("c/loft_log.h")),
    ("loft_net.h", include_str!("c/loft_net.h")),
    ("loft_os.h", include_str!("c/loft_os.h")),
    ("loft_paged.h", include_str!("c/loft_paged.h")),
    ("loft_paged_load.h", include_str!("c/loft_paged_load.h")),
    ("loft_parse.h", include_str!("c/loft_parse.h")),
    ("loft_upgrade.h", include_str!("c/loft_upgrade.h")),
    ("loft_process.h", include_str!("c/loft_process.h")),
    ("loft_radix.h", include_str!("c/loft_radix.h")),
    ("loft_radix_db.h", include_str!("c/loft_radix_db.h")),
    ("loft_radix_walk.h", include_str!("c/loft_radix_walk.h")),
    ("loft_rt.h", include_str!("c/loft_rt.h")),
    ("loft_sock.h", include_str!("c/loft_sock.h")),
    ("loft_store.h", include_str!("c/loft_store.h")),
    ("loft_text.h", include_str!("c/loft_text.h")),
];

/// Does any of `paths` name [`CRT_RUNTIME_HEADER`]?
fn wants_runtime_headers(paths: &[std::path::PathBuf]) -> bool {
    paths.iter().any(|p| {
        crate::file_access::read_to_string(p).is_ok_and(|t| t.contains(CRT_RUNTIME_HEADER))
    })
}

/// Write [`CRT_RUNTIME_HEADERS`] into `dir` when one of `paths` names [`CRT_RUNTIME_HEADER`].
///
/// # Errors
/// When a header cannot be written.
pub fn put_runtime_headers(
    dir: &std::path::Path,
    paths: &[std::path::PathBuf],
) -> Result<(), String> {
    if !wants_runtime_headers(paths) {
        return Ok(());
    }
    for (name, content) in CRT_RUNTIME_HEADERS {
        crate::file_access::write(dir.join(name), content)
            .map_err(|e| format!("cannot write {name}: {e}"))?;
    }
    Ok(())
}

/// Build (or reuse) the shim for `pkg_dir` from `sources`, returning the shared
/// library's path.
///
/// The loft runner's C runtime shim (`selfhost/crt`) includes `<loft_bodies.c>`: the
/// standard library's compiled bodies (`c::bodies`).  They are written by THIS binary into the
/// directory the shim compiles in, so their Unicode tables and code match this binary's
/// interpreter and C programs.  Written for a shim whose source names
/// it; a child `loft --emit-c-bodies` writes it, so no global state of this process is touched.
/// When that fails the file holds the two calls answering -1: the runner then runs every loft
/// body, slower, never wrong.
const BODIES: &str = "loft_bodies.c";

/// The contract with nothing carried: every lookup and call answers -1.  What a shim is built
/// with when the fragment (`c::bodies::emit_bodies`) cannot be written.
pub const BODY_STUBS: &str = "int64_t loft_body_find(const char *name, int64_t len) { (void) name; (void) len; return -1; }\n\
     int64_t loft_body_call(int64_t entry, int64_t stk, int64_t sp) { (void) entry; (void) stk; (void) sp; return -1; }\n\
     int64_t loft_body_call_dest(int64_t entry, int64_t stk, int64_t sp, int64_t s, int64_t r, int64_t p) { (void) entry; (void) stk; (void) sp; (void) s; (void) r; (void) p; return -1; }\n";

/// Does any of `paths` name [`BODIES`]?
fn wants_bodies(paths: &[std::path::PathBuf]) -> bool {
    paths
        .iter()
        .any(|p| crate::file_access::read_to_string(p).is_ok_and(|t| t.contains(BODIES)))
}

/// The bodies' text, written once per process.
fn bodies_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let stubs = BODY_STUBS;
        let Ok(exe) = std::env::current_exe() else {
            return stubs.to_string();
        };
        let dir =
            crate::platform::scratch_dir().join(format!("loft_bodies_{}", std::process::id()));
        if crate::file_access::create_dir_all(&dir).is_err() {
            return stubs.to_string();
        }
        let stub = dir.join("stub.loft");
        let out = dir.join(BODIES);
        let ran = if crate::file_access::write(&stub, "fn main() {\n}\n").is_ok() {
            let mut cmd = Spawn::new(Program::os(&exe)).env("LOFT_NO_WARNINGS", "1");
            cmd.push_arg("--emit-c-bodies")
                .push_arg(&out)
                .push_arg(&stub);
            cmd.run(b"").ok()
        } else {
            None
        };
        let written = ran.as_ref().is_some_and(|o| o.status.success());
        if !written {
            // Said once: the runner still runs every function, as its loft body.
            let why = ran.map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string());
            eprintln!(
                "loft: the compiled standard-library bodies were not written ({}); the loft \
                 runner runs their loft bodies",
                why.filter(|w| !w.is_empty())
                    .unwrap_or_else(|| "no output".to_string())
            );
        }
        let text = if written {
            crate::file_access::read_to_string(&out).unwrap_or_else(|_| stubs.to_string())
        } else {
            stubs.to_string()
        };
        let _ = crate::file_access::remove_dir_all(&dir);
        text
    })
}

/// Everything a compile of the shim sources `paths` searches beyond the shims' own directories,
/// written into `dir`: the build's width header, the compiled-bodies fragment when a shim names
/// it, and the headers of the dependencies each shim's package declares (`gpu_gl`'s
/// `#include "gpu/gpu_backend.h"`).  The ONE list every build that compiles shims in a single
/// command stages, so a target cannot leave one out.
///
/// # Errors
/// When a file cannot be written.
pub fn put_shim_includes(
    dir: &std::path::Path,
    paths: &[std::path::PathBuf],
) -> Result<(), String> {
    put_width_header(dir)?;
    put_runtime_headers(dir, paths)?;
    put_bodies(dir, paths)?;
    put_dep_headers_of(dir, paths)
}

/// Write [`BODIES`] into `dir` when one of `paths` names it.
///
/// # Errors
/// When the file cannot be written.
pub fn put_bodies(dir: &std::path::Path, paths: &[std::path::PathBuf]) -> Result<(), String> {
    if !wants_bodies(paths) {
        return Ok(());
    }
    crate::file_access::write(dir.join(BODIES), bodies_text())
        .map_err(|e| format!("cannot write {BODIES}: {e}"))
}

/// One package's dependency headers: (the dependency's name, the directories holding its
/// `[c] shim` sources) for each dependency the package's shim includes a header of.
type DepHeaders = Vec<(String, Vec<String>)>;

/// The dependency headers of each package whose shim includes one, by package directory
/// (@C165).  Declared by the parse — or by a warm load, from the parse it replays — before a
/// shim is compiled, so every compile of one package reads the headers of the copies this
/// program resolved, whichever site compiles it.
static DEP_HEADERS: std::sync::Mutex<Vec<(String, DepHeaders)>> = std::sync::Mutex::new(Vec::new());

/// Declare that the shim of the package at `pkg_dir` includes headers of `deps`: each a
/// dependency's name and the directories of that dependency's own shim sources.  A second
/// declaration for one package replaces the first.
pub fn declare_dep_headers(pkg_dir: &str, deps: DepHeaders) {
    let mut all = DEP_HEADERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    all.retain(|(dir, _)| !crate::file_access::same_path(dir, pkg_dir));
    if !deps.is_empty() {
        all.push((pkg_dir.to_string(), deps));
    }
}

/// What [`declare_dep_headers`] holds for the package at `pkg_dir`.
#[must_use]
pub fn dep_headers(pkg_dir: &str) -> DepHeaders {
    DEP_HEADERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(dir, _)| crate::file_access::same_path(dir, pkg_dir))
        .map(|(_, deps)| deps.clone())
        .unwrap_or_default()
}

/// Every declaration, for the startup cache to write.
#[must_use]
pub fn all_dep_headers() -> Vec<(String, DepHeaders)> {
    DEP_HEADERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The header files (`*.h`, by name) of dependency directories `dirs`, sorted, each once: a
/// name two directories hold is the first one's.
fn dep_header_files(dirs: &[String]) -> Vec<(String, crate::file_access::PathText)> {
    let mut out: Vec<(String, crate::file_access::PathText)> = Vec::new();
    for dir in dirs {
        for entry in crate::file_access::read_dir(dir.as_str()).unwrap_or_default() {
            let Some(name) = crate::file_access::file_name(&entry) else {
                continue;
            };
            if crate::file_access::has_extension(&entry, "h")
                && !out.iter().any(|(n, _)| *n == name)
            {
                out.push((name, entry));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Put the headers of the dependencies the package at `pkg_dir` declared
/// ([`declare_dep_headers`]) into `dir`, each dependency's under its own name: a shim then
/// includes one as `"<dependency>/<header>.h"` (@C165).  `dir` is the directory a shim compile
/// already searches (`loft_width.h`'s).
///
/// # Errors
/// When a header cannot be copied.
pub fn put_dep_headers(dir: &std::path::Path, pkg_dir: &str) -> Result<(), String> {
    for (dep, dirs) in dep_headers(pkg_dir) {
        let files = dep_header_files(&dirs);
        if files.is_empty() {
            continue;
        }
        let into = dir.join(&dep);
        crate::file_access::create_dir_all(&into).map_err(|e| format!("cannot create {e}"))?;
        for (name, from) in files {
            let text = crate::file_access::read(&from)
                .map_err(|e| format!("cannot read `{dep}/{name}`: {e}"))?;
            crate::file_access::write(into.join(&name), text)
                .map_err(|e| format!("cannot write `{dep}/{name}`: {e}"))?;
        }
    }
    Ok(())
}

/// [`put_dep_headers`] for every declared package that owns one of `sources`: what a compile
/// of several packages' shims in one command searches.
///
/// # Errors
/// As [`put_dep_headers`].
pub fn put_dep_headers_of(
    dir: &std::path::Path,
    sources: &[std::path::PathBuf],
) -> Result<(), String> {
    for (pkg_dir, _) in all_dep_headers() {
        if sources
            .iter()
            .any(|s| crate::file_access::is_under(&s.to_string_lossy(), &pkg_dir))
        {
            put_dep_headers(dir, &pkg_dir)?;
        }
    }
    Ok(())
}

/// The quoted includes of `bytes`, as written.
fn quoted_includes(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(bytes).lines() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix("include") else {
            continue;
        };
        if let Some(name) = rest
            .trim_start()
            .strip_prefix('"')
            .and_then(|r| r.split('"').next())
        {
            out.push(name.to_string());
        }
    }
    out
}

/// Which of `deps` (the dependencies a package's `loft.toml` declares) the shim `sources` of
/// the package at `pkg_dir` include a header of: an include spelled `"<dependency>/<file>"`
/// that names no file beside its includer.  Read from the sources and the package's own
/// headers they include; nothing is compiled.  Empty for a shim that includes only its own
/// files, which then builds exactly as it did before a dependency's header could be named.
#[must_use]
pub fn wanted_deps(pkg_dir: &str, sources: &[String], deps: &[String]) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    let mut todo: Vec<std::path::PathBuf> = sources
        .iter()
        .map(|s| std::path::Path::new(pkg_dir).join(s))
        .collect();
    let mut seen: Vec<crate::file_access::PathText> = Vec::new();
    while let Some(file) = todo.pop() {
        let Some(resolved) = crate::file_access::canonical(&file) else {
            continue;
        };
        if seen.contains(&resolved) {
            continue;
        }
        seen.push(resolved);
        let Ok(bytes) = crate::file_access::read(&file) else {
            continue;
        };
        let dir = file.parent().unwrap_or_else(|| std::path::Path::new("."));
        for name in quoted_includes(&bytes) {
            let local = dir.join(&name);
            if crate::file_access::exists(&local) {
                todo.push(local);
            } else if let Some((dep, _)) = name.split_once('/')
                && deps.iter().any(|d| d == dep)
                && !wanted.iter().any(|w| w == dep)
            {
                wanted.push(dep.to_string());
            }
        }
    }
    wanted.sort();
    wanted
}

/// What the bodies depend on beyond the shim's sources: the loft build that writes them —
/// the content of the sources it was built from and its flags ([`crate::cache::build_identity_tag`]),
/// never the executable's path or modification time, so one build of one commit names the
/// same shim in every checkout and on every machine (reproducible builds).
fn bodies_identity() -> String {
    crate::cache::build_identity_tag()
}

/// The artifact is **content-addressed**: its name carries a hash of the shim
/// sources, so editing a shim produces a different file rather than racing to
/// overwrite the one another process may be reading — the same reasoning that
/// made the Rust cdylibs content-addressed (loft#715), and it costs nothing to
/// apply here. An existing artifact with the right name IS the freshness check.
///
/// # Errors
/// Returns a message naming the cure when a source is unreadable, when `cc` is
/// absent, or when the compile fails (carrying `cc`'s own diagnostics — the
/// author needs the C error, not our summary of it).
pub fn build(pkg_dir: &str, sources: &[String]) -> Result<std::path::PathBuf, String> {
    let (stem, paths, out_dir) = identity(pkg_dir, sources)?;
    let so = out_dir.join(crate::platform::cdylib_file_name(&stem));
    if crate::file_access::exists(&so) {
        return Ok(so);
    }
    crate::file_access::create_dir_all(&out_dir).map_err(|e| format!("cannot create {e}"))?;

    // Build in a unique temporary DIRECTORY and rename over: the publish is
    // atomic, so a concurrent reader sees either no file or a complete one,
    // never a partial library it would `dlopen`.
    //
    // The artifacts carry their FINAL names inside the staging directory because a
    // linker records the filename it was given. Building `<stem>.<pid>.tmp` and
    // renaming afterwards leaves the temporary name recorded in the PE import table,
    // causing Windows to fail process start with `STATUS_DLL_NOT_FOUND` (WINDOWS.md).
    //
    // Staging in a temporary DIRECTORY with the final basename keeps the recorded
    // name clean while remaining an atomic same-directory rename (`-Wl,--soname`
    // has no effect on PE).
    let final_name = crate::file_access::file_name(&so).unwrap_or_else(|| stem.clone());
    let stage = out_dir.join(format!(".stage.{}", std::process::id()));
    crate::file_access::create_dir_all(&stage).map_err(|e| format!("cannot create {e}"))?;
    let tmp = stage.join(&final_name);
    let mut cmd = Spawn::new(Program::os(cc_program()));
    // `@C158`: these fixed flags are a shim's only ones — a package declares none.
    cmd.push_arg("-O2").push_arg("-fPIC").push_arg("-shared");
    put_width_header(&stage)?;
    put_runtime_headers(&stage, &paths)?;
    put_bodies(&stage, &paths)?;
    put_dep_headers(&stage, pkg_dir)?;
    cmd.push_arg("-I").push_arg(&stage);
    if crate::keys::width32_all() {
        cmd.push_arg("-DLOFT_WIDTH32");
    }
    // A shim must not drag its COMPILER's runtime along. A MinGW `cc` links
    // `libgcc_s_seh-1.dll` (and `libwinpthread-1.dll`) by default, so the shim
    // loads only where MinGW's `bin` is on PATH — which the build machine has and
    // a consumer does not. Measured: the shim was staged correctly beside the
    // binary and Windows still refused to start the process
    // (`STATUS_DLL_NOT_FOUND`), because the missing import was the runtime and
    // not the shim.
    //
    // Static-linking it is the fix rather than staging two more DLLs: the shims
    // are three-line trampolines, the runtime they actually use is a rounding
    // error, and a self-contained artifact is one fewer thing to ship. Harmless
    // where it does not apply — a non-MinGW `cc` has nothing to statically link.
    cmd.push_args(crate::platform::shim_cc_runtime_args());
    // `-Wall -Wextra` deliberately absent: a warning in the AUTHOR's C is theirs
    // to see when they compile it, not a reason for a consumer's build to look
    // broken. Errors still fail the build below.
    cmd.push_arg("-o").push_arg(&tmp);
    // macOS bakes the `-o` PATH into the library as its INSTALL NAME — the whole
    // path, not just the basename — so the staging directory would leak into it
    // even though the name is now right. Pin it explicitly to where the library
    // ends up. (Windows needs no counterpart: its recorded name follows the
    // basename, which the staging shape above already makes correct.)
    for arg in crate::platform::install_name_args(&final_name, crate::platform::host_lib_os()) {
        cmd.push_arg(arg);
    }
    // Windows links against an IMPORT LIBRARY, not the DLL, and `cc -shared`
    // writes one only when asked. Built in the staging directory beside the
    // DLL's own and renamed with it below, so the pair is published together — a
    // consumer that found the `.dll` and not yet the `.lib` would fail exactly
    // as if the flag had never been added.
    //
    // This is the file that carried the bug: the import library records the DLL
    // name from the linker's `-o`, and every binary linking it copies that
    // string in as the thing to ask the loader for.
    let implib = crate::platform::shim_implib_name(&final_name, crate::platform::host_lib_os())
        .map(|name| (stage.join(&name), out_dir.join(name)));
    if let Some((tmp_lib, _)) = &implib {
        for arg in crate::platform::shim_implib_args(
            &tmp_lib.to_string_lossy(),
            crate::platform::host_lib_os(),
        ) {
            cmd.push_arg(arg);
        }
    }
    for p in &paths {
        cmd.push_arg(p);
    }
    // After the sources, where a gcc link resolves them: the system libraries a shim that opens
    // a socket or reads the certificate store needs on Windows (Winsock and the rest,
    // `platform::c_system_link_libs`), as a C backend program's own link names them.  None
    // elsewhere.
    cmd.push_args(crate::platform::c_system_link_libs());
    // `@C158`: one of the fixed flags.  The runtime headers a shim compiles call the C math
    // library (`floor`, `trunc`), so the shim names it itself: a `dlopen` resolves it only from
    // the library's own dependencies or a host that happens to keep `libm`, and a program whose
    // code needs none links without it.
    cmd.push_args(crate::platform::c_shim_math_libs());
    let out = match cmd.run(b"") {
        Ok(out) => out,
        Err(e) => {
            let _ = crate::file_access::remove_dir_all(&stage);
            // No compiler: a shim already built for these sources serves (one a release or
            // `loft build-native` made, with another `cc`).
            if let Some(found) = built_for_sources(pkg_dir, sources, &out_dir) {
                return Ok(found);
            }
            return Err(format!(
                "`[c] shim` needs a C compiler and `{}` could not be run ({e}). Install one \
                 (`cc`/`gcc`/`clang`), or set CC to the one to use",
                cc_program()
            ));
        }
    };
    if !out.status.success() {
        let _ = crate::file_access::remove_dir_all(&stage);
        // The caller already names the package; repeating it here only pushed
        // cc's own diagnostics further down the line, and those are what the
        // author needs to read first.
        return Err(format!(
            "did not compile.\n{}",
            String::from_utf8_lossy(&out.stderr).trim_end()
        ));
    }
    // The import library first: the DLL's rename is what makes the shim visible
    // to the cache check at the top, so anything that must accompany it has to
    // already be in place when that happens.
    if let Some((tmp_lib, final_lib)) = &implib {
        published(tmp_lib, final_lib).map_err(|e| {
            let _ = crate::file_access::remove_dir_all(&stage);
            format!(
                "the shim built but its import library `{}` could not be published: {e}",
                final_lib.display()
            )
        })?;
    }
    // A rename onto an existing file is fine — same content-addressed name means
    // the same bytes, so whoever wins publishes an identical library.
    let published = published(&tmp, &so)
        .map_err(|e| format!("cannot publish the shim to `{}`: {e}", so.display()));
    // The staging directory goes whatever happened: it is named for this process,
    // so nothing else will ever reuse it, and a leftover would accumulate one
    // empty directory per build.
    let _ = crate::file_access::remove_dir_all(&stage);
    published?;
    if let Some(key) = source_key(pkg_dir, sources) {
        let _ = crate::file_access::write(sidecar_of(&so), key);
    }
    Ok(so)
}

/// Move a built file to its content-addressed name.  Windows replaces no library another process
/// has loaded: what is there then holds the same bytes, and serves.
fn published(built: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    match crate::file_access::rename(built, to) {
        Err(e) if !crate::file_access::exists(to) => Err(e),
        _ => Ok(()),
    }
}

/// The file beside a built shim naming its sources key ([`source_key`]).
fn sidecar_of(so: &std::path::Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.src", so.to_string_lossy()))
}

/// A shim in `out_dir` built for exactly these sources, by whichever compiler built it.
fn built_for_sources(
    pkg_dir: &str,
    sources: &[String],
    out_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let key = source_key(pkg_dir, sources)?;
    crate::file_access::read_dir(out_dir)
        .ok()?
        .into_iter()
        .map(|p| p.native().clone())
        .filter(|p| {
            p.len() > ".src".len() && p[p.len() - ".src".len()..].eq_ignore_ascii_case(".src")
        })
        .find(|p| crate::file_access::read_to_string(p.as_str()).is_ok_and(|k| k == key))
        .map(|p| std::path::PathBuf::from(&p[..p.len() - ".src".len()]))
        .filter(|so| crate::file_access::exists(so))
}

/// Hash every file `bytes` (the text of `file`) reaches through `#include "…"`, resolved against
/// the including file's directory and followed transitively, each file once however its path is
/// spelled (`seen` holds the resolved paths).  A `<…>`
/// include is the toolchain's, which the compiler identity already keys; a quoted one that does
/// not resolve here is left to the compiler, which reports it.
fn hash_local_includes(
    hasher: &mut sha2::Sha256,
    file: &std::path::Path,
    bytes: &[u8],
    seen: &mut Vec<crate::file_access::PathText>,
) {
    use sha2::Digest;
    walk_local_includes(file, bytes, seen, &mut |name, _, text| {
        hasher.update(name.as_bytes());
        hasher.update(text);
    });
}

/// The walk [`hash_local_includes`] hashes: `visit(name, header, text)` for every local header
/// `bytes` (the text of `file`) reaches, in include order, each before the headers it includes.
fn walk_local_includes(
    file: &std::path::Path,
    bytes: &[u8],
    seen: &mut Vec<crate::file_access::PathText>,
    visit: &mut dyn FnMut(&str, &std::path::Path, &[u8]),
) {
    let dir = file.parent().unwrap_or_else(|| std::path::Path::new("."));
    for line in String::from_utf8_lossy(bytes).lines() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix("include") else {
            continue;
        };
        let Some(name) = rest
            .trim_start()
            .strip_prefix('"')
            .and_then(|r| r.split('"').next())
        else {
            continue;
        };
        let header = dir.join(name);
        let Some(resolved) = crate::file_access::canonical(&header) else {
            continue;
        };
        if seen.contains(&resolved) {
            continue;
        }
        let Ok(text) = crate::file_access::read(&header) else {
            continue;
        };
        seen.push(resolved);
        visit(name, &header, &text);
        walk_local_includes(&header, &text, seen, visit);
    }
}

/// Every file a shim built from `sources` (absolute paths, `CLibrary::shim`) is compiled from:
/// each source and every local header it reaches — the files its key hashes.  A program
/// bundle's drift manifest hashes them too: the bundle names the shim its cold parse built, so
/// an edit to one of them must be a miss, or the warm run binds the library built from the old
/// sources.
pub fn compiled_files(sources: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<crate::file_access::PathText> = Vec::new();
    for s in sources {
        let p = std::path::Path::new(s);
        let Ok(bytes) = crate::file_access::read(p) else {
            continue;
        };
        out.push(s.clone());
        seen.extend(crate::file_access::canonical(p));
        walk_local_includes(p, &bytes, &mut seen, &mut |_, header, _| {
            out.push(header.to_string_lossy().into_owned());
        });
    }
    out
}

/// The shim's artefact identity: its stem (`<package>_shim_<key>`, the key a hash of the
/// sources and the compiler), its source paths, and the directory its artefacts land in.
/// One home for it, so the shared library and the static archive of the same sources can
/// never be keyed apart.
fn identity(
    pkg_dir: &str,
    sources: &[String],
) -> Result<(String, Vec<std::path::PathBuf>, std::path::PathBuf), String> {
    identity_with(pkg_dir, sources, true)
}

/// The shim's key over what it is compiled FROM — its sources, their headers, the width, the
/// bodies and the dependencies' headers — without the compiler that built it: written beside a
/// built shim (`.src`), so a run that has no compiler can still find a shim built for these
/// sources (a prebuilt one), where the full key needs `cc` to be run.
fn source_key(pkg_dir: &str, sources: &[String]) -> Option<String> {
    identity_with(pkg_dir, sources, false)
        .ok()
        .map(|(stem, _, _)| stem)
}

fn identity_with(
    pkg_dir: &str,
    sources: &[String],
    with_compiler: bool,
) -> Result<(String, Vec<std::path::PathBuf>, std::path::PathBuf), String> {
    if sources.is_empty() {
        return Err("no shim sources".to_string());
    }
    let dir = std::path::Path::new(pkg_dir);
    use sha2::{Digest, Sha256};
    let mut paths = Vec::with_capacity(sources.len());
    let mut hasher = Sha256::new();
    for s in sources {
        // The manifest's name is read from the package; the C writer's is resolved already.
        let mut p = dir.join(s);
        if !crate::file_access::exists(&p) && std::path::Path::new(s).starts_with(dir) {
            p = std::path::PathBuf::from(s);
        }
        let bytes = crate::file_access::read(&p).map_err(|e| {
            format!(
                "names `{s}`, which cannot be read ({e}) — the path resolves against \
                 the package directory"
            )
        })?;
        // A source is named from its package (`c/twice.c`) however the caller spelled it: the
        // parse passes the manifest's relative name, the C writer the resolved path, and keyed
        // by the spelling the archive and the shared library of one source came apart — and
        // the archive's name carried the checkout's path (REPRODUCIBLE_OUTPUT.md).
        let named = p.strip_prefix(dir).map_or_else(
            |_| crate::file_access::portable(&p),
            crate::file_access::portable,
        );
        hasher.update(named.as_bytes());
        hasher.update(&bytes);
        // A header the source includes is part of what it compiles to (loft#2220): without it,
        // a change to that header alone reused the archive built from the old one.
        let mut seen: Vec<crate::file_access::PathText> =
            crate::file_access::canonical(&p).into_iter().collect();
        hash_local_includes(&mut hasher, &p, &bytes, &mut seen);
        paths.push(p);
    }

    // The compiler identity belongs in the key: the same source built by a
    // different `cc` is a different artifact, and reusing one across a toolchain
    // change is how a stale ABI survives an upgrade.
    if with_compiler {
        hasher.update(cc_identity().as_bytes());
        // The shared library's link names the math library: one linked before it did not is
        // another artefact, and loads only beside a host that keeps `libm`.
        for lib in crate::platform::c_shim_math_libs() {
            hasher.update(lib.as_bytes());
        }
    }
    // A 32-bit build compiles the same source to different code (`loft_width.h`); a
    // 64-bit build's key omits the suffix so its archive name stays stable.
    if crate::keys::width32_all() {
        hasher.update(b"w32");
    }
    // The compiled bodies and staged runtime headers a shim includes are this binary's.
    if wants_bodies(&paths) || wants_runtime_headers(&paths) {
        hasher.update(bodies_identity().as_bytes());
    }
    // A dependency's headers are part of what the shim compiles to (@C165): another copy of
    // the dependency, or a changed header in it, is another artefact.
    for (dep, dirs) in dep_headers(pkg_dir) {
        hasher.update(dep.as_bytes());
        for (name, file) in dep_header_files(&dirs) {
            hasher.update(name.as_bytes());
            hasher.update(crate::file_access::read(&file).unwrap_or_default());
        }
    }
    let digest = hasher.finalize();
    let key = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));
    Ok((
        format!("{}_shim_{key:016x}", stem_of(pkg_dir)),
        paths,
        dir.join(OUT_DIR),
    ))
}

/// The shim as a STATIC archive, beside the shared library of the same sources,
/// for a program that links its libraries into the binary (`--static`, `#link static`).
/// Built on demand: the interpreter and a dynamic program never need it.  Compiled by the
/// host's shim archiver (`platform::shim_archiver`) — `cc` + `ar`, or MSVC `cl` + `lib` on
/// Windows, whose program link cannot take the MinGW objects of the shared shim.  `Ok(None)`
/// where this host has no archiver; the static link then keeps the shim beside the binary.
///
/// # Errors
/// As [`build`]: an unreadable source, no compiler, a compile that fails, or no archiver.
pub fn archive(pkg_dir: &str, sources: &[String]) -> Result<Option<std::path::PathBuf>, String> {
    let Some(tools) = crate::platform::shim_archiver() else {
        return Ok(None);
    };
    archive_with(tools, &cc_program(), pkg_dir, sources).map(Some)
}

/// A static archive for a unit the C backend writes (a `[c] shim`, the runtime's TLS
/// client), built for the compiler that links the unit (`platform::c_unit_archiver`): `cc` +
/// `ar`, or for `cl` MSVC's `cl` + `lib` with the static C runtime.  It cannot share
/// [`archive`]'s on Windows: that one is MSVC's with the DLL runtime rustc links, whose `.lib`
/// MinGW's `ld` refuses ("corrupt .drectve") and whose runtime a `cl` unit does not link.
///
/// # Errors
/// As [`archive`], and `cl` linking the unit with no Build Tools' `lib.exe` to be found.
pub fn cc_archive(pkg_dir: &str, sources: &[String]) -> Result<std::path::PathBuf, String> {
    let tools = crate::platform::c_unit_archiver()?;
    archive_with(tools, &crate::platform::c_unit_compiler(), pkg_dir, sources)
}

/// Build the archive with `tools`; `cc` is the compiler of the `Unix` archiver.
fn archive_with(
    tools: &crate::platform::ShimArchiver,
    cc: &str,
    pkg_dir: &str,
    sources: &[String],
) -> Result<std::path::PathBuf, String> {
    let (stem, paths, out_dir) = identity(pkg_dir, sources)?;
    let name = tools.file_name(&stem);
    let archive = out_dir.join(&name);
    if crate::file_access::exists(&archive) {
        return Ok(archive);
    }
    crate::file_access::create_dir_all(&out_dir).map_err(|e| format!("cannot create {e}"))?;
    // Staged and renamed like the shared library, for the same reason: a concurrent
    // static link sees no archive or a complete one.
    let stage = out_dir.join(format!(".stage-a.{}", std::process::id()));
    crate::file_access::create_dir_all(&stage).map_err(|e| format!("cannot create {e}"))?;
    put_width_header(&stage)?;
    put_runtime_headers(&stage, &paths)?;
    put_bodies(&stage, &paths)?;
    put_dep_headers(&stage, pkg_dir)?;
    let fail = |msg: String| {
        let _ = crate::file_access::remove_dir_all(&stage);
        Err(msg)
    };
    // `cl` writes its diagnostics to stdout, `cc` and `ar` to stderr: the author needs
    // them whichever it was.
    let said = |o: &crate::platform::process::Ran| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
        .trim_end()
        .to_string()
    };
    let objects: Vec<std::path::PathBuf> = (0..paths.len())
        .map(|i| stage.join(format!("{i}.o")))
        .collect();
    // The sources compile side by side, as many at once as the host has cores: the runtime's
    // TLS client is a hundred files (`c::tls`), a minute and more one after another.
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(paths.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let first_failure: std::sync::Mutex<Option<(usize, String)>> = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= paths.len() {
                        break;
                    }
                    let why = match tools.compile(cc, &paths[i], &objects[i], &stage).run(b"") {
                        Ok(o) if o.status.success() => continue,
                        Ok(o) => format!("did not compile.\n{}", said(&o)),
                        Err(e) => format!(
                            "`[c] shim` needs a C compiler and `{}` could not be run ({e})",
                            tools.compiler(cc)
                        ),
                    };
                    // The lowest-numbered failure is the one reported, as a serial build would.
                    let mut f = first_failure
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if f.as_ref().is_none_or(|(j, _)| i < *j) {
                        *f = Some((i, why));
                    }
                }
            });
        }
    });
    if let Some((_, why)) = first_failure
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        return fail(why);
    }
    let tmp = stage.join(&name);
    match tools.archive(&tmp, &objects).run(b"") {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            return fail(format!(
                "`{}` could not archive the shim.\n{}",
                tools.archiver(),
                said(&o)
            ));
        }
        Err(e) => {
            return fail(format!(
                "a static link of a `[c] shim` needs `{}` ({e})",
                tools.archiver()
            ));
        }
    }
    let published = crate::file_access::rename(&tmp, &archive).map_err(|e| {
        format!(
            "cannot publish the shim archive to `{}`: {e}",
            archive.display()
        )
    });
    let _ = crate::file_access::remove_dir_all(&stage);
    published.map(|()| archive)
}

/// The static archive of a C library a package ships, which a static native link
/// puts into the binary: the package's `[c] shim`, archived on demand ([`archive`]), or a
/// `lib<stem>.a` the package ships beside the shared library.  `None` when there is none, or
/// where this host has no archive of that kind (`platform::shim_archiver`,
/// `platform::c_archive_file_name`).
#[must_use]
pub fn static_archive_for(
    lib: &crate::data::CLibrary,
    path: &std::path::Path,
) -> Option<std::path::PathBuf> {
    if let Some(m) = crate::manifest::read_manifest(&format!("{}/loft.toml", lib.pkg_dir))
        && !m.c_shim.is_empty()
        && build(&lib.pkg_dir, &m.c_shim).ok().as_deref() == Some(path)
    {
        return match archive(&lib.pkg_dir, &m.c_shim) {
            Ok(a) => a,
            Err(why) => {
                eprintln!("loft: `[c] shim` for `{}`: {why}", lib.pkg_dir);
                None
            }
        };
    }
    let file = crate::file_access::file_name(path)?;
    let archive = path
        .parent()?
        .join(crate::platform::c_archive_file_name(&library_stem(&file))?);
    crate::file_access::exists(&archive).then_some(archive)
}

/// Does a static link put the C libraries the package at `pkg_dir` ships INTO the
/// binary?  Only when every one of them has a static archive ([`static_archive_for`]).  A
/// `#c` symbol is attributed to its package, never to one of its libraries, so a package
/// whose libraries are split — one inside the binary, one bound at start — would leave its
/// symbols nowhere a lookup by name can reach: a symbol linked into a binary is not in its
/// dynamic symbol table.  Such a package keeps all of them bound instead.
#[must_use]
pub fn archived_package(data: &crate::data::Data, pkg_dir: &str) -> bool {
    let shipped: Vec<_> = data
        .shipped_c_libraries()
        .into_iter()
        .filter(|(c, _)| c.pkg_dir == pkg_dir)
        .collect();
    !shipped.is_empty()
        && shipped
            .iter()
            .all(|(c, path)| static_archive_for(c, path).is_some())
}

/// Which `#c` symbols the C libraries a package ships DEFINE, asked of their
/// shared form on the build machine.  A package that also declares an optional library has
/// every `#c` symbol resolved by name at run time (`Data::c_symbol_is_lazy`), and under a
/// static link that cannot reach its archived shim: nothing references the archive's
/// objects at link time, so the linker leaves them out.  The symbols the shipped libraries
/// define are declared `extern "C"` instead, which links them; the rest stay lazy, for the
/// optional library.  The shared library and the archive are built from the same sources,
/// so they define the same symbols.  The libraries are loaded once per package.
#[derive(Default)]
pub struct ShippedExports {
    #[cfg(feature = "native-extensions")]
    loaded: std::collections::HashMap<String, Vec<libloading::Library>>,
}

impl ShippedExports {
    /// Does a C library the package at `pkg_dir` ships define `symbol`?
    #[cfg(feature = "native-extensions")]
    pub fn defines(&mut self, data: &crate::data::Data, pkg_dir: &str, symbol: &str) -> bool {
        let libs = self.loaded.entry(pkg_dir.to_string()).or_insert_with(|| {
            data.shipped_c_libraries()
                .into_iter()
                .filter(|(c, _)| c.pkg_dir == pkg_dir)
                // SAFETY: the package's own library, the one `--interpret` loads to run it.
                .filter_map(|(_, path)| unsafe { crate::file_access::load_library(&path) }.ok())
                .collect()
        });
        libs.iter().any(|l| {
            // SAFETY: only the address is asked for; nothing is called through it.
            unsafe { l.get::<*const ()>(symbol.as_bytes()) }.is_ok()
        })
    }

    /// Without a loader nothing can be attributed: every symbol stays lazy.
    #[cfg(not(feature = "native-extensions"))]
    pub fn defines(&mut self, _data: &crate::data::Data, _pkg_dir: &str, _symbol: &str) -> bool {
        false
    }
}

/// `libfoo.so.5` / `libfoo.dylib` / `foo.dll` / `libfoo.a` -> `foo`: the library's name as
/// `-l` takes it — the file's name without the `lib` the linker adds back and without any
/// extension or version.
#[must_use]
pub fn library_stem(file: &str) -> String {
    let base = file.strip_prefix("lib").unwrap_or(file);
    [".so", ".dylib", ".dll", ".a"]
        .iter()
        .find_map(|ext| base.split_once(ext).map(|(stem, _)| stem))
        .unwrap_or(base)
        .to_string()
}

/// The C compiler to drive: `CC` when set, else `cc`.
pub(crate) fn cc_program() -> String {
    std::env::var("CC").unwrap_or_else(|_| "cc".to_string())
}

/// A short identity for the compiler, folded into the artifact key. Its own
/// version banner, or the program name when it will not report one.
pub(crate) fn cc_identity() -> String {
    // Asked once per process: every artefact lookup keys on it, and a static link asks for
    // the shim and its archive several times.
    static IDENTITY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IDENTITY.get_or_init(cc_identity_uncached).clone()
}

fn cc_identity_uncached() -> String {
    Spawn::new(Program::os(cc_program()))
        .arg("--version")
        .run(b"")
        .ok()
        .filter(|o| o.status.success())
        .map_or_else(cc_program, |o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string()
        })
}

/// A filesystem-safe stem for the package directory, so the artifact names the
/// library it belongs to rather than a bare hash.
fn stem_of(pkg_dir: &str) -> String {
    let raw = crate::file_access::file_name(pkg_dir).unwrap_or_else(|| "shim".to_string());
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if cleaned.is_empty() {
        "shim".to_string()
    } else {
        cleaned
    }
}

/// What a wasm32 compile of the shim of the package at `pkg_dir` searches, written into
/// `include`: loft's small C library and its headers, `loft_width.h`, and the headers of the
/// dependencies the shim includes one of (@C165).
fn put_wasm_headers(include: &std::path::Path, pkg_dir: &str) -> Result<(), String> {
    for (name, text) in [
        ("string.h", WASM_STRING_H),
        ("stdlib.h", WASM_STDLIB_H),
        ("stdio.h", WASM_STDIO_H),
        ("loft_wasm_libc.c", WASM_LIBC),
        ("loft_width.h", LOFT_WIDTH_H),
    ] {
        crate::file_access::write(include.join(name), text)
            .map_err(|e| format!("cannot write {name}: {e}"))?;
    }
    put_dep_headers(include, pkg_dir)
}

/// The shim route — the shim as wasm32 OBJECTS for a wasm target
/// (`--native-wasm`, `--html`): each source compiled by a C cross-compiler
/// (`LOFT_WASM_CC`, else `clang`) freestanding against the headers of `src/c/wasm/`, plus
/// loft's own freestanding C library (`loft_wasm_libc.c`) built the same way, so one set of
/// objects links into the WASI module beside Rust's libc and into the browser module where
/// there is none.  A `#c` call then reaches the shim's symbol directly, which is what makes
/// a `[c] shim` library a wasm library too; a declared `[c] libs` entry still has no route.
/// Cached under `native-auto/`, keyed as [`build`] keys the shared library plus the
/// cross-compiler's identity.  For a browser page (`browser`) the sources are compiled with
/// `LOFT_BROWSER` defined, so a shim can reach the page's `loft_gl` imports there and keep a
/// WASI module free of them; the two builds are cached apart.
///
/// # Errors
/// An unreadable source, no cross-compiler, or a compile that fails — a shim that opens a
/// file or needs a function this library does not carry is one such failure, and the right
/// one: the browser has no files.
pub fn wasm_objects(
    pkg_dir: &str,
    sources: &[String],
    browser: bool,
) -> Result<Vec<std::path::PathBuf>, String> {
    let (stem, paths, out_dir) = identity(pkg_dir, sources)?;
    let cc = wasm_cc_program();
    let key = crate::cache::stable_hash(&[
        if browser {
            b"browser".as_slice()
        } else {
            b"wasi".as_slice()
        },
        wasm_cc_identity(&cc).as_bytes(),
        WASM_LIBC.as_bytes(),
        WASM_STRING_H.as_bytes(),
        WASM_STDLIB_H.as_bytes(),
        WASM_STDIO_H.as_bytes(),
    ]);
    let dir = out_dir.join(format!("{stem}.wasm32-{key:016x}"));
    let mut objects: Vec<std::path::PathBuf> = (0..paths.len())
        .map(|i| dir.join(format!("{i}.o")))
        .collect();
    objects.push(dir.join("loft_wasm_libc.o"));
    if objects.iter().all(crate::file_access::exists) {
        return Ok(objects);
    }
    // Staged and renamed whole, as the shared library is: a concurrent build sees no
    // directory or a complete one.
    let stage = out_dir.join(format!(".stage-w.{}", std::process::id()));
    let include = stage.join("include");
    crate::file_access::create_dir_all(&include).map_err(|e| format!("cannot create {e}"))?;
    let fail = |msg: String| {
        let _ = crate::file_access::remove_dir_all(&stage);
        Err(msg)
    };
    if let Err(why) = put_wasm_headers(&include, pkg_dir) {
        return fail(why);
    }
    let mut sources_to_build: Vec<(std::path::PathBuf, std::path::PathBuf)> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), stage.join(format!("{i}.o"))))
        .collect();
    sources_to_build.push((
        include.join("loft_wasm_libc.c"),
        stage.join("loft_wasm_libc.o"),
    ));
    for (src, obj) in &sources_to_build {
        let mut cmd = Spawn::new(Program::os(&cc));
        if browser {
            cmd.push_arg("-DLOFT_BROWSER");
        }
        if crate::keys::width32_all() {
            cmd.push_arg("-DLOFT_WIDTH32");
        }
        let run = cmd
            .arg("--target=wasm32-unknown-unknown")
            .arg("-ffreestanding")
            .arg("-nostdlib")
            .arg("-O2")
            .arg("-fvisibility=default")
            .arg("-I")
            .arg(&include)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(obj)
            .run(b"");
        match run {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                return fail(format!(
                    "`{}` does not compile for wasm32.\n{}",
                    src.display(),
                    String::from_utf8_lossy(&o.stderr).trim_end()
                ));
            }
            Err(e) => {
                return fail(format!(
                    "a `[c] shim` on a wasm target needs a C compiler that targets wasm32 \
                     (`clang`; LOFT_WASM_CC names another) and `{cc}` could not be run ({e})"
                ));
            }
        }
    }
    let _ = crate::file_access::remove_dir_all(&include);
    if !crate::file_access::exists(&dir) && crate::file_access::rename(&stage, &dir).is_err() {
        // Another build published the same directory first; its objects are the same.
        let _ = crate::file_access::remove_dir_all(&stage);
    }
    if objects.iter().all(crate::file_access::exists) {
        Ok(objects)
    } else {
        Err(format!(
            "the wasm objects were not published to {}",
            dir.display()
        ))
    }
}

/// Whether `object` is loft's wasm C library, which [`wasm_objects`] puts beside every package's
/// own objects: a program links one copy of it.
#[must_use]
pub fn is_wasm_libc(object: &std::path::Path) -> bool {
    crate::file_access::file_name(object).is_some_and(|n| n == "loft_wasm_libc.o")
}

/// The freestanding C library and headers a shim sees on a wasm target (`src/c/wasm/`).
const WASM_LIBC: &str = include_str!("c/wasm/loft_wasm_libc.c");
const WASM_STRING_H: &str = include_str!("c/wasm/string.h");
const WASM_STDLIB_H: &str = include_str!("c/wasm/stdlib.h");
const WASM_STDIO_H: &str = include_str!("c/wasm/stdio.h");

fn wasm_cc_program() -> String {
    std::env::var("LOFT_WASM_CC").unwrap_or_else(|_| "clang".to_string())
}

fn wasm_cc_identity(cc: &str) -> String {
    Spawn::new(Program::os(cc))
        .arg("--version")
        .run(b"")
        .ok()
        .filter(|o| o.status.success())
        .map_or_else(
            || cc.to_string(),
            |o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            },
        )
}

#[cfg(test)]
mod tests {
    use crate::file_access as fa;

    fn stem(dir: &std::path::Path) -> String {
        super::identity(&dir.to_string_lossy(), &["shim/s.c".to_string()])
            .expect("identity")
            .0
    }

    /// loft#2220 — a shim's key covers the headers its source includes with `#include "…"`,
    /// two levels down, so a change to one alone builds a new shim; nothing changed keeps it.
    #[test]
    fn a_shims_key_covers_the_headers_it_includes() {
        let dir = std::env::temp_dir().join(format!("loft_shim_key_{}", std::process::id()));
        let _ = fa::remove_dir_all(&dir);
        fa::create_dir_all(dir.join("shim")).expect("scratch");
        fa::write(
            dir.join("shim/s.c"),
            "#include \"v.h\"\nint f(void) { return V; }\n",
        )
        .expect("source");
        fa::write(dir.join("shim/v.h"), "#include \"w.h\"\n").expect("header");
        fa::write(dir.join("shim/w.h"), "#define V 1\n").expect("nested header");
        let first = stem(&dir);
        assert_eq!(stem(&dir), first, "nothing changed: the same key");
        fa::write(dir.join("shim/w.h"), "#define V 2\n").expect("nested header");
        let second = stem(&dir);
        assert_ne!(second, first, "a change two headers down is a new key");
        fa::write(dir.join("shim/v.h"), "#include \"w.h\"\n#define W 1\n").expect("header");
        assert_ne!(
            stem(&dir),
            second,
            "a change to the included header is a new key"
        );
        let _ = fa::remove_dir_all(&dir);
    }
}
