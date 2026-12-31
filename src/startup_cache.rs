// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I86 — Startup cache & embedded stdlib

//! Opt-in stdlib and whole-program startup cache wiring.
//!
//! On a **warm** run (the `LOFT_STDLIB_CACHE` env var set and a valid bundle on
//! disk), [`warm_load_stdlib`] mmaps the precompiled stdlib bundle — the native
//! [`crate::data::Data`] **and** its database type schema — into the parser,
//! skipping the parse of `default/` entirely (~12× faster).
//! On a **cold** run, [`save_stdlib_cache`] writes that bundle after the parse.
//!
//! The cache file is keyed by [`crate::cache::stdlib_cache_key`] (stdlib
//! content, loft version, build id, target, feature set), so any stdlib edit
//! or toolchain bump lands at a fresh path and the stale bundle is simply
//! never read.  Default behaviour (env var unset) is unchanged: both functions
//! are no-ops, so normal runs always parse.

use crate::parser::Parser;

/// The cache-bundle path when the cache is enabled and the stdlib is readable;
/// `None` to disable (env var unset/empty, or `default/` unreadable).
#[cfg(feature = "mmap")]
fn cache_target(default_dir: &str) -> Option<std::path::PathBuf> {
    // A ledger run (@PLN201) arms its site table while the program closes, which a replayed
    // image skips: it is never loaded from, nor saved to, the cache.
    if crate::ledger::armed_for_build() {
        return None;
    }
    if std::env::var_os("LOFT_STDLIB_CACHE").is_none_or(|v| v.is_empty())
        && !crate::cache::program_cache_enabled()
    {
        return None;
    }
    let srcs = crate::cache::collect_stdlib_sources(default_dir);
    if srcs.is_empty() {
        return None;
    }
    Some(crate::cache::stdlib_cache_path(
        &crate::cache::stdlib_cache_key(default_dir, &srcs),
    ))
}

/// Warm path: if the cache is enabled and a valid bundle exists, load the stdlib
/// `Data` + type schema into `p` and return `true` (the caller then skips
/// parsing `default/`).  Returns `false` to fall back to a cold parse.
#[cfg(feature = "mmap")]
#[must_use]
pub fn warm_load_stdlib(p: &mut Parser, default_dir: &str) -> bool {
    let Some(path) = cache_target(default_dir) else {
        return false;
    };
    match crate::ir_read::open_bundle_into(&path.to_string_lossy(), &mut p.database) {
        Ok(data) => {
            p.data.take_table(data);
            // Recency is USE, so the images a live build keeps loading survive the prune.
            crate::cache::touch_now(&path);
            true
        }
        Err(_) => false, // cache miss (different key / absent) → cold parse
    }
}

/// Non-`mmap` builds (e.g. the wasm config) have no file-backed store, so the
/// cache is always a no-op and the caller always parses.
#[cfg(not(feature = "mmap"))]
#[must_use]
pub fn warm_load_stdlib(_p: &mut Parser, _default_dir: &str) -> bool {
    false
}

/// Cold path: after `default/` has been parsed into `p`, write the stdlib bundle
/// so the next run can warm-load it.  No-op when the cache is disabled.
#[cfg(feature = "mmap")]
pub fn save_stdlib_cache(p: &Parser, default_dir: &str) {
    let Some(path) = cache_target(default_dir) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = crate::file_access::create_dir_all(parent);
    }
    let _ = crate::ir_store::save_bundle(&p.data, &p.database, &path.to_string_lossy());
    crate::cache::prune_stdlib_images();
}

/// Non-`mmap` builds: no bundle to write.
#[cfg(not(feature = "mmap"))]
pub fn save_stdlib_cache(_p: &Parser, _default_dir: &str) {}

// ─── whole-program cache ─────────────────────────────────────────────────────
//
// The stdlib cache above caches `default/` only; the whole-program cache caches
// the ENTIRE post-parse program (stdlib + the script's lazily-loaded libs + the
// user file) keyed on the script path, validated by a drift manifest of every
// parsed source's content hash.  On a repeated run of an unchanged program it
// skips ALL parsing.  The caller (`main.rs`) gates these on the cache env var;
// they assume the gate has already passed.

/// The stdlib a program bundle was built against, as the `stdk` line of its manifest:
/// the stdlib cache key over every `default/` file's name and content.  A program bundle
/// holds the parsed stdlib, and a program-cache miss may take the stdlib from its own cache,
/// so the bundle's source list need not name the stdlib files at all — this line is what
/// ties the bundle to the library it was parsed against, and an edited, added, removed or
/// renamed `default/` file changes it.  `None` when `default/` cannot be read.
#[cfg(feature = "mmap")]
fn stdlib_key_hex(default_dir: &str) -> Option<String> {
    crate::cache::stdlib_fingerprint(default_dir).map(|(key, _)| hex32(&key))
}

