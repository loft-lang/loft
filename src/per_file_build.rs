// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native C99 generator: the per-file build's driver

//! @PLN249 B10d — the per-file build's driver: a native program built file by file.
//!
//! The program's directory keeps, per program, the headers of its library files and each
//! library file's C unit (`.loft/per-file/<program>/`).  Before the program is parsed,
//! [`prepare`] rebuilds the library files that moved: each changed file, and each file that
//! uses a header whose `@api` stamp moved, in a process of its own — a root that only uses
//! the file, every other library placed from its header — which writes the file's header and
//! unit.  Files that use each other are one job.  Jobs whose files use nothing still to be
//! built run side by side, `LOFT_C_UNITS_JOBS` at a time.
//!
//! The program's own file is then parsed here with every library placed: its front end runs
//! in every build, and its build writes the link unit (`c::link`) beside its own.  [`splice`]
//! puts each placed file's stored unit in place of the declarations the build wrote for it
//! and checks that every copy of a function no one file owns is the same text in every unit.
//!
//! A fresh state, or one written by another loft, is a whole build: the program's process
//! parses every file, writes every header and unit, and stores them.

use loft::data::Data;
use loft::file_access as fa;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What the headers call the program's own file (`headers::files_of`).
const MAIN: &str = "main";

/// Where a program's per-file state lies.
pub(crate) struct Prepared {
    /// The program's roots as a library process is handed them (`LOFT_SOURCE_ROOTS`): a file is
    /// named from them in a function's C name and an assert's text, so each process names it as
    /// the program does.
    roots: String,
    /// The program's own file, which is no library of it where a library `use`s it.
    own: String,
    pub(crate) state: PathBuf,
    pub(crate) hdr: PathBuf,
    units: PathBuf,
    /// Where this build looks for libraries, as `main.uses` holds it ([`looked_in`]).
    looked: Vec<String>,
    /// How many library files' front ends this build ran.
    pub(crate) front_ends: usize,
    /// The program's per-file lock ([`hold_state`]), released when this is dropped.
    _lock: loft::timeout::LockFile,
}

/// Hold the per-file state of the program at `state` for this build: its headers, units and
/// job directories are shared by every build of the program in its directory, and a cold build
/// clears them, so two builds of one program at once (a test harness, two terminals) take
/// turns.  The second then finds every file fresh and only links.  A deadline-armed run waits
/// within its budget ([`loft::timeout::lock_within_budget`]) and fails saying so.  The lock
/// file lies beside the state, which a cold build removes.  `None` where the lock file cannot
/// be made: this user cannot write there.
fn hold_state(state: &Path) -> Result<Option<loft::timeout::LockFile>, Stop> {
    let Some(parent) = state.parent() else {
        return Ok(None);
    };
    if fa::create_dir_all(parent).is_err() {
        return Ok(None);
    }
    let stem = fa::file_name(state).unwrap_or_default();
    let Ok(f) = fa::open_lock_file(parent.join(format!("{stem}.lock"))) else {
        return Ok(None);
    };
    loft::timeout::lock_within_budget(&f, "another build of this program (its per-file state)")
        .map_err(|waited| {
            Stop::Failed(format!(
                "loft: another build of this program held {} for {:.1} s, past this run's \
                 time budget",
                state.display(),
                waited.as_secs_f64()
            ))
        })?;
    Ok(Some(f))
}

/// A library file the state knows: its key, its source and what its header's `.keys` says.
struct Lib {
    label: String,
    path: String,
    keys: Option<Keys>,
}

/// The parts of a header's `.keys` the driver reads.
struct Keys {
    source_len: u64,
    source_hash: u64,
    /// The name the file was compiled under (`headers::Header::file_name`).
    file_name: String,
    build: String,
    /// The files the file depends on, each as its label and file: those it uses (`@use`) and
    /// those its bodies call into without using (`@reaches`).
    uses: Vec<(String, String)>,
    api: String,
    /// The components the file's package binds (`headers::components_of_file`).
    components: Option<u64>,
    /// The file declares a loft function with a body (`@bodied`): only then does its unit hold
    /// anything.
    bodied: bool,
    /// Each function's key and the keys of the functions it calls (`@calls`, @PLN249 B18).
    calls: Vec<(String, Vec<String>)>,
}

/// How the state names files, asked from one of the directories beside its headers: `hdr`,
/// `units` or a job's own headers, all one level below the state (`source_name::Places`).
fn places(dir: &Path) -> loft::source_name::Places {
    loft::source_name::Places::new(dir, "")
}

fn read_keys(path: &Path) -> Option<Keys> {
    let text = fa::read_to_string(path).ok()?;
    // A `use` is no standard-library file, so that directory is not asked.
    let places = places(path.parent()?);
    let mut keys = Keys {
        source_len: 0,
        source_hash: 0,
        file_name: String::new(),
        build: String::new(),
        uses: Vec::new(),
        api: String::new(),
        components: None,
        bodied: false,
        calls: Vec::new(),
    };
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("@source ") {
            (keys.source_len, keys.source_hash) = loft::headers::read_source_line(v);
        } else if let Some(v) = line.strip_prefix("@file ") {
            keys.file_name = v.to_string();
        } else if let Some(v) = line.strip_prefix("@build ") {
            keys.build = v.to_string();
        } else if let Some(v) = line.strip_prefix("@components ") {
            keys.components = v.trim().parse().ok();
        } else if let Some(v) = line
            .strip_prefix("@use ")
            .or_else(|| line.strip_prefix("@reaches "))
        {
            if let Some((l, p)) = v.split_once('\t') {
                keys.uses.push((l.to_string(), places.found(p)));
            }
        } else if let Some(v) = line.strip_prefix("@api ") {
            keys.api = v.to_string();
        } else if line.starts_with("@bodied ") {
            keys.bodied = true;
        } else if let Some(v) = line.strip_prefix("@calls ") {
            let mut words = v.split(' ').skip(1);
            if let Some(own) = words.next() {
                keys.calls
                    .push((own.to_string(), words.map(str::to_string).collect()));
            }
        }
    }
    Some(keys)
}

/// A header's file in `hdr`, by its file key (`::` written `.`).
fn header_file(hdr: &Path, label: &str) -> PathBuf {
    hdr.join(format!("{}.hdr", header_stem(label)))
}

/// A label as its header's file name holds it: a key's `::` is no part of a file name on every
/// system (`headers::check_all` writes `<stem>.hdr`).
fn header_stem(label: &str) -> String {
    label.replace("::", ".")
}

/// The stored unit of library file `path`, generated from what its unit is generated from now
/// besides its source (`native_key::unit_inputs`, `@FR-Art-Key`): a unit stored under other
/// inputs is no unit of this build's, so its file is built again.
fn unit_file(units: &Path, path: &str) -> PathBuf {
    let inputs = loft::opt::native_key::unit_inputs(path);
    units.join(format!("{}{inputs}.c", unit_prefix(units, path)))
}

/// The start of every stored unit's name of library file `path`, whatever it was generated
/// from.
fn unit_prefix(units: &Path, path: &str) -> String {
    let name = places(units).stored(path);
    let stem = fa::file_stem(Path::new(path)).unwrap_or_default();
    // Source the compiler wrote itself is named `<cursor>`, which no file can be everywhere.
    let stem = stem.trim_matches(['<', '>']);
    format!(
        "{stem}-{:016x}-",
        loft::cache::stable_hash(&[name.as_bytes()])
    )
}

fn remove_header(hdr: &Path, label: &str) {
    let h = header_file(hdr, label);
    let base = h.to_string_lossy().to_string();
    for p in [
        format!("{base}.seen"),
        format!("{base}.keys"),
        format!("{base}.dschema"),
        format!("{base}.{}", loft::program_layouts::LAYOUTS),
        format!("{base}.{}", loft::program_asks::ASKS),
        base,
    ] {
        let _ = fa::remove_file(&p);
    }
}