#[cfg(feature = "mmap")]
fn hex32(key: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64);
    for b in key {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Parse-time state a warm load cannot re-derive (it skips parsing), read back
/// from the manifest on a valid hit.
#[cfg(feature = "mmap")]
struct ManifestState {
    /// `bfid <identity>`: the image this manifest was written with ([`crate::cache::file_identity`]
    /// of the writer's own temp file).  A warm load takes the bundle only when it is still that
    /// image (`@FR-S-Pair`, loft#2532); `None` (a manifest without the line) is a miss there.
    bundle_id: Option<String>,
    /// The `#cwd` directive's resolved path-resolution mode.
    program_relative: bool,
    /// `[library] native` registrations: `(stem, pkg_dir)` per native cdylib
    /// the parse registered (#310 — re-resolved at warm load so a cached run
    /// dlopens the same libraries, with cold-equal freshness checks).
    native_lib_regs: Vec<(String, String)>,
    /// `[native] crate` registrations: `(crate, pkg_dir)` per native package —
    /// what `Data::native_packages` holds (the rlib the `--native` path links).
    /// The IR bundle does not serialize it, and `--native` codegen maps every
    /// `#native` symbol to its owning crate through it — so without replaying it a
    /// warm `--native` build P269s a reachable `#native` fn as "no implementation
    /// in any registered native crate" (the ssh-lib regression).
    native_crate_regs: Vec<(String, String)>,
    /// @PLN119 — `[library] placement` registrations: `(name, spelling, pkg_dir)` per library
    /// that asked to run OUT OF PROCESS.  `mark_exports` writes its marks into `Data`, so the
    /// bundle already carries them — but the WORKER that those marked functions dispatch to is
    /// started from this list, and a warm load never ran the parse that built it.  Without the
    /// replay the marks point at `compile.rs`'s "native function not loaded" stub, so a placed
    /// library works on its first run and panics on its second.
    placed_libs: Vec<(String, String, String)>,
    /// The `[c] libs` / `[c] optional-libs` declarations (`Data::c_libraries`).  The bundle
    /// does not serialize them, and both backends read them after the parse: the interpreter
    /// opens each required library before `main`, and `--native` puts each on the link line.
    /// Without the replay a C-binding program runs on its first launch and fails on its
    /// second, with "symbol not found" or an undefined symbol at link time.
    c_libraries: Vec<crate::data::CLibrary>,
    /// @C165 — the dependency headers each shim includes (`c_shim::declare_dep_headers`): a
    /// package's directory, a dependency's name and the directories of that dependency's shim
    /// sources.  A C build compiles a shim after the parse, and a warm load never ran the
    /// parse that declared them; without the replay the second C build of a program finds no
    /// header.
    dep_headers: Vec<(String, String, Vec<String>)>,
    /// loft#1684 — the auto-native cdylib each `use`d library was built into (N3), by
    /// path.  The bundle already carries the functions' native MARKS (it is written after
    /// `probe_and_mark_exports`), so a warm load needs only the artifacts to dlopen; each
    /// must still exist or the load is a miss and the cold path rebuilds it.
    auto_native_libs: Vec<String>,
    /// Where the unit of each library the cold run interpreted would be (`native_adopt::
    /// find_unit`).  The bundle carries no marks for those, so once one exists the load is a
    /// miss and the cold path adopts it.
    missing_units: Vec<String>,
    /// loft#1684 — the context the marks were decided under ([`native_lib_context`]).  A
    /// run whose context differs (`LOFT_NO_NATIVE_LIBS`, a forced build failure, `--html`)
    /// would mark differently, so it misses rather than replaying another run's marks.
    native_ctx: String,
    /// Diagnostics the COLD parse produced, replayed on a warm load so a cached run says
    /// exactly what an uncached one says.  Without this the parser does not run, so nothing
    /// warns — the same program reports differently on its second run, and a library's CI
    /// (`LOFT_DENY_WARNINGS`) turns on whether anyone had run the build before.
    diagnostics: Vec<crate::diagnostics::DiagEntry>,
    /// Def-table index where USER definitions start (the stdlib def count when
    /// the user-file parse began).  A warm load restores stdlib + user defs in
    /// one table, so without this boundary the no-`main` test-fn fallback sees
    /// an empty user range and silently runs nothing (#358).
    user_def_start: Option<u32>,
    /// #444 — `[wasm.bridge]` state a `use`d library's manifest contributes:
    /// the `routes` map (`loft_sym → (crate, bridge_fn)`), the bridge crate
    /// packages, and the host-JS preamble files.  Manifest-derived parse state
    /// the IR bundle does not serialize, so — like `native_lib_regs` — a warm
    /// load must replay it or `--html` codegen sees an empty route table and
    /// emits a host-import `extern` for an already-routed `#native`, colliding
    /// (`E0428`) with the library's public wrapper of the same name.
    wasm_bridge_routes: Vec<(String, String, String)>,
    wasm_bridge_packages: Vec<(String, String)>,
    wasm_bridge_host_js: Vec<String>,
    /// The `[[font]]` and `[[embed]]` declarations of every package a `use` reached: what a page
    /// built from this program carries for its libraries (`Parser::register_page_declarations`).
    declared_fonts: Vec<crate::manifest::FontDecl>,
    declared_embeds: Vec<crate::manifest::EmbedDecl>,
    /// @PLN204 — `w32src <source>` / `wideinst <def>`: the 32-bit regime's sources and the
    /// instances of 64-bit templates (`Data::width32_state`).  A warm load without them read
    /// every file as 64-bit, and the C of a `#width 32` program lost its `int32_t`.
    width32_sources: Vec<u16>,
    wide_instances: Vec<u32>,
}

#[cfg(feature = "mmap")]
impl ManifestState {
    /// What keeps the image from the libraries' units on disk: one it dispatches to is not there,
    /// or one it interprets in the place of is.
    fn units_moved(&self) -> Option<String> {
        let there = |so: &&String| crate::file_access::is_file(so);
        if let Some(so) = self.auto_native_libs.iter().find(|so| !there(so)) {
            return Some(format!("auto-native artifact {so} is gone"));
        }
        let so = self.missing_units.iter().find(there)?;
        Some(format!("a unit was built since: {so}"))
    }

    /// Whether the parse registered nothing beyond loft sources — no `[native] crate`,
    /// `[library] native`, placement or `[wasm.bridge]` entry.  What the source-keyed
    /// native fast path (@PLN166 B3) requires: each of those is something a warm load
    /// RE-RESOLVES (a cdylib's freshness, a worker to start), and a path that runs no
    /// parse-time code cannot.  A `[c]` declaration is not among them: the binary the fast
    /// path reuses was linked against it, and nothing about it is re-resolved.
    fn registers_only_loft_sources(&self) -> bool {
        self.native_lib_regs.is_empty()
            && self.auto_native_libs.is_empty()
            && self.missing_units.is_empty()
            && self.native_crate_regs.is_empty()
            && self.placed_libs.is_empty()
            && self.wasm_bridge_routes.is_empty()
            && self.wasm_bridge_packages.is_empty()
            && self.wasm_bridge_host_js.is_empty()
    }
}

/// The file each of `libs` resolves to beside its package (`platform::existing_lib_beside`, as
/// the C writer asks), `-` where none is there: TAB-separated, in order.
#[cfg(feature = "mmap")]
fn c_library_files(libs: &[crate::data::CLibrary]) -> String {
    libs.iter()
        .map(|c| {
            crate::platform::existing_lib_beside(
                std::path::Path::new(&c.pkg_dir),
                &c.name,
                crate::platform::host_lib_os(),
            )
            .unwrap_or_else(|| "-".to_string())
        })
        .collect::<Vec<_>>()
        .join("\t")
}

/// On a valid match, returns the parse-time [`ManifestState`] persisted in the
/// manifest.  `None` on a miss: absent manifest, stale build signature, or any
/// source drifted since the bundle was written.
#[cfg(feature = "mmap")]
#[expect(clippy::too_many_lines, reason = "inherited")]
fn manifest_state(
    manifest: &std::path::Path,
    stdlib_key: &str,
    script_abspath: &str,
) -> Option<ManifestState> {
    let Ok(text) = crate::file_access::read_to_string(manifest) else {
        return manifest_miss(&format!("no manifest at {}", manifest.display()));
    };
    let mut lines = text.lines();
    // @PLN11 G2/M6 — the first line pins THIS build's signature.  A binary
    // upgrade (new store layout / codegen / version / features) changes it, so a
    // stale bundle is a clean cache miss (reparse), never a wrong-format load
    // (`Store::is_store_file`'s fixed magic can't catch a layout change).
    match lines.next().and_then(|l| l.strip_prefix("sig ")) {
        Some(sig) if sig == crate::cache::build_signature() => {}
        _ => return manifest_miss("the build signature differs"),
    }
    // `stdk <key>`: the stdlib this bundle was parsed against (`stdlib_key_hex`).  Required —
    // a bundle that cannot name its stdlib could be one built over a library that has since
    // changed, and serving it answers with the old library in silence.
    match lines.next().and_then(|l| l.strip_prefix("stdk ")) {
        Some(k) if k == stdlib_key => {}
        _ => return manifest_miss("the stdlib key differs"),
    }
    // @PLN11 — optional `prel <0|1>` header: the parse-time `program_relative`
    // flag (the `#cwd` directive's resolved effect).  Present in manifests this
    // build wrote; absent only in pre-fix manifests, which the build-signature
    // bump already invalidates — so the `true` default is never actually read.
    let mut program_relative = true;
    let mut next = lines.next();
    // `bfid <identity>` (loft#2532): which image this manifest belongs to.  Optional here —
    // the native fast path reads a manifest without its image — and required by the warm load.
    let mut bundle_id = None;
    if let Some(rest) = next.and_then(|l| l.strip_prefix("bfid ")) {
        bundle_id = Some(rest.to_string());
        next = lines.next();
    }
    if let Some(rest) = next.and_then(|l| l.strip_prefix("prel ")) {
        program_relative = rest != "0";
        next = lines.next();
    }
    // Optional `udef <n>` header (#358): where user defs start.  Like `prel`,
    // absent only in pre-fix manifests, which the build-signature bump already
    // invalidates — so the `None` fallback is never actually read.
    let mut user_def_start = None;
    if let Some(rest) = next.and_then(|l| l.strip_prefix("udef ")) {
        user_def_start = rest.parse::<u32>().ok();
        next = lines.next();
    }
    // Optional `nlib <stem> <pkg_dir>` headers (#310): one per `[library]
    // native` registration the parse performed.  A stem is a Rust crate stem
    // (no spaces), so the remainder after the second space is the package dir
    // verbatim — directories may contain spaces.
    let mut native_lib_regs = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("nlib ")) {
        let (stem, pkg_dir) = rest.split_once(' ')?;
        native_lib_regs.push((stem.to_string(), pkg_dir.to_string()));
        next = lines.next();
    }
    // Optional `ncrate <crate> <pkg_dir>` headers: one per `[native] crate`
    // registration (`Data::native_packages`) — replayed so a warm `--native`
    // build repopulates the native-symbol→crate map instead of P269-ing. A crate
    // name has no spaces, so the remainder after the first space is the dir.
    let mut native_crate_regs = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("ncrate ")) {
        let (krate, pkg_dir) = rest.split_once(' ')?;
        native_crate_regs.push((krate.to_string(), pkg_dir.to_string()));
        next = lines.next();
    }
    // Optional `plib <name> <spelling> <pkg_dir>` headers: one per out-of-process placed
    // library.  A package name and a placement spelling each have no spaces, so `splitn(3)`
    // leaves the package dir verbatim — directories may contain them.
    let mut placed_libs = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("plib ")) {
        let mut it = rest.splitn(3, ' ');
        let name = it.next()?.to_string();
        let spelling = it.next()?.to_string();
        let pkg_dir = it.next()?.to_string();
        placed_libs.push((name, spelling, pkg_dir));
        next = lines.next();
    }
    // Optional `clib <0|1> <name>\t<pkg_dir>` headers: one per `[c]` library, the flag
    // saying `optional-libs`.  A TAB separates the name from the package dir, because a dir
    // may contain spaces and a library shipped beside its package is named by a path.
    let mut c_libraries = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("clib ")) {
        let (flag, rest) = rest.split_once(' ')?;
        let mut fields = rest.split('\t');
        let name = fields.next()?;
        let pkg_dir = fields.next()?;
        c_libraries.push(crate::data::CLibrary {
            name: name.to_string(),
            pkg_dir: pkg_dir.to_string(),
            optional: flag == "1",
            // A shim's sources follow its package dir, one per TAB-separated field.
            shim: fields.map(str::to_string).collect(),
        });
        next = lines.next();
    }
    // Optional `chdr <pkg_dir>\t<dependency>\t<dir>…` headers: one per dependency a
    // package's shim includes a header of.
    let mut dep_headers = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("chdr ")) {
        let mut fields = rest.split('\t');
        let pkg_dir = fields.next()?;
        let dep = fields.next()?;
        dep_headers.push((
            pkg_dir.to_string(),
            dep.to_string(),
            fields.map(str::to_string).collect(),
        ));
        next = lines.next();
    }
    // `cfnd <file>\t…`: the file each `[c]` library resolved to beside its package, in `clib`
    // order.  The C a program is written as depends on it (`c::emit_program`: a library found
    // there is opened at start and its functions called through the handle, one not found is
    // linked by name), so a library built, removed or renamed since the cold run is a miss and
    // the cold path writes the program again: the same source, the same C.
    let found = next
        .and_then(|l| l.strip_prefix("cfnd "))
        .map(str::to_string);
    if found.is_some() {
        next = lines.next();
    }
    if !c_libraries.is_empty() && found.as_deref() != Some(c_library_files(&c_libraries).as_str()) {
        return manifest_miss("a `[c]` library's file appeared or went since the cold run");
    }
    // `actx <context>`: required — a bundle that cannot say which native-library context
    // marked it cannot be matched against this run's.  Then optional `alib <path>` lines, one
    // per auto-native cdylib; a path may contain spaces, so the whole remainder is the path.
    let Some(native_ctx) = next
        .and_then(|l| l.strip_prefix("actx "))
        .map(str::to_string)
    else {
        return manifest_miss(&format!("no actx line where expected: {next:?}"));
    };
    next = lines.next();
    let mut auto_native_libs = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("alib ")) {
        auto_native_libs.push(rest.to_string());
        next = lines.next();
    }
    // Optional `amis <path>` headers, one per library interpreted for want of a unit.
    let mut missing_units = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("amis ")) {
        missing_units.push(rest.to_string());
        next = lines.next();
    }
    // Optional `diag <encoded>` headers: the diagnostics the cold parse emitted, one per
    // line (see `DiagEntry::encode_for_cache`).  A line that will not decode fails the whole
    // manifest — a bundle that cannot reproduce what the parse SAID must not be served,
    // because the failure mode is silence and silence reads as "no problem".
    let mut diagnostics = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("diag ")) {
        diagnostics.push(crate::diagnostics::DiagEntry::decode_from_cache(rest)?);
        next = lines.next();
    }
    // #444 — optional `wbroute <loft_sym> <crate> <bridge_fn>` headers: the
    // `[wasm.bridge].routes` map.  The three tokens are a `#native` symbol, a
    // crate name, and a bridge fn — none contains a space — so `splitn(3)` is
    // exact.  `wbpkg`/`wbhostjs` follow (their tail is a path that MAY contain
    // spaces, so they split only on the first / no space).
    let mut wasm_bridge_routes = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("wbroute ")) {
        let mut it = rest.splitn(3, ' ');
        let sym = it.next()?.to_string();
        let krate = it.next()?.to_string();
        let bridge_fn = it.next()?.to_string();
        wasm_bridge_routes.push((sym, krate, bridge_fn));
        next = lines.next();
    }
    let mut wasm_bridge_packages = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("wbpkg ")) {
        let (krate, pkg_dir) = rest.split_once(' ')?;
        wasm_bridge_packages.push((krate.to_string(), pkg_dir.to_string()));
        next = lines.next();
    }
    let mut wasm_bridge_host_js = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("wbhostjs ")) {
        wasm_bridge_host_js.push(rest.to_string());
        next = lines.next();
    }
    let mut declared_fonts = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("wbfont ")) {
        let [family, native, url, stylesheet] = told(rest)?;
        declared_fonts.push(crate::manifest::FontDecl {
            family,
            native,
            url,
            stylesheet,
        });
        next = lines.next();
    }
    let mut declared_embeds = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("wbembed ")) {
        let [path, source, root] = told(rest)?;
        declared_embeds.push(crate::manifest::EmbedDecl {
            path,
            source,
            root: root?,
        });
        next = lines.next();
    }
    let mut width32_sources = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("w32src ")) {
        width32_sources.push(rest.parse().ok()?);
        next = lines.next();
    }
    let mut wide_instances = Vec::new();
    while let Some(rest) = next.and_then(|l| l.strip_prefix("wideinst ")) {
        wide_instances.push(rest.parse().ok()?);
        next = lines.next();
    }
    // Optional `rlsd <line>` header (loft#3173): what decided the releases this program was made
    // of ([`resolved_by`]), held against what decides them now.
    let mut decided = None;
    if let Some(rest) = next.and_then(|l| l.strip_prefix("rlsd ")) {
        decided = Some(rest);
        next = lines.next();
    }
    // `seen <what> <path>`: the places the `use`s looked at ([`crate::resolution_inputs`]).
    while let Some(rest) = next.and_then(|l| l.strip_prefix("seen ")) {
        if let Some(path) = crate::resolution_inputs::changed(rest) {
            return manifest_miss(&format!("a `use` may resolve otherwise: {path} changed"));
        }
        next = lines.next();
    }
    // Remaining lines: `<hexhash> <path>` for every parsed source.
    let mut read = Vec::new();
    let mut cur = next;
    while let Some(line) = cur {
        let (hexhash, path) = line.split_once(' ')?;
        match crate::cache::file_hash(path) {
            Some(c) if hex32(&c) == hexhash => read.push(path),
            _ => return manifest_miss(&format!("source {path} changed")),
        }
        cur = lines.next();
    }
    if decided.is_some_and(|was| was != resolved_by(script_abspath, read.iter().copied())) {
        return manifest_miss("another lock or another release decides now");
    }
    // An empty source list is not a valid hit.
    (!read.is_empty()).then_some(ManifestState {
        bundle_id,
        program_relative,
        native_lib_regs,
        native_crate_regs,
        placed_libs,
        c_libraries,
        dep_headers,
        auto_native_libs,
        missing_units,
        native_ctx,
        diagnostics,
        user_def_start,
        wasm_bridge_routes,
        wasm_bridge_packages,
        wasm_bridge_host_js,
        declared_fonts,
        declared_embeds,
        width32_sources,
        wide_instances,
    })
}

/// The values of a declaration on one line of the manifest, TAB-separated: `=<value>` with its
/// control characters escaped, `-` for one the declaration leaves out.  Read back by [`told`].
#[cfg(feature = "mmap")]
fn tell(values: &[Option<&str>]) -> String {
    let cells: Vec<String> = values
        .iter()
        .map(|v| {
            v.map_or_else(
                || "-".to_string(),
                |v| format!("={}", crate::interp::compile::escape_text(v)),
            )
        })
        .collect();
    cells.join("\t")
}

/// The `N` values [`tell`] wrote; `None` for any other line.
#[cfg(feature = "mmap")]
fn told<const N: usize>(line: &str) -> Option<[Option<String>; N]> {
    let mut values = Vec::with_capacity(N);
    for cell in line.split('\t') {
        values.push(match cell.strip_prefix('=') {
            Some(v) => Some(crate::interp::compile::unescape_text(v)),
            None if cell == "-" => None,
            None => return None,
        });
    }
    values.try_into().ok()
}

/// [`warm_miss`] for the manifest reader.
#[cfg(feature = "mmap")]
fn manifest_miss<T>(why: &str) -> Option<T> {
    if crate::keys::env_set("LOFT_TRACE_WARM") {
        eprintln!("[warm] manifest: {why}");
    }
    None
}

/// A warm-load miss, named under `LOFT_TRACE_WARM=1` — a miss is otherwise silent, and a
/// program that never warms runs its whole front end on every launch without a word
/// (loft#1684 was that, for every program using a library with a native build).
#[cfg(feature = "mmap")]
fn warm_miss(why: &str) -> Option<u32> {
    if crate::keys::env_set("LOFT_TRACE_WARM") {
        eprintln!("[warm] miss: {why}");
    }
    None
}

/// loft#1684 — what a cold run's auto-native step decided, for [`save_program`] to persist:
/// the context the marks were decided under ([`native_lib_context`]) and the cdylibs they
/// dispatch to.
pub struct AutoNative<'a> {
    pub ctx: &'a str,
    pub libs: &'a [String],
    /// Where the unit of each library that was interpreted would be.
    pub missing: &'a [String],
}