/// Is the header of `lib` one this loft wrote from the source as it is now?
fn fresh(hdr: &Path, lib: &Lib) -> bool {
    let Some(keys) = &lib.keys else {
        return false;
    };
    let h = header_file(hdr, &lib.label);
    fa::exists(&h)
        && loft::headers::source_unchanged(
            &h.to_string_lossy(),
            &lib.path,
            keys.source_len,
            keys.source_hash,
        )
        && keys.components == Some(loft::headers::components_of_file(&lib.path))
}

/// Is the program's own file another than the last build read?  Asked for the libraries that `use` it.
fn own_file_moved(prepared: &Prepared) -> bool {
    let main = header_file(&prepared.hdr, MAIN);
    read_keys(&with_ext(&main, "keys")).is_none_or(|k| {
        !loft::headers::source_unchanged(
            &main.to_string_lossy(),
            &prepared.own,
            k.source_len,
            k.source_hash,
        )
    })
}

fn uses_own(lib: &Lib, prepared: &Prepared) -> bool {
    (lib.keys.as_ref()).is_some_and(|k| k.uses.iter().any(|(_, p)| *p == prepared.own))
}

/// Does the store hold what the build of `lib` wrote: its code, or [`NO_CODE`]?  An empty unit of
/// a file that declares functions (`@bodied`) is one an earlier loft stored over the good one
/// ([`store_absent_unit`]), and every link against it fails.
fn has_unit(units: &Path, lib: &Lib) -> bool {
    let bodied = lib.keys.as_ref().is_some_and(|k| k.bodied);
    fa::metadata(unit_file(units, &lib.path)).is_ok_and(|m| m.len() > 0 || !bodied)
}

/// The state directory of program `abs_file` and its lock, held: the first of the program's
/// build directories where the lock, the headers and the units can all be written.
fn held_state(abs_file: &str) -> Result<(PathBuf, loft::timeout::LockFile), Stop> {
    let stem = fa::file_stem(Path::new(abs_file)).unwrap_or_else(|| "program".to_string());
    let states = crate::native_utils::build_dirs(abs_file).map(|d| d.join("per-file").join(&stem));
    for (nth, state) in states.iter().enumerate() {
        // The lock first: a cold build that holds it clears what lies below.
        if let Some(lock) = hold_state(state)?
            && ["", "hdr", "units"]
                .iter()
                .all(|d| crate::native_utils::takes_files(&state.join(d)))
        {
            crate::native_utils::note_use(state, nth);
            return Ok((state.clone(), lock));
        }
    }
    Err(Stop::Failed(format!(
        "loft: no directory to build {abs_file} in: tried {}",
        states.map(|s| s.display().to_string()).join(", ")
    )))
}

impl Prepared {
    /// The program's roots, as its library processes are handed them: the process that links
    /// the program names its files from them too, so every process names a file alike.
    pub(crate) fn roots(&self) -> loft::source_name::Roots {
        let (main_dir, std_dir) = self.roots.split_once('\n').unwrap_or((&self.roots, ""));
        loft::source_name::Roots {
            main_dir: main_dir.to_string(),
            std_dir: std_dir.to_string(),
            reads: true,
            found: loft::source_name::Found::default(),
        }
    }
}

/// Bring the library files' headers and units of program `abs_file` up to date, building each
/// moved file in a process of its own; `lib_flags` are the program's `--lib` directories.
///
/// # Errors
/// A library file that does not compile: its process's diagnostics.
/// Why a per-file build could not prepare its libraries.
pub(crate) enum Stop {
    /// The C backend refused a library file's unit, saying which file and why.
    Refused { file: String, why: String },
    /// A library file's process found errors in it: these diagnostics, and its exit code.
    Diagnosed(String, i32),
    /// Anything else, said as it is to be printed.
    Failed(String),
}

/// What the C backend refused in a build file by file, for the person who asked for the build: the
/// file, the reason, and the two ways to run the program all the same.  Nothing else is built in
/// its place: a build answers what was asked, or says why it does not.
pub(crate) fn refusal(file: &str, why: &str) -> String {
    format!(
        "{file}: {why}\n  LOFT_PER_FILE=0 builds all files of the program together; \
         --interpret runs it without a build."
    )
}

impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Failed(why)
    }
}

/// Where a library job's process records that the C backend refused its unit: beside the C it
/// was asked to write (`--native-emit <out>`), so the driver tells a refusal from a failure.
pub(crate) fn refusal_marker(out: &Path) -> PathBuf {
    with_ext(out, "refused")
}

/// The start of a job's header directory, beside the state's own `hdr`: a header names files
/// from the directory it lies in, so one moved from there to `hdr` still names them.
const JOB_HDR: &str = "hdr-job-";

/// The directories a run was told to look for libraries in — each `--lib`, each entry of
/// `LOFT_LIB` — in order, as the state names files.  A library's header keeps which file each
/// `use` found, which holds only while the same directories are asked.
fn looked_in(hdr: &Path, lib_flags: &[String]) -> Vec<String> {
    let places = places(hdr);
    let listed = std::env::var_os("LOFT_LIB").unwrap_or_default();
    lib_flags
        .iter()
        .cloned()
        .chain(
            std::env::split_paths(&listed)
                .filter(|d| !d.as_os_str().is_empty())
                .map(|d| d.to_string_lossy().into_owned()),
        )
        .map(|d| places.stored(&d))
        .collect()
}

/// Does nothing of the state hold for this build?  No build finished here, another loft wrote
/// it, it was built with other library directories, where a `use` may name another file, or a
/// file is named otherwise since (a `loft.toml` came or went), which its functions' C names hold.
fn state_is_old(prepared: &Prepared, libs: &[Lib]) -> bool {
    let build = loft::cache::header_signature();
    let roots = prepared.roots();
    recorded_looks(&prepared.state).as_ref() != Some(&prepared.looked)
        || libs.iter().any(|l| {
            l.keys.as_ref().is_some_and(|k| {
                k.build != build
                    || (fa::exists(&l.path)
                        && k.file_name != loft::source_name::name(&l.path, &roots))
            })
        })
}

/// What [`looked_in`] answered for the build that wrote the state; `None` where none finished.
fn recorded_looks(state: &Path) -> Option<Vec<String>> {
    let text = fa::read_to_string(state.join("main.uses")).ok()?;
    Some(
        text.lines()
            .filter_map(|l| l.strip_prefix("@lib "))
            .map(str::to_string)
            .collect(),
    )
}

/// Adds to `dirty` the files that are built again for the asks (`program_asks`): a form asked of a
/// file it was not built with is made, and the file that asked is built with the answer, one round
/// for each file a call goes through.  The first of them after `round` rounds, as a failure says it.
fn open_asks(
    hdr: &Path,
    labels: &[String],
    round: usize,
    dirty: &mut HashSet<usize>,
) -> Option<String> {
    let mut first = None;
    for u in loft::program_asks::unsettled(&hdr.to_string_lossy(), labels) {
        if u.label.is_empty() {
            continue;
        }
        if trace() {
            eprintln!(
                "per-file: round {round}: {} is built again: {}",
                u.label, u.why
            );
        }
        dirty.extend(labels.iter().position(|l| *l == u.label));
        first.get_or_insert_with(|| {
            format!(
                "loft: {} still has to be built again after {round} rounds: {}",
                u.label, u.why
            )
        });
    }
    first
}