/// loft#1684 — the context a cold run decides its auto-native marks under: whether `use`d
/// libraries may build native at all (`LOFT_NO_NATIVE_LIBS`), whether each must
/// (`LOFT_REQUIRE_NATIVE`), whether their build is forced to fail (`LOFT_FORCE_NATIVE_BUILD_FAIL`), whether this is an `--html` build (which
/// skips a `[wasm.bridge]` library's cdylib), and whether it is a C build (which skips every
/// host cdylib, [`crate::native_build::c_target`]).  And whether it ships (`@FR-E-Assert`): that
/// image carries no assertion, so a checked build must not replay it.  Persisted in the manifest
/// and compared on a warm load, so a bundle is only replayed under the context that marked it.
#[must_use]
pub fn native_lib_context(html: bool, open_world: bool) -> String {
    format!(
        "nolibs={} require={} forcefail={} html={} c={} open={} ship={}",
        u8::from(std::env::var_os("LOFT_NO_NATIVE_LIBS").is_some()),
        u8::from(std::env::var_os("LOFT_REQUIRE_NATIVE").is_some()),
        u8::from(std::env::var_os("LOFT_FORCE_NATIVE_BUILD_FAIL").is_some()),
        u8::from(html),
        u8::from(crate::native_build::c_target()),
        u8::from(open_world),
        u8::from(crate::ship_tier::shipped_units())
    )
}

/// Hand the shim builder the dependency headers a cached parse declared (@C165), grouped by
/// package.
#[cfg(feature = "mmap")]
fn declare_dep_headers(lines: Vec<(String, String, Vec<String>)>) {
    let mut by_pkg: Vec<(String, Vec<(String, Vec<String>)>)> = Vec::new();
    for (pkg_dir, dep, dirs) in lines {
        match by_pkg.iter_mut().find(|(dir, _)| *dir == pkg_dir) {
            Some((_, deps)) => deps.push((dep, dirs)),
            None => by_pkg.push((pkg_dir, vec![(dep, dirs)])),
        }
    }
    for (pkg_dir, deps) in by_pkg {
        crate::c_shim::declare_dep_headers(&pkg_dir, deps);
    }
}

/// Whole-program warm load: if a valid bundle exists for `script_abspath` and
/// every source it was built from is unchanged, load the entire `Data` + type
/// schema into `p` and return `Some(user_def_start)` — the def-table index
/// where user definitions begin (the caller then skips **all** parsing and
/// uses the boundary for the no-`main` test-fn fallback, #358).  `None` is a
/// cache miss: fall back to a cold parse.
#[cfg(feature = "mmap")]
#[must_use]
pub fn warm_load_program(
    p: &mut Parser,
    script_abspath: &str,
    default_dir: &str,
    native_ctx: &str,
    store_out: &mut Option<(crate::database::Stores, crate::keys::DbRef)>,
) -> Option<u32> {
    // A ledger run (@PLN201) instruments the program as it closes, which a replay skips.
    if crate::ledger::armed_for_build() {
        return None;
    }
    let (bundle, manifest) = crate::cache::program_cache_paths(script_abspath, &p.lib_dirs);
    // `LOFT_TIMING`: the two halves of a warm start that are not the parse — hashing the
    // stdlib sources for the key, and materialising the bundle (@PLN179 finding 001).
    let t_key = std::time::Instant::now();
    let key = stdlib_key_hex(default_dir);
    let key_ms = t_key.elapsed().as_secs_f64() * 1000.0;
    let t_manifest = std::time::Instant::now();
    let Some(state) = key.and_then(|k| manifest_state(&manifest, &k, script_abspath)) else {
        return warm_miss("no manifest, or its build, stdlib or a source changed");
    };
    let manifest_ms = t_manifest.elapsed().as_secs_f64() * 1000.0;
    // loft#1684 — the marks in the bundle were decided under the cold run's context; a
    // different one would mark differently.  And every auto-native artifact the marks
    // dispatch to must still be on disk (a sweep or `make rebuild-native-cdylibs` may have
    // removed it): checked BEFORE committing to the bundle, so a missing one is a clean
    // miss and the cold path rebuilds it.  The artifact's NAME carries the loft build and
    // the type-layout fingerprint, and the bundle's manifest pins both the build and every
    // library source, so an existing file is the one the cold run built for these marks.
    if state.native_ctx != native_ctx {
        return warm_miss("the native-library context differs from the run that marked it");
    }
    // `@FR-S-Pair` (loft#2532) — the image is the manifest's own.  Two runs writing one slot at
    // once (a plain and a `--ship` emit of one file share it) each rename their image and then
    // their manifest, so one's image can end beside the other's manifest; the manifest then
    // validates, and the image is read under parse state it was not written with.
    if !crate::keys::bundle_identity_off()
        && (state.bundle_id.is_none() || state.bundle_id != crate::cache::file_identity(&bundle))
    {
        return warm_miss("the image beside the manifest is another writer's");
    }
    if let Some(why) = state.units_moved() {
        return warm_miss(&why);
    }
    // #310 — re-resolve the parse-time `[library] native` registrations the
    // warm load skips, BEFORE committing to the bundle: each cdylib gets the
    // same prebuilt-or-auto-build freshness check a cold parse runs (a loft
    // rebuild still triggers the package rebuild).  Any failure → treat the
    // whole thing as a cache miss and let the cold path report it.
    let native_libs = match resolve_native_libs(&state.native_lib_regs) {
        Ok(libs) => libs,
        Err(why) => return warm_miss(&why),
    };
    // @PLN11 Arc N / N1 — touch-on-use: a warm hit marks the bundle recently-used
    // so the idle-TTL GC keeps actively-run programs and ages out one-offs.
    crate::cache::touch_now(&bundle);
    let bundle_s = bundle.to_string_lossy();
    // @PLN11 G2/M6 — with LOFT_CODEGEN_STORE, do a *skeleton* load: mmap the
    // bundle, reconstruct only the def table (bodies stay in the store), and
    // hand the store back so codegen reads bodies straight from it — skipping
    // read_data's body rebuild.  Otherwise full read_data (the M2/M5 default).
    let t_load = std::time::Instant::now();
    let loaded = if std::env::var_os("LOFT_CODEGEN_STORE").is_some() {
        match crate::ir_read::open_program_store(&bundle_s) {
            Ok((stores, root, data, schema)) => {
                p.database.install_schema(schema);
                p.data.take_table(data);
                *store_out = Some((stores, root));
                true
            }
            Err(_) => false,
        }
    } else {
        match crate::ir_read::open_bundle_into(&bundle_s, &mut p.database) {
            Ok(data) => {
                p.data.take_table(data);
                true
            }
            Err(_) => false,
        }
    };
    if crate::keys::env_set("LOFT_TIMING") {
        eprintln!(
            "LOFT_TIMING warm_load stdlib_key={key_ms:.2}ms manifest={manifest_ms:.2}ms bundle={:.2}ms",
            t_load.elapsed().as_secs_f64() * 1000.0
        );
    }
    if !loaded {
        return warm_miss("the bundle did not load");
    }
    // Repopulate `native_packages` (the `[native] crate` regs) — the IR bundle
    // stores only the def table, so a warm load loses them and `--native` codegen
    // P269s a reachable `#native` fn. Re-push them, then re-derive
    // `native_symbol_crates` via the SAME backfill the cold path runs after its
    // manifest registration (map each `#native` def to the package dir that is the
    // longest prefix of its source file).
    for (krate, pkg_dir) in &state.native_crate_regs {
        if !p.data.native_packages.iter().any(|(c, _)| c == krate) {
            p.data
                .native_packages
                .push((krate.clone(), pkg_dir.clone()));
        }
    }
    p.backfill_native_symbol_crates();
    // @PLN11 — restore the parse-time `#cwd` path-resolution mode the warm
    // load skipped.  Without it a cached `#cwd` program resolves relative
    // paths program-relative instead of cwd-relative, silently reading the
    // wrong base (e.g. the indexer scanning nothing).  `source_dir` needs no
    // such restore — main.rs sets it every run from the script path.
    p.database.program_relative = state.program_relative;
    // #310 — restore the native-cdylib registrations: without these,
    // `extensions::load_all` gets an empty list on warm runs and every
    // `#native` call hits the "native function not loaded" stub.
    p.pending_native_libs = native_libs;
    // loft#1684 — the auto-native cdylibs load through the same list: `main` hands it to
    // `extensions::load_all` beside the cold path's own auto-native artifacts, and the
    // shared-store bridges are wired from the marks the bundle carries.
    for so in state.auto_native_libs {
        if !p.pending_native_libs.contains(&so) {
            p.pending_native_libs.push(so);
        }
    }
    // @PLN119 — restore the out-of-process placement registrations.  `main` starts a worker
    // for each entry here and points the marked functions at it; the marks themselves came
    // back with the bundle (`mark_exports` writes them into `Data`), so without this the
    // marked calls resolve to the "native function not loaded" stub instead.  A spelling this
    // build cannot parse fails the whole warm load rather than dropping the library: falling
    // back to in-process would run the program correctly and isolate nothing, which is the one
    // outcome `Placement::parse` refuses for exactly this reason.
    for (name, spelling, pkg_dir) in &state.placed_libs {
        let placement = crate::lib_placement::Placement::parse(spelling).ok()?;
        p.pending_placed_libs
            .push((name.clone(), pkg_dir.clone(), placement));
    }
    // The `[c]` declarations: both backends read them from `Data` after the parse.
    p.data.c_libraries = state.c_libraries;
    // @C165 — and the dependency headers their shims include, for a compile after this load.
    declare_dep_headers(state.dep_headers);
    // Replay what the cold parse said.  The parser did not run, so these are the only
    // diagnostics this run will have; `main` renders them through the same path a cold run
    // uses, so `LOFT_ERRORS`, colour and the warnings-off filter all still apply.
    for e in state.diagnostics {
        p.diagnostics.restore_from_cache(e);
    }
    p.native_lib_regs = state.native_lib_regs;
    p.data.declared_fonts = state.declared_fonts;
    p.data.declared_embeds = state.declared_embeds;
    replay_parse_state(
        &mut p.data,
        state.wasm_bridge_routes,
        state.wasm_bridge_packages,
        state.wasm_bridge_host_js,
        state.width32_sources,
        state.wide_instances,
    );
    if crate::keys::env_set("LOFT_TRACE_WARM") {
        eprintln!("[warm] hit: {}", bundle.display());
    }
    Some(state.user_def_start.unwrap_or_else(|| p.data.definitions()))
}