pub(crate) fn prepare(
    abs_file: &str,
    lib_flags: &[String],
    std_dir: &str,
) -> Result<Prepared, Stop> {
    let (state, lock) = held_state(abs_file)?;
    let hdr = state.join("hdr");
    let units = state.join("units");
    let mut prepared = Prepared {
        roots: format!("{}\n{std_dir}", loft::source_name::program_dir(abs_file)),
        own: fa::plain_canonical_str(abs_file),
        state: state.clone(),
        hdr: hdr.clone(),
        units,
        looked: looked_in(&hdr, lib_flags),
        front_ends: 0,
        _lock: lock,
    };
    for left in fa::read_dir(&state).unwrap_or_default() {
        // The headers of a job a stopped build left.
        if fa::file_name(&left).is_some_and(|n| n.starts_with(JOB_HDR)) {
            let _ = fa::remove_dir_all(&left);
        }
    }
    let mut libs = known_libs(&prepared);
    if state_is_old(&prepared, &libs) {
        start_over(&prepared)?;
        return Ok(prepared);
    }
    libs.retain(|l| fa::exists(&l.path));
    let own_moved = own_file_moved(&prepared);
    forget_unknown_headers(&hdr, &libs);
    let groups = ordered_groups(&libs);
    // A file with no stored unit is built again too: a build that failed may have written its
    // header and nothing else.
    let mut dirty: HashSet<usize> = (0..libs.len())
        .filter(|&i| {
            !fresh(&hdr, &libs[i])
                || !has_unit(&prepared.units, &libs[i])
                || (own_moved && uses_own(&libs[i], &prepared))
        })
        .collect();
    // Each level's groups use only groups of earlier levels: a level's jobs run at once.
    let level_of = levels_of(&libs, &groups);
    let mut rebuilt = 0;
    let levels = level_of.iter().copied().max().map_or(0, |m| m + 1);
    let labels: Vec<String> = libs.iter().map(|l| l.label.clone()).collect();
    let mut round = 0;
    for level in (0..levels).cycle() {
        if level == 0 {
            let open = open_asks(&hdr, &labels, round, &mut dirty);
            if dirty.is_empty() {
                break;
            }
            if let Some(why) = open.filter(|_| round > 2 * labels.len() + 4) {
                return Err(Stop::Failed(why));
            }
            round += 1;
        }
        let jobs: Vec<usize> = (0..groups.len())
            .filter(|&g| level_of[g] == level && groups[g].iter().any(|i| dirty.contains(i)))
            .collect();
        if jobs.is_empty() {
            continue;
        }
        let before: HashMap<usize, String> = jobs
            .iter()
            .flat_map(|&g| groups[g].iter())
            .map(|&i| {
                (
                    i,
                    libs[i]
                        .keys
                        .as_ref()
                        .map(|k| k.api.clone())
                        .unwrap_or_default(),
                )
            })
            .collect();
        rebuilt += match build_level(
            &mut prepared,
            abs_file,
            lib_flags,
            &groups,
            &libs,
            &jobs,
            &dirty,
            &before,
        ) {
            Err(Stop::Diagnosed(why, _)) if loft::per_file::misses_loader(&why) => {
                if trace() {
                    eprintln!("per-file: a file names what only its loader gives");
                }
                start_over(&prepared)?;
                return Ok(prepared);
            }
            built => built?,
        };
        dirty_users(&hdr, &mut libs, &before, &mut dirty);
    }
    crate::build_times::reused_libraries(libs.len() - rebuilt.min(libs.len()), false);
    Ok(prepared)
}

/// After a level's files were built, `before` holding the `@api` each had: they are `dirty` no more,
/// and one whose `@api` moved makes the files that use it so.
fn dirty_users(
    hdr: &Path,
    libs: &mut [Lib],
    before: &HashMap<usize, String>,
    dirty: &mut HashSet<usize>,
) {
    for (&i, old) in before {
        let keys = read_keys(&with_ext(&header_file(hdr, &libs[i].label), "keys"));
        let new = keys.as_ref().map(|k| k.api.clone()).unwrap_or_default();
        libs[i].keys = keys;
        if &new != old {
            let path = &libs[i].path;
            dirty.extend((0..libs.len()).filter(|&j| {
                let keys = libs[j].keys.as_ref();
                keys.is_some_and(|k| k.uses.iter().any(|(_, p)| p == path))
            }));
        }
    }
    dirty.retain(|i| !before.contains_key(i));
}

/// Empty the state: every header and unit is the whole build's to write again.
fn start_over(prepared: &Prepared) -> Result<(), Stop> {
    let _ = fa::remove_dir_all(&prepared.state);
    for d in [&prepared.hdr, &prepared.units] {
        fa::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    crate::build_times::reused_libraries(0, true);
    Ok(())
}

/// Build the groups `jobs` of one level (@PLN249 B18): a group of more than one file with one
/// dirty member, the others' headers fresh, runs that member's front end alone against them,
/// unless the headers put it in a cross-file call cycle ([`in_call_cycles`]); the group is built
/// whole when that fails (a call cycle the edit made, a partner that cannot be placed or is
/// reached by no `use`) or the member's `@api` moved, which its partners read.
/// `LOFT_NO_LONE_MEMBER=1` builds every group whole.  `before` holds each member's `@api`
/// before the level ran; how many files were built is returned.
///
/// # Errors
/// A group that does not compile: its process's diagnostics.
#[allow(clippy::too_many_arguments)]
fn build_level(
    prepared: &mut Prepared,
    abs_file: &str,
    lib_flags: &[String],
    groups: &[Vec<usize>],
    libs: &[Lib],
    jobs: &[usize],
    dirty: &HashSet<usize>,
    before: &HashMap<usize, String>,
) -> Result<usize, Stop> {
    let hdr = prepared.hdr.clone();
    let mut rebuilt = 0;
    let lone_ok = std::env::var_os("LOFT_NO_LONE_MEMBER").is_none();
    let cycles = if lone_ok {
        in_call_cycles(libs)
    } else {
        HashSet::new()
    };
    let plan: Vec<Job> = jobs
        .iter()
        .map(|&g| {
            let edited: Vec<usize> = groups[g]
                .iter()
                .copied()
                .filter(|i| dirty.contains(i))
                .collect();
            if lone_ok && groups[g].len() > 1 && edited.len() == 1 && !cycles.contains(&edited[0]) {
                Job {
                    group: g,
                    members: edited,
                    lone: true,
                }
            } else {
                Job {
                    group: g,
                    members: groups[g].clone(),
                    lone: false,
                }
            }
        })
        .collect();
    for job in &plan {
        for &i in &job.members {
            remove_header(&hdr, &libs[i].label);
        }
    }
    let results = run_level(prepared, abs_file, lib_flags, libs, &plan)?;
    prepared.front_ends += plan.len();
    let mut whole: Vec<Job> = Vec::new();
    for (job, result) in plan.iter().zip(results) {
        match result {
            // A member that fails alone is built with its group, whose diagnostics are the
            // program's: a refusal (`LONE_REFUSED`), or a name only a partner reached by
            // no `use` declares — a group is also formed by a type a file names.
            Err(e) if job.lone => {
                if trace() {
                    let msg = match &e {
                        Stop::Refused { why: s, .. } | Stop::Diagnosed(s, _) | Stop::Failed(s) => {
                            s.as_str()
                        }
                    };
                    let why = msg
                        .lines()
                        .find(|l| {
                            l.contains(loft::per_file::LONE_REFUSED) || l.starts_with("error")
                        })
                        .unwrap_or_default();
                    eprintln!("per-file: alone it answered {why}");
                }
            }
            Err(e) => return Err(e),
            Ok(()) if job.lone => {
                let i = job.members[0];
                let moved = read_keys(&with_ext(&header_file(&hdr, &libs[i].label), "keys"))
                    .map(|k| k.api)
                    .unwrap_or_default()
                    != before.get(&i).cloned().unwrap_or_default();
                if !moved {
                    rebuilt += 1;
                    continue;
                }
            }
            Ok(()) => {
                rebuilt += job.members.len();
                continue;
            }
        }
        whole.push(Job {
            group: job.group,
            members: groups[job.group].clone(),
            lone: false,
        });
    }
    if !whole.is_empty() {
        for job in &whole {
            for &i in &job.members {
                remove_header(&hdr, &libs[i].label);
            }
        }
        for result in run_level(prepared, abs_file, lib_flags, libs, &whole)? {
            result?;
        }
        prepared.front_ends += whole.len();
        rebuilt += whole.iter().map(|j| j.members.len()).sum::<usize>();
    }
    Ok(rebuilt)
}

/// `LOFT_TRACE_PER_FILE`: name each library front end the build runs and each unit it compiles
/// (NATIVE.md § The per-file build).
pub(crate) fn trace() -> bool {
    std::env::var_os("LOFT_TRACE_PER_FILE").is_some()
}

/// The level of each group of [`ordered_groups`]: one past the highest level of a group it uses,
/// so the groups of one level use none of each other and are built side by side.
fn levels_of(libs: &[Lib], groups: &[Vec<usize>]) -> Vec<usize> {
    let mut level_of: Vec<usize> = vec![0; groups.len()];
    let group_of: HashMap<usize, usize> = groups
        .iter()
        .enumerate()
        .flat_map(|(g, m)| m.iter().map(move |&i| (i, g)))
        .collect();
    let index: HashMap<&str, usize> = libs
        .iter()
        .enumerate()
        .map(|(i, l)| (l.path.as_str(), i))
        .collect();
    let deps = |i: usize| -> Vec<usize> {
        libs[i].keys.as_ref().map_or_else(Vec::new, |k| {
            k.uses
                .iter()
                .filter_map(|(_, p)| index.get(p.as_str()).copied())
                .collect()
        })
    };
    for (g, members) in groups.iter().enumerate() {
        for &i in members {
            for d in deps(i) {
                let dg = group_of[&d];
                if dg != g {
                    level_of[g] = level_of[g].max(level_of[dg] + 1);
                }
            }
        }
    }
    level_of
}

/// One front end a level runs: the files of group `group` it builds, all of them or (`lone`,
/// @PLN249 B18) its one dirty member against the other members' headers.
struct Job {
    group: usize,
    members: Vec<usize>,
    lone: bool,
}

/// Build the `jobs` of one level, `LOFT_C_UNITS_JOBS` processes at a time: a pool of
/// workers each taking the next job, so a slow file holds back no other; each job's result,
/// in `jobs` order — a job that does not compile answers its process's diagnostics.
///
/// # Errors
/// A worker thread that panicked.
fn run_level(
    prepared: &Prepared,
    abs_file: &str,
    lib_flags: &[String],
    libs: &[Lib],
    jobs: &[Job],
) -> Result<Vec<Result<(), Stop>>, Stop> {
    let width = crate::c_driver::units_jobs().max(1);
    let begin = std::time::Instant::now();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: std::sync::Mutex<Vec<(usize, Result<crate::build_times::Proc, Stop>)>> =
        std::sync::Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|s| {
        for _ in 0..width.min(jobs.len()) {
            s.spawn(|| {
                loop {
                    let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(k) else { break };
                    let members: Vec<&Lib> = job.members.iter().map(|&i| &libs[i]).collect();
                    let r = run_job(prepared, abs_file, lib_flags, job.group, &members, job.lone);
                    if let Ok(mut all) = results.lock() {
                        all.push((k, r));
                    }
                }
            });
        }
    });
    let mut all = results
        .into_inner()
        .map_err(|_| "a build thread panicked".to_string())?;
    if all.len() != jobs.len() {
        return Err(Stop::Failed("a build thread panicked".into()));
    }
    all.sort_by_key(|(k, _)| *k);
    let mut procs = Vec::with_capacity(all.len());
    let mut out = Vec::with_capacity(all.len());
    for (_, r) in all {
        out.push(r.map(|p| procs.push(p)));
    }
    crate::build_times::phase("library front ends", width, begin, procs, 0, "");
    Ok(out)
}

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    PathBuf::from(format!("{}.{ext}", p.to_string_lossy()))
}

/// Every library file the state knows: those its headers' `@use` lines and the program's own
/// (`main.uses`) name, each with its header's `.keys` where it has one.  The program's own file is
/// none of them, also where one of them `use`s it: it is compiled with the program, as `main`.
fn known_libs(prepared: &Prepared) -> Vec<Lib> {
    let (state, hdr, own) = (&prepared.state, &prepared.hdr, prepared.own.as_str());
    let places = places(hdr);
    let mut named: BTreeMap<String, String> = BTreeMap::new();
    if let Ok(text) = fa::read_to_string(state.join("main.uses")) {
        for line in text.lines() {
            if let Some((l, p)) = line.split_once('\t') {
                named.insert(places.found(p), l.to_string());
            }
        }
    }
    let mut seen: HashMap<String, Keys> = HashMap::new();
    let mut todo: Vec<(String, String)> =
        named.iter().map(|(p, l)| (l.clone(), p.clone())).collect();
    while let Some((label, path)) = todo.pop() {
        if seen.contains_key(&path) {
            continue;
        }
        let keys = read_keys(&with_ext(&header_file(hdr, &label), "keys"));
        if let Some(k) = &keys {
            for (l, p) in k.uses.iter().filter(|(_, p)| p != own) {
                named.entry(p.clone()).or_insert_with(|| l.clone());
                todo.push((l.clone(), p.clone()));
            }
        }
        seen.insert(
            path,
            keys.unwrap_or(Keys {
                source_len: u64::MAX,
                source_hash: 0,
                file_name: String::new(),
                build: String::new(),
                uses: Vec::new(),
                api: String::new(),
                components: None,
                bodied: false,
                calls: Vec::new(),
            }),
        );
    }
    named
        .into_iter()
        .map(|(path, label)| {
            let keys = seen.remove(&path).filter(|k| k.source_len != u64::MAX);
            Lib { label, path, keys }
        })
        .collect()
}

/// Remove each header in `hdr` of a file no library of `libs` is: one a failed build wrote, which
/// has no stored unit, would be placed and leave the link without the file's code.
fn forget_unknown_headers(hdr: &Path, libs: &[Lib]) {
    let known: HashSet<PathBuf> = (libs.iter().map(|l| l.label.as_str()))
        .chain([MAIN])
        .map(|label| header_file(hdr, label))
        .collect();
    let Ok(entries) = fa::read_dir(hdr) else {
        return;
    };
    for e in entries {
        let Some(name) = fa::file_name(&e) else {
            continue;
        };
        let path = hdr.join(name);
        if fa::extension(&path).is_some_and(|x| x == "hdr") && !known.contains(&path) {
            for p in [
                with_ext(&path, "seen"),
                with_ext(&path, "keys"),
                with_ext(&path, "dschema"),
                with_ext(&path, loft::program_layouts::LAYOUTS),
                with_ext(&path, loft::program_asks::ASKS),
                path,
            ] {
                let _ = fa::remove_file(&p);
            }
        }
    }
}