/// Each `[library] native` registration's library path, deduplicated in registration order, or
/// an error when any registration fails to resolve (a warm-cache miss: cold parse runs instead).
#[cfg(feature = "mmap")]
fn resolve_native_libs(regs: &[(String, String)]) -> Result<Vec<String>, String> {
    let mut libs = Vec::new();
    for (stem, pkg_dir) in regs {
        let Some(path) = crate::interp::extensions::resolve_native_lib(pkg_dir, stem) else {
            return Err(format!(
                "native library {stem} in {pkg_dir} does not resolve"
            ));
        };
        if !libs.contains(&path) {
            libs.push(path);
        }
    }
    Ok(libs)
}

/// The parse-time `Data` state the IR bundle does not carry, replayed on a warm hit exactly as
/// the cold parse populated it.  #444 — the `[wasm.bridge]` state: `--html` codegen keys the
/// host-import-extern skip AND the routed-call on `wasm_bridge_routes`, so an empty table makes
/// those two decisions disagree and collide (E0428); `packages` drives the bridge-crate link
/// and `host_js` the HTML preamble.  @PLN204 — the 32-bit regime's sources and wide instances,
/// without which a warm run read every file as 64-bit.
#[cfg(feature = "mmap")]
fn replay_parse_state(
    data: &mut crate::data::Data,
    routes: Vec<(String, String, String)>,
    packages: Vec<(String, String)>,
    host_js: Vec<String>,
    width32_sources: Vec<u16>,
    wide_instances: Vec<u32>,
) {
    for (sym, krate, bridge_fn) in routes {
        data.wasm_bridge_routes.insert(sym, (krate, bridge_fn));
    }
    data.wasm_bridge_packages = packages;
    data.wasm_bridge_host_js_files = host_js;
    for src in width32_sources {
        data.set_width32(src, true);
    }
    for d in wide_instances {
        data.mark_wide_instance(d);
    }
}

/// The files a program bundle's manifest hashes: every parsed source and the nearest
/// `loft.toml` above each, and every file a `[c] shim` is compiled from, sorted, without the
/// stdlib's own files (the `stdk` line pins them).
#[cfg(feature = "mmap")]
fn hashed_sources(p: &Parser, default_dir: &str) -> Vec<String> {
    // Manifests decide which sources belong to the program: editing `[dependencies]`
    // can make a program fail to resolve while leaving every already-parsed source file
    // unchanged.  Hash each source's nearest `loft.toml` beside it so editing a manifest
    // invalidates the cached bundle.
    let manifests: Vec<String> = p
        .parsed_sources
        .iter()
        .filter_map(|src| {
            std::path::Path::new(src)
                .ancestors()
                .skip(1)
                .map(|d| d.join("loft.toml"))
                .find(|m| crate::file_access::is_file(m))
                .map(|m| m.to_string_lossy().into_owned())
        })
        .collect();
    // A `[c] shim`'s sources and the headers they include: the bundle names the shim its cold
    // parse built from them, so an edit to one is a miss as an edit to a `.loft` source is.
    let shims: Vec<String> = p
        .data
        .c_libraries
        .iter()
        .flat_map(|c| crate::c_shim::compiled_files(&c.shim))
        .collect();
    let mut paths: Vec<String> = p
        .parsed_sources
        .iter()
        .chain(&manifests)
        .chain(&shims)
        .cloned()
        .collect();
    paths.sort_unstable();
    paths.dedup();
    // The stdlib's own files are pinned by the `stdk` line — a hash of exactly
    // `default_dir/*.loft`, memoised by size and mtime — so they are not listed again:
    // re-hashing their 240 kB on every warm start was most of its manifest check (@PLN179
    // finding 001).  An edit to one changes the key, and the load misses there first.
    let stdlib = crate::file_access::plain_canonical(std::path::Path::new(default_dir));
    paths.retain(|src| {
        let src = std::path::Path::new(src.as_str());
        !crate::file_access::has_extension(src, "loft")
            || src
                .parent()
                .is_none_or(|d| crate::file_access::plain_canonical(d) != stdlib)
    });
    paths
}