/// The libraries in groups of files that use each other, each group after the groups it uses.
/// @PLN249 B18 — the files a function of which is in a cycle of calls with another file's, by
/// the calls their headers name (`@calls`): a member of these built alone would be refused
/// (`Parser::refuse_lone_cycles`), so the driver builds its group at once.  The headers are
/// the last build's: an edit that joins a file to such a cycle is refused by its lone job.
fn in_call_cycles(libs: &[Lib]) -> HashSet<usize> {
    let mut node: HashMap<&str, u32> = HashMap::new();
    let mut file_of: Vec<usize> = Vec::new();
    for (i, l) in libs.iter().enumerate() {
        for (own, _) in l.keys.iter().flat_map(|k| &k.calls) {
            node.entry(own.as_str()).or_insert_with(|| {
                file_of.push(i);
                file_of.len() as u32 - 1
            });
        }
    }
    let mut edges: Vec<Vec<u32>> = vec![Vec::new(); file_of.len()];
    for l in libs {
        for (own, callees) in l.keys.iter().flat_map(|k| &k.calls) {
            let from = node[own.as_str()] as usize;
            edges[from].extend(callees.iter().filter_map(|c| node.get(c.as_str()).copied()));
        }
    }
    let mut out = HashSet::new();
    for group in
        loft::frame_calls::sccs_of_all(file_of.len() as u32, &|n| &edges[n as usize]).iter()
    {
        let files: HashSet<usize> = group.iter().map(|&n| file_of[n as usize]).collect();
        if files.len() > 1 {
            out.extend(files);
        }
    }
    out
}

fn ordered_groups(libs: &[Lib]) -> Vec<Vec<usize>> {
    let index: HashMap<&str, u32> = libs
        .iter()
        .enumerate()
        .map(|(i, l)| (l.path.as_str(), i as u32))
        .collect();
    let edges: Vec<Vec<u32>> = libs
        .iter()
        .map(|l| {
            l.keys.as_ref().map_or_else(Vec::new, |k| {
                k.uses
                    .iter()
                    .filter_map(|(_, p)| index.get(p.as_str()).copied())
                    .collect()
            })
        })
        .collect();
    loft::frame_calls::sccs_of_all(libs.len() as u32, &|n| &edges[n as usize])
        .iter()
        .map(|g| g.iter().map(|&n| n as usize).collect())
        .collect()
}

/// A directory that goes when its job ends, however it ends.
struct Removed(PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = fa::remove_dir_all(&self.0);
    }
}