/// The lines of program `p`'s manifest after its `sig`/`stdk` head: what the parse
/// registered, the diagnostics it said, and every source it read with its content hash.
/// `None` when a source cannot be read or there is none: such a manifest would never validate.
#[cfg(feature = "mmap")]
fn manifest_body(
    p: &Parser,
    script_abspath: &str,
    default_dir: &str,
    user_def_start: u32,
    placed_libs: &[(String, String, crate::lib_placement::Placement)],
    auto_native: &AutoNative<'_>,
) -> Option<String> {
    use std::fmt::Write as _;
    let paths = hashed_sources(p, default_dir);
    let mut lines = String::new();
    // @PLN11 — persist the parse-time path-resolution mode (the `#cwd` directive's
    // resolved effect) so a warm load (which skips parsing) can restore it.
    let _ = writeln!(lines, "prel {}", u8::from(p.database.program_relative));
    // #358 — persist where user defs start so a warm load (which skips parsing)
    // can run the no-`main` test-fn fallback over exactly the user functions.
    let _ = writeln!(lines, "udef {user_def_start}");
    // #310 — persist each `[library] native` registration so a warm load can
    // re-resolve (and freshness-check) the cdylibs the parse registered.
    for (stem, pkg_dir) in &p.native_lib_regs {
        let _ = writeln!(lines, "nlib {stem} {pkg_dir}");
    }
    // Persist each `[native] crate` registration (`Data::native_packages`) so a
    // warm `--native` build repopulates the native-symbol→crate map — without it
    // the IR bundle (def table only) leaves it empty and codegen P269s a reachable
    // `#native` fn as "no implementation in any registered native crate".
    for (krate, pkg_dir) in &p.data.native_packages {
        let _ = writeln!(lines, "ncrate {krate} {pkg_dir}");
    }
    // @PLN119 — persist the out-of-process placement registrations.  Taken as an ARGUMENT
    // rather than read off the parser, because `main` has already `mem::take`n them by the
    // time this runs: the list drives both the native-candidate exclusion and the worker
    // install, so it is consumed before the bundle is written.
    for (name, pkg_dir, placement) in placed_libs {
        let _ = writeln!(lines, "plib {name} {} {pkg_dir}", placement.spelling());
    }
    // The `[c]` library declarations, read back into `Data::c_libraries` by a warm load.
    for lib in &p.data.c_libraries {
        let _ = write!(
            lines,
            "clib {} {}\t{}",
            u8::from(lib.optional),
            lib.name,
            lib.pkg_dir
        );
        for src in &lib.shim {
            let _ = write!(lines, "\t{src}");
        }
        lines.push('\n');
    }
    // @C165 — the dependency headers of the packages this program loaded.
    for (pkg_dir, deps) in crate::c_shim::all_dep_headers() {
        if !p.data.c_libraries.iter().any(|c| c.pkg_dir == pkg_dir) {
            continue;
        }
        for (dep, dirs) in deps {
            let _ = write!(lines, "chdr {pkg_dir}\t{dep}");
            for dir in dirs {
                let _ = write!(lines, "\t{dir}");
            }
            lines.push('\n');
        }
    }
    // The file each `[c]` library resolved to (`cfnd`, read by `manifest_state`).
    if !p.data.c_libraries.is_empty() {
        let _ = writeln!(lines, "cfnd {}", c_library_files(&p.data.c_libraries));
    }
    // loft#1684 — the native-library context, then each auto-native cdylib (see
    // `ManifestState::auto_native_libs`).
    let _ = writeln!(lines, "actx {}", auto_native.ctx);
    for so in auto_native.libs {
        let _ = writeln!(lines, "alib {so}");
    }
    for so in auto_native.missing {
        let _ = writeln!(lines, "amis {so}");
    }
    // The diagnostics this parse produced, so a warm load can say what the cold run said.
    // Order is preserved: the renderer's warning-cascade dedup and the caller's
    // errors-only filter both depend on it.
    for e in p.diagnostics.entries() {
        let _ = writeln!(lines, "diag {}", e.encode_for_cache());
    }
    // #444 — persist the `[wasm.bridge]` state so a warm load reconstructs the
    // route table `--html` codegen reads (the IR bundle stores only the def
    // table).  Routes are sorted for a byte-stable manifest; the read side
    // rebuilds a `HashMap` so order is immaterial there.
    let mut routes: Vec<(&String, &(String, String))> = p.data.wasm_bridge_routes.iter().collect();
    routes.sort_by(|a, b| a.0.cmp(b.0));
    for (sym, (krate, bridge_fn)) in routes {
        let _ = writeln!(lines, "wbroute {sym} {krate} {bridge_fn}");
    }
    for (krate, pkg_dir) in &p.data.wasm_bridge_packages {
        let _ = writeln!(lines, "wbpkg {krate} {pkg_dir}");
    }
    for host_js in &p.data.wasm_bridge_host_js_files {
        let _ = writeln!(lines, "wbhostjs {host_js}");
    }
    for f in &p.data.declared_fonts {
        let values = [&f.family, &f.native, &f.url, &f.stylesheet].map(Option::as_deref);
        let _ = writeln!(lines, "wbfont {}", tell(&values));
    }
    for e in &p.data.declared_embeds {
        let values = [e.path.as_deref(), e.source.as_deref(), Some(&e.root)];
        let _ = writeln!(lines, "wbembed {}", tell(&values));
    }
    let (width32_sources, wide_instances) = p.data.width32_state();
    for src in width32_sources {
        let _ = writeln!(lines, "w32src {src}");
    }
    for d in wide_instances {
        let _ = writeln!(lines, "wideinst {d}");
    }
    let _ = writeln!(
        lines,
        "rlsd {}",
        resolved_by(script_abspath, paths.iter().map(String::as_str))
    );
    lines.push_str(&p.resolution_inputs.lines(&paths));
    for path in &paths {
        let Some(h) = crate::cache::file_hash(path) else {
            return None; // an unreadable source → don't cache (would never validate)
        };
        let _ = writeln!(lines, "{} {path}", hex32(&h));
    }
    if paths.is_empty() {
        return None; // no sources → an unvalidatable manifest; skip caching
    }
    Some(lines)
}

/// A per-file build's manifest for `script_abspath` (@PLN249): [`save_program`]'s, with no
/// image.  A per-file build keeps no whole-program bundle, its parse having placed files from
/// their headers, so a warm load misses on a manifest without `bfid`; the native fast path
/// reads the manifest alone, and a binary this build makes is then served from its sources'
/// key as a whole build's is (@PLN166 B3).
#[cfg(feature = "mmap")]
pub fn save_source_manifest(
    p: &Parser,
    script_abspath: &str,
    key_dirs: &[String],
    default_dir: &str,
    user_def_start: u32,
    auto_native: &AutoNative<'_>,
) {
    if crate::ledger::armed_for_build() {
        return;
    }
    let Some(stdk) = stdlib_key_hex(default_dir) else {
        return;
    };
    let (_, manifest) = crate::cache::program_cache_paths(script_abspath, key_dirs);
    let Some(lines) = manifest_body(
        p,
        script_abspath,
        default_dir,
        user_def_start,
        &[],
        auto_native,
    ) else {
        return;
    };
    if let Some(parent) = manifest.parent() {
        let _ = crate::file_access::create_dir_all(parent);
    }
    let head = format!("sig {}\nstdk {stdk}\n", crate::cache::build_signature());
    publish_manifest(&manifest, &format!("{head}{lines}"));
}

/// Cold path: after the full parse, write the whole-program bundle + its drift
/// manifest for `script_abspath` (every deduped parsed source + its content
/// hash).  The bundle is published first, then the manifest atomically — so a
/// manifest is only ever present alongside a complete bundle.
///
/// @C70 — the whole-program bundle is the image; a library is never imaged on its own.
#[cfg(feature = "mmap")]
pub fn save_program(
    p: &Parser,
    script_abspath: &str,
    key_dirs: &[String],
    default_dir: &str,
    user_def_start: u32,
    placed_libs: &[(String, String, crate::lib_placement::Placement)],
    auto_native: &AutoNative<'_>,
) {
    // A ledger run's closed program is instrumented: never the image a later run replays.
    if crate::ledger::armed_for_build() {
        return;
    }
    let Some(stdk) = stdlib_key_hex(default_dir) else {
        return; // no readable stdlib → a bundle that could not be tied to one
    };
    // Keyed on the search path the warm load will see — before the parse appended the
    // registry packages it resolved (`key_dirs`, captured by the caller; loft#1684).
    let (bundle, manifest) = crate::cache::program_cache_paths(script_abspath, key_dirs);

    let Some(lines) = manifest_body(
        p,
        script_abspath,
        default_dir,
        user_def_start,
        placed_libs,
        auto_native,
    ) else {
        return;
    };
    // @PLN11 G2/M6 — pin the build signature first so a binary upgrade
    // invalidates this bundle (see `manifest_matches`).
    let head = format!("sig {}\nstdk {stdk}\n", crate::cache::build_signature());

    if let Some(parent) = bundle.parent() {
        let _ = crate::file_access::create_dir_all(parent);
    }
    let Ok(image) = crate::ir_store::save_bundle_identified(
        &p.data,
        &p.database,
        &bundle.to_string_lossy(),
        &crate::ir_store::BundleFacts::default(),
    ) else {
        return;
    };
    // `@FR-S-Pair` (loft#2532) — the manifest names the image this process wrote, so it never
    // validates a sibling's image renamed into the slot after this one.
    let lines = format!("{head}bfid {image}\n{lines}");
    // Manifest last + atomically, through a tmp name of THIS PROCESS's own — the same shape
    // `ir_store::save_bundle` uses for the bundle beside it, and for the same reason.  A fixed
    // `.manifest.tmp` is shared by every loft writing the same program, so two of them
    // interleave their bytes into one file and both rename it: the reader then validates a
    // manifest that is a MIX of two writes.  Its `diag` lines are the visible half — a warm
    // load replays fewer diagnostics than the cold run produced, so one side of a
    // parity comparison reports a warning the other does not (loft#1129).  Concurrent loft
    // processes over one bundle are not a test artefact: two builds at once is an ordinary
    // thing for a user to do.
    publish_manifest(&manifest, &lines);
    // @PLN11 G2 / track 1 — with the cache default-on, bound the directory size
    // by evicting the oldest bundles after each cold save.
    crate::cache::prune_program_cache();
}

/// Write a program manifest atomically, through a temp name of THIS process's own, and name the
/// save under `LOFT_TRACE_WARM`.
#[cfg(feature = "mmap")]
fn publish_manifest(manifest: &std::path::Path, lines: &str) {
    let tmp = crate::file_access::with_extension(
        manifest,
        &format!("manifest.{}.tmp", crate::file_access::scratch_tag()),
    );
    if crate::file_access::write(&tmp, lines.as_bytes()).is_ok() {
        let _ = crate::file_access::rename(&tmp, manifest);
        if crate::keys::env_set("LOFT_TRACE_WARM") {
            eprintln!(
                "[warm] saved {} (pid {})",
                manifest.display(),
                std::process::id()
            );
        }
    }
    let _ = crate::file_access::remove_file(&tmp);
}

/// @PLN166 B3 — what a native run needs to exec a cached binary WITHOUT parsing: the
/// binary, and the two parse-time facts the driver would otherwise take from the parse.
pub struct NativeHit {
    /// The cached binary the sidecar names; the caller still runs the P254 safety check.
    pub binary: std::path::PathBuf,
    /// The `#cwd` directive's resolved effect (the binary is run with cwd = source dir
    /// under it, exactly as after a parse).
    pub program_relative: bool,
    /// What the cold parse said, replayed so this run says it too.
    pub diagnostics: Vec<crate::diagnostics::DiagEntry>,
}

/// @PLN166 B3 — the source-keyed native fast path.  `Some` when the binary built from
/// THIS program, under THIS build and `fingerprint`, is provably the one a parse + codegen +
/// rustc would produce again: the program's drift manifest validates (every parsed source's
/// content hash and the stdlib key — the same oracle the interpreter trusts to skip parsing),
/// the sidecar's build signature and fingerprint match, and the manifest registers nothing
/// a warm load would have to re-resolve.  `None` is a miss; the caller then takes the path
/// that parses, generates and checks the binary cache by the generated Rust as before.
///
/// **Only a pure-loft program is served** — no `[native] crate`, `[library] native`,
/// placement or `[wasm.bridge]` registration.  Those are the inputs a warm load re-resolves
/// (a cdylib's freshness, a worker to start), and the fast path runs no code that could;
/// refusing them keeps every such program on the path that computes, at the cost of the
/// ~10 ms this path saves.  `fingerprint` is the caller's hash over every remaining codegen
/// and rustc input (flags, rlib identity, rustflags); the env policy is the caller's too.
#[cfg(feature = "mmap")]
#[must_use]
pub fn native_fast_path(
    script_abspath: &str,
    lib_dirs: &[String],
    default_dir: &str,
    fingerprint: u64,
) -> Option<NativeHit> {
    let (bundle, manifest) = crate::cache::program_cache_paths(script_abspath, lib_dirs);
    let sidecar = crate::cache::native_sidecar_path(&manifest);
    // The sidecar first: three cheap lines before the manifest's hash walk.
    let text = crate::file_access::read_to_string(&sidecar).ok()?;
    let mut lines = text.lines();
    match lines.next().and_then(|l| l.strip_prefix("sig ")) {
        Some(sig) if sig == crate::cache::build_signature() => {}
        _ => return None,
    }
    match lines.next().and_then(|l| l.strip_prefix("fp ")) {
        Some(fp) if fp == format!("{fingerprint:016x}") => {}
        _ => return None,
    }
    let binary = std::path::PathBuf::from(lines.next()?.strip_prefix("bin ")?);
    // The manifest the binary was built beside.  The manifest is SHARED with every other
    // mode: an `--interpret` run of an edited source rewrites it for the new source, and
    // without this line the next native run would validate the new source against it and
    // exec the old source's binary — a silent answer from code that is gone.
    let built_beside = lines.next()?.strip_prefix("man ")?.to_string();
    // A line this build does not know is a sidecar this build did not write.
    if lines.next().is_some() {
        return None;
    }
    if !crate::file_access::is_file(&binary) {
        return None;
    }
    if crate::cache::file_hash(manifest.to_str()?).map(|h| hex32(&h)) != Some(built_beside) {
        return None;
    }
    let state = manifest_state(&manifest, &stdlib_key_hex(default_dir)?, script_abspath)?;
    if !state.registers_only_loft_sources() {
        return None;
    }
    // A hit is a use: keep the bundle the sidecar depends on out of the idle-TTL sweep.
    crate::cache::touch_now(&bundle);
    Some(NativeHit {
        binary,
        program_relative: state.program_relative,
        diagnostics: state.diagnostics,
    })
}

/// @PLN166 B3 — record that `binary` is the native binary of the program whose manifest
/// is current, under `fingerprint`.  Written only beside an EXISTING manifest, because the
/// manifest is what validates the sources on the next run; atomically, through a tmp name
/// of this process's own, for the same reason the manifest is (loft#1129).
#[cfg(feature = "mmap")]
pub fn save_native_sidecar(
    script_abspath: &str,
    lib_dirs: &[String],
    fingerprint: u64,
    binary: &std::path::Path,
) {
    let (_, manifest) = crate::cache::program_cache_paths(script_abspath, lib_dirs);
    if !crate::file_access::is_file(&manifest) {
        return;
    }
    let Some(binary) = binary.to_str() else {
        return;
    };
    let Some(built_beside) = manifest.to_str().and_then(crate::cache::file_hash) else {
        return;
    };
    let sidecar = crate::cache::native_sidecar_path(&manifest);
    let body = format!(
        "sig {}\nfp {fingerprint:016x}\nbin {binary}\nman {}\n",
        crate::cache::build_signature(),
        hex32(&built_beside)
    );
    let tmp = crate::file_access::with_extension(
        &sidecar,
        &format!("native.{}.tmp", crate::file_access::scratch_tag()),
    );
    if crate::file_access::write(&tmp, body.as_bytes()).is_ok() {
        let _ = crate::file_access::rename(&tmp, &sidecar);
    }
    let _ = crate::file_access::remove_file(&tmp);
}

#[cfg(not(feature = "mmap"))]
#[must_use]
pub fn native_fast_path(
    _script_abspath: &str,
    _lib_dirs: &[String],
    _default_dir: &str,
    _fingerprint: u64,
) -> Option<NativeHit> {
    None
}
#[cfg(not(feature = "mmap"))]
pub fn save_source_manifest(
    _p: &Parser,
    _script_abspath: &str,
    _key_dirs: &[String],
    _default_dir: &str,
    _user_def_start: u32,
    _auto_native: &AutoNative<'_>,
) {
}

#[cfg(not(feature = "mmap"))]
pub fn save_native_sidecar(
    _script_abspath: &str,
    _lib_dirs: &[String],
    _fingerprint: u64,
    _binary: &std::path::Path,
) {
}

/// Non-`mmap` builds: the whole-program cache is unavailable.
#[cfg(not(feature = "mmap"))]
#[must_use]
pub fn warm_load_program(
    _p: &mut Parser,
    _script_abspath: &str,
    _default_dir: &str,
    _native_ctx: &str,
    _store_out: &mut Option<(crate::database::Stores, crate::keys::DbRef)>,
) -> Option<u32> {
    None
}
#[cfg(not(feature = "mmap"))]
pub fn save_program(
    _p: &Parser,
    _script_abspath: &str,
    _key_dirs: &[String],
    _default_dir: &str,
    _user_def_start: u32,
    _placed_libs: &[(String, String, crate::lib_placement::Placement)],
    _auto_native: &AutoNative<'_>,
) {
}

#[cfg(all(test, feature = "mmap"))]
mod ncrate_manifest_tests {
    use super::*;