/// Build one group of library files in a process of its own: a root that uses only them, every
/// other library placed from its header.  Their headers go into the state's header directory,
/// their units into its unit store, and their front end's cost into the per-file table.
#[expect(
    clippy::too_many_lines,
    reason = "one job's process in order: its root, its run, and the moves of its members' headers and units"
)]
fn run_job(
    prepared: &Prepared,
    abs_file: &str,
    lib_flags: &[String],
    job: usize,
    members: &[&Lib],
    lone: bool,
) -> Result<crate::build_times::Proc, Stop> {
    // A directory no other build of the program writes at the same time.
    let work = prepared
        .state
        .join("jobs")
        .join(format!("{job}-{}", fa::scratch_tag()));
    let _ = fa::remove_dir_all(&work);
    fa::create_dir_all(&work).map_err(|e| e.to_string())?;
    let new_hdr = prepared
        .state
        .join(format!("{JOB_HDR}{job}-{}", fa::scratch_tag()));
    fa::create_dir_all(&new_hdr).map_err(|e| e.to_string())?;
    let _made = Removed(new_hdr.clone());
    let root = work.join("root.loft");
    let out = work.join("unit.c");
    let mut text = String::new();
    let mut binds = Vec::new();
    for (j, m) in members.iter().enumerate() {
        let id = format!("per_file_unit_{j}");
        text.push_str(&format!("use {id};\n"));
        binds.push(format!("{id}={}={}", m.label, m.path));
    }
    text.push_str("\nfn main() {\n}\n");
    fa::write(&root, text).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let program = loft::platform::process::Program::os(&exe);
    let peak_file = work.join("peak");
    let mut cmd = if crate::build_times::asked() {
        loft::platform::process::measured(program, &peak_file)
    } else {
        loft::platform::process::Spawn::new(program)
    };
    // The directories as the program's process holds them (`plain_canonical_str`): a library
    // file is named by the same path in every process, or one file would be two.
    let mut args: Vec<String> = Vec::new();
    for d in lib_flags {
        args.push("--lib".to_string());
        args.push(fa::plain_canonical_str(d));
    }
    args.push("--native-emit".to_string());
    args.push(out.to_string_lossy().to_string());
    args.push(root.to_string_lossy().to_string());
    let mut env = vec![
        ("LOFT_HEADERS", prepared.hdr.to_string_lossy().to_string()),
        ("LOFT_WRITE_HEADERS", new_hdr.to_string_lossy().to_string()),
        ("LOFT_C_UNITS", "1".to_string()),
        ("LOFT_UNIT_USE", binds.join(";")),
        ("LOFT_PER_FILE", "0".to_string()),
        ("LOFT_SOURCE_ROOTS", prepared.roots.clone()),
        ("LOFT_NO_CACHE", "1".to_string()),
    ];
    if lone {
        env.push(("LOFT_LONE_MEMBER", "1".to_string()));
    }
    for a in &args {
        cmd.push_arg(a);
    }
    for (k, v) in &env {
        cmd.push_env(k, v);
    }
    // The job's command, beside its work: a job that fails leaves its directory, and
    // `sh rerun.sh` runs it again by hand, alone (SPLIT_BUILD.md § The per-file build).
    let quote = |v: &str| format!("'{}'", v.replace('\'', "'\\''"));
    let mut script = format!(
        "#!/bin/sh\nmkdir -p {}\n",
        quote(&new_hdr.to_string_lossy())
    );
    for (k, v) in &env {
        script.push_str(&format!("{k}={} \\\n", quote(v)));
    }
    script.push_str(&quote(&exe.to_string_lossy()));
    for a in &args {
        script.push(' ');
        script.push_str(&quote(a));
    }
    script.push_str(" \"$@\"\n");
    let _ = fa::write(work.join("rerun.sh"), script);
    // A live rebuild's world check (`LOFT_CHECK_WORLD`) asks of the program's types: a library
    // job parses no program, and would refuse every world it was handed.
    cmd = cmd.env_remove("LOFT_CHECK_WORLD");
    if trace() {
        let names: Vec<&str> = members.iter().map(|m| m.path.as_str()).collect();
        eprintln!("per-file: front end {}", names.join(" "));
        if lone {
            eprintln!("per-file: built alone {}", names.join(" "));
        }
    }
    let start = std::time::Instant::now();
    let mut ran = cmd
        .run(&[])
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    ran.peak_kib = loft::platform::process::measured_peak(&peak_file).or(ran.peak_kib);
    let ms = start.elapsed().as_millis() as u64;
    if !ran.status.success() {
        if let Ok(why) = fa::read_to_string(refusal_marker(&out)) {
            let files: Vec<&str> = members.iter().map(|m| m.path.as_str()).collect();
            return Err(Stop::Refused {
                file: files.join(", "),
                why,
            });
        }
        let why = String::from_utf8_lossy(&ran.stderr).trim_end().to_string();
        return Err(match ran.status.code() {
            Some(code) => Stop::Diagnosed(why, code),
            None => Stop::Failed(why),
        });
    }
    // A trace asked of the run is asked of its jobs: what a job's front end says reaches the
    // terminal, each line marked `job: ` — a job parses its own files on purpose, and its trace
    // read as the run's would say the run parsed them.
    if trace() || std::env::var_os("LOFT_TRACE_HEADERS").is_some() {
        for line in String::from_utf8_lossy(&ran.stderr).lines() {
            eprintln!("job: {line}");
        }
    }
    // A member's header replaces the one the build holds.  A header is placed with its file's
    // stored unit, so it moves after this job has stored that, the `.hdr` itself last: a build
    // stopped between the two leaves the file without a header, and the next one builds it.
    let stems: HashSet<String> = members.iter().map(|m| header_stem(&m.label)).collect();
    // The file each header this job wrote describes, from the `@use` lines of its headers: a
    // header of a file the job parsed from source moves only with that file's unit.
    let mut file_of: HashMap<String, String> = HashMap::new();
    for entry in fa::read_dir(&new_hdr).map_err(|e| e.to_string())? {
        if let Some(name) = fa::file_name(&entry)
            && name.ends_with(".hdr.keys")
            && let Some(keys) = read_keys(&new_hdr.join(&name))
        {
            for (label, path) in keys.uses {
                file_of.insert(header_stem(&label), path);
            }
        }
    }
    let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // The members this job compiled itself, by the headers it wrote for them.
    let mut built: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in fa::read_dir(&new_hdr).map_err(|e| e.to_string())? {
        let Some(name) = fa::file_name(&entry) else {
            continue;
        };
        let Some((stem, _)) = name.split_once(".hdr") else {
            continue;
        };
        if stems.contains(stem) {
            built.entry(stem.to_string()).or_default().push(name);
        } else {
            used.entry(stem.to_string()).or_default().push(name);
        }
    }
    // A file this job parsed from source because the build held no header for it — one being
    // built beside this job, or one whose header a stopped build removed — leaves its header
    // too, so the jobs after this one place it instead of parsing it again, and a build stopped
    // in this level leaves the next one the files' uses to group them by.  Only where the build
    // holds none: the file's own job still runs, and its header and unit replace this one.  The
    // `.hdr` itself moves last, so a job that finds it finds its keys and schema beside it.
    // `LOFT_NO_USED_HEADERS=1` keeps a member's header alone.
    // Such a header is placed with its file's stored unit like a member's (@FR-F-Order): the
    // unit this job generated, from the source it parsed, is stored below beside it.  Left
    // behind, the build's next link placed the new header with the unit an earlier build had
    // stored — that file's code from before an edit — whenever the file's own job did not run
    // in this build because the build had not yet learnt of the file.
    let keep_used = std::env::var_os("LOFT_NO_USED_HEADERS").is_none();
    let mut leaves: HashMap<String, Vec<String>> = HashMap::new();
    for (stem, mut names) in used {
        let header = format!("{stem}.hdr");
        let Some(path) = file_of.get(&stem) else {
            continue;
        };
        if !keep_used || fa::exists(prepared.hdr.join(&header)) {
            continue;
        }
        names.sort_by_key(|n| *n == header);
        leaves.insert(fa::plain_canonical_str(path), names);
    }
    let c = fa::read_to_string(&out).map_err(|e| e.to_string())?;
    let mut stored: HashSet<String> = HashSet::new();
    // Each member's file, and whether this job compiled it.
    let own: HashMap<String, bool> = members
        .iter()
        .map(|m| {
            (
                fa::plain_canonical_str(&m.path),
                built.contains_key(&header_stem(&m.label)),
            )
        })
        .collect();
    let mut parsed_units: HashMap<String, String> = HashMap::new();
    for (name, body) in units_of(&c) {
        let Some(path) = name.strip_prefix("file ") else {
            continue;
        };
        let path = fa::plain_canonical_str(path);
        // Only a member's unit is this job's to store.  A placed file's unit here holds only
        // what its header carries a body for (a default's function, a field's fill), and its
        // own build's unit holds that and the rest.
        if body.contains(loft::c::SPLIT_PLACED) {
            continue;
        }
        // A member this job placed too: a job beside it parsed the file first and left its header
        // and unit, and nothing here says so where this C names none of the file's functions.
        if own.get(&path) == Some(&false) {
            continue;
        }
        if !own.contains_key(&path) {
            if leaves.contains_key(&path) {
                let unit = stored_unit(prepared, &path, body);
                parsed_units.insert(path, unit);
            }
            continue;
        }
        store_unit(&prepared.units, &path, &stored_unit(prepared, &path, body))?;
        stored.insert(path);
    }
    // A parsed file's unit is stored before its header moves, the `.hdr` itself last; a file
    // the C holds no unit of has no code of its own, and its unit says so.
    for (path, names) in leaves {
        let unit = parsed_units
            .remove(&path)
            .unwrap_or_else(|| NO_CODE.to_string());
        store_unit(&prepared.units, &path, &unit)?;
        for name in names {
            let _ = fa::rename(new_hdr.join(&name), prepared.hdr.join(&name));
        }
    }
    let mut rows = Vec::new();
    for m in members {
        if !stored.contains(&m.path) {
            let own = built.contains_key(&header_stem(&m.label));
            store_absent_unit(&prepared.hdr, &prepared.units, &m.path, &m.label, own)?;
        }
        rows.push((
            loft::source_name::name(&m.path, &prepared.roots()),
            crate::unit_times::Row {
                front_ms: Some(ms),
                front_kib: ran.peak_kib,
                program: loft::source_name::name(abs_file, &prepared.roots()),
                ..crate::unit_times::Row::default()
            },
        ));
    }
    for (stem, mut names) in built {
        let header = format!("{stem}.hdr");
        names.sort_by_key(|n| *n == header);
        for name in names {
            let _ = fa::rename(new_hdr.join(&name), prepared.hdr.join(&name));
        }
    }
    crate::unit_times::record(&prepared.hdr, &rows);
    // A job that ends well keeps its root and its `rerun.sh`, so the slowest job of the last
    // build runs again by hand, alone or under a profiler (PERFORMANCE.md § What makes a slow
    // compile a bug); its emitted C and the headers it wrote go.
    for entry in fa::read_dir(&work).unwrap_or_default() {
        let Some(name) = fa::file_name(&entry) else {
            continue;
        };
        if name == "root.loft" || name == "rerun.sh" {
            continue;
        }
        let path = work.join(&name);
        let _ = if fa::is_dir(&path) {
            fa::remove_dir_all(&path)
        } else {
            fa::remove_file(&path)
        };
    }
    let names: Vec<&str> = members
        .iter()
        .map(|m| m.path.rsplit(['/', '\\']).next().unwrap_or(&m.path))
        .collect();
    // A use-cycle's job reads as its first file and how many more: a cycle of dozens of
    // files named in full would fill the report.
    let what = match names.as_slice() {
        [one] => (*one).to_string(),
        [first, rest @ ..] => format!("{first} and {} more of its use cycle", rest.len()),
        [] => String::new(),
    };
    Ok(crate::build_times::Proc {
        what,
        wall_ms: ms,
        cpu_ms: ran.cpu_ms,
        peak_kib: ran.peak_kib,
    })
}

/// The unit of library file `path` as it is stored: its marker names the file from the
/// program's roots (`source_name::name`), however the process that built it opened the file —
/// by the path a job is handed, or by the one a `use` found — so a unit is the same text
/// whichever build wrote it.
fn stored_unit(prepared: &Prepared, path: &str, body: &str) -> String {
    format!(
        "{}file {}*/\n{body}",
        loft::c::SPLIT_UNIT,
        loft::source_name::name(path, &prepared.roots())
    )
}

/// The stored unit of a file its build wrote no C for: it declares only interfaces, types,
/// generics or tests.  A unit that is EMPTY was never written by the build of its file, so a
/// reader takes it for a missing one ([`has_unit`]) and the two are never confused.
const NO_CODE: &str = "/* no code */\n";

/// The C a job wrote holds no unit of its own member `path`.  Either this job compiled the file
/// (`built`) and it has no code of its own — or a job beside this one parsed the file from
/// source first and left its header, which this job then placed instead of building the file,
/// and that job stored the unit beside it: storing [`NO_CODE`] over it lost every function of
/// the file at the link.  A level removes its files' headers before its first job, so in a level
/// of more files than jobs at once a file queued late meets this whenever an earlier job uses it.
///
/// Whether the file declares functions (`@bodied`) does not tell the two apart: a `#test` in a
/// library is a function no program's C holds.
fn store_absent_unit(
    hdr: &Path,
    units: &Path,
    path: &str,
    label: &str,
    built: bool,
) -> Result<(), String> {
    if built {
        return store_unit(units, path, NO_CODE);
    }
    let missing =
        || format!("loft: the build of {path} wrote no code for the functions it declares");
    // No header at all: neither this job nor another built the file.
    let keys = read_keys(&with_ext(&header_file(hdr, label), "keys")).ok_or_else(missing)?;
    if !keys.bodied {
        return store_unit(units, path, NO_CODE);
    }
    // The header was removed before this level's jobs ran and moves after its unit is stored, so
    // a unit found here is of the current source.
    if fa::read_to_string(unit_file(units, path)).is_ok_and(|u| !u.is_empty()) {
        return Ok(());
    }
    Err(missing())
}

/// Remove every stored unit of library file `path`, whatever inputs it was stored under.
fn remove_units(units: &Path, path: &str) {
    let prefix = unit_prefix(units, path);
    for old in fa::read_dir(units).unwrap_or_default() {
        if fa::has_extension(&old, "c")
            && fa::file_name(&old).is_some_and(|n| n.starts_with(&prefix))
        {
            let _ = fa::remove_file(&old);
        }
    }
}

fn store_unit(units: &Path, path: &str, text: &str) -> Result<(), String> {
    let f = unit_file(units, path);
    // A unit stored under other inputs is never read again.
    remove_units(units, path);
    let tmp = with_ext(&f, &format!("{}.tmp", crate::file_access::scratch_tag()));
    fa::write(&tmp, text).map_err(|e| e.to_string())?;
    fa::rename(&tmp, &f).map_err(|e| e.to_string())
}

/// The units of a split build's C, each as its marker's name and its body.
fn units_of(c: &str) -> Vec<(&str, &str)> {
    c.split(loft::c::SPLIT_UNIT)
        .filter(|u| !u.is_empty())
        .filter_map(|u| u.split_once("*/\n"))
        .collect()
}

/// In the state while files are built again for a moved layout ([`layouts_moved`]).
const AGAIN: &str = "layouts.moved";

/// In the state while files are built again for what they ask of each other, which that is
/// ([`asks_open`]).
const ASKED: &str = "asks.open";

/// What [`layouts_moved`] answers.
#[derive(PartialEq, Eq)]
pub(crate) enum Layouts {
    /// Every unit agrees with the program.
    Agree,
    /// Some units hold another layout and are gone: build the program again.
    Moved,
    /// A form of a function that another file asked for is not there after the files were built
    /// for it; what is missing.
    Missing(String),
    /// The state could not be removed and would answer the same again.
    Stuck,
}

/// Was every file of the program built with the answers its asks have now (`program_asks`)?
/// Where one was not, the next build makes what is asked for.
fn asks_open(prepared: &Prepared, data: &Data) -> Layouts {
    let hdr = prepared.hdr.to_string_lossy();
    if let Err(e) = loft::program_asks::store_main(&hdr, data) {
        return Layouts::Missing(format!("{hdr}: what the program asks is not written: {e}"));
    }
    let labels: Vec<String> = (known_libs(prepared).into_iter())
        .map(|l| l.label)
        .collect();
    let open: Vec<String> = (loft::program_asks::unsettled(&hdr, &labels).into_iter())
        .map(|u| {
            let of = if u.label.is_empty() {
                "the program"
            } else {
                &u.label
            };
            format!("{of}: {}", u.why)
        })
        .collect();
    let asked = prepared.state.join(ASKED);
    if open.is_empty() {
        let _ = fa::remove_file(&asked);
        return Layouts::Agree;
    }
    let text = open.join("\n");
    if trace() {
        for why in &open {
            eprintln!("per-file: the program is built again: {why}");
        }
    }
    if fa::read_to_string(&asked).is_ok_and(|before| before == text)
        || fa::write(&asked, &text).is_err()
    {
        let _ = fa::remove_file(&asked);
        return Layouts::Missing(text);
    }
    Layouts::Moved
}

/// Was a placed file's unit generated with another layout of a type than this program gives it
/// (`@FR-L-Total`, loft#3041)?  Then the units of the files that can reach the type go, so the
/// next build runs those files again, with the program's linked types as this one stored them,
/// and the caller builds the program again.  Where that settles nothing (a hook the program's
/// own file puts on a library's type is seen by no library process), the whole state goes, and
/// the next build parses every file.
pub(crate) fn layouts_moved(
    prepared: &Prepared,
    data: &Data,
    stores: &loft::database::Stores,
) -> Layouts {
    let again = prepared.state.join(AGAIN);
    let moved = loft::program_layouts::disagreements(&prepared.hdr.to_string_lossy(), data, stores);
    let path_of = |s: u16| loft::headers::source_path(data, s).map(fa::plain_canonical_str);
    let mut uses: HashMap<String, Vec<String>> = HashMap::new();
    if !moved.is_empty() {
        for lib in known_libs(prepared) {
            let of = lib.keys.map(|k| k.uses).unwrap_or_default();
            uses.insert(lib.path, of.into_iter().map(|(_, p)| p).collect());
        }
    }
    // A file reads a type's records only where its uses lead to the file that declares it.
    let reaches = |from: &str, of: &HashSet<String>| {
        let mut seen: HashSet<&str> = HashSet::from([from]);
        let mut todo = vec![from];
        while let Some(f) = todo.pop() {
            if of.contains(f) {
                return true;
            }
            for u in uses.get(f).into_iter().flatten() {
                if seen.insert(u) {
                    todo.push(u);
                }
            }
        }
        false
    };
    let mut stale: Vec<(String, String)> = Vec::new();
    for m in moved {
        let Some(path) = path_of(m.source) else {
            continue;
        };
        let std = m.types_of.contains(&loft::data::STD_SOURCE);
        let of: HashSet<String> = m.types_of.iter().filter_map(|&s| path_of(s)).collect();
        if std || reaches(&path, &of) {
            stale.push((path, m.why));
        }
    }
    if stale.is_empty() {
        let _ = fa::remove_file(&again);
        return asks_open(prepared, data);
    }
    let everything = fa::exists(&again);
    if trace() {
        let what = if everything { "every file" } else { "one file" };
        for (path, why) in &stale {
            eprintln!("per-file: {what} is built again: {path} {why}");
        }
    }
    if everything || fa::write(&again, "").is_err() {
        let _ = fa::remove_dir_all(&prepared.state);
        return if fa::exists(&prepared.hdr) {
            Layouts::Stuck
        } else {
            Layouts::Moved
        };
    }
    for (path, _) in &stale {
        remove_units(&prepared.units, path);
    }
    Layouts::Moved
}

/// The extern lines of every stored unit: what the link unit defines (`c::link`).
pub(crate) fn link_seed(prepared: &Prepared) -> String {
    let mut seed = String::new();
    if let Ok(entries) = fa::read_dir(&prepared.units) {
        for e in entries {
            if let Ok(text) =
                fa::read_to_string(prepared.units.join(fa::file_name(&e).unwrap_or_default()))
            {
                for line in text.lines().filter(|l| {
                    l.starts_with("extern const ")
                        || l.starts_with(loft::per_file::RECIPE_OPEN)
                        || loft::c::dispatcher_code(l).is_some()
                        || *l == loft::c::DROP_CLOSURE
                        || *l == loft::c::TYPE_NAMED
                        || l.starts_with(loft::c::SIDECAR_OPEN)
                        || *l == loft::c::NET_DEFINE
                }) {
                    seed.push_str(line);
                    seed.push('\n');
                }
            }
        }
    }
    seed
}