    /// A kept program follows what its resolution read: a feed file of another length, and a
    /// place that comes to hold something, each make the manifest a miss (loft#3173).
    ///
    /// @falsified-at: hand-measured — `resolution_inputs::changed` answering
    ///   `None` for a stamp: the longer feed still validates.  CHANNEL: `manifest_state`.
    #[test]
    fn a_manifest_is_stale_once_a_file_its_resolution_read_changed() {
        let dir = std::env::temp_dir().join(format!("loft_seen_{}", std::process::id()));
        crate::file_access::create_dir_all(&dir).unwrap();
        let src = dir.join("s.loft").to_string_lossy().to_string();
        let feed = dir.join("advisories.json");
        let place = dir.join("lib/probe.loft");
        crate::file_access::write(&src, "fn main() {}\n").unwrap();
        crate::file_access::write(&feed, "{}").unwrap();
        let inputs = crate::resolution_inputs::ResolutionInputs::default();
        inputs.stamped(&feed);
        inputs.place(&place.to_string_lossy());
        let manifest = dir.join("m.manifest");
        let save = || {
            let content = format!(
                "sig {}\nstdk k\nactx c\n{}{} {src}\n",
                crate::cache::build_signature(),
                inputs.lines(std::slice::from_ref(&src)),
                hex32(&crate::cache::file_hash(&src).expect("hash source")),
            );
            crate::file_access::write(&manifest, content).unwrap();
        };
        let kept = || manifest_state(&manifest, "k", &src).is_some();
        save();
        assert!(kept(), "nothing changed");
        crate::file_access::write(&feed, "{ }").unwrap();
        assert!(!kept(), "the feed has another length");
        save();
        assert!(kept(), "written again beside the new feed");
        crate::file_access::create_dir_all(place.parent().unwrap()).unwrap();
        crate::file_access::write(&place, "").unwrap();
        assert!(!kept(), "a place that held nothing holds a file");
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    /// The cache manifest must replay an `ncrate <crate> <pkg_dir>` header so a warm `--native`
    /// build repopulates `native_packages` (the ssh-lib P269 regression). Exercises the read
    /// side of that round-trip beside the existing `nlib` header.
    #[test]
    fn manifest_state_parses_ncrate_native_packages() {
        let dir = std::env::temp_dir().join(format!("loft_ncrate_{}", std::process::id()));
        crate::file_access::create_dir_all(&dir).unwrap();
        let src = dir.join("s.loft");
        crate::file_access::write(&src, "fn main() {}\n").unwrap();
        let src_str = src.to_string_lossy().to_string();
        let hash = crate::cache::file_hash(&src_str).expect("hash source");
        let manifest = dir.join("m.manifest");
        let content = format!(
            "sig {}\nstdk k\nnlib loft_foo /pkgs/foo\nncrate loft-foo /pkgs/foo\nclib 0 libpq.so.5\t/pkgs/my db\nclib 1 lib/own.so\t/pkgs/foo\nchdr /pkgs/my db\tlayer\t/pkgs/layer one/c\t/pkgs/layer one/inc\ncfnd -\t-\nactx c\nalib /pkgs/foo/native-auto/lib foo.so\namis /pkgs/bar/native-auto/lib bar.so\n{} {}\n",
            crate::cache::build_signature(),
            hex32(&hash),
            src_str,
        );
        crate::file_access::write(&manifest, &content).unwrap();

        // A manifest whose `[c]` libraries carry no `cfnd` line (written before it existed)
        // cannot say which files the C was written against: a miss.
        crate::file_access::write(&manifest, content.replace("cfnd -\t-\n", "")).unwrap();
        assert!(
            manifest_state(&manifest, "k", "").is_none(),
            "no cfnd line: a miss"
        );
        crate::file_access::write(&manifest, &content).unwrap();
        let state = manifest_state(&manifest, "k", "").expect("valid manifest hit");
        assert_eq!(
            state.native_crate_regs,
            vec![("loft-foo".to_string(), "/pkgs/foo".to_string())],
            "the ncrate header must round-trip into native_crate_regs"
        );
        assert_eq!(
            state.native_lib_regs,
            vec![("loft_foo".to_string(), "/pkgs/foo".to_string())],
            "the sibling nlib header still parses beside ncrate"
        );
        assert_eq!(
            state.c_libraries,
            vec![
                crate::data::CLibrary {
                    name: "libpq.so.5".to_string(),
                    pkg_dir: "/pkgs/my db".to_string(),
                    optional: false,
                    shim: Vec::new(),
                },
                crate::data::CLibrary {
                    name: "lib/own.so".to_string(),
                    pkg_dir: "/pkgs/foo".to_string(),
                    optional: true,
                    shim: Vec::new(),
                },
            ],
            "each clib header round-trips, a package dir keeping its space"
        );
        assert_eq!(
            state.dep_headers,
            vec![(
                "/pkgs/my db".to_string(),
                "layer".to_string(),
                vec![
                    "/pkgs/layer one/c".to_string(),
                    "/pkgs/layer one/inc".to_string()
                ],
            )],
            "a chdr header round-trips, each directory keeping its space (@C165)"
        );
        assert_eq!(state.native_ctx, "c", "the actx header round-trips");
        assert_eq!(
            state.auto_native_libs,
            vec!["/pkgs/foo/native-auto/lib foo.so".to_string()],
            "an alib path keeps its spaces"
        );
        assert_eq!(
            state.missing_units,
            vec!["/pkgs/bar/native-auto/lib bar.so".to_string()],
            "an amis path keeps its spaces"
        );
        // loft#1684 — a manifest with no `actx` cannot say which native-library context
        // marked its bundle, so it is a miss.
        let bare = content.replace("actx c\n", "");
        crate::file_access::write(&manifest, &bare).unwrap();
        assert!(
            manifest_state(&manifest, "k", "").is_none(),
            "no actx → miss"
        );
        let _ = crate::file_access::remove_dir_all(&dir);
    }

    /// @PLN166 B3 — the source-keyed native fast path serves only a program whose manifest
    /// registers nothing beyond loft sources.  One registration of any kind — here an
    /// `ncrate`, the case that P269'd a warm `--native` build once — is enough to refuse.
    #[test]
    fn the_native_fast_path_refuses_a_manifest_with_a_registration() {
        let dir = std::env::temp_dir().join(format!("loft_nsk_pure_{}", std::process::id()));
        crate::file_access::create_dir_all(&dir).unwrap();
        let src = dir.join("s.loft");
        crate::file_access::write(&src, "fn main() {}\n").unwrap();
        let src_str = src.to_string_lossy().to_string();
        let source_line = format!(
            "{} {}",
            hex32(&crate::cache::file_hash(&src_str).unwrap()),
            src_str
        );
        let manifest = dir.join("m.manifest");
        let sig = crate::cache::build_signature();
        // Each registration sits where the manifest reader expects it: the library headers
        // before the required `actx` line, the auto-native and wasm-bridge ones after it.
        for (header, pure) in [
            ("", true),
            ("ncrate loft-foo /pkgs/foo\n", false),
            ("nlib loft_foo /pkgs/foo\n", false),
            ("plib foo worker /pkgs/foo\n", false),
            ("alib /pkgs/foo/native-auto/libfoo.so\n", false),
            ("amis /pkgs/foo/native-auto/libfoo.so\n", false),
            ("wbroute n_x foo bridge_x\n", false),
            ("wbpkg foo /pkgs/foo\n", false),
            ("wbhostjs /pkgs/foo/host.js\n", false),
            ("wbfont =F\t-\t=f.woff2\t-\n", true),
            ("wbembed =a b.txt\t-\t=/pkgs/foo\n", true),
            ("w32src 3\n", true),
            ("wideinst 1200\n", true),
        ] {
            let after_actx = [
                "alib ",
                "amis ",
                "wbroute ",
                "wbpkg ",
                "wbhostjs ",
                "wbfont ",
                "wbembed ",
                "w32src ",
                "wideinst ",
            ]
            .iter()
            .any(|p| header.starts_with(p));
            let (before, after) = if after_actx {
                ("", header)
            } else {
                (header, "")
            };
            crate::file_access::write(
                &manifest,
                format!("sig {sig}\nstdk k\n{before}actx c\n{after}{source_line}\n"),
            )
            .unwrap();
            let state = manifest_state(&manifest, "k", "")
                .unwrap_or_else(|| panic!("the manifest with {header:?} must validate"));
            assert_eq!(
                state.registers_only_loft_sources(),
                pure,
                "a manifest carrying {header:?}"
            );
        }
        let _ = crate::file_access::remove_dir_all(&dir);
    }
}

/// What decided which releases the program in `script_path` was made of, as one line: the lock
/// that governs it with its content, and the releases on this machine of every registry
/// package among `sources`.
///
/// A kept image of the program answers only while this is what it was (loft#3173).  Its sources
/// cannot tell: another lock, or a newer release beside the one that was read, changes none of
/// them.
#[cfg(feature = "mmap")]
fn resolved_by<'a>(script_path: &str, sources: impl Iterator<Item = &'a str>) -> String {
    let lock = match crate::resolution_scope::resolution_scope(script_path).governing_lock() {
        Some(path) => {
            use std::fmt::Write as _;
            let named = path.to_string_lossy();
            let mut said = String::new();
            for byte in crate::cache::file_hash(&named).unwrap_or_default() {
                let _ = write!(said, "{byte:02x}");
            }
            format!("{said} {named}")
        }
        None => "-".to_string(),
    };
    format!("{}\t{lock}", releases_beside(sources))
}

/// Every release in the registry cache of the packages `sources` lie in, `name-version` each.
#[cfg(all(feature = "mmap", feature = "registry"))]
fn releases_beside<'a>(sources: impl Iterator<Item = &'a str>) -> String {
    let cache = crate::file_access::plain_canonical(&crate::registry_index::cache_dir());
    let read: std::collections::BTreeSet<String> = sources
        .filter_map(|src| {
            // The real path: a home reached through a link, or by a short name of Windows, is
            // another spelling of the same directory.
            let real = crate::file_access::plain_canonical(std::path::Path::new(src));
            let inside = real.strip_prefix(&cache).ok()?;
            Some(
                inside
                    .components()
                    .next()?
                    .as_os_str()
                    .to_str()?
                    .to_string(),
            )
        })
        .collect();
    if read.is_empty() {
        return String::new();
    }
    let here = crate::registry_index::installed_packages();
    let beside: Vec<String> = here
        .iter()
        .filter(|(name, _, _)| {
            here.iter()
                .any(|(n, v, _)| n == name && read.contains(&format!("{n}-{v}")))
        })
        .map(|(name, version, _)| format!("{name}-{version}"))
        .collect();
    beside.join(" ")
}

#[cfg(all(feature = "mmap", not(feature = "registry")))]
fn releases_beside<'a>(_sources: impl Iterator<Item = &'a str>) -> String {
    String::new()
}