/// The program's C as written with every library placed, made whole: each placed file's
/// stored unit in place of what the build wrote for it.  A library this build parsed (a fresh
/// state, a file the program uses for the first time) has its unit stored for the next.
///
/// # Errors
/// A placed file with no stored unit, or a function no one file owns whose copies differ.
pub(crate) fn splice(
    c: &str,
    data: &Data,
    prepared: &Prepared,
    abs_file: &str,
) -> Result<String, String> {
    loft::timeout::checkpoint_phase("per-file/splice");
    let placed: HashSet<String> = data
        .placed_sources
        .iter()
        .filter_map(|&s| loft::headers::source_path(data, s))
        .map(fa::plain_canonical_str)
        .collect();
    let mut head = Vec::new();
    let mut tail = Vec::new();
    let mut stored: HashSet<String> = HashSet::new();
    for (name, body) in units_of(c) {
        let unit = format!("{}{name}*/\n{body}", loft::c::SPLIT_UNIT);
        let path = name.strip_prefix("file ").map(fa::plain_canonical_str);
        match path.as_deref() {
            Some(path) if placed.contains(path) => {}
            Some(path) if path != abs_file && !body.contains(loft::c::SPLIT_PLACED) => {
                let unit = stored_unit(prepared, path, body);
                store_unit(&prepared.units, path, &unit)?;
                stored.insert(path.to_string());
                head.push(unit);
            }
            _ if name == "runtime" => tail.push(unit),
            _ => head.push(unit),
        }
    }
    // A file whose header this build wrote and whose C is no unit has no code of its own, and
    // its unit says so, as a library process stores one: the next build reads the file as built.
    for s in loft::headers::written_sources(data) {
        if let Some(path) = loft::headers::source_path(data, s).map(fa::plain_canonical_str)
            && path != abs_file
            && !stored.contains(&path)
        {
            store_unit(&prepared.units, &path, NO_CODE)?;
        }
    }
    let mut paths: Vec<String> = placed.into_iter().collect();
    paths.sort_unstable();
    for path in &paths {
        let want = unit_file(&prepared.units, path);
        let text = fa::read_to_string(&want).map_err(|_| {
            // What is stored for the file under other inputs, if anything: a unit another
            // build stored under its own switches tells a missing unit from a moved one.
            let prefix = unit_prefix(&prepared.units, path);
            let others: Vec<String> = fa::read_dir(&prepared.units)
                .unwrap_or_default()
                .iter()
                .filter_map(fa::file_name)
                .filter(|n| n.starts_with(&prefix))
                .collect();
            format!(
                "the per-file build has no unit of {path} ({} wanted; stored: {}); remove {} \
                 and build again",
                fa::file_name(&want).unwrap_or_default(),
                if others.is_empty() {
                    "none".to_string()
                } else {
                    others.join(", ")
                },
                prepared.state.display()
            )
        })?;
        if !text.is_empty() && text != NO_CODE {
            head.push(text);
        }
    }
    head.extend(tail);
    check_copies(&head)?;
    record_program_uses(data, prepared);
    // A library with no function body has no unit in the C: its unit says so, as a job stores
    // such a member's, or the next build takes the file for one a failed build left
    // with a header and no unit, and runs its front end again.
    for lib in known_libs(prepared) {
        if lib.keys.as_ref().is_some_and(|k| !k.bodied)
            && !fa::exists(unit_file(&prepared.units, &lib.path))
        {
            store_unit(&prepared.units, &lib.path, NO_CODE)?;
        }
    }
    Ok(head.concat())
}

/// `@PLN249 B10c` — every copy of a function no one file owns is the same text in every unit
/// that holds one: a copy that differs is a fact of the whole program that a unit built apart
/// could not see, refused by name rather than linked.
fn check_copies(units: &[String]) -> Result<(), String> {
    let mut seen: HashMap<&str, (&str, &str)> = HashMap::new();
    for unit in units {
        let name = unit
            .strip_prefix(loft::c::SPLIT_UNIT)
            .and_then(|u| u.split_once("*/"))
            .map_or("", |(n, _)| n);
        let Some(at) = unit.find(loft::c::COPY_MARK) else {
            continue;
        };
        for copy in unit[at..]
            .split(loft::c::COPY_MARK)
            .filter(|c| !c.is_empty())
        {
            let Some((f, text)) = copy.split_once("*/\n") else {
                continue;
            };
            match seen.get(f) {
                Some((other, before)) if *before != text => {
                    return Err(format!(
                        "the per-file build wrote `{f}` differently in unit {other} and unit {name}"
                    ));
                }
                Some(_) => {}
                None => {
                    seen.insert(f, (name, text));
                }
            }
        }
    }
    Ok(())
}

/// The libraries the program's own file uses, by key and file: the next build's start.
fn record_program_uses(data: &Data, prepared: &Prepared) {
    let keys = loft::headers::FileKeys::new(data);
    let places = places(&prepared.hdr);
    let mut text = String::new();
    for d in &prepared.looked {
        text.push_str(&format!("@lib {d}\n"));
    }
    for s in data.uses_of(loft::data::MAIN_SOURCE) {
        if let Some(path) = loft::headers::source_path(data, s) {
            text.push_str(&format!("{}\t{}\n", keys.of(data, s), places.stored(path)));
        }
    }
    let f = prepared.state.join("main.uses");
    let _ = fa::write(&f, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A member another job of the level built first keeps that job's unit, a file of types
    /// alone and one its own job found no code in are stored as [`NO_CODE`], and a file whose functions nobody wrote stops the build — where
    /// each was stored empty, and the link named hundreds of undefined functions.
    #[test]
    fn a_member_without_code_never_empties_the_unit_another_job_stored() {
        let dir = std::env::temp_dir().join(format!("loft_absent_unit_{}", std::process::id()));
        let (hdr, units) = (dir.join("hdr"), dir.join("units"));
        fa::create_dir_all(&hdr).unwrap();
        fa::create_dir_all(&units).unwrap();
        let keys = |label: &str, text: &str| {
            fa::write(with_ext(&header_file(&hdr, label), "keys"), text).unwrap();
        };
        let read = |path: &str| fa::read_to_string(unit_file(&units, path)).unwrap();

        keys("built", "@source 1\n@bodied 1\n");
        store_unit(&units, "/p/built.loft", "int f(void);").unwrap();
        assert_eq!(
            store_absent_unit(&hdr, &units, "/p/built.loft", "built", false),
            Ok(())
        );
        assert_eq!(read("/p/built.loft"), "int f(void);");

        keys("types", "@source 1\n");
        store_unit(&units, "/p/types.loft", "stale").unwrap();
        assert_eq!(
            store_absent_unit(&hdr, &units, "/p/types.loft", "types", false),
            Ok(())
        );
        assert_eq!(read("/p/types.loft"), NO_CODE);

        // Generics beside a `#test`: a function no program's C holds.
        keys("tests", "@source 1\n@bodied 4\n");
        assert_eq!(
            store_absent_unit(&hdr, &units, "/p/tests.loft", "tests", true),
            Ok(())
        );
        assert_eq!(read("/p/tests.loft"), NO_CODE);

        keys("lost", "@source 1\n@bodied 1\n");
        assert!(store_absent_unit(&hdr, &units, "/p/lost.loft", "lost", false).is_err());
        assert!(store_absent_unit(&hdr, &units, "/p/none.loft", "none", false).is_err());
        let _ = fa::remove_dir_all(&dir);
    }
}
